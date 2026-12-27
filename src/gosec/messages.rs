//! Local Go API argument checks. Each policy identifies which arguments matter.
use super::{enabled, flow::package, suppressed};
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

// Only a conversion recognized for this argument's purpose stops propagation.
fn quoted(code: &str, path: &str, method: &str) -> bool {
    if matches!(code, "G701" | "G702" | "G704") {
        return false;
    }
    match (path, method) {
        ("path" | "path/filepath", "Base")
        | ("path/filepath", "Rel")
        | ("strconv", "ParseBool") => code == "G703",
        ("net/mail", "ParseAddress" | "ParseAddressList") => code == "G707",
        ("io", "LimitReader") => code == "G709",
        ("html", "EscapeString")
        | ("html/template", "HTMLEscapeString" | "JSEscapeString" | "URLQueryEscaper") => {
            matches!(code, "G705" | "G708")
        }
        ("strings", "ReplaceAll") | ("strconv", "Quote") => code == "G706",
        ("net/url", "QueryEscape" | "PathEscape") => {
            matches!(code, "G705" | "G708" | "G710") || code == "G706" && method == "QueryEscape"
        }
        ("encoding/json", "Marshal" | "MarshalIndent") => matches!(code, "G705" | "G706"),
        ("strconv", "Atoi" | "ParseInt" | "ParseUint") => code != "G707",
        ("strconv", "Itoa") => !matches!(code, "G703" | "G707"),
        ("strconv", "ParseFloat") => !matches!(code, "G707" | "G710"),
        ("strconv", "FormatInt") => matches!(code, "G705" | "G706" | "G708" | "G710"),
        ("strconv", "FormatUint") => matches!(code, "G705" | "G708" | "G710"),
        ("strconv", "FormatFloat") => matches!(code, "G705" | "G706" | "G708"),
        _ => false,
    }
}

fn declared<'a>(f: &'a File<'_>, imports: &Imports<'a>, i: usize) -> Option<(&'a str, &'a str)> {
    let param = binding(f, f.text(i), i)?;
    let ty = param + 1 + usize::from(f.text(param + 1) == "*");
    Some((import(f, imports, ty)?, f.text(ty + 2)))
}

fn input(code: &str, ty: Option<(&str, &str)>) -> bool {
    match ty {
        Some(("bufio", "Scanner" | "Reader")) => code != "G710",
        Some(("net/url", "Values")) => {
            matches!(code, "G701" | "G705" | "G707" | "G708" | "G709" | "G710")
        }
        Some(("net/url", "URL")) => matches!(code, "G701" | "G703" | "G706" | "G707" | "G710"),
        Some(("net/http", "Request")) => true,
        _ => false,
    }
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
    code: &str,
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
                if path == "os"
                    && code != "G710"
                    && (method == "Args"
                        || (code != "G705" && method == "Getenv")
                        || (code == "G703" && method == "ReadFile"))
                {
                    return true;
                }
                if quoted(code, path, method)
                    && f.text(i + 3) == "("
                    && let Some(close) = f.pair(i + 3)
                {
                    i = close + 1;
                    continue;
                }
            }
            if ident(f.text(i)) && f.text(i - 1) != "." {
                if input(code, declared(f, imports, i)) {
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

fn policy(
    f: &File<'_>,
    imports: &Imports<'_>,
    i: usize,
) -> Option<(&'static str, &'static str, std::ops::Range<usize>)> {
    let method = f.text(i + 2);
    Some(match (import(f, imports, i), method) {
        (None, _)
            if matches!(
                method.strip_suffix("Context").unwrap_or(method),
                "Query" | "QueryRow" | "Exec" | "Prepare"
            ) && matches!(declared(f, imports, i), Some(("database/sql", "DB" | "Tx"))) =>
        {
            // Bound values that follow the SQL text are separate arguments.
            let query = usize::from(method.ends_with("Context"));
            ("G701", "SQL injection via taint analysis", query..query + 1)
        }
        (Some("os/exec"), "Command" | "CommandContext")
        | (Some("os"), "StartProcess")
        | (Some("syscall"), "Exec" | "ForkExec" | "StartProcess") => (
            "G702",
            "Command injection via taint analysis",
            0..usize::MAX,
        ),
        (
            Some("os"),
            "Open" | "OpenFile" | "Create" | "ReadFile" | "WriteFile" | "Remove" | "RemoveAll"
            | "Rename" | "Mkdir" | "MkdirAll" | "Stat" | "Lstat" | "Chmod" | "Chown",
        )
        | (Some("io/ioutil"), "ReadFile" | "WriteFile" | "ReadDir")
        | (Some("path/filepath"), "Walk" | "WalkDir") => {
            ("G703", "Path traversal via taint analysis", 0..usize::MAX)
        }
        (Some("net/http"), "ServeFile" | "ServeFileFS") => {
            let name = if method == "ServeFileFS" { 3 } else { 2 };
            ("G703", "Path traversal via taint analysis", name..name + 1)
        }
        (
            Some("net/http"),
            "Get" | "Head" | "Post" | "PostForm" | "NewRequest" | "NewRequestWithContext",
        )
        | (Some("net"), "Dial" | "DialTimeout" | "LookupHost")
        | (Some("net/http/httputil"), "NewSingleHostReverseProxy") => {
            let destination = match method {
                "Dial" | "DialTimeout" | "NewRequest" => 1,
                "NewRequestWithContext" => 2,
                _ => 0,
            };
            (
                "G704",
                "SSRF via taint analysis",
                destination..destination + 1,
            )
        }
        (None, "Do" | "Get" | "Head" | "Post")
            if declared(f, imports, i) == Some(("net/http", "Client")) =>
        {
            ("G704", "SSRF via taint analysis", 0..1)
        }
        (
            Some("log"),
            "Print" | "Printf" | "Println" | "Fatal" | "Fatalf" | "Fatalln" | "Panic" | "Panicf"
            | "Panicln",
        ) => ("G706", "Log injection via taint analysis", 0..usize::MAX),
        // slog handlers encode attribute values separately from the message.
        (Some("log/slog"), "Info" | "Warn" | "Error" | "Debug") => {
            ("G706", "Log injection via taint analysis", 0..1)
        }
        (Some("net/smtp"), "SendMail") => (
            "G707",
            "SMTP command/header injection via taint analysis",
            2..4,
        ),
        (Some("net/http"), "Redirect") => ("G710", "Open redirect via taint analysis", 2..3),
        (Some("encoding/xml" | "gopkg.in/yaml.v2"), "NewDecoder" | "Unmarshal")
        | (Some("encoding/gob"), "NewDecoder") => (
            "G709",
            "Unsafe deserialization of untrusted data via taint analysis",
            0..1,
        ),
        (None, "Write") if declared(f, imports, i) == Some(("net/http", "ResponseWriter")) => {
            ("G705", "XSS via taint analysis", 0..1)
        }
        (None, "Mail" | "Rcpt") if declared(f, imports, i) == Some(("net/smtp", "Client")) => (
            "G707",
            "SMTP command/header injection via taint analysis",
            0..1,
        ),
        (None, "Parse") if declared(f, imports, i) == Some(("text/template", "Template")) => (
            "G708",
            "Server-side template injection via taint analysis",
            0..1,
        ),
        _ => return None,
    })
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    if ![
        "G701", "G702", "G703", "G704", "G705", "G706", "G707", "G708", "G709", "G710",
    ]
    .iter()
    .any(|code| enabled(settings, code))
    {
        return;
    }
    let imports: Imports<'_> = crate::staticcheck::imports(f)
        .into_iter()
        .map(|(_, name, path)| (name, path))
        .collect();
    let graph = std::cell::LazyCell::new(|| ssa(f));
    let mut budget = (f.tokens.len() * 64).clamp(8192, 1_000_000);
    for i in 1..f.tokens.len() {
        let open = i + 3;
        if f.text(open) != "(" || f.text(i + 1) != "." {
            continue;
        }
        let Some((code, message, positions)) = policy(f, &imports, i) else {
            continue;
        };
        if !enabled(settings, code) || suppressed(f, open, code, settings) {
            continue;
        }
        let args = arguments(f, open)
            .into_iter()
            .take(positions.end)
            .skip(positions.start)
            .map(|(a, b)| (a, b + 1))
            .collect();
        if raw_message(f, &imports, &graph, code, args, &mut budget) {
            out.push(f.finding(open, code, message));
        }
    }
}
