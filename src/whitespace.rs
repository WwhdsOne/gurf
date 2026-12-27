use crate::{File, Finding, complexity::header};
use serde_json::Value;

pub fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let multi_if = settings["multi-if"] == true;
    let multi_func = settings["multi-func"] == true;
    // Upstream visits function declarations and the closures inside them,
    // excluding package-level variables initialized with function literals.
    let mut function_end = 0;
    let mut pending = Vec::new();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < f.tokens.len() {
        if f.text(i) == "func"
            && let Some(h) = header(f, i)
            && f.text(h.body) == "{"
            && (h.name.is_some() || i < function_end)
        {
            if h.name.is_some() {
                function_end = f.pair(h.body).unwrap();
            }
            pending.push((
                h.body,
                multi_func && f.tokens[i].line < f.tokens[h.body - 1].line,
            ));
            i = h.body;
        }
        if i <= function_end && function_end != 0 {
            match f.text(i) {
                "if" | "for" | "switch" | "select" | "else" if f.text(i + 1) != "if" => {
                    if let Some((body, cond)) = control(f, i + 1, function_end) {
                        let want = multi_if
                            && f.text(i) == "if"
                            && cond < body
                            && f.tokens[cond].line < f.tokens[body - 1].line;
                        pending.push((body, want));
                    }
                }
                "{" => {
                    let known = pending.last().is_some_and(|&(open, _)| open == i);
                    let standalone = blocks.last() == Some(&true) && starts_statement(f, i);
                    if known || standalone {
                        let want = known && pending.pop().unwrap().1;
                        check_block(f, i, want, out);
                    }
                    blocks.push(known || standalone);
                }
                "}" => {
                    blocks.pop();
                }
                _ => {}
            }
        }
        i += 1;
    }
}

// A standalone block can follow an explicit or implicit semicolon.
fn starts_statement(f: &File<'_>, i: usize) -> bool {
    let prev = f.tokens[i - 1];
    match prev.text {
        "{" | ";" | ":" => true,
        "struct" | "interface" => false,
        _ if prev.line == f.tokens[i].line => false,
        "}" | ")" | "]" | "++" | "--" => true,
        s => s.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '\'' | '"' | '`')),
    }
}

// Track the condition separately from any initializer. Composite literals
// (for example, range []int{1}) and calls may occur before the actual body.
fn control(f: &File<'_>, mut i: usize, end: usize) -> Option<(usize, usize)> {
    let mut cond = i;
    let mut literal = false;
    while i < end {
        match f.text(i) {
            ";" => {
                cond = i + 1;
                literal = false;
            }
            "(" => {
                i = f.pair(i)?;
                literal = false;
            }
            "[" => {
                literal |= matches!(f.text(i + 1), "]" | "...")
                    || matches!(
                        f.text(i - 1),
                        "map" | "range" | ":=" | "=" | "==" | "!=" | ","
                    );
                i = f.pair(i)?;
            }
            "func" => {
                let h = header(f, i)?;
                if f.text(h.body) != "{" {
                    return None;
                }
                i = f.pair(h.body)?;
                literal = false;
            }
            "interface" | "struct" if f.text(i + 1) == "{" => {
                i = f.pair(i + 1)?;
                literal = true;
            }
            "{" if literal => {
                i = f.pair(i)?;
                literal = false;
            }
            "{" => return Some((i, cond)),
            _ => {}
        }
        i += 1;
    }
    None
}

fn check_block(f: &File<'_>, open: usize, want: bool, out: &mut Vec<Finding>) {
    let close = f.pair(open).unwrap();
    if close == open + 1 {
        return;
    }
    let brace = f.tokens[open];
    let first = f.tokens[open + 1];
    let last = f.tokens[close - 1];
    let end = f.tokens[close];
    if want && first.line <= brace.line + 1 {
        let mut issue = f.finding(
            open,
            "WHITESPACE",
            "multi-line statement should be followed by a newline",
        );
        issue.column += 1;
        out.push(issue);
    } else if !want && first.line > brace.line + 1 {
        let gap = &f.src[brace.start + 1..first.start];
        if let Some(offset) = leading(gap) {
            let mut issue = f.finding(open, "WHITESPACE", "unnecessary leading newline");
            issue.column += 1 + offset;
            out.push(issue);
        }
    }
    if end.line > last.line + 1 {
        let gap = &f.src[last.start + last.text.len()..end.start];
        let whitespace = if want {
            gap
        } else {
            &gap[gap.trim_end().len()..]
        };
        if whitespace.bytes().filter(|&b| b == b'\n').count() >= 2 {
            out.push(f.finding(close, "WHITESPACE", "unnecessary trailing newline"));
        }
    }
}

// Comments between the brace and the first statement count as content.
// An inline comment shifts the upstream diagnostic to its end column.
fn leading(gap: &str) -> Option<usize> {
    let mut offset = 0;
    let mut rest = gap;
    loop {
        let tail = rest.trim_start();
        let lines = rest[..rest.len() - tail.len()]
            .bytes()
            .filter(|&b| b == b'\n')
            .count();
        if lines != 0 {
            return (lines >= 2).then_some(offset);
        }
        let len = if tail.starts_with("//") {
            tail.find(['\n', '\r'])?
        } else if tail.starts_with("/*") {
            let len = tail.find("*/")? + 2;
            if tail[..len].contains('\n') {
                return None;
            }
            len
        } else {
            return None;
        };
        if rest.len() > tail.len() {
            offset = gap.len() - tail.len() + len;
        }
        rest = &tail[len..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn issues(src: &str, settings: Value) -> Vec<(usize, usize, String)> {
        let f = File::parse(src).unwrap();
        let mut out = vec![];
        check(&f, &mut out, &settings);
        out.into_iter()
            .map(|d| (d.line, d.column, d.message))
            .collect()
    }

    #[test]
    fn checks_blocks_only_inside_function_declarations() {
        let src = "package p\nvar global = func(){\n\nprintln(1)\n\n}\nfunc F() {\n\na := [][]int{{\n\n1,\n\n}}\nif len(a)>0 {\n\nprintln(a)\n\n}\n\n}";
        let mut got = issues(src, Value::Null);
        got.sort();
        assert_eq!(
            got,
            [
                (7, 11, "unnecessary leading newline".into()),
                (14, 14, "unnecessary leading newline".into()),
                (18, 1, "unnecessary trailing newline".into()),
                (20, 1, "unnecessary trailing newline".into()),
            ]
        );
    }

    #[test]
    fn comments_and_empty_blocks() {
        let src = "package p\nfunc F() { // text\n\nprintln(1)\n// note\n}\nfunc G(){\n// note\n\nprintln(1)\n\n}\nfunc Empty() {\n\n// no op\n\n}";
        assert_eq!(
            issues(src, Value::Null),
            [
                (2, 19, "unnecessary leading newline".into()),
                (12, 1, "unnecessary trailing newline".into()),
            ]
        );
    }

    #[test]
    fn carriage_returns_and_multiline_strings() {
        let src = "package p\r\nfunc F() {\r\nx := 1\r\n{ // note\r\n\r\nprintln(x)\r\n}\r\nprintln(`a\n\nb`)\r\n}";
        assert_eq!(
            issues(src, Value::Null),
            [(4, 10, "unnecessary leading newline".into())]
        );
    }

    #[test]
    fn multiline_conditions_exclude_the_initializer() {
        let src = "package p\nfunc F(\nx bool,\n) {\nif ok := x;\nok {\nprintln(1)\n}\nif x &&\nx {\nprintln(2)\n}\n}";
        assert!(issues(src, Value::Null).is_empty());
        let msg = "multi-line statement should be followed by a newline".to_string();
        assert_eq!(
            issues(src, json!({"multi-if":true})),
            [(10, 4, msg.clone())]
        );
        assert_eq!(issues(src, json!({"multi-func":true})), [(4, 4, msg)]);
    }

    #[test]
    fn multiline_closure_and_nested_blocks() {
        let src = "package p\nfunc F() {\nf := func(\nx int,\n) {\n// note\nprintln(x)\n}\nfor _, x := range []int{1} {\n\nf(x)\n}\n{\n\nf(1)\n}\n}";
        assert_eq!(
            issues(src, json!({"multi-func":true})),
            [
                (9, 29, "unnecessary leading newline".into()),
                (13, 2, "unnecessary leading newline".into()),
            ]
        );
    }
}
