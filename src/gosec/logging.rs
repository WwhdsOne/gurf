//! G706 checks log message text. slog attributes are handled separately by the logger.
use super::{flow::package, suppressed};
use crate::{
    File, Finding,
    errcheck::syntax::{end_of, ident},
    gocritic::{arguments, binding},
    ineffassign::{Ssa, ssa},
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

type Imports<'a> = HashMap<&'a str, &'a str>;

fn import<'a>(f: &File<'_>, imports: &Imports<'a>, i: usize) -> Option<&'a str> {
    let name = f.text(i);
    let path = imports.get(name)?;
    package(f, i, name).then_some(*path)
}

fn quoted(path: &str, method: &str) -> bool {
    matches!(
        (path, method),
        ("strings", "ReplaceAll")
            | ("net/url", "QueryEscape")
            | ("encoding/json", "Marshal" | "MarshalIndent")
            | (
                "strconv",
                "Quote"
                    | "Atoi"
                    | "Itoa"
                    | "ParseInt"
                    | "ParseUint"
                    | "ParseFloat"
                    | "FormatInt"
                    | "FormatFloat"
            )
    )
}

// Select the matching RHS of a parallel assignment. The SSA read positions in
// that expression still refer to the versions before any LHS was updated.
fn rhs(f: &File<'_>, lhs: usize) -> Option<(usize, usize)> {
    let mut op = lhs + 1;
    while f.text(op) == "," && ident(f.text(op + 1)) {
        op += 2;
    }
    if op == lhs + 1 && f.text(op) == "string" {
        op += 1;
    }
    if !matches!(f.text(op), ":=" | "=" | "+=") {
        return None;
    }
    let mut i = op + 1;
    let mut n = lhs;
    while n >= 2 && f.text(n - 1) == "," && ident(f.text(n - 2)) {
        let end = end_of(f, i);
        if f.text(end) != "," {
            return None;
        }
        i = end + 1;
        n -= 2;
    }
    Some((i, end_of(f, i)))
}

fn raw_message(
    f: &File<'_>,
    imports: &Imports<'_>,
    graph: &Ssa,
    mut pending: Vec<(usize, usize)>,
    budget: &mut usize,
) -> bool {
    let mut visited = HashSet::new();
    while let Some((mut i, end)) = pending.pop() {
        while i < end {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            if let Some(path) = import(f, imports, i) {
                let method = f.text(i + 2);
                if path == "os" && matches!(method, "Getenv" | "Args") {
                    return true;
                }
                if quoted(path, method)
                    && f.text(i + 3) == "("
                    && let Some(close) = f.pair(i + 3)
                {
                    i = close + 1;
                    continue;
                }
            }
            if ident(f.text(i)) && f.text(i - 1) != "." {
                if f.text(i + 1) == "."
                    && let Some(param) = binding(f, f.text(i), i)
                    && f.text(param + 1) == "*"
                    && matches!(
                        (import(f, imports, param + 2), f.text(param + 4)),
                        (Some("bufio"), "Scanner" | "Reader")
                            | (Some("net/http"), "Request")
                            | (Some("net/url"), "URL")
                    )
                {
                    return true;
                }
                for &def in graph.definitions(i).unwrap_or_default() {
                    if *budget == 0 {
                        return false;
                    }
                    *budget -= 1;
                    if !visited.insert(def) {
                        continue;
                    }
                    if let Some(value) = rhs(f, def) {
                        pending.push(value);
                        if f.text(def + 1) == "+=" {
                            pending.push((def, def + 1));
                        }
                    }
                }
            }
            i += 1;
        }
    }
    false
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let imports: Imports<'_> = crate::staticcheck::imports(f)
        .into_iter()
        .map(|(_, name, path)| (name, path))
        .collect();
    if !imports.values().any(|p| matches!(*p, "log" | "log/slog")) {
        return;
    }
    let graph = std::cell::LazyCell::new(|| ssa(f));
    let mut budget = (f.tokens.len() * 64).clamp(8192, 1_000_000);
    for i in 1..f.tokens.len() {
        let open = i + 3;
        if f.text(open) != "(" || f.text(i + 1) != "." {
            continue;
        }
        let method = f.text(i + 2);
        let mut args = match (import(f, &imports, i), method) {
            (
                Some("log"),
                "Print" | "Printf" | "Println" | "Fatal" | "Fatalf" | "Fatalln" | "Panic"
                | "Panicf" | "Panicln",
            ) => arguments(f, open),
            (Some("log/slog"), "Info" | "Warn" | "Error" | "Debug") => {
                arguments(f, open).into_iter().take(1).collect()
            }
            _ => continue,
        };
        for (_, end) in &mut args {
            *end += 1;
        }
        if !suppressed(f, open, "G706", settings)
            && raw_message(f, &imports, &graph, args, &mut budget)
        {
            out.push(f.finding(open, "G706", "Log injection via taint analysis"));
        }
    }
}
