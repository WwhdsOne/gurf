//! First-argument policies for the net/http and os package functions.
use super::{config::Source, flow::package};
use crate::{errcheck::syntax::ident, gocritic::arguments};
use std::collections::{HashMap, HashSet};

// Only identifiers that are whole operands count. Ignore arguments of nested calls.
fn variable(s: &Source<'_>, mut a: usize, b: usize) -> bool {
    let f = s.f;
    let mut i = a;
    while i <= b + 1 {
        if i > b || f.text(i) == "+" {
            if i == a + 1 && ident(f.text(a)) && s.string(a, i).is_none() {
                return true;
            }
            a = i + 1;
        }
        i = f.pair(i).filter(|&j| j > i).unwrap_or(i) + 1;
    }
    false
}

pub(super) fn check(
    s: &Source<'_>,
    http: bool,
    files: bool,
    mut emit: impl FnMut(usize, &'static str, &'static str),
) {
    let f = s.f;
    let http = http.then(|| f.import("net/http", "http")).flatten();
    let os = f.import("os", "os");
    let ioutil = f.import("io/ioutil", "ioutil");
    let files = files && (os.is_some() || ioutil.is_some());
    if http.is_none() && !files {
        return;
    }
    let fp = f.import("path/filepath", "filepath");
    let path = f.import("path", "path");
    let is = |i, alias: Option<&str>| alias.is_some_and(|pkg| package(f, i, pkg));
    let clean = |i| {
        is(i, fp)
            && matches!(f.text(i + 2), "Clean" | "Rel" | "EvalSymlinks")
            && f.text(i + 3) == "("
    };
    let join = |i| f.text(i + 2) == "Join" && (is(i, fp) || is(i, path)) && f.text(i + 3) == "(";
    // Grouped parameter declarations share a type position, but not a variable.
    let key = |at| s.declaration(at).map(|decl| (decl, f.text(at)));
    let mut cleaned = HashSet::new();
    let mut joined = HashMap::new();
    for i in 1..f.tokens.len() {
        if f.text(i + 3) != "(" || f.text(i + 1) != "." {
            continue;
        }
        let method = f.text(i + 2);
        if is(i, http)
            && matches!(
                method,
                "Get" | "Head" | "Post" | "PostForm" | "Do" | "RoundTrip"
            )
            && let Some(&(a, b)) = arguments(f, i + 3).first()
            && a == b
            && ident(f.text(a))
            && (s.global_var(a) || variable(s, a, b))
        {
            emit(i, "G107", "Potential HTTP request made with variable url");
        }
        if !files {
            continue;
        }
        if i >= 2 && matches!(f.text(i - 1), ":=" | "=") && (clean(i) || join(i)) {
            let lhs = if i >= 4 && f.text(i - 3) == "," {
                i - 4
            } else {
                i - 2
            };
            let decl = if f.text(i - 1) == ":=" {
                Some(i - 2)
            } else {
                s.declaration(lhs)
            };
            if let Some(decl) = decl {
                let name = (decl, f.text(lhs));
                if clean(i) {
                    cleaned.insert(name);
                } else {
                    joined.insert(name, i);
                }
            }
        }
        if !(is(i, os) && matches!(method, "Open" | "OpenFile" | "ReadFile" | "Create")
            || is(i, ioutil) && method == "ReadFile")
        {
            continue;
        }
        let Some(&(a, b)) = arguments(f, i + 3).first() else {
            continue;
        };
        let normalized_var = |at| key(at).is_some_and(|k| cleaned.contains(&k));
        let named = a == b && ident(f.text(a));
        let init = if named {
            if normalized_var(a) {
                continue;
            }
            key(a).and_then(|k| joined.get(&k).copied())
        } else {
            (join(a) && f.pair(a + 3) == Some(b)).then_some(a)
        };
        if let Some(init) = init {
            // gosec treats an assigned Join differently from a direct call.
            let mut base = false;
            let mut normalized = false;
            let mut dynamic = named;
            for (x, y) in arguments(f, init + 3) {
                base |= x == y && s.string(x, y + 1).is_some();
                normalized |= clean(x) || (x == y && normalized_var(x));
                dynamic |= variable(s, x, y);
            }
            if !dynamic || (base && normalized) {
                continue;
            }
        } else if !variable(s, a, b) {
            continue;
        }
        emit(i, "G304", "Potential file inclusion via variable");
    }
}
