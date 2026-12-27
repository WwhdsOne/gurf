//! G408 checks writes to outer bindings in a callback literal.
use super::{config::Source, flow::package};
use crate::{
    errcheck::syntax::{ident, spans},
    goconst::assignment,
    gocritic::binding,
    revive::function_body,
};

const FIELD: &str = "PublicKeyCallback";
const MESSAGE: &str = "Stateful misuse of ssh.PublicKeyCallback leading to auth bypass";

fn config(s: &Source<'_>, mut at: usize, pkg: &str) -> bool {
    let f = s.f;
    if f.text(at) == ")" && at >= 3 && f.text(at - 2) == "*" && f.text(at - 3) == "(" {
        at -= 1;
    }
    while let Some(decl) = s.declaration(at).filter(|&i| i < at) {
        let mut ty = decl + 1;
        if matches!(f.text(ty), ":=" | "=") {
            ty += 1;
        }
        if f.text(ty) == "new" && f.text(ty + 1) == "(" {
            ty += 2;
        }
        ty += usize::from(matches!(f.text(ty), "*" | "&"));
        if package(f, ty, pkg) {
            return f.text(ty + 2) == "ServerConfig";
        }
        if ty >= at || !ident(f.text(ty)) || matches!(f.text(ty + 1), "." | "(") {
            break;
        }
        at = ty;
    }
    false
}

fn closure(s: &Source<'_>, mut at: usize) -> Option<usize> {
    let f = s.f;
    while f.text(at) != "func" {
        if !ident(f.text(at)) || matches!(f.text(at + 1), "(" | ".") {
            return None;
        }
        let decl = s.declaration(at)?;
        let last = (decl + 1..at).rev().find(|&i| {
            f.text(i) == f.text(at)
                && f.text(i + 1) == "="
                && f.text(i - 1) != "."
                && s.declaration(i) == Some(decl)
        });
        let rhs = last.map_or_else(|| s.init(at), |i| i + 2);
        if rhs >= at {
            return None;
        }
        at = rhs;
    }
    Some(at)
}

fn writes_outer(s: &Source<'_>, at: usize) -> bool {
    let f = s.f;
    let Some(start) = closure(s, at) else {
        return false;
    };
    if f.text(start + 1) != "(" {
        return false;
    }
    let Some(body) = f.pair(start + 1).and_then(|p| function_body(f, p + 1)) else {
        return false;
    };
    let mut i = body + 1;
    while i < f.pair(body).unwrap_or(body) {
        let op = f.text(i);
        if op == "func"
            && let Some(inner) = f.pair(i + 1).and_then(|p| function_body(f, p + 1))
        {
            i = f.pair(inner).unwrap_or(inner) + 1;
            continue;
        }
        if (assignment(op) && op != ":=") || matches!(op, "++" | "--") {
            // Walk each assignment target back past selectors and subscripts.
            let mut base = i - 1;
            while base > body {
                if f.text(base) == "]"
                    && let Some(open) = f.pair(base)
                {
                    base = open - 1;
                } else if f.text(base - 1) == "." {
                    base -= 2;
                } else if f.text(base) == ")"
                    && base >= 3
                    && f.text(base - 2) == "*"
                    && f.text(base - 3) == "("
                {
                    base -= 1;
                } else {
                    let name = f.text(base);
                    if ident(name)
                        && name != "_"
                        && binding(f, name, base)
                            .map_or_else(|| s.global_var(base), |decl| decl < start)
                    {
                        return true;
                    }
                    if f.text(base - 1) != "," {
                        break;
                    }
                    base -= 2;
                }
            }
        }
        i += 1;
    }
    false
}

pub(super) fn check(
    s: &Source<'_>,
    pkg: &str,
    mut emit: impl FnMut(usize, &'static str, &'static str),
) {
    let f = s.f;
    for at in 2..f.tokens.len() {
        if f.text(at) == FIELD
            && f.text(at - 1) == "."
            && f.text(at + 1) == "="
            && config(s, at - 2, pkg)
            && writes_outer(s, at + 2)
        {
            emit(at, "G408", MESSAGE);
        } else if f.text(at) == "ServerConfig" && f.text(at + 1) == "{" && package(f, at - 2, pkg) {
            for (key, _) in spans(f, at + 1, false) {
                if f.text(key) == FIELD && f.text(key + 1) == ":" && writes_outer(s, key + 2) {
                    emit(key + 1, "G408", MESSAGE);
                }
            }
        }
    }
}
