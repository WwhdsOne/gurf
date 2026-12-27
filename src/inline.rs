//! Read-only diagnostics for Go's //go:fix inline declarations.
use crate::{File, Finding, composites, formatters};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

// golangci-lint v2.14.0 in the comparison suite was compiled with Go 1.27.1.
const STD_VERSION: [u32; 3] = [1, 27, 1];

#[derive(Clone, Copy)]
enum Kind {
    Constant,
    Alias,
    Function,
}

// Public top-level declarations marked //go:fix inline in Go 1.27.
fn standard(path: &str, name: &str) -> Option<Kind> {
    match (path, name) {
        ("reflect", "Ptr") => Some(Kind::Constant),
        ("reflect", "PtrTo")
        | ("go/importer", "For")
        | ("go/types", "NewSignature")
        | (
            "io/ioutil",
            "ReadAll" | "ReadFile" | "WriteFile" | "NopCloser" | "TempDir" | "TempFile",
        ) => Some(Kind::Function),
        _ => None,
    }
}

#[derive(Default)]
struct Exports {
    name: String,
    members: HashMap<String, Kind>,
}

impl Exports {
    fn collect(&mut self, f: &File<'_>) {
        if !f.src.contains("//go:fix inline") {
            return;
        }
        self.name = f.text(1).to_owned();
        for (i, t) in f.tokens.iter().enumerate() {
            let kind = match t.text {
                "const" if f.text(i + 2) == "=" => Kind::Constant,
                "type" if f.text(i + 2) == "=" => Kind::Alias,
                "func" if f.text(i + 2) == "(" => Kind::Function,
                _ => continue,
            };
            if f.src[..t.start]
                .trim_end()
                .lines()
                .next_back()
                .is_some_and(|line| line.trim() == "//go:fix inline")
            {
                self.members.insert(f.text(i + 1).to_owned(), kind);
            }
        }
    }

    fn load(dir: &Path) -> Self {
        let mut exports = Self::default();
        if let Ok(items) = fs::read_dir(dir) {
            for e in items.flatten() {
                let name = e.file_name();
                let name = name.to_string_lossy();
                if name.ends_with(".go")
                    && !name.ends_with("_test.go")
                    && !name.starts_with(['_', '.'])
                    && e.file_type().is_ok_and(|ty| ty.is_file())
                    && let Ok(text) = fs::read_to_string(e.path())
                    && text.contains("//go:fix inline")
                    && let Ok(parsed) = File::parse(&text)
                {
                    exports.collect(&parsed);
                }
            }
        }
        exports
    }
}

fn shadowed(f: &File<'_>, at: usize) -> bool {
    let name = f.text(at);
    let mut j = at;
    while j > 0 {
        j -= 1;
        if f.text(j) == "}" {
            j = f.pair(j).unwrap_or(j);
        } else if f.text(j) == "func" && f.text(j + 1) != "(" {
            break;
        } else if f.text(j) == name
            && j > 0
            && f.text(j - 1) != "."
            && (f.text(j + 1) == ":="
                || matches!(f.text(j - 1), "var" | "const" | "type")
                || (matches!(f.text(j - 1), "(" | ",")
                    && (f.text(j + 1).starts_with(char::is_alphabetic)
                        || matches!(f.text(j + 1), "*" | "["))))
        {
            return true;
        }
    }
    false
}

fn older_than_std(v: &str) -> bool {
    let mut parts = v.split('.');
    let Ok(major) = parts.next().unwrap_or("").parse() else {
        return false;
    };
    let Ok(minor) = parts.next().unwrap_or("").parse() else {
        return false;
    };
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    [major, minor, patch] < STD_VERSION
}

pub fn check_package(dir: &Path, files: &[(&Path, File<'_>)], out: &mut [Vec<Finding>]) {
    let absolute = std::path::absolute(dir).unwrap_or_else(|_| dir.into());
    let module = composites::module_root(&absolute);
    let version = module
        .as_ref()
        .and_then(|(root, _)| fs::read_to_string(root.join("go.mod")).ok())
        .and_then(|src| {
            src.lines().find_map(|line| {
                line.trim()
                    .strip_prefix("go ")?
                    .split_whitespace()
                    .next()
                    .map(str::to_owned)
            })
        });
    let mut local = HashMap::<&str, Exports>::new();
    for (path, f) in files {
        if path.extension().is_some_and(|ext| ext == "go") && f.src.contains("//go:fix inline") {
            local.entry(f.text(1)).or_default().collect(f);
        }
    }
    let mut packages = HashMap::<PathBuf, Exports>::new();
    for ((path, f), findings) in files.iter().zip(out) {
        if path.extension().is_none_or(|ext| ext != "go") {
            continue;
        }
        let own = local.get(f.text(1));
        let mut imported = HashMap::new();
        for imp in formatters::imports(f) {
            if matches!(imp.alias, "_" | ".") {
                continue;
            }
            let default = imp.path.rsplit('/').next().unwrap_or("");
            if matches!(
                imp.path,
                "reflect" | "io/ioutil" | "go/types" | "go/importer"
            ) {
                let alias = if imp.alias.is_empty() {
                    default
                } else {
                    imp.alias
                };
                imported.insert(alias.to_owned(), (imp.path, default.to_owned(), None));
            } else if let Some((root, name)) = &module
                && let Some(rest) = imp.path.strip_prefix(name)
                && let Some(target) = composites::package_dir(root, rest)
            {
                let symbols = packages
                    .entry(target.clone())
                    .or_insert_with(|| Exports::load(&target));
                if !symbols.members.is_empty() {
                    let alias = if imp.alias.is_empty() {
                        symbols.name.as_str()
                    } else {
                        imp.alias
                    };
                    imported.insert(
                        alias.to_owned(),
                        (imp.path, symbols.name.clone(), Some(target)),
                    );
                }
            }
        }
        if imported.is_empty() && own.is_none() {
            continue;
        }
        for (i, token) in f.tokens.iter().enumerate() {
            if i > 0 && matches!(f.text(i - 1), "." | "func" | "type" | "const" | "var") {
                continue;
            }
            let (kind, package, member, std) = if f.text(i + 1) == "." {
                let Some((import, pkg, path)) = imported.get(token.text) else {
                    continue;
                };
                let name = f.text(i + 2);
                let kind = match path {
                    Some(path) => packages[path].members.get(name).copied(),
                    None => standard(import, name),
                };
                let Some(kind) = kind else {
                    continue;
                };
                (kind, pkg.as_str(), i + 2, path.is_none())
            } else if let Some(symbols) = own
                && let Some(kind) = symbols.members.get(token.text)
            {
                (*kind, symbols.name.as_str(), i, false)
            } else {
                continue;
            };
            if shadowed(f, i) {
                continue;
            }
            let name = f.text(member);
            let display = if member == i {
                name.into()
            } else {
                format!("{}.{name}", token.text)
            };
            let (pos, msg) = match kind {
                Kind::Constant => (i, format!("Constant {display} should be inlined")),
                Kind::Alias => (i, format!("Type alias {display} should be inlined")),
                Kind::Function if f.text(member + 1) != "(" => continue,
                Kind::Function if std && version.as_deref().is_some_and(older_than_std) => (
                    member + 1,
                    format!(
                        "cannot inline call to {package}.{name} (declared using go1.27.1) into a file using go{}",
                        version.as_deref().unwrap()
                    ),
                ),
                Kind::Function => (i, format!("Call of {package}.{name} should be inlined")),
            };
            findings.push(f.finding(pos, "VET.inline", msg));
        }
    }
}
