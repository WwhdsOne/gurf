use super::{ident, imports, raw, seq, shadowed};
use crate::{File, Finding};
use std::collections::HashMap;

// Return the first top-level delimiter, ignoring nested expressions.
fn find(f: &File<'_>, mut at: usize, end: usize, stop: &[&str]) -> usize {
    while at < end && !stop.contains(&f.text(at)) {
        at = f.pair(at).filter(|&j| j > at).unwrap_or(at) + 1;
    }
    at
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, test: bool) {
    let mut seen = HashMap::new();
    let mut packages = HashMap::new();
    for (i, name, path) in imports(f) {
        let pos = i - usize::from(f.text(i - 1) == name);
        packages.insert(name, path);
        if name == "." && !test {
            out.push(f.finding(pos, "ST1001", "should not use dot imports"));
        }
        if let Some(first) = seen.insert(path, pos)
            && name != "_"
        {
            out.push(f.finding(
                first,
                "ST1019",
                format!("package {path:?} is being imported more than once"),
            ));
            out.push(f.finding(
                pos,
                "ST1019(related information)",
                format!("other import of {path:?}"),
            ));
        }
    }
    let mut scope = 0;
    for (i, t) in f.tokens.iter().enumerate() {
        let mut emit = |code, msg: &str| out.push(f.finding(i, code, msg));
        match t.text {
            "{" => scope += 1,
            "}" => scope -= 1,
            "if" => {
                if i >= 2 && seq(f, i - 2, &["for", "{"]) {
                    let block = find(f, i + 1, f.tokens.len(), &["{", ";", "}"]);
                    if seq(f, block, &["{", "break", "}"]) && f.text(block + 3) != "else" {
                        emit("QF1006", "could lift into loop condition");
                    }
                }
                if f.text(i.saturating_sub(1)) != "else"
                    && let Some(tag) = if_tag(f, i)
                {
                    emit("QF1003", &format!("could use tagged switch on {tag}"));
                }
            }
            "switch" => switch(f, i, out),
            "!" if f.text(i + 1) == "(" => {
                let end = f.pair(i + 1).unwrap();
                if find(
                    f,
                    i + 2,
                    end,
                    &["==", "!=", "&&", "||", "<", ">", "<=", ">="],
                ) < end
                {
                    emit("QF1001", "could apply De Morgan's law");
                }
            }
            "-" | "/" | "%" | "^" | "&" | "|" | "&&" | "||" | "&^"
                if i >= 2
                    && ident(f.text(i - 1))
                    && f.text(i - 1) == f.text(i + 1)
                    && (!matches!(t.text, "&&" | "||")
                        || (matches!(
                            f.text(i - 2),
                            "if" | "(" | "return" | "=" | ":=" | "case"
                        ) && matches!(f.text(i + 2), ")" | "{" | ":" | "}" | ";")))
                    && !matches!(f.text(i - 2), "." | "+" | "-" | "*" | "/" | "%" | "&" | "|")
                    && !matches!(
                        f.text(i + 2),
                        "." | "(" | "[" | "+" | "-" | "*" | "/" | "%" | "&" | "|"
                    ) =>
            {
                out.push(f.finding(
                    i - 1,
                    "SA4000",
                    format!(
                        "identical expressions on the left and right side of the '{}' operator",
                        t.text
                    ),
                ));
            }
            "append" if i > 0 && matches!(f.text(i - 1), "=" | ":=") && f.text(i + 1) == "(" => {
                let end = f.pair(i + 1).unwrap();
                if end > i + 2 && find(f, i + 2, end, &[",", "..."]) == end {
                    emit("SA4021", "x = append(y) is equivalent to x = y");
                }
            }
            "func" if scope == 0 => {
                let mut p = i + 1;
                if f.text(p) == "(" {
                    p = f.pair(p).unwrap() + 1;
                }
                p += 1;
                if f.text(p) == "[" {
                    p = f.pair(p).unwrap() + 1;
                }
                if f.text(p) == "("
                    && let Some(r) = f.pair(p).map(|j| j + 1)
                    && seq(f, r, &["(", "error", ","])
                    && f.text(f.pair(r).unwrap() - 1) != "error"
                {
                    out.push(f.finding(
                        r + 1,
                        "ST1008",
                        "error should be returned as the last argument",
                    ));
                }
            }
            _ => {}
        }
        if f.text(i + 1) != "." || f.text(i + 3) != "(" || (i > 0 && f.text(i - 1) == ".") {
            continue;
        }
        let Some(&pkg) = packages.get(t.text) else {
            continue;
        };
        let method = f.text(i + 2);
        let end = f.pair(i + 3).unwrap();
        match (pkg, method) {
            ("strings" | "bytes", "Replace" | "SplitN" | "SplitAfterN")
                if end >= 3 && seq(f, end - 3, &[",", "-", "1"]) && !shadowed(f, i) =>
            {
                let alt = if method == "Replace" {
                    "ReplaceAll"
                } else {
                    method.trim_end_matches('N')
                };
                out.push(f.finding(i, "QF1004", format!("could use {pkg}.{alt} instead")));
            }
            ("strings" | "bytes", "Index" | "IndexAny" | "IndexRune")
                if t.text == pkg && !shadowed(f, i) =>
            {
                let op = f.text(end + 1);
                if (matches!(op, "<" | ">=") && f.text(end + 2) == "0")
                    || (matches!(op, "==" | "!=" | ">") && seq(f, end + 2, &["-", "1"]))
                {
                    let prefix = if matches!(op, "==" | "<") { "!" } else { "" };
                    let comma = find(f, i + 4, end, &[","]);
                    if comma < end {
                        out.push(f.finding(
                            i,
                            "S1003",
                            format!(
                                "should use {prefix}{pkg}.Contains{}({}, {}) instead",
                                &method[5..],
                                raw(f, i + 4, comma),
                                raw(f, comma + 1, end)
                            ),
                        ));
                    }
                }
            }
            ("errors", "New") | ("fmt", "Errorf") if !shadowed(f, i) => {
                if scope == 0 && i >= 2 && f.text(i - 1) == "=" && ident(f.text(i - 2)) {
                    let name = f.text(i - 2);
                    let prefix = if name.starts_with(char::is_uppercase) {
                        "Err"
                    } else {
                        "err"
                    };
                    if !name.starts_with(prefix) {
                        out.push(f.finding(
                            i - 2,
                            "ST1012",
                            format!("error var {name} should have name of the form {prefix}Foo"),
                        ));
                    }
                }
                let lit = f.text(i + 4);
                if test
                    || scope == 0
                    || !lit.starts_with(['"', '`'])
                    || !matches!(f.text(i + 5), "," | ")")
                {
                    continue;
                }
                let s = lit.trim_matches(['"', '`']);
                if s.ends_with(['.', ':', '!', '\n']) || s.ends_with("\\n") {
                    out.push(f.finding(
                        i,
                        "ST1005",
                        "error strings should not end with punctuation or newlines",
                    ));
                }
                if let Some((first, _)) = s.split_once(' ')
                    && first.starts_with(char::is_uppercase)
                    && !first
                        .chars()
                        .skip(1)
                        .any(|c| c.is_uppercase() || c.is_numeric() || c == '(')
                    && !f.src.contains(&format!("func {first}("))
                    && !f.src.contains(&format!("type {first} "))
                {
                    out.push(f.finding(i, "ST1005", "error strings should not be capitalized"));
                }
            }
            (
                "context",
                "WithCancel" | "WithTimeout" | "WithValue" | "WithDeadline" | "WithCancelCause",
            )
            | ("net/http", "NewRequestWithContext")
                if f.text(i + 4) == "nil" && !shadowed(f, i) =>
            {
                out.push(super::nil_context(f, i + 4));
            }
            ("os/signal", "Notify") if !shadowed(f, i) => {
                if let Some(j) = (0..i)
                    .rev()
                    .find(|&j| seq(f, j, &[f.text(i + 4), ":=", "make", "(", "chan"]))
                    && f.pair(j + 3) == Some(j + 8)
                {
                    out.push(f.finding(
                        i + 4,
                        "SA1017",
                        "the channel used with signal.Notify should be buffered",
                    ));
                }
                for j in i + 4..end {
                    if f.text(j + 1) == "."
                        && matches!(f.text(j + 2), "SIGKILL" | "SIGSTOP" | "Kill")
                        && matches!(packages.get(f.text(j)), Some(&"syscall" | &"os"))
                    {
                        let signal = raw(f, j, j + 3);
                        out.push(f.finding(
                            j,
                            "SA1016",
                            format!("{signal} cannot be trapped (did you mean syscall.SIGTERM?)"),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
}

fn comparable<'a>(
    f: &File<'a>,
    mut start: usize,
    end: usize,
    tag: &mut Option<&'a str>,
) -> Option<()> {
    while start < end {
        let eq = find(f, start, end, &["==", "!=", "&&", "||", ","]);
        if eq >= end || f.text(eq) != "==" || !ident(f.text(start)) {
            return None;
        }
        let name = raw(f, start, eq);
        if tag.is_some_and(|t| t != name) {
            return None;
        }
        *tag = Some(name);
        let next = find(f, eq + 1, end, &["||", ",", "&&"]);
        if next < end && f.text(next) == "&&"
            || (start..next).any(|n| matches!(f.text(n), "(" | "<-"))
        {
            return None;
        }
        start = next + 1;
    }
    Some(())
}

fn if_tag<'a>(f: &File<'a>, mut i: usize) -> Option<&'a str> {
    let mut tag = None;
    let mut count = 0;
    loop {
        let open = find(f, i + 1, f.tokens.len(), &["{", ";", "}"]);
        if f.text(open) != "{" {
            return None;
        }
        let end = f.pair(open)?;
        if !seq(f, end + 1, &["else", "if"]) && count == 0 {
            return None;
        }
        comparable(f, i + 1, open, &mut tag)?;
        if (open..end).any(|n| matches!(f.text(n), "break" | "continue" | "fallthrough")) {
            return None;
        }
        count += 1;
        if !seq(f, end + 1, &["else", "if"]) {
            return tag;
        }
        i = end + 2;
    }
}

fn switch(f: &File<'_>, i: usize, out: &mut Vec<Finding>) {
    let name = f.text(i + 1);
    let typed = ident(name) && seq(f, i + 2, &[".", "(", "type", ")", "{"]);
    let open = i + if typed { 6 } else { 1 };
    if f.text(open) != "{" {
        return;
    }
    let end = f.pair(open).unwrap();
    let mut tag = None;
    let mut j = open + 1;
    let mut related = vec![];
    while j < end {
        if f.text(j) != "case" {
            j = f.pair(j).unwrap_or(j) + 1;
            continue;
        }
        let colon = find(f, j + 1, end, &[":"]);
        if !typed {
            if comparable(f, j + 1, colon, &mut tag).is_none() {
                return;
            }
        } else if find(f, j + 1, colon, &[","]) == colon {
            let expected = raw(f, j + 1, colon);
            let next = find(f, colon + 1, end, &["case", "default"]);
            for k in colon + 1..next {
                if seq(f, k, &[name, ".", "("]) && raw(f, k + 3, f.pair(k + 2).unwrap()) == expected
                {
                    related.push(f.finding(
                        k,
                        "S1034(related information)",
                        "could eliminate this type assertion",
                    ));
                }
            }
        }
        j = colon + 1;
    }
    if !related.is_empty() {
        out.push(f.finding(i+1,"S1034",format!("assigning the result of this type assertion to a variable (switch {name} := {name}.(type)) could eliminate type assertions in switch cases")));
        out.extend(related);
    }
    if let Some(tag) = tag {
        out.push(f.finding(i, "QF1002", format!("could use tagged switch on {tag}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn codes(src: &str) -> Vec<&'static str> {
        let f = File::parse(src).unwrap();
        let mut out = vec![];
        check(&f, &mut out, false);
        out.into_iter().map(|d| d.code).collect()
    }
    #[test]
    fn switches_and_loops_require_equivalent_conditions() {
        let src = r#"package p
func f(x, y int) {
 if x == 1 || x == 2 {} else if x == 3 {}
 if x == 1 {} else if y == 2 {}
 if call() == 1 {} else if call() == 2 {}
 switch { case x == 1: case x == 2: }
 for { if x > 3 { break }; x++ }
 for { if x > 3 { break } else { return } }
}"#;
        assert_eq!(codes(src), ["QF1003", "QF1002", "QF1006"]);
    }
    #[test]
    fn imports_and_type_assertions() {
        let src = r#"package p
import (s "strings"; "bytes")
func f(arg any) {
 _=s.Replace("x", "a","b",-1)
 _=s.Replace("x", "a","b",1)
 _=bytes.Index(a,b) < 0
 switch arg.(type) {
 case string: println(arg.(string))
 case int,int32: println(arg.(int))
 }
}"#;
        assert_eq!(
            codes(src),
            ["QF1004", "S1003", "S1034", "S1034(related information)"]
        );
    }
}
