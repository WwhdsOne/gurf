use crate::{File, Finding};
use std::{collections::HashSet, fs, path::Path};

pub fn check(file: &File<'_>, path: &Path, out: &mut Vec<Finding>) {
    let literals: Vec<_> = (1..file.tokens.len())
        .filter(|&i| {
            file.text(i + 1) == "."
                && file.text(i + 2).starts_with(char::is_uppercase)
                && file.text(i + 3) == "{"
                // In "func() pkg.T { ... }" the brace starts the function body.
                && !matches!(file.text(i - 1), "." | ")" | "]" | "*" | "if" | "for" | "switch")
                && unkeyed(file, i + 3)
        })
        .collect();
    if literals.is_empty() {
        return;
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let Ok(dir) = parent.canonicalize() else {
        return;
    };
    let Some((root, module)) = module_root(&dir) else {
        return;
    };
    let mut visited = HashSet::new();
    for token in &file.tokens {
        if !token.text.starts_with(['"', '`']) {
            continue;
        }
        let import = token.text.trim_matches(['"', '`']);
        let Some(rest) = import.strip_prefix(&module) else {
            continue;
        };
        if !visited.insert(import) {
            continue;
        }
        let default = import.rsplit('/').next().unwrap();
        let Some(alias) = file.import(import, default) else {
            continue;
        };
        if !literals.iter().any(|&i| file.text(i) == alias) {
            continue;
        }
        let Some(pkg) = package_dir(root, rest) else {
            continue;
        };
        if pkg == dir {
            continue;
        }
        let expected_package = (file.import(import, "") == Some("")).then_some(default);
        let Some(names) = structs(&pkg, expected_package) else {
            continue;
        };
        for &i in &literals {
            let name = file.text(i + 2);
            if file.text(i) == alias && names.contains(name) {
                out.push(file.finding(
                    i,
                    "VET.composites",
                    format!("{import}.{name} struct literal uses unkeyed fields"),
                ));
            }
        }
    }
}

fn unkeyed(file: &File<'_>, open: usize) -> bool {
    let mut i = open + 1;
    let end = file.pair(open).unwrap_or(open);
    while i < end {
        if file.text(i) == ":" {
            return false;
        }
        i = file.pair(i).unwrap_or(i) + 1;
    }
    end > open + 1
}

pub(crate) fn module_root(dir: &Path) -> Option<(&Path, String)> {
    for root in dir.ancestors() {
        let path = root.join("go.mod");
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(m) if m.is_file() => {}
            _ => return None,
        }
        let src = fs::read_to_string(path).ok()?;
        return src.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            if words.next()? != "module" {
                return None;
            }
            Some((root, words.next()?.trim_matches(['"', '`']).to_owned()))
        });
    }
    None
}

pub(crate) fn package_dir(root: &Path, rest: &str) -> Option<std::path::PathBuf> {
    let mut dir = root.to_owned();
    if rest.is_empty() {
        return Some(dir);
    }
    // An import must never traverse a symlink, a parent directory or another module.
    for part in rest.strip_prefix('/')?.split('/') {
        if part.is_empty()
            || part.starts_with('.')
            || part == "vendor"
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        {
            return None;
        }
        dir.push(part);
        if !dir.symlink_metadata().ok()?.is_dir() {
            return None;
        }
        match dir.join("go.mod").symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return None,
        }
    }
    Some(dir)
}

fn structs(dir: &Path, expected_package: Option<&str>) -> Option<HashSet<String>> {
    let mut names = HashSet::new();
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let filename = entry.file_name();
        let filename = filename.to_str()?;
        if !filename.ends_with(".go")
            || filename.ends_with("_test.go")
            || filename.starts_with(['.', '_'])
            || !entry.file_type().ok()?.is_file()
        {
            continue;
        }
        let src = fs::read_to_string(entry.path()).ok()?;
        if !src.contains("struct") {
            continue;
        }
        let file = File::parse(&src).ok()?;
        if file.text(0) != "package" || expected_package.is_some_and(|p| p != file.text(1)) {
            continue;
        }
        let mut i = 0;
        while i < file.tokens.len() {
            if file.text(i) == "type" && file.text(i + 2) == "struct" && file.text(i + 3) == "{" {
                names.insert(file.text(i + 1).to_owned());
            }
            // Skip entire function bodies and anonymous struct declarations.
            i = file.pair(i).unwrap_or(i) + 1;
        }
    }
    Some(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("go.mod"), "module example.org/app\n").unwrap();
        fs::create_dir(root.path().join("model")).unwrap();
        fs::write(
            root.path().join("model/model.go"),
            r#"package model
type Pair struct { A, B int }
type List []int
type Dict map[int]int
func local() { type Hidden struct { A int } }
"#,
        )
        .unwrap();
        root
    }

    fn findings(dir: &Path, src: &str) -> Vec<Finding> {
        let mut out = Vec::new();
        check(&File::parse(src).unwrap(), &dir.join("main.go"), &mut out);
        out
    }

    #[test]
    fn points_at_the_qualified_type_and_keeps_nested_colons() {
        let root = module();
        let src = r#"package app
import m "example.org/app/model"
var a = &m.Pair{xs[1:][0], 2}
var b = []m.Pair{m.Pair{1, 2}}
var c = m.Pair{A: 1, B: 2}
var d = m.Pair{}
var e = m.List{1, 2}
var f = m.Dict{1: 2}
var g = m.Hidden{1}
var h = m.Unknown{1}
var i = []m.Pair{{1, 2}}
var j = map[string]m.Pair{"k": {1, 2}}
func pair() m.Pair { return m.Pair{} }
var newPair = func() m.Pair { return m.Pair{A: 42} }
"#;
        let out = findings(root.path(), src);
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].line, out[0].column), (3, 10));
        assert_eq!((out[1].line, out[1].column), (4, 18));
        assert_eq!(out[0].code, "VET.composites");
        assert_eq!(
            out[0].message,
            "example.org/app/model.Pair struct literal uses unkeyed fields"
        );
    }

    #[test]
    fn respects_module_and_package_boundaries() {
        let root = module();
        let src = "package app\nimport \"example.org/app/model\"\nvar v = model.Pair{1, 2}";
        assert_eq!(findings(root.path(), src).len(), 1);
        assert!(findings(&root.path().join("model"), src).is_empty());
        for path in [
            "example.org/app2/model",
            "example.org/app/../model",
            "example.org/app//model",
        ] {
            assert!(findings(root.path(), &src.replace("example.org/app/model", path)).is_empty());
        }
        fs::write(
            root.path().join("model/go.mod"),
            "module example.org/app/model",
        )
        .unwrap();
        assert!(findings(root.path(), src).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlinked_directories_and_sources() {
        use std::os::unix::fs::symlink;
        let root = module();
        let other = module();
        let src = "package app\nimport m \"example.org/app/link\"\nvar v = m.Pair{1, 2}";
        let link = root.path().join("link");
        symlink(other.path().join("model"), &link).unwrap();
        assert!(findings(root.path(), src).is_empty());
        fs::remove_file(&link).unwrap();
        fs::create_dir(&link).unwrap();
        symlink(other.path().join("model/model.go"), link.join("file.go")).unwrap();
        assert!(findings(root.path(), src).is_empty());
    }
}
