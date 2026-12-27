//! Local Go directory walk callback policy (G122).
use super::{config::Source, flow::package};
use crate::{
    File,
    complexity::header,
    errcheck::syntax::{end_of, ident, spans},
};
use std::collections::{HashMap, HashSet};

const MESSAGE: &str = "Filesystem operation in filepath.Walk/WalkDir callback uses race-prone path; consider root-scoped APIs (e.g. os.Root) to prevent symlink TOCTOU traversal";

// Match gosec v2.29.0's walk_symlink_race.go by actual import and argument index.
pub(super) fn check(s: &Source<'_>, mut emit: impl FnMut(usize, &'static str, &'static str)) {
    let f = s.f;
    let fp = f.import("path/filepath", "filepath");
    let fs = f.import("io/fs", "fs");
    if fp.is_none() && fs.is_none() {
        return;
    }
    let os = f.import("os", "os");
    let ioutil = f.import("io/ioutil", "ioutil");
    if os.is_none() && ioutil.is_none() {
        return;
    }
    let mut named = HashMap::new();
    let mut callbacks = Vec::new();
    for i in 0..f.tokens.len() {
        if f.text(i) == "func" && ident(f.text(i + 1)) && f.text(i + 2) == "(" {
            named.insert(f.text(i + 1), i);
        }
        if !matches!(f.text(i + 2), "Walk" | "WalkDir") || f.text(i + 3) != "(" {
            continue;
        }
        let arg = if fp.is_some_and(|pkg| package(f, i, pkg)) {
            1
        } else if f.text(i + 2) == "WalkDir" && fs.is_some_and(|pkg| package(f, i, pkg)) {
            2
        } else {
            continue;
        };
        if let Some(&span) = spans(f, i + 3, false).get(arg) {
            callbacks.push(span);
        }
    }
    let mut scanned = HashSet::new();
    for (mut at, mut end) in callbacks {
        // Resolve a literal, a named function or a short chain of local bindings.
        for _ in 0..20 {
            while f.text(at) == "(" && f.pair(at) == Some(end - 1) {
                at += 1;
                end -= 1;
            }
            if f.text(at) == "func" {
                break;
            }
            if at + 1 != end || !ident(f.text(at)) {
                break;
            }
            let init = s.init(at);
            if init == at {
                if s.declaration(at).is_none()
                    && let Some(&decl) = named.get(f.text(at))
                {
                    at = decl;
                }
                break;
            }
            at = init;
            end = end_of(f, at);
        }
        if f.text(at) == "func" && scanned.insert(at) {
            scan(f, at, os, ioutil, |pos| emit(pos, "G122", MESSAGE));
        }
    }
}

fn path_count(f: &File<'_>, i: usize, os: Option<&str>, ioutil: Option<&str>) -> usize {
    if f.text(i + 3) != "(" {
        return 0;
    }
    let name = f.text(i + 2);
    if os.is_some_and(|pkg| package(f, i, pkg)) {
        match name {
            "Rename" | "Symlink" | "Link" => 2,
            "Open" | "OpenFile" | "Create" | "WriteFile" | "ReadFile" | "Remove" | "RemoveAll"
            | "Mkdir" | "MkdirAll" | "Chmod" | "Chown" | "Lchown" | "Chtimes" => 1,
            _ => 0,
        }
    } else {
        usize::from(
            matches!(name, "ReadFile" | "WriteFile")
                && ioutil.is_some_and(|pkg| package(f, i, pkg)),
        )
    }
}

fn derived(f: &File<'_>, paths: &HashSet<&str>, start: usize, end: usize) -> bool {
    (start..end).any(|i| paths.contains(f.text(i)) && f.text(i - 1) != "." && f.text(i + 1) != ":")
}

fn scan(
    f: &File<'_>,
    at: usize,
    os: Option<&str>,
    ioutil: Option<&str>,
    mut report: impl FnMut(usize),
) {
    let Some(h) = header(f, at) else { return };
    let first = at + 2 + usize::from(h.name.is_some());
    let param = f.text(first);
    if f.text(h.body) != "{" || !ident(param) || param == "_" || f.text(first + 1) == "," {
        return;
    }
    let mut paths = HashSet::from([param]);
    let mut shadows = Vec::new();
    let mut i = h.body + 1;
    let end = f.pair(h.body).unwrap_or(i);
    while i < end {
        if f.text(i) == "func"
            && let Some(nested) = header(f, i)
            && f.text(nested.body) == "{"
        {
            // A nested function has its own body in the upstream SSA representation.
            i = f.pair(nested.body).unwrap_or(nested.body) + 1;
            continue;
        }
        if f.text(i) == "{" {
            shadows.push(Vec::new());
        } else if f.text(i) == "}"
            && let Some(changes) = shadows.pop()
        {
            for (name, had_path) in changes.into_iter().rev() {
                if had_path {
                    paths.insert(name);
                } else {
                    paths.remove(name);
                }
            }
        }
        let name = f.text(i);
        if ident(name)
            && name != "_"
            && !matches!(f.text(i - 1), "." | ",")
            && matches!(f.text(i + 1), ":=" | "=")
        {
            let rhs = i + 2;
            let depends = derived(f, &paths, rhs, end_of(f, rhs).min(end));
            let declaration = f.text(i + 1) == ":=" || f.text(i - 1) == "var";
            if declaration && let Some(changes) = shadows.last_mut() {
                changes.push((name, paths.contains(name)));
            }
            if depends {
                paths.insert(name);
            } else if declaration || shadows.is_empty() {
                paths.remove(name);
            }
        }
        let count = path_count(f, i, os, ioutil);
        if count > 0
            && spans(f, i + 3, false)
                .into_iter()
                .take(count)
                .any(|(a, b)| derived(f, &paths, a, b))
        {
            let prev = f.text(i - 1);
            report(if matches!(prev, "go" | "defer") {
                i - 1
            } else {
                i + 3
            });
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(src: &str) -> Vec<usize> {
        let f = File::parse(src).unwrap();
        let mut out = Vec::new();
        check(&Source::new(&f), |i, code, msg| {
            assert_eq!((code, msg), ("G122", MESSAGE));
            out.push(f.tokens[i].line);
        });
        out.sort_unstable();
        out
    }

    #[test]
    fn named_and_local_callbacks_use_imports_and_report_once() {
        let src = r#"package p
import ("io/fs"; "os"; fp "path/filepath")
func inspect(dir string, tree fs.FS, root *os.Root) {
    _ = fs.WalkDir(tree, ".", visit)
    _ = fp.WalkDir(dir, visit)
    _ = fp.Walk(dir, func(p string, _ fs.FileInfo, err error) error {
        _, _ = root.Open(p)
        _, _ = os.Open(dir)
        _, err = os.Open(p)
        return err
    })
}
func visit(path string, _ fs.DirEntry, err error) error {
    name := fp.Clean(path)
    _, err = os.Open(name)
    return err
}"#;
        assert_eq!(findings(src), [9, 15]);
    }

    #[test]
    fn ignores_independent_names_nested_functions_and_shadowed_variables() {
        let src = r#"package p
import ("io/fs"; files "os"; "path/filepath")
func walk(root string) {
    cb := func(path string, _ fs.DirEntry, err error) error {
        if err != nil { path := root; _, _ = files.Open(path) }
        _ = func() { _, _ = files.Open(path) }
        _, _ = files.Open(filepath.Clean(path))
        path = root
        _, _ = files.Open(path)
        return err
    }
    alias := cb
    _ = filepath.WalkDir(root, alias)
}
func unused(path string) { _, _ = files.Open(path) }"#;
        assert_eq!(findings(src), [7]);
    }
}
