// Configured formatters in "run" report the first edit per file without rewriting it.
use crate::{File, Finding, config::Config};
use serde_json::Value;
use std::collections::HashSet;

pub fn check(f: &File<'_>, cfg: &Config, out: &mut Vec<Finding>) -> Result<(), String> {
    let gofmt = cfg.enabled.contains("gofmt");
    let goimports = cfg.enabled.contains("goimports");
    let gofumpt = cfg.enabled.contains("gofumpt");
    let settings = &cfg.raw["formatters"]["settings"];
    let simplify = settings["gofmt"]["simplify"] != false;
    let format = |simplify| {
        rasp_go::format(f.src, rasp_go::Options { simplify })
            .map(|after| first_difference(f.src, &after))
            .map_err(|err| err.to_string())
    };
    // Formatting also validates syntax, including when all formatters are disabled.
    let simple = gofumpt || (gofmt && simplify);
    let formatted = format(simple)?;
    let plain = if simple && formatted.is_some() && (goimports || (gofmt && !simplify)) {
        format(false)?
    } else {
        formatted
    };
    let mut report = |code, line: Option<usize>| {
        if let Some(line) = line {
            out.push(Finding {
                code,
                line,
                column: 1,
                message: "File is not properly formatted".into(),
            });
        }
    };
    if gofmt {
        report("FMT001", if simplify { formatted } else { plain });
    }
    if goimports || gofumpt {
        let imports = imports(f);
        // Each formatter orders the original imports itself, before Go printing.
        let with_imports = |base: Option<usize>, edit: Option<usize>| {
            if let (Some(line), Some(_), Some(first), Some(last)) =
                (base, edit, imports.first(), imports.last())
                && (first.line.saturating_sub(1)..=last.line).contains(&line)
            {
                return edit;
            }
            base.into_iter().chain(edit).min()
        };
        if goimports {
            let edit = import_edits(f, &imports, &settings["goimports"]);
            report("GOIMPORTS", with_imports(plain, edit));
        }
        if gofumpt {
            let opts = &settings["gofumpt"];
            report(
                "GOFUMPT",
                [
                    with_imports(formatted, std_group(&imports, opts)),
                    crate::gofumpt::first_change(f, opts),
                ]
                .into_iter()
                .flatten()
                .min(),
            );
        }
    }
    Ok(())
}

fn first_difference(src: &str, after: &str) -> Option<usize> {
    if src == after {
        return None;
    }
    let old = src.split_inclusive('\n').collect::<Vec<_>>();
    let new = after.split_inclusive('\n').collect::<Vec<_>>();
    crate::diff::first_edit(&old, &new, 1)
}

#[derive(Clone, Copy)]
pub(crate) struct Import<'a> {
    pub(crate) path: &'a str,
    pub(crate) alias: &'a str,
    identity: &'a str,
    line: usize,
    declaration: usize,
    commented: bool,
    doc_lines: usize,
}

pub(crate) fn imports<'a>(f: &File<'a>) -> Vec<Import<'a>> {
    let mut imports = Vec::new();
    let mut i = 2;
    while i < f.tokens.len() {
        match f.text(i) {
            ";" => {
                i += 1;
                continue;
            }
            "import" => {}
            _ => break,
        }
        let declaration = f.tokens[i].line;
        let start = imports.len();
        let block = f.pair(i + 1);
        let mut j = i + 1 + usize::from(block.is_some());
        let end = block.unwrap_or(j + 1);
        let mut cgo = false;
        while j < end {
            if f.text(j) == ";" {
                j += 1;
                continue;
            }
            let t = f.tokens[j];
            let prev = f.tokens[j - 1];
            let alias = if t.text.starts_with(['"', '`']) {
                ""
            } else {
                j += 1;
                t.text
            };
            let Some(literal) = f.tokens.get(j) else {
                break;
            };
            let path = literal.text.trim_matches(['"', '`']);
            cgo |= path == "C";
            let before = &f.src[prev.start + prev.text.len()..t.start];
            let after = f.src[literal.start + literal.text.len()..]
                .split('\n')
                .next()
                .unwrap_or_default();
            let doc_lines = before
                .lines()
                .skip(1)
                .filter(|s| !s.trim().is_empty())
                .count();
            imports.push(Import {
                path,
                alias,
                identity: &f.src[t.start..literal.start + literal.text.len()],
                line: t.line,
                declaration,
                doc_lines,
                commented: doc_lines > 0 || after.contains('/'),
            });
            j += 1;
        }
        if cgo {
            imports.truncate(start);
        }
        i = block.map_or(j, |close| close + 1);
    }
    imports
}

fn group(path: &str, settings: &Value) -> u8 {
    if settings["local-prefixes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|p| !p.is_empty() && (path.starts_with(p) || path == p.trim_end_matches('/')))
    {
        3
    } else if path.starts_with("appengine") {
        2
    } else {
        u8::from(path.split('/').next().unwrap_or("").contains('.'))
    }
}

fn import_edits(f: &File<'_>, imports: &[Import<'_>], settings: &Value) -> Option<usize> {
    let first = imports.first().map(|imp| imp.declaration);
    if first != imports.last().map(|imp| imp.declaration) {
        return first;
    }
    let change = resolution(f, imports);
    let mut previous_end = None;
    for run in imports.chunk_by(|a, b| b.line <= a.line + 1) {
        // A sorted block of at least two imports leaves a blank before the next doc comment.
        if let Some(end) = previous_end
            && run[0].doc_lines > 0
            && run[0].line == end + run[0].doc_lines + 1
        {
            return change.into_iter().chain(previous_end).min();
        }
        previous_end = run.last().filter(|_| run.len() >= 2).map(|i| i.line);
        if run.len() < 2 {
            continue;
        }
        let mut grouped: Vec<_> = run
            .iter()
            .map(|v| (group(v.path, settings), v.path, v.alias, v.identity))
            .collect();
        if grouped.iter().all(|p| p.0 == grouped[0].0) {
            continue;
        }
        grouped.sort_unstable();
        let old: Vec<_> = run.iter().map(|i| i.identity).collect();
        let mut new = Vec::new();
        let mut previous = grouped[0].0;
        for (key, _, _, path) in grouped {
            if key != previous {
                new.push("");
            }
            new.push(path);
            previous = key;
        }
        let line = crate::diff::first_edit(&old, &new, run[0].line);
        return change.into_iter().chain(line).min();
    }
    change
}

// Unlike goimports, gofumpt gathers standard packages across blank lines.
fn std_group(imports: &[Import<'_>], settings: &Value) -> Option<usize> {
    let first = imports.first()?;
    let module = settings["module-path"]
        .as_str()
        .unwrap_or("")
        .split('/')
        .next()?;
    let mut last = first.line;
    let mut top = true;
    let mut standard = vec![];
    let mut other = vec![];
    let mut pending_gap = false;
    let mut old = vec![];
    for imp in imports {
        if imp.declaration != first.declaration {
            return Some(first.declaration);
        }
        let gap = imp.line > last + 1 && !imp.commented;
        if gap {
            old.push("");
        }
        old.push(imp.identity);
        let entry = (imp.path, imp.alias, imp.identity);
        top &= !gap;
        pending_gap |= gap;
        let root = imp.path.split('/').next()?;
        let external = root.contains('.')
            || root == module
            || imp.path.starts_with("test/")
            || imp.path.starts_with("example/")
            || (!top && !imp.alias.is_empty())
            || ((!top || !other.is_empty()) && imp.commented);
        if external {
            if pending_gap && !other.is_empty() {
                other.push(("", "", ""));
            }
            pending_gap = false;
            other.push(entry);
        } else {
            standard.push(entry);
        }
        last = imp.line;
    }
    standard.sort_unstable();
    if !standard.is_empty() && !other.is_empty() {
        standard.push(("", "", ""));
    }
    if !imports.iter().any(|i| i.commented) {
        for run in other.split_mut(|item| item.0.is_empty()) {
            run.sort_unstable()
        }
    }
    standard.extend(other);
    let standard = standard.into_iter().map(|v| v.2).collect::<Vec<_>>();
    crate::diff::first_edit(&old, &standard, first.line)
}

fn resolution(f: &File<'_>, imports: &[Import<'_>]) -> Option<usize> {
    let mut selectors = HashSet::new();
    let mut names = HashSet::new();
    let mut missing = HashSet::new();
    for (i, t) in f.tokens.iter().enumerate() {
        if i > 0 && f.text(i - 1) == "." {
            continue;
        }
        if f.text(i + 1) == "." {
            selectors.insert(t.text);
            // shortcut: only unambiguous common standard selectors until a package index is available.
            if matches!(
                (t.text, f.text(i + 2)),
                (
                    "fmt",
                    "Print" | "Printf" | "Println" | "Sprintf" | "Errorf" | "Fprintf"
                ) | (
                    "strings",
                    "Join" | "Split" | "TrimSpace" | "Contains" | "NewReader" | "Builder"
                ) | (
                    "json",
                    "Marshal" | "Unmarshal" | "NewDecoder" | "NewEncoder"
                ) | ("errors", "New" | "Is" | "As" | "Join")
                    | (
                        "os",
                        "Args" | "ReadFile" | "WriteFile" | "Stdout" | "Stderr" | "Getenv"
                    )
                    | ("context", "Context" | "Background" | "TODO")
                    | ("time", "Now" | "Sleep" | "Second" | "Duration" | "Time")
                    | (
                        "http",
                        "Request" | "ResponseWriter" | "ListenAndServe" | "Client"
                    )
            ) {
                missing.insert(t.text);
            }
        } else if t
            .text
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_lowercase)
        {
            names.insert(t.text);
        }
    }
    let mut seen = HashSet::new();
    for imp in imports {
        let mut parts = imp.path.rsplit('/');
        let base = parts.next()?;
        let versioned = base
            .strip_prefix('v')
            .is_some_and(|n| n.parse::<u32>().is_ok());
        let package = if versioned {
            parts.next().unwrap_or(base)
        } else {
            base
        };
        let assumed = package
            .strip_prefix("go-")
            .unwrap_or(package)
            .split(|c: char| c != '_' && !c.is_alphanumeric())
            .next()?;
        missing.remove(assumed);
        if versioned
            && imp.alias.is_empty()
            && selectors.contains(base)
            && !names.contains(base)
            && !selectors.contains(assumed)
        {
            return Some(imp.line);
        }
        if matches!(imp.alias, "_" | ".") {
            continue;
        }
        if imp.alias.is_empty()
            && !versioned
            && !assumed.is_empty()
            && !seen.insert(assumed)
            && selectors.contains(assumed)
            && selectors
                .iter()
                .any(|s| s.len() > assumed.len() && s.starts_with(assumed) && !names.contains(s))
        {
            return Some(imp.line);
        }
        let name = if imp.alias.is_empty() {
            // A third-party package's declared name can differ from its import path.
            if imp.path.contains('.')
                || imp.path.contains('-')
                || matches!(imp.path, "math/rand/v2" | "encoding/json/v2")
            {
                continue;
            }
            base
        } else {
            imp.alias
        };
        if !selectors.contains(name) {
            return Some(if imports.len() == 1 {
                imp.declaration
            } else {
                imp.line
            });
        }
    }
    if missing.iter().any(|s| !names.contains(s)) {
        return Some(imports.first().map_or_else(
            || f.tokens.get(1).map_or(1, |p| p.line + 1),
            |i| i.declaration,
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(src: &str, fmt: &str, settings: Value) -> Option<usize> {
        let mut cfg = Config::parse(
            ["--no-config", "--enable-only", fmt]
                .map(Into::into)
                .into_iter(),
            true,
        )
        .unwrap();
        cfg.raw["formatters"]["settings"][fmt] = settings;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &cfg, &mut out).unwrap();
        assert!(out.len() <= 1);
        out.first().map(|f| f.line)
    }

    #[test]
    fn import_groups_respect_existing_sections_and_local_prefixes() {
        let src = "package p\n\nimport (\n\t_ \"a.io/a\"\n\t_ \"b.io/team\"\n)\n";
        let local = json!({"local-prefixes":["b.io/team/"]});
        assert_eq!(run(src, "goimports", Value::Null), None);
        assert_eq!(run(src, "goimports", local.clone()), Some(4));
        let split = src.replace("a.io/a\"\n", "a.io/a\"\n\n");
        assert_eq!(run(&split, "goimports", local), None);
        let src = "package p\n\nimport (\n\t\"fmt\"\n\t\"mylib/log\"\n)\n\nfunc f() { fmt.Print(log.Name) }\n";
        assert_eq!(run(src, "gofumpt", Value::Null), None);
        assert_eq!(
            run(src, "gofumpt", json!({"module-path":"mylib/core"})),
            Some(4)
        );
    }

    #[test]
    fn import_resolution_is_conservative_about_shadowed_selectors_and_cgo() {
        let ok = "package p\n\n// #include <stdlib.h>\nimport \"C\"\n\nimport (\n\t. \"fmt\"\n\t_ \"net/http/pprof\"\n\talias \"strings\"\n)\n\nfunc f(fmt Logger) { fmt.Println(alias.TrimSpace(\"ok\")) }\n";
        assert_eq!(run(ok, "goimports", Value::Null), None);
        let src = "package p\n\nimport \"fmt\"\n\nfunc f() { println(\"fmt.Println\") }\n";
        assert_eq!(run(src, "goimports", Value::Null), Some(3));
        let src = "package p\n\nfunc f() { fmt.Println(1) }\n";
        assert_eq!(run(src, "goimports", Value::Null), Some(2));
        assert_eq!(run(src, "gofumpt", Value::Null), None);
    }

    #[test]
    fn import_positions_follow_the_first_diff_anchor() {
        for (names, line) in [
            (vec!["a.io/q", "time"], 4),
            (vec!["a.io/q", "b.io/b", "time"], 3),
            (vec!["fmt", "a.io/q", "b.io/b", "time"], 4),
            (vec!["fmt", "a.io/q", "time"], 5),
        ] {
            let items = names
                .iter()
                .map(|s| format!("\t_ \"{s}\"\n"))
                .collect::<String>();
            let src = format!("package p\n\nimport (\n{items})\n");
            for tool in ["goimports", "gofumpt"] {
                assert_eq!(run(&src, tool, Value::Null), Some(line), "{src}");
            }
        }
    }

    #[test]
    fn go_import_names_use_version_and_go_prefix_conventions() {
        let src = "package p\n\nimport \"a.io/go-json\"\n\nfunc f() { json.Marshal(1) }\n";
        assert_eq!(run(src, "goimports", Value::Null), None);
        let versioned = "package p\n\nimport \"a.io/api/v1\"\n\nfunc f() { v1.Call() }\n";
        assert_eq!(run(versioned, "goimports", Value::Null), Some(3));
        assert_eq!(
            run(
                &versioned.replace("import ", "import v1 "),
                "goimports",
                Value::Null
            ),
            None
        );
    }
    #[test]
    fn preserves_leading_comments_separately_from_trailing_comments() {
        let src = "package p\n\nimport (\n\t\"time\"\n\n\t_ \"x.org/plugin\" // registration\n\t\"abc/p\"\n)\n\nfunc f() { p.Sleep(time.Second) }\n";
        assert_eq!(run(src, "gofumpt", Value::Null), Some(3));
        let src = "package p\n\nimport (\n\t_ \"g.io/a\"\n\t_ \"os\"\n\t_ \"a.io/b\"\n)\n";
        for tool in ["goimports", "gofumpt"] {
            assert_eq!(run(src, tool, Value::Null), Some(4));
        }
    }

    #[test]
    fn mixed_imports_keep_the_original_breaks_when_standard_packages_move() {
        let src = "package p\n\nimport (\n\t\"os\"\n\n\t\"x.org/pkg\"\n\n\t\"abc/p\"\n\tq \"abc/q\"\n)\n\nfunc f() { pkg.Show(os.Args, p.Name, q.Name) }\n";
        assert_eq!(run(src, "gofumpt", Value::Null), Some(3));
        let comments = "package p\n\nimport (\n\t_ \"x.io/a\"\n\t// Optional packages\n\t_ \"x.io/b\"\n\t_ \"x.io/c\"\n\t_ \"time\"\n)\n";
        assert_eq!(run(comments, "goimports", Value::Null), Some(5));
    }
    #[test]
    fn comment_after_a_sorted_import_block_starts_a_new_section() {
        let src = "package p\n\nimport (\n\t_ \"x.io/a\"\n\t_ \"x.io/b\"\n\t// plugin\n\t_ \"x.io/c\"\n)\n";
        assert_eq!(run(src, "goimports", Value::Null), Some(5));
        let spaced = src.replace("\t// plugin", "\n\t// plugin");
        assert_eq!(run(&spaced, "goimports", Value::Null), None);
    }
    #[test]
    fn conflicting_unaliased_imports_can_require_an_explicit_package_name() {
        let imports = "package p\n\nimport (\n\t\"a.io/cli\"\n\t\"b.io/cli\"\n)\n\nfunc f() { cli.Init(); clicomplete.Init() }\n";
        assert_eq!(run(imports, "goimports", Value::Null), Some(5));
    }

    #[test]
    fn simplification_is_independent_of_import_formatting() {
        let src = "package p\n\nvar x = []struct{ N int }{struct{ N int }{1}}\n";
        assert_eq!(run(src, "gofmt", json!({"simplify":false})), None);
        assert_eq!(run(src, "goimports", Value::Null), None);
        assert_eq!(run(src, "gofumpt", Value::Null), Some(3));
    }
}
