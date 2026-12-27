//! Optional local unused diagnostics. Resolve reads to the innermost active
//! declaration, including reads captured by nested functions.
use super::{Brace, end_of, ident, last_name, specs};
use crate::{File, Finding, revive};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

struct Binding {
    at: usize,
    start: usize,
    end: usize,
    report: bool,
}

pub(super) fn check(
    files: &[(&Path, File<'_>)],
    settings: &Value,
    out: &mut Vec<(usize, Finding)>,
    live: &HashSet<(usize, usize)>,
) {
    let parameters = settings["parameters-are-used"] == false;
    let variables = settings["local-variables-are-used"] == false;
    let post_reads = settings["post-statements-are-reads"] == true;
    if !parameters && !variables {
        return;
    }
    for (index, (path, f)) in files.iter().enumerate() {
        if !path.extension().is_some_and(|e| e == "go")
            || (settings["generated-is-used"] != false && f.is_generated())
        {
            continue;
        }
        let mut bindings = HashMap::<&str, Vec<Binding>>::new();
        let mut writes = HashSet::new();
        let mut scopes = Vec::new();
        let mut i = 0;
        while i < f.tokens.len() {
            while scopes.last().is_some_and(|&end| end <= i) {
                scopes.pop();
            }
            if f.text(i) == "func"
                && let Some((name, args)) = revive::signature(f, i)
                && let Some(body) = revive::function_body(f, f.pair(args).unwrap() + 1)
            {
                let end = f.pair(body).unwrap();
                if name.is_some_and(|n| !live.contains(&(index, n))) {
                    i = end + 1;
                    continue;
                }
                for at in revive::parameter_names(f, args) {
                    bindings.entry(f.text(at)).or_default().push(Binding {
                        at,
                        start: body + 1,
                        end,
                        report: parameters,
                    });
                }
                scopes.push(end);
                i = body + 1;
                continue;
            }
            let Some(&end) = scopes.last() else {
                i += 1;
                continue;
            };
            match f.text(i) {
                "{" => scopes.push(f.pair(i).unwrap()),
                "var" => {
                    let mut add = |a, b| {
                        for at in (a..=last_name(f, a, b)).step_by(2) {
                            writes.insert(at);
                            if ident(f.text(at)) && f.text(at) != "_" {
                                bindings.entry(f.text(at)).or_default().push(Binding {
                                    at,
                                    start: b,
                                    end,
                                    report: variables,
                                });
                            }
                        }
                    };
                    if f.text(i + 1) == "(" {
                        for (a, b) in specs(f, i + 2, f.pair(i + 1).unwrap()) {
                            add(a, b);
                        }
                    } else if i + 1 < end {
                        add(i + 1, end_of(f, i + 1, end));
                    }
                }
                "=" | ":=" if i > 0 => {
                    let mut first = i - 1;
                    while first >= 2 && f.text(first - 1) == "," && ident(f.text(first - 2)) {
                        first -= 2;
                    }
                    let mut scope = end;
                    let mut start = i + 1;
                    if f.text(i) == ":=" {
                        if first > 0
                            && matches!(f.text(first - 1), "for" | "if" | "switch")
                            && let Some(body) = crate::ineffassign::control_body(f, i + 1, end)
                        {
                            scope = f.pair(body).unwrap();
                            if f.text(scope + 1) == "else" && f.text(scope + 2) == "{" {
                                scope = f.pair(scope + 2).unwrap();
                            }
                            start = end_of(f, i + 1, body);
                        } else {
                            start = end_of(f, i + 1, end);
                        }
                    }
                    for at in (first..i).step_by(2) {
                        let name = f.text(at);
                        if !ident(name) || name == "_" {
                            continue;
                        }
                        writes.insert(at);
                        if f.text(i) == ":=" {
                            let vars = bindings.entry(name).or_default();
                            // A short declaration may reuse a name in the same scope.
                            if !vars.iter().rev().any(|v| v.end == scope && v.start <= at) {
                                vars.push(Binding {
                                    at,
                                    start,
                                    end: scope,
                                    report: variables,
                                });
                            }
                        }
                    }
                }
                "++" | "--" if !post_reads => {
                    writes.insert(i - 1);
                }
                "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "&^=" => {
                    writes.insert(i - 1);
                }
                _ => {}
            }
            i += 1;
        }

        let mut blocks = Vec::new();
        for (i, t) in f.tokens.iter().enumerate() {
            match t.text {
                "{" => {
                    blocks.push(Brace::new(f, i, None, blocks.last()));
                    continue;
                }
                "}" => {
                    blocks.pop();
                    continue;
                }
                _ => {}
            }
            if t.text == "_"
                || (i > 0 && f.text(i - 1) == ".")
                || (f.text(i + 1) == ":"
                    && i > 0
                    && blocks.last().is_some_and(|b| is_field_or_label(f, b, i)))
                || writes.contains(&i)
            {
                continue;
            }
            if let Some(vars) = bindings.get_mut(t.text)
                && !vars.iter().any(|v| v.at == i)
                && let Some(v) = vars.iter_mut().rev().find(|v| v.start <= i && i < v.end)
            {
                v.report = false;
            }
        }
        for v in bindings.into_values().flatten().filter(|v| v.report) {
            out.push((
                index,
                f.finding(v.at, "UNUSED", format!("var {} is unused", f.text(v.at))),
            ));
        }
    }
}

// A colon also occurs after a slice bound, switch case or map key, all reads.
fn is_field_or_label(f: &File<'_>, block: &Brace<'_>, at: usize) -> bool {
    let prev = f.text(at - 1);
    if matches!(prev, "[" | "case") || block.element.is_some() {
        return false;
    }
    matches!(prev, "{" | "," | ";") || f.tokens[at - 1].line < f.tokens[at].line
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(src: &str, params: bool, locals: bool, post: bool) -> Vec<String> {
        let files = [(Path::new("example.go"), File::parse(src).unwrap())];
        let settings = json!({
            "parameters-are-used":!params,
            "local-variables-are-used":!locals,
            "post-statements-are-reads":post
        });
        super::super::check_with_settings(&files, &settings)
            .into_iter()
            .map(|(_, f)| f.message)
            .collect()
    }

    #[test]
    fn generated_objects_are_implicitly_used_by_default() {
        let src = "// Code generated by gen. DO NOT EDIT.\npackage p\nfunc Add(arg int){}";
        assert!(names(src, true, true, false).is_empty());
    }

    #[test]
    fn parameter_liveness_respects_captures_writes_and_shadowing() {
        let src = r#"package p
func Show(n, other int, _ string) (total int) {
    if n > 0 { other := n; println(other) }
    go func(s string) { println(n) }("")
    return
}"#;
        assert_eq!(
            names(src, true, false, false),
            ["var other is unused", "var _ is unused", "var s is unused"]
        );
        assert!(names(src, false, true, false).is_empty());
    }
    #[test]
    fn a_slice_bound_map_key_and_range_body_are_reads() {
        let src = r#"package p
type S struct { n int }
func Filter(data []int, offset, key, n int) {
    _ = data[offset:]
    _ = map[int]int{1: 1, key: 3}
    _ = S{n: 3}
    _ = map[int]S{1: {n: 3}}
    for _, v := range []int{1,2} { println(v) }
}"#;
        assert_eq!(names(src, true, true, false), ["var n is unused"]);
    }

    #[test]
    fn skip_reads_in_the_initializer_and_restore_the_outer_variable() {
        let src = r#"package p
func Count(n int, data []int) {
    if n := n+1; n>0 { println(n) }
    for _, value := range data { value++ }
    var count int
    count++
}"#;
        assert_eq!(
            names(src, true, true, false),
            ["var value is unused", "var count is unused"]
        );
        assert!(names(src, true, true, true).is_empty());
    }
}
