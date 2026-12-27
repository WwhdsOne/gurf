//! Local standard-library call checks share the file's declarations and suppression policy.
use super::{config::Source, enabled, enabled_for, flow::package, suppressed};
use crate::{
    File, Finding,
    errcheck::syntax::{end_of, ident},
    gocritic::arguments,
    revive::{function_body, parameter_names, signature},
};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

pub(super) const HEADER: &str =
    "Sensitive headers should not be re-added in redirect policy callbacks";
const COPY: &str = "Unsafe redirect policy may propagate sensitive headers across origins";
const FORM: &str = "Unbounded form parsing in HTTP handlers can cause memory exhaustion";
const FORMAT: &str = "SQL string formatting";
const CONCAT: &str = "SQL string concatenation";

// Match net/http request parameters by declaration. A redirect callback also takes []*http.Request.
fn requests(s: &Source<'_>, http: &str, mut emit: impl FnMut(usize, &'static str, &'static str)) {
    let f = s.f;
    let mut params = HashMap::new();
    let mut headers = HashSet::new();
    for (i, t) in f.tokens.iter().enumerate() {
        if t.text == "func"
            && let Some((_, open)) = signature(f, i)
            && function_body(f, f.pair(open).unwrap() + 1).is_some()
        {
            let mut first = None;
            let mut via = false;
            for (start, end) in arguments(f, open) {
                if end - start < 4
                    || f.text(end) != "Request"
                    || f.text(end - 3) != "*"
                    || !package(f, end - 2, http)
                {
                    continue;
                }
                if end == start + 4 {
                    params.insert(start, false);
                    first.get_or_insert(start);
                } else if f.text(end - 4) == "]" && f.text(end - 5) == "[" {
                    via = true
                }
            }
            if via && let Some(req) = first {
                params.insert(req, true);
            }
        }
        if params.is_empty() || i == 0 {
            continue;
        }
        if t.text == ":="
            && ident(f.text(i + 1))
            && let Some(&redirect) = s.declaration(i + 1).and_then(|key| params.get(&key))
        {
            if end_of(f, i + 1) == i + 2 {
                params.insert(i - 1, redirect);
            } else if redirect
                && f.text(i + 2) == "."
                && f.text(i + 3) == "Header"
                && end_of(f, i + 1) == i + 4
            {
                headers.insert(i - 1);
            }
        }
        if t.text != "."
            || !matches!(
                f.text(i + 1),
                "Header" | "ParseMultipartForm" | "Set" | "Add"
            )
        {
            continue;
        }
        let Some(decl) = s.declaration(i - 1) else {
            continue;
        };
        let dot = match (params.get(&decl), f.text(i + 1)) {
            (Some(_), "ParseMultipartForm") if f.text(i + 2) == "(" => {
                emit(i + 2, "G120", FORM);
                continue;
            }
            (Some(true), "Header") if f.text(i + 2) == "=" => {
                emit(i + 1, "G119", COPY);
                continue;
            }
            (Some(true), "Header") if f.text(i + 2) == "." => i + 2,
            _ if headers.contains(&decl) => i,
            _ => continue,
        };
        if matches!(f.text(dot + 1), "Set" | "Add")
            && f.text(dot + 2) == "("
            && let Some(&(a, b)) = arguments(f, dot + 2).first()
            && let Some(key) = s.string(a, b + 1)
            && matches!(
                key.to_ascii_lowercase().as_str(),
                "cookie" | "authorization" | "proxy-authorization"
            )
        {
            emit(dot + 2, "G119", HEADER);
        }
    }
}

static QUERY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(SELECT|DELETE|INSERT|UPDATE|INTO|FROM|WHERE)[ \n\r\t]").unwrap()
});

fn formatted(s: &Source<'_>, start: usize, end: usize) -> bool {
    static FORMAT_SPEC: LazyLock<Regex> = LazyLock::new(|| Regex::new("%[^bdoxXfFp]").unwrap());
    let f = s.f;
    if f.text(start + 3) != "("
        || f.pair(start + 3) != Some(end - 1)
        || !matches!(
            f.text(start + 2),
            "Sprint" | "Sprintf" | "Sprintln" | "Fprintf"
        )
        || !f
            .import("fmt", "fmt")
            .is_some_and(|pkg| package(f, start, pkg))
    {
        return false;
    }
    let args = arguments(f, start + 3);
    let pos = usize::from(f.text(start + 2) == "Fprintf");
    let Some(&(a, b)) = args.get(pos) else {
        return false;
    };
    let Some(fmt) = s.string(a, b + 1) else {
        return false;
    };
    if !QUERY.is_match(&fmt) || !FORMAT_SPEC.is_match(&fmt) {
        return false;
    }
    args.len() == pos + 1
        || args[pos + 1..].iter().any(|&(a, b)| {
            if s.string(a, b + 1).is_some()
                || (a == b
                    && (f.text(a).starts_with(|c: char| c.is_ascii_digit())
                        || matches!(f.text(a), "true" | "false" | "nil")))
            {
                return false;
            }
            !(f.text(a + 2) == "QuoteIdentifier"
                && f.import("github.com/lib/pq", "pq")
                    .is_some_and(|pkg| package(f, a, pkg)))
        })
}

// A top-level string addition counts here. Additions inside nested calls do not.
fn added(f: &File<'_>, mut i: usize, end: usize) -> bool {
    while i < end {
        if f.text(i) == "+" {
            return true;
        }
        i = f.pair(i).filter(|&close| close > i).unwrap_or(i) + 1;
    }
    false
}

fn query(s: &Source<'_>, call: usize, sql: &str) -> Option<(usize, &'static str, &'static str)> {
    let f = s.f;
    let method = f.text(call + 2);
    let offset = usize::from(method.ends_with("Context"));
    if !matches!(
        method.strip_suffix("Context").unwrap_or(method),
        "Query" | "QueryRow" | "Exec" | "Prepare"
    ) {
        return None;
    }
    let decl = s.declaration(call)?;
    let ty = decl + 1 + usize::from(f.text(decl + 1) == "*");
    let typed = package(f, ty, sql) && matches!(f.text(ty + 2), "DB" | "Tx" | "Conn");
    let opened = matches!(f.text(ty), ":=" | "=")
        && package(f, ty + 1, sql)
        && matches!(f.text(ty + 3), "Open" | "OpenDB");
    if !typed && !opened {
        return None;
    }

    let &(a, b) = arguments(f, call + 3).get(offset)?;
    let named = a == b && ident(f.text(a));
    let start = if named { s.init(a) } else { a };
    let end = if named { end_of(f, start) } else { b + 1 };
    if named && start > 0 && f.text(start - 1) == ":=" && formatted(s, start, end) {
        return Some((start, "G201", FORMAT));
    }
    if f.text(f.pair(call + 3)? + 1) == "." {
        return None;
    }
    if added(f, start, end)
        && s.string(start, end).is_none()
        && (named || (f.text(start).starts_with(['"', '`']) && QUERY.is_match(f.text(start))))
    {
        return Some((start, "G202", CONCAT));
    }
    if named && start < a && s.string(start, end).is_some_and(|q| QUERY.is_match(&q)) {
        let decl = s.declaration(a)?;
        for j in end..call {
            if f.text(j) != f.text(a) || s.declaration(j) != Some(decl) {
                continue;
            }
            let rhs = match f.text(j + 1) {
                "+=" => j + 2,
                "=" if f.text(j + 2) == f.text(a) && f.text(j + 3) == "+" => j + 4,
                _ => continue,
            };
            if s.string(rhs, end_of(f, rhs)).is_none() {
                return Some((j, "G202", CONCAT));
            }
        }
    }
    None
}

fn commands(s: &Source<'_>, mut emit: impl FnMut(usize, &'static str, &'static str)) {
    let f = s.f;
    for (_, alias, path) in crate::staticcheck::imports(f) {
        if !matches!(path, "os/exec" | "golang.org/x/sys/execabs" | "syscall") {
            continue;
        }
        let mut params = HashSet::new();
        for (i, token) in f.tokens.iter().enumerate() {
            if token.text == "func"
                && let Some((_, open)) = signature(f, i)
            {
                params.extend(parameter_names(f, open));
            }
            let name = f.text(i + 2);
            if f.text(i + 3) != "(" || !package(f, i, alias) {
                continue;
            }
            let matched = if path == "syscall" {
                matches!(name, "Exec" | "ForkExec" | "StartProcess")
            } else {
                matches!(name, "Command" | "CommandContext")
            };
            if !matched {
                continue;
            }
            for (slot, (a, b)) in arguments(f, i + 3)
                .into_iter()
                .skip(usize::from(name == "CommandContext"))
                .enumerate()
            {
                if s.string(a, b + 1).is_some() || (a == b && f.text(a) == "nil") {
                    continue;
                }
                if a == b && ident(f.text(a)) {
                    if slot == 0 && s.declaration(a).is_some_and(|d| params.contains(&d)) {
                        continue;
                    }
                    emit(i, "G204", "Subprocess launched with variable");
                } else {
                    emit(
                        i,
                        "G204",
                        "Subprocess launched with a potential tainted input or cmd arguments",
                    );
                }
                break;
            }
        }
    }
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let http = (enabled(settings, "G119") || enabled(settings, "G120"))
        .then(|| f.import("net/http", "http"))
        .flatten();
    let sql = (enabled(settings, "G201") || enabled(settings, "G202"))
        .then(|| f.import("database/sql", "sql"))
        .flatten();
    let cmd = enabled(settings, "G204");
    let headers = enabled(settings, "G113");
    let walk = enabled(settings, "G122");
    let archive = enabled(settings, "G305");
    let urls = enabled(settings, "G107");
    let files = enabled(settings, "G304");
    let callbacks = enabled(settings, "G408")
        .then(|| f.import("golang.org/x/crypto/ssh", "ssh"))
        .flatten();
    if http.is_none()
        && sql.is_none()
        && callbacks.is_none()
        && ![cmd, headers, walk, archive, urls, files].contains(&true)
    {
        return;
    }
    let s = Source::new(f);
    let mut emit = |at, code, msg: &str| {
        if enabled_for(settings, code, msg) && !suppressed(f, at, code, settings) {
            out.push(f.finding(at, code, msg));
        }
    };
    if let Some(pkg) = callbacks {
        super::callbacks::check(&s, pkg, &mut emit)
    }
    if urls || files {
        super::inputs::check(&s, urls, files, &mut emit)
    }
    if headers {
        super::http_policy::check(&s, &mut emit)
    }
    if walk {
        super::walk::check(&s, &mut emit)
    }
    if archive {
        super::archive::check(&s, &mut emit)
    }
    if cmd {
        commands(&s, &mut emit)
    }
    if let Some(pkg) = http {
        requests(&s, pkg, &mut emit)
    }
    if let Some(pkg) = sql {
        for i in 1..f.tokens.len() {
            if f.text(i + 1) == "."
                && f.text(i + 3) == "("
                && !matches!(f.text(i - 1), "." | "return" | "defer" | "go")
                && let Some((at, code, msg)) = query(&s, i, pkg)
            {
                emit(at, code, msg)
            }
        }
    }
}
