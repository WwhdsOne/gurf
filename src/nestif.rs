use crate::{File, Finding};
use serde_json::Value;

use crate::ineffassign::control_body;
pub fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let threshold = settings["min-complexity"].as_i64().unwrap_or(5);
    crate::gocognit::functions(f, |_, _, mut i, end| {
        while i < end {
            if f.text(i) == "if"
                && let Some((open, next, score)) = tree(f, i, end)
            {
                if score as i64 >= threshold {
                    let cond = condition(f, i + 1, open);
                    let mut d = f.finding(
                        i,
                        "NESTIF",
                        format!("`if {cond}` has complex nested blocks (complexity: {score})"),
                    );
                    d.column = 1;
                    out.push(d);
                }
                i = next;
            } else {
                i += 1;
            }
        }
    });
}

// An if-tree has one diagnostic. Only if and else bodies deepen the
// nesting here, regardless of intervening loops, switches or closures.
fn tree(f: &File<'_>, root: usize, end: usize) -> Option<(usize, usize, usize)> {
    let open = control_body(f, root + 1, end)?;
    let mut stack = vec![f.pair(open)?];
    let mut score = 0;
    let mut i = open + 1;
    while i < end {
        if stack.last() == Some(&i) {
            stack.pop();
            i += 1;
            if f.text(i) == "else" {
                score += 1;
                let next = match f.text(i + 1) {
                    "if" => control_body(f, i + 2, end)?,
                    "{" => i + 1,
                    _ => return None,
                };
                stack.push(f.pair(next)?);
                i = next + 1;
            } else if stack.is_empty() {
                return Some((open, i, score));
            }
        } else if f.text(i) == "if" {
            score += stack.len();
            let next = control_body(f, i + 1, end)?;
            stack.push(f.pair(next)?);
            i = next + 1;
        } else {
            i += 1;
        }
    }
    None
}

fn condition(f: &File<'_>, mut start: usize, open: usize) -> String {
    let mut i = start;
    while i < open {
        if f.text(i) == ";" {
            start = i + 1;
        }
        i = f.pair(i).filter(|&p| p > i).unwrap_or(i) + 1;
    }
    // The Go printer receives just the condition AST, without surrounding
    // comments. Preserve logical line breaks and the contents of literals.
    let mut raw = String::new();
    let mut offset = f.tokens[start].start;
    for t in &f.tokens[start..open] {
        if offset < t.start {
            raw.push(if f.src[offset..t.start].contains('\n') {
                '\n'
            } else {
                ' '
            });
        }
        raw.push_str(t.text);
        offset = t.start + t.text.len();
    }
    let src = format!("package p\nvar _ = {raw}\n");
    rasp_go::format(&src, rasp_go::Options { simplify: false })
        .ok()
        .and_then(|s| {
            s.split_once("var _ = ").map(|(_, v)| {
                v.trim()
                    .lines()
                    .map(str::trim_start)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        })
        .unwrap_or(raw)
}

pub fn warnings(_settings: &Value) -> Vec<String> {
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn reports_only_root_if_and_omits_initializer() {
        let src =
            "package p\nfunc F(){\n for ok {\n  if n:=next(); n>0&&ok { if a { if b {} } }\n }\n}";
        let f = File::parse(src).unwrap();
        let mut out = vec![];
        check(&f, &mut out, &Value::Null);
        assert!(out.is_empty());
        check(&f, &mut out, &json!({"min-complexity":3}));
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].line, out[0].column), (4, 1));
        assert_eq!(
            out[0].message,
            "`if n > 0 && ok` has complex nested blocks (complexity: 3)"
        );
    }

    #[test]
    fn condition_omits_comments_and_preserves_embedded_strings() {
        let src = r#"package p
func f(){
 if a /* left */ && b /* right */ {if c{}}
 if ready:=func()bool{if b {if c{return true}};return false}();ready {if c{}}
 if s=="/*" {if c{}}
}"#;
        let mut got = vec![];
        check(
            &File::parse(src).unwrap(),
            &mut got,
            &json!({"min-complexity":1}),
        );
        assert_eq!(
            got.iter().map(|x| x.message.as_str()).collect::<Vec<_>>(),
            [
                "`if a && b` has complex nested blocks (complexity: 1)",
                "`if ready` has complex nested blocks (complexity: 1)",
                "`if s == \"/*\"` has complex nested blocks (complexity: 1)",
            ]
        );
    }
    #[test]
    fn else_if_cost_is_flat_and_else_body_increases_depth() {
        let src = r#"package p
func F(){
 if a {if b {} else if c { if d {} } else {}}
 if b {if c {} else {if d {}}}
}
var x=func(){if a {if b {if c {if d{}}}}}
"#;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out, &Value::Null);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].message,
            "`if a` has complex nested blocks (complexity: 5)"
        );
    }
}
