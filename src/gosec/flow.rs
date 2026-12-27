//! Local assignment, resource lifetime and struct initialization policies.
use super::{enabled, enabled_for, suppressed};
use crate::{
    File, Finding,
    errcheck::syntax::{end_of, ident},
    gocritic::{arguments, binding},
    revive::{function_body, signature},
};
use serde_json::Value;
use std::collections::HashSet;

pub(super) const BACKGROUND: &str =
    "Goroutine uses context.Background/TODO while request-scoped context is available";
pub(super) const CANCEL: &str =
    "context cancellation function returned by WithCancel/WithTimeout/WithDeadline is not called";
pub(super) const LOOP: &str =
    "Long-running loop performs calls without a ctx.Done() cancellation guard";
const NARROW: &str =
    "Potential Integer overflow made by strconv.Atoi result conversion to int16/32";
const COOKIE: &str = "http.Cookie missing or has insecure Secure, HttpOnly, or SameSite attribute";

pub(super) fn package(f: &File<'_>, at: usize, alias: &str) -> bool {
    f.text(at) == alias
        && f.text(at + 1) == "."
        && (at == 0 || f.text(at - 1) != ".")
        && binding(f, alias, at).is_none()
}

// Stop at the closing brace of this block, skipping nested blocks.
fn block_end(f: &File<'_>, mut i: usize) -> usize {
    while i < f.tokens.len() && f.text(i) != "}" {
        i = f.pair(i).filter(|&end| end > i).unwrap_or(i) + 1;
    }
    i
}

fn narrowing(f: &File<'_>, pkg: &str, mut report: impl FnMut(usize)) {
    let mut converted = HashSet::new();
    for i in 4..f.tokens.len() {
        if f.text(i + 2) == "Atoi"
            && f.text(i + 3) == "("
            && package(f, i, pkg)
            && matches!(f.text(i - 1), ":=" | "=")
            && f.text(i - 3) == ","
            && !(i >= 5 && matches!(f.text(i - 5), "var" | "."))
        {
            let name = f.text(i - 4);
            if name != "_"
                && ident(name)
                && let Some(decl) = binding(f, name, i)
            {
                converted.insert((name, decl));
            }
        } else if !converted.is_empty()
            && matches!(f.text(i), "int16" | "int32")
            && f.text(i - 1) != "."
            && f.text(i + 1) == "("
            && f.text(i + 3) == ")"
            && let Some(decl) = binding(f, f.text(i + 2), i)
            && converted.contains(&(f.text(i + 2), decl))
            && binding(f, f.text(i), i).is_none()
        {
            report(i);
        }
    }
}

fn local_uses<'a>(
    f: &'a File<'_>,
    name_at: usize,
    after: usize,
) -> impl Iterator<Item = usize> + 'a {
    let name = f.text(name_at);
    let decl = binding(f, name, after);
    (after..block_end(f, after))
        .filter(move |&j| {
            f.text(j) == name
                && f.text(j - 1) != "."
                && f.text(j + 1) != ":="
                && binding(f, name, j) == decl
        })
        .take_while(move |&j| f.text(j + 1) != "=")
}

fn incomplete_cookie(f: &File<'_>, i: usize, http: &str) -> Option<usize> {
    if f.text(i + 2) != "Cookie" || !package(f, i, http) {
        return None;
    }
    let mut stored = false;
    let (mut secure, mut only, mut same) = (false, false, false);
    let mut store = |field: &str, value: usize| {
        stored = true;
        match field {
            "Secure" => secure = f.text(value) == "true",
            "HttpOnly" => only = f.text(value) == "true",
            "SameSite" => {
                same = matches!(f.text(value), "2" | "3")
                    || (package(f, value, http)
                        && matches!(f.text(value + 2), "SameSiteStrictMode" | "SameSiteLaxMode"))
            }
            _ => {}
        }
    };
    let assigned = |start: usize| {
        start
            .checked_sub(2)
            .filter(|&lhs| ident(f.text(lhs)) && matches!(f.text(lhs + 1), ":=" | "="))
    };
    let (at, variable, after) = if f.text(i + 3) == "{" {
        for (k, _) in arguments(f, i + 3) {
            if f.text(k + 1) == ":" {
                store(f.text(k), k + 2)
            }
        }
        (
            i + 3,
            assigned(i - usize::from(f.text(i - 1) == "&")),
            f.pair(i + 3)? + 1,
        )
    } else if f.text(i - 1) == "(" && f.text(i - 2) == "new" && f.text(i + 3) == ")" {
        (i - 1, assigned(i - 2), i + 4)
    } else if f.text(i - 2) == "var" {
        (i - 1, Some(i - 1), i + 3)
    } else {
        return None;
    };
    if let Some(lhs) = variable {
        for j in local_uses(f, lhs, after) {
            if f.text(j + 1) == "." && f.text(j + 3) == "=" {
                store(f.text(j + 2), j + 4)
            }
        }
    }
    (stored && !(secure && only && same)).then_some(at)
}

// shortcut: follow local uses until reassignment, extend to alias graphs for indirect ownership transfers.
fn lost_cancel(f: &File<'_>, pkg: usize) -> bool {
    if pkg < 4 || !matches!(f.text(pkg - 1), "=" | ":=") || f.text(pkg - 3) != "," {
        return false;
    }
    let name = f.text(pkg - 2);
    if name == "_" {
        return true;
    }
    if !ident(name) {
        return false;
    }
    let after = f.pair(pkg + 3).unwrap() + 1;
    for j in local_uses(f, pkg - 2, after) {
        if f.text(j + 1) == "("
            || matches!(f.text(j - 1), "return" | "(" | "," | ":")
            || (matches!(f.text(j - 1), "=" | ":=") && f.text(j - 2) != "_")
        {
            return false;
        }
    }
    true
}

fn background(f: &File<'_>, i: usize, ctx: &str) -> bool {
    matches!(f.text(i + 2), "Background" | "TODO") && f.text(i + 3) == "(" && package(f, i, ctx)
}

fn detached(f: &File<'_>, go: usize, ctx: &str, callees: &[&str]) -> bool {
    if callees.contains(&f.text(go + 1))
        && f.text(go + 2) == "("
        && binding(f, f.text(go + 1), go).is_none()
    {
        return true;
    }
    let end = end_of(f, go + 1);
    if f.text(go + 1) == "func" {
        return (go + 2..end).any(|i| background(f, i, ctx));
    }
    let Some(open) = (go + 1..end).find(|&k| f.text(k) == "(") else {
        return false;
    };
    arguments(f, open).into_iter().any(|(a, b)| {
        background(f, a, ctx)
            || (a == b
                && binding(f, f.text(a), go).is_some_and(|decl| {
                    matches!(f.text(decl + 1), ":=" | "=") && background(f, decl + 2, ctx)
                }))
    })
}

fn unguarded_loop(f: &File<'_>, open: usize) -> Option<usize> {
    // Go reports the first instruction of the loop, even if a later call blocks.
    let mut first = None;
    let mut blocking = false;
    for i in open + 1..f.pair(open)? {
        if matches!(f.text(i), "return" | "break" | "goto" | "panic")
            || (f.text(i) == "Done" && f.text(i - 1) == "." && f.text(i + 1) == "(")
        {
            return None;
        }
        if first.is_none() && f.text(i) == "(" && ident(f.text(i - 1)) {
            first = Some(i);
        }
        if blocking || f.text(i + 3) != "(" || f.text(i + 1) != "." {
            continue;
        }
        let alias = match f.text(i + 2) {
            "Sleep" => f.import("time", "time"),
            "Get" | "Head" | "Post" | "PostForm" => f.import("net/http", "http"),
            "ReadFile" | "WriteFile" | "Open" | "OpenFile" => f.import("os", "os"),
            _ => None,
        };
        if alias.is_some_and(|a| package(f, i, a)) {
            blocking = true;
        }
    }
    first.filter(|_| blocking)
}

fn context(
    f: &File<'_>,
    ctx: &str,
    http: Option<&str>,
    mut report: impl FnMut(usize, &'static str),
) {
    let mut scopes = Vec::new();
    let mut callees = Vec::new();
    for (i, t) in f.tokens.iter().enumerate() {
        if t.text == "func"
            && let Some((name, p)) = signature(f, i)
            && let Some(body) = function_body(f, f.pair(p).unwrap() + 1)
        {
            let end = f.pair(body).unwrap();
            let params = arguments(f, p);
            let scoped = params.iter().any(|&(start, end)| {
                matches!(end - start, 2 | 3) && f.text(end) == "Context" && package(f, end - 2, ctx)
            }) || (params.iter().any(|&(start, end)| {
                matches!(end - start, 3 | 4)
                    && f.text(end - 3) == "*"
                    && f.text(end) == "Request"
                    && http.is_some_and(|h| package(f, end - 2, h))
            }) && (body + 1..end)
                .any(|j| f.text(j) == "Context" && f.text(j - 1) == "." && f.text(j + 1) == "("));
            scopes.push((body, end, scoped));
            if let Some(name) = name
                && (body + 1..end).any(|j| background(f, j, ctx))
            {
                callees.push(f.text(name));
            }
        }
        if matches!(t.text, "WithCancel" | "WithTimeout" | "WithDeadline")
            && i >= 2
            && f.text(i + 1) == "("
            && package(f, i - 2, ctx)
            && lost_cancel(f, i - 2)
        {
            report(i + 1, CANCEL)
        }
    }
    // A closure has its own parameter list even when it captures outer values.
    let mut scopes = scopes.into_iter().peekable();
    let mut stack = Vec::new();
    for (i, t) in f.tokens.iter().enumerate() {
        while scopes.peek().is_some_and(|&(body, _, _)| body < i) {
            stack.push(scopes.next().unwrap());
        }
        while stack.last().is_some_and(|&(_, end, _)| i >= end) {
            stack.pop();
        }
        if !stack.last().is_some_and(|&(_, _, scoped)| scoped) {
            continue;
        }
        if t.text == "go" && detached(f, i, ctx, &callees) {
            report(i, BACKGROUND)
        } else if t.text == "for"
            && f.text(i + 1) == "{"
            && let Some(pos) = unguarded_loop(f, i + 1)
        {
            report(pos, LOOP)
        }
    }
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let mut emit = |at, code, message| {
        if enabled_for(settings, code, message) && !suppressed(f, at, code, settings) {
            out.push(f.finding(at, code, message));
        }
    };
    if enabled(settings, "G109")
        && let Some(pkg) = f.import("strconv", "strconv")
    {
        narrowing(f, pkg, |at| emit(at, "G109", NARROW));
    }
    let http = f.import("net/http", "http");
    if enabled(settings, "G118")
        && let Some(ctx) = f.import("context", "context")
    {
        context(f, ctx, http, |at, msg| emit(at, "G118", msg));
    }
    if enabled(settings, "G124")
        && let Some(h) = http
    {
        for i in 2..f.tokens.len() {
            if let Some(at) = incomplete_cookie(f, i, h) {
                emit(at, "G124", COOKIE)
            }
        }
    }
}
