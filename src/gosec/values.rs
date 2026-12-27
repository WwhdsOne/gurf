//! G115 shares the package-wide operand type resolver with unconvert.
use super::{enabled, suppressed};
use crate::{
    File, Finding,
    goconst::{integer, number},
    gocritic::{arguments, binding},
};
use serde_json::Value;

fn word(ty: &str) -> bool {
    matches!(ty, "uint" | "int" | "uintptr")
}

fn limits(ty: &str) -> Option<(i128, i128)> {
    let width = if word(ty) {
        // gosec v2.29 models platform integers as 64-bit, including on 32-bit targets.
        64u32
    } else {
        let bits = ty
            .trim_start_matches('u')
            .strip_prefix("int")?
            .parse()
            .ok()?;
        if !matches!(bits, 8 | 16 | 32 | 64) {
            return None;
        }
        bits
    };
    let top = 1i128 << width;
    Some(if ty.starts_with('u') {
        (0, top - 1)
    } else {
        (-top / 2, top / 2 - 1)
    })
}

fn literal(f: &File<'_>, mut at: usize, end: usize) -> Option<i128> {
    if at + 3 == end && f.text(at + 1) == "." && f.import("math", "math") == Some(f.text(at)) {
        let field = f.text(at + 2);
        let (lo, hi) = limits(&field.get(3..)?.to_ascii_lowercase())?;
        return match field.get(..3)? {
            "Min" => Some(lo),
            "Max" => Some(hi),
            _ => None,
        };
    }
    let neg = f.text(at) == "-";
    at += usize::from(neg);
    if at >= end {
        return None;
    }
    let (num, last) = number(f, at);
    let value = i128::from(integer(num)?);
    (last + 1 == end).then_some(if neg { -value } else { value })
}

fn fits(f: &File<'_>, mut start: usize, mut end: usize, target: (i128, i128)) -> bool {
    while start + 1 < end
        && limits(f.text(start)).is_some()
        && f.text(start + 1) == "("
        && f.pair(start + 1) == Some(end - 1)
    {
        start += 2;
        end -= 1;
    }
    if let Some(n) = literal(f, start, end) {
        return (target.0..=target.1).contains(&n);
    }
    if f.text(start + 1) == "."
        && matches!(f.text(start + 2), "ParseUint" | "ParseInt")
        && f.text(start + 3) == "("
        && f.import("strconv", "strconv") == Some(f.text(start))
        && binding(f, f.text(start), start).is_none()
        && let Some(&(k, last)) = arguments(f, start + 3).get(2)
        && let Some(bits @ 1..=64) = literal(f, k, last + 1)
    {
        let max = 1i128 << bits;
        let (lo, hi) = if f.text(start + 2) == "ParseUint" {
            (0, max - 1)
        } else {
            (-max / 2, max / 2 - 1)
        };
        return lo >= target.0 && hi <= target.1;
    }
    false
}

fn initialized_in_range(f: &File<'_>, open: usize, target: (i128, i128)) -> bool {
    let end = f.pair(open).unwrap();
    if end != open + 2 {
        return fits(f, open + 1, end, target);
    }
    let name = f.text(open + 1);
    let Some(at) = binding(f, name, open) else {
        return false;
    };
    let mut rhs = match (f.text(at + 1), f.text(at + 2)) {
        ("=" | ":=", _) => at + 2,
        (_, "=") => at + 3,
        _ => return false,
    };
    // binding() returns the last name in a grouped declaration. Advance
    // past complete expressions, leaving a sole tuple call in slot zero.
    let mut first = at;
    while first >= 2
        && f.text(first - 1) == ","
        && crate::errcheck::syntax::ident(f.text(first - 2))
    {
        first -= 2;
    }
    let mut end = crate::errcheck::syntax::end_of(f, rhs);
    while f.text(first) != name {
        if first >= at || f.text(end) != "," {
            return false;
        }
        first += 2;
        rhs = end + 1;
        end = crate::errcheck::syntax::end_of(f, rhs);
    }
    if rhs >= open
        || (rhs..open).any(|i| {
            f.text(i) == name
                && matches!(
                    f.text(i + 1),
                    "=" | ":=" | "++" | "--" | "+=" | "-=" | "*=" | "/=" | "<<=" | "|="
                )
        })
    {
        return false;
    }
    fits(f, rhs, end, target)
}

// Only combine positive conjunctions and the negation of early-exit disjunctions.
fn guarded(f: &File<'_>, open: usize, mut bounds: (i128, i128), target: (i128, i128)) -> bool {
    let end = f.pair(open).unwrap();
    if end > open + 3
        && f.text(open + 2) == "&"
        && literal(f, open + 3, end).is_some_and(|m| m >= 0 && m <= target.1)
    {
        return true;
    }
    if end != open + 2 {
        return false;
    }
    let name = f.text(open + 1);
    for i in (0..open).rev() {
        let t = f.text(i);
        if t == "func"
            || (t == name && matches!(f.text(i + 1), "=" | ":=" | "++" | "--" | "+=" | "-=" | "*="))
        {
            break;
        }
        if t != "if" {
            continue;
        }
        let Some(body) = crate::ineffassign::control_body(f, i + 1, open) else {
            continue;
        };
        let exit = f.pair(body).unwrap() < open;
        if exit && !matches!(f.text(body + 1), "return" | "panic" | "continue" | "break") {
            continue;
        }
        if (i + 1..body).any(|j| f.text(j) == if exit { "&&" } else { "||" }) {
            continue;
        }
        let mut start = i + 1;
        for stop in i + 1..=body {
            if stop != body && !matches!(f.text(stop), "&&" | "||") {
                continue;
            }
            if f.text(start) == name
                && let Some(n) = literal(f, start + 2, stop)
            {
                match (f.text(start + 1), exit) {
                    (">", false) | ("<=", true) => bounds.0 = bounds.0.max(n + 1),
                    (">=", false) | ("<", true) => bounds.0 = bounds.0.max(n),
                    ("<", false) | (">=", true) => bounds.1 = bounds.1.min(n - 1),
                    ("<=", false) | (">", true) => bounds.1 = bounds.1.min(n),
                    _ => {}
                }
            }
            start = stop + 1;
        }
    }
    bounds.0 >= target.0 && bounds.1 <= target.1
}

pub(crate) fn conversion(
    f: &File<'_>,
    open: usize,
    from: &str,
    to: &str,
    settings: &Value,
) -> Option<Finding> {
    let src = limits(from)?;
    let dst = limits(to)?;
    if (word(from) && word(to))
        || (src.0 >= dst.0 && src.1 <= dst.1)
        || initialized_in_range(f, open, dst)
        || guarded(f, open, src, dst)
        || suppressed(f, open, "G115", settings)
    {
        return None;
    }
    Some(f.finding(
        open,
        "G115",
        format!("integer overflow conversion {from} -> {to}"),
    ))
}

fn reader(f: &File<'_>, i: usize, imports: &[(usize, &str, &str)]) -> bool {
    let name = f.text(i);
    let call = f.text(i + 2);
    if call == "Open" {
        return binding(f, name, i).is_some_and(|v| {
            let ty = v + 1 + usize::from(f.text(v + 1) == "*");
            f.text(ty + 1) == "."
                && f.text(ty + 2) == "File"
                && imports
                    .iter()
                    .any(|&(_, alias, path)| path == "archive/zip" && f.text(ty) == alias)
        });
    }
    matches!(call, "NewReader" | "NewReaderDict")
        && binding(f, name, i).is_none()
        && imports.iter().any(|&(_, alias, path)| {
            alias == name
                && match path {
                    "compress/zlib" | "compress/flate" => true,
                    "compress/gzip" | "compress/bzip2" | "compress/lzw" | "archive/tar"
                    | "archive/zip" => call == "NewReader",
                    _ => false,
                }
        })
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    if enabled(settings, "G602") {
        slices(f, out, settings)
    }
    if !enabled(settings, "G110") {
        return;
    }
    let Some(io) = f.import("io", "io") else {
        return;
    };
    let imports = crate::staticcheck::imports(f);
    let mut readers = std::collections::HashSet::new();
    for i in 2..f.tokens.len() {
        if f.text(i + 1) != "." || f.text(i + 3) != "(" || f.text(i - 1) == "." {
            continue;
        }
        let name = f.text(i);
        let call = f.text(i + 2);
        if name == io && matches!(call, "Copy" | "CopyBuffer") && binding(f, io, i).is_none() {
            if let Some(&(arg, end)) = arguments(f, i + 3).get(1)
                && arg == end
                && let Some(decl) = binding(f, f.text(arg), arg)
                && readers.contains(&(f.text(arg), decl))
                && !suppressed(f, i, "G110", settings)
            {
                out.push(f.finding(
                    i,
                    "G110",
                    "Potential DoS vulnerability via decompression bomb",
                ));
            }
        } else if matches!(f.text(i - 1), ":=" | "=") && reader(f, i, &imports) {
            let mut lhs = i - 2;
            while lhs >= 2 && f.text(lhs - 1) == "," {
                lhs -= 2
            }
            if lhs > 0
                && !matches!(f.text(lhs - 1), "." | "var")
                && f.text(lhs) != "_"
                && let Some(decl) = binding(f, f.text(lhs), i)
            {
                readers.insert((f.text(lhs), decl));
            }
        }
    }
}

fn length(f: &File<'_>, start: usize) -> Option<i128> {
    if f.text(start) == "make"
        && f.text(start + 1) == "("
        && f.text(start + 2) == "["
        && f.text(start + 3) == "]"
        && binding(f, "make", start).is_none()
    {
        let (a, b) = *arguments(f, start + 1).get(1)?;
        return literal(f, a, b + 1);
    }
    if f.text(start) != "[" || f.text(start + 1) != "]" {
        return None;
    }
    let open = if f.text(start + 3) == "." {
        start + 5
    } else {
        start + 3
    };
    if f.text(open) != "{" {
        return None;
    }
    let (mut size, mut next) = (0, 0);
    for (a, _) in arguments(f, open) {
        if f.text(a + 1) == ":" {
            next = literal(f, a, a + 1)?;
        }
        next += 1;
        size = size.max(next);
    }
    Some(size)
}

fn slices(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    // shortcut: forget lengths on reassignment until branch joins carry range information.
    let mut scopes = vec![std::collections::HashMap::new()];
    for i in 1..f.tokens.len() {
        let name = f.text(i - 1);
        match f.text(i) {
            "{" => scopes.push(std::collections::HashMap::new()),
            "}" => {
                scopes.pop();
            }
            "var" if f.text(i + 2) == "[" && f.text(i + 3) == "]" => {
                let end = crate::errcheck::syntax::end_of(f, i + 2);
                let size = if f.text(end) == "=" {
                    length(f, end + 1)
                } else {
                    Some(0)
                };
                scopes.last_mut().unwrap().insert(f.text(i + 1), size);
            }
            ":=" | "="
                if name != "_"
                    && crate::errcheck::syntax::ident(name)
                    && (i < 2 || f.text(i - 2) != ".") =>
            {
                if f.text(i) == ":=" || (i >= 2 && f.text(i - 2) == "var") {
                    scopes.last_mut().unwrap().insert(name, length(f, i + 1));
                } else if let Some(size) = scopes.iter_mut().rev().find_map(|m| m.get_mut(name)) {
                    *size = None;
                }
            }
            "[" if i >= 2 && !matches!(f.text(i - 2), "." | "var") => {
                let Some(&Some(size)) = scopes.iter().rev().find_map(|m| m.get(name)) else {
                    continue;
                };
                let end = f.pair(i).unwrap();
                // G602 in v2.14.0 compares explicit slice bounds to length, even with spare capacity.
                let msg = if let Some(colon) = (i + 1..end).find(|&j| f.text(j) == ":") {
                    if ![literal(f, i + 1, colon), literal(f, colon + 1, end)]
                        .into_iter()
                        .flatten()
                        .any(|n| n > size)
                    {
                        continue;
                    }
                    "slice bounds out of range"
                } else if literal(f, i + 1, end).is_some_and(|n| n >= size) {
                    "slice index out of range"
                } else {
                    continue;
                };
                if !suppressed(f, i, "G602", settings) {
                    out.push(f.finding(i, "G602", msg))
                }
            }
            _ => {}
        }
    }
}
