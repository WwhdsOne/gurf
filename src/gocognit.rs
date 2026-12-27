use crate::{File, Finding};
use serde_json::Value;

use crate::{
    complexity::{header, method_name},
    ineffassign::control_body,
};

/// Declared functions are separate roots. A closure is part of the body
/// containing it, and package-level function literals have no such root.
pub(crate) fn functions<'a>(f: &File<'a>, mut visit: impl FnMut(usize, &'a str, usize, usize)) {
    let mut i = 0;
    while i < f.tokens.len() {
        if f.text(i) == "func"
            && let Some(h) = header(f, i)
            && let Some(name) = h.name
            && f.text(h.body) == "{"
            && let Some(end) = f.pair(h.body)
        {
            visit(i, name, h.body + 1, end);
            i = end + 1;
        } else {
            i = f.pair(i).filter(|&end| end > i).unwrap_or(i) + 1;
        }
    }
}

fn ignored(f: &File<'_>, at: usize) -> bool {
    let start = at
        .checked_sub(1)
        .map_or(0, |j| f.tokens[j].start + f.text(j).len());
    let gap = &f.src[start..f.tokens[at].start];
    let Some((_, comments)) = gap.split_once('\n') else {
        return false;
    };
    comments
        .rsplit('\n')
        .skip(1)
        .take_while(|s| s.trim_start().starts_with("//"))
        .any(|s| s.trim_start().trim_end_matches('\r') == "//gocognit:ignore")
}

pub fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let limit = settings["min-complexity"].as_i64().unwrap_or(30);
    functions(f, |at, name, start, end| {
        if ignored(f, at) {
            return;
        }
        let count = score(f, at, name, start, end);
        if count as i64 > limit {
            let label = method_name(f, at, name);
            out.push(f.finding(
                at,
                "GOCOGNIT",
                format!("cognitive complexity {count} of func `{label}` is high (> {limit})"),
            ));
        }
    });
}

// Inspect only possible self-calls. Selectors and calls to a function
// variable shadowing the declaration do not introduce recursion.
fn recursive(f: &File<'_>, decl: usize, call: usize) -> bool {
    if f.text(decl + 1) == "(" {
        return false;
    }
    let name = f.text(call);
    let mut i = decl;
    while i < call {
        if f.text(i) == "func"
            && let Some(h) = header(f, i)
            && f.text(h.body) == "{"
            && h.body < call
            && f.pair(h.body).is_some_and(|end| end > call)
            && let Some((_, params)) = crate::revive::signature(f, i)
        {
            let results = f.pair(params).unwrap() + 1;
            if Some(params)
                .into_iter()
                .chain((f.text(results) == "(").then_some(results))
                .any(|open| crate::revive::parameter_names(f, open).any(|p| f.text(p) == name))
            {
                return false;
            }
        }
        if i > 0
            && f.text(i) == name
            && (f.text(i + 1) == ":=" || f.text(i - 1) == "var")
            && crate::errcheck::syntax::end_of(f, i + 2) <= call
        {
            return false;
        }
        i = f.pair(i).filter(|&end| end > i && end < call).unwrap_or(i) + 1;
    }
    true
}

fn score(f: &File<'_>, decl: usize, name: &str, start: usize, end: usize) -> usize {
    let mut count = 0;
    // A header is scored at its enclosing depth. Enter the new level
    // only at the body, including when a header contains a closure.
    let mut pending = Vec::new();
    let mut bodies = Vec::new();
    let mut boolean = vec![""];
    let mut i = start;
    while i < end {
        let prev = f.text(i - 1);
        if f.tokens[i].line > f.tokens[i - 1].line
            && (matches!(prev, ")" | "]" | "}")
                || prev.starts_with(|c: char| {
                    c.is_alphanumeric() || matches!(c, '_' | '\'' | '"' | '`')
                }))
        {
            *boolean.last_mut().unwrap() = "";
        }
        let token = f.text(i);
        match token {
            "if" | "switch" | "select" | "for" => {
                *boolean.last_mut().unwrap() = "";
                count += if prev == "else" { 1 } else { 1 + bodies.len() };
                if let Some(open) = control_body(f, i + 1, end) {
                    pending.push(open);
                }
            }
            // A plain else contributes one but adds no nesting level.
            "else" if f.text(i + 1) != "if" => count += 1,
            "func" if prev != "]" => {
                if let Some(h) = header(f, i)
                    && h.body < end
                    && f.text(h.body) == "{"
                {
                    pending.push(h.body);
                    i = h.body;
                    continue;
                }
            }
            "goto" | "break" | "continue"
                if f.tokens[i + 1].line == f.tokens[i].line
                    && crate::errcheck::syntax::ident(f.text(i + 1)) =>
            {
                count += 1
            }
            "{" | "(" | "[" => {
                if pending.last() == Some(&i) {
                    pending.pop();
                    bodies.push(f.pair(i).unwrap());
                }
                boolean.push("");
            }
            "}" | ")" | "]" => {
                if bodies.last() == Some(&i) {
                    bodies.pop();
                }
                if boolean.len() > 1 {
                    boolean.pop();
                }
            }
            // Count runs of identical operators, independently within
            // parentheses and across comma-separated subexpressions.
            "&&" | "||" => {
                let last = boolean.last_mut().unwrap();
                count += usize::from(*last != token);
                *last = token;
            }
            "," | ":" | ";" | "=" | ":=" | "case" | "return" => *boolean.last_mut().unwrap() = "",
            _ if token == name && prev != "." && f.text(i + 1) == "(" && recursive(f, decl, i) => {
                count += 1
            }
            _ => {}
        }
        i += 1;
    }
    count
}

pub fn warnings(_settings: &Value) -> Vec<String> {
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn messages(src: &str, limit: i64) -> Vec<String> {
        let mut out = vec![];
        check(
            &File::parse(src).unwrap(),
            &mut out,
            &json!({"min-complexity":limit}),
        );
        out.into_iter().map(|d| d.message).collect()
    }
    #[test]
    fn counts_runs_separately_inside_parentheses_and_arguments() {
        let src = "package p;func F(a,b,c bool) { if a && b && c || a || b { return }; g(a && (b && c), b && c) }";
        assert_eq!(
            messages(src, 5),
            ["cognitive complexity 6 of func `F` is high (> 5)"]
        );
        assert!(messages(src, 6).is_empty());
    }
    #[test]
    fn adjacent_else_if_conditions_are_separate_expressions() {
        let src = "package p;func F(){ if a && b {} else if c && d {} }";
        assert_eq!(
            messages(src, 3),
            ["cognitive complexity 4 of func `F` is high (> 3)"]
        );
    }

    #[test]
    fn counts_label_jumps_closures_and_recursion() {
        let src = r#"package p
type S[T any] struct{}
func (s *S[T]) Run() {
outer:
 for ok {
  if a { continue outer } else if b {break} else {if c {return}}
 }
 go func() { switch x {case 0: if d { return }} }()
}
func Rec(v int) int { if v==0{return 0};return Rec(v-1) }
var local=func(){if ok {}}
//gocognit:ignore
func Hidden(){if ok {}}
"#;
        assert_eq!(
            messages(src, 0),
            [
                "cognitive complexity 13 of func `(*S).Run` is high (> 0)",
                "cognitive complexity 2 of func `Rec` is high (> 0)"
            ]
        );
    }
    #[test]
    fn same_named_parameters_and_local_calls_are_not_recursion() {
        let src = r#"package p
func f(f func()) { f() }
func g() { g:=func() {}; g() }
func h() { { h:=func() {}; h() }; h() }
func k() { _ = func(k func()){ k() }; k() }
"#;
        assert_eq!(
            messages(src, 0),
            [
                "cognitive complexity 1 of func `h` is high (> 0)",
                "cognitive complexity 1 of func `k` is high (> 0)"
            ]
        );
    }
    #[test]
    fn select_switch_and_closure_have_distinct_nesting() {
        let src = "package p;func f(){ for ok {select {case v:=<-in:switch v.(type){case int:if debug{return}};default: go func(){if ok {f()}}()}} }";
        assert_eq!(
            messages(src, 0),
            ["cognitive complexity 15 of func `f` is high (> 0)"]
        );
    }
    #[test]
    fn default_is_strictly_over_thirty() {
        for n in [30, 31] {
            let f = format!("package p; func F(){{ {} }}", "if ok {};".repeat(n));
            let mut out = vec![];
            check(&File::parse(&f).unwrap(), &mut out, &Value::Null);
            assert_eq!(out.len(), usize::from(n > 30));
        }
    }
}
