//! Function line and statement limits, matching ultraware/funlen v0.2.0.
use crate::{File, Finding};
use gosyn::ast::{self, Declaration, Expression, Statement};
use serde_json::Value;

pub fn warnings(s: &Value) -> Vec<String> {
    s.as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| !match k.as_str() {
            "lines" | "statements" => v.is_i64(),
            "ignore-comments" => v.is_boolean(),
            _ => false,
        })
        .map(|(k, _)| format!("unsupported linters.settings.funlen.{k} (ignored)"))
        .collect()
}

// gosyn leaves semicolons after block-shaped statements as Empty nodes.
// Retain explicit empty statements after the separator.
pub(crate) fn actual_stmts(list: &[Statement]) -> impl Iterator<Item = &Statement> {
    list.iter().enumerate().filter_map(move |(i, s)| {
        if i > 0
            && matches!(s, Statement::Empty(_))
            && matches!(
                &list[i - 1],
                Statement::Switch(_)
                    | Statement::TypeSwitch(_)
                    | Statement::Block(_)
                    | Statement::Select(_)
                    | Statement::For(_)
                    | Statement::Range(_)
                    | Statement::If(ast::IfStmt { else_: Some(_), .. })
            )
        {
            None
        } else {
            Some(s)
        }
    })
}

fn statements(list: &[Statement]) -> usize {
    let mut count = 0;
    let mut stack = vec![list];
    while let Some(block) = stack.pop() {
        for stmt in actual_stmts(block) {
            count += 1;
            match stmt {
                Statement::Block(b) => {
                    count -= 1;
                    stack.push(&b.list);
                }
                Statement::If(s) => stack.push(&s.body.list),
                Statement::For(s) => stack.push(&s.body.list),
                Statement::Range(s) => stack.push(&s.body.list),
                Statement::Switch(ast::SwitchStmt { block, .. })
                | Statement::TypeSwitch(ast::TypeSwitchStmt { block, .. }) => {
                    count += block.body.len();
                    for case in &block.body {
                        stack.push(&case.body);
                    }
                }
                // Only case clauses recurse into their bodies. Communication
                // clauses, an else branch, and ordinary callbacks do not.
                Statement::Select(s) => count += s.body.body.len(),
                _ => {
                    let inline = match stmt {
                        Statement::Go(s) => Some(&*s.call.func),
                        Statement::Defer(s) => Some(&*s.call.func),
                        Statement::Assign(s) => s.right.first(),
                        _ => None,
                    };
                    if let Some(Expression::FuncLit(lit)) = inline {
                        stack.push(&lit.body.list);
                    }
                }
            }
        }
    }
    count
}

pub fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value, ast: &ast::File) {
    let limit = |key: &str, default| {
        settings[key]
            .as_i64()
            .filter(|&n| n != 0)
            .unwrap_or(default)
            .max(0) as usize
    };
    let max_stmts = limit("statements", 40);
    let max_lines = limit("lines", 60);
    let ignore = settings["ignore-comments"] != false;
    // gosyn uses Unicode scalar indices, Go diagnostics use byte columns.
    let mut starts = vec![(0, 0)];
    starts.extend(
        f.src
            .char_indices()
            .enumerate()
            .filter_map(|(n, (byte, c))| (c == '\n').then_some((n + 1, byte + 1))),
    );
    let line = |p| starts.partition_point(|&(pos, _)| pos <= p);
    for d in &ast.decl {
        let Declaration::Function(fun) = d else {
            continue;
        };
        let Some(body) = &fun.body else {
            continue;
        };
        let name = &fun.name.name;
        let n = if max_stmts == 0 {
            0
        } else {
            statements(&body.list)
        };
        let message = if n > max_stmts {
            format!("Function '{name}' has too many statements ({n} > {max_stmts})")
        } else {
            if max_lines == 0 {
                continue;
            }
            let start = line(fun.typ.pos);
            let end = line(body.pos.1);
            let mut lines = end.saturating_sub(start + 1);
            if lines <= max_lines {
                continue;
            }
            if ignore {
                let first = ast.comments.partition_point(|c| c.pos < fun.typ.pos);
                for c in ast.comments[first..]
                    .iter()
                    .take_while(|c| c.pos < body.pos.1)
                {
                    let comment = line(c.pos);
                    if comment > start && comment + c.text.matches('\n').count() < end {
                        lines = lines.saturating_sub(1);
                    }
                }
            }
            if lines <= max_lines {
                continue;
            }
            format!("Function '{name}' is too long ({lines} > {max_lines})")
        };
        let row = line(fun.name.pos);
        let (ch, byte) = starts[row - 1];
        let column = f.src[byte..]
            .char_indices()
            .nth(fun.name.pos - ch)
            .map_or(1, |(pos, _)| pos + 1);
        out.push(Finding {
            code: "FUNLEN",
            message,
            line: row,
            column,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn messages(src: &str, config: Value) -> Vec<String> {
        let f = File::parse(src).unwrap();
        let ast = gosyn::parse_source(src).unwrap();
        let mut out = vec![];
        check(&f, &mut out, &config, &ast);
        out.into_iter().map(|v| v.message).collect()
    }
    #[test]
    fn statements_take_precedence_and_else_is_not_counted() {
        let src = "package x\nfunc F() {\nif true {\nprintln(1)\n} else {\nprintln(2)\n}\n}";
        assert_eq!(
            messages(src, json!({"statements":1,"lines":1})),
            ["Function 'F' has too many statements (2 > 1)"]
        );
        assert!(messages(src, json!({"statements":2,"lines":-1})).is_empty());
    }
    #[test]
    fn lines_comments_and_negative_limits() {
        let src = "package x\nfunc F() {\n// explain\n/* two\nlines */\nprintln(1)\n}";
        assert!(messages(src, json!({"lines":2})).is_empty());
        assert_eq!(
            messages(src, json!({"lines":2,"ignore-comments":false})),
            ["Function 'F' is too long (4 > 2)"]
        );
        assert!(messages(src, json!({"statements":-1,"lines":-1})).is_empty());
    }
    #[test]
    fn assigned_and_deferred_closures_and_case_clauses() {
        let src = "package x\nfunc F(n int){\nf := func(){println(1)}\ndefer func(){ f() }()\nswitch n {case 1: f(); default: n++}\n}";
        assert_eq!(
            messages(src, json!({"statements":3})),
            ["Function 'F' has too many statements (9 > 3)"]
        );
    }
}
