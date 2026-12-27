//! Slice capacity diagnostics following alexkohler/prealloc v1.1.0.
use crate::{
    File, Finding,
    errcheck::{
        symbols::Project,
        syntax::{Expr, Scope, Source, end_of, ident, spans, specs},
    },
    ineffassign::control_body,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

pub fn warnings(settings: &Value) -> Vec<String> {
    settings
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| {
            !matches!(k.as_str(), "simple" | "range-loops" | "for-loops") || !v.is_boolean()
        })
        .map(|(k, _)| format!("unsupported linters.settings.prealloc.{k} (ignored)"))
        .collect()
}

pub fn check_package(files: &[(&Path, File<'_>)], out: &mut [Vec<Finding>], settings: &Value) {
    let mut types = HashSet::new();
    let mut channels = HashSet::new();
    let mut global_slices = HashSet::new();
    let mut projects = HashMap::new();
    for (path, f) in files {
        if !path.extension().is_some_and(|s| s == "go") {
            continue;
        }
        let project = projects
            .entry(f.text(1))
            .or_insert_with(|| Project::new(path.parent().unwrap_or(Path::new(".")), f.text(1)));
        project.local.index(&Source::new(f, &project.name));
        let mut nesting = 0usize;
        for (i, t) in f.tokens.iter().enumerate() {
            match t.text {
                "{" => nesting += 1,
                "}" => nesting = nesting.saturating_sub(1),
                "var"
                    if nesting == 0
                        && specs(f, i + 1).iter().any(|&at| {
                            let ty = at + 1 + usize::from(f.text(at + 1) == "=");
                            f.text(ty) == "[" && f.text(ty + 1) == "]"
                        }) =>
                {
                    global_slices.insert(f.text(1));
                }
                _ => {}
            }
            if ident(t.text)
                && (f.text(i + 1) == "chan" || (f.text(i + 1) == "<-" && f.text(i + 2) == "chan"))
            {
                channels.insert((f.text(1), t.text));
            }
            if t.text == "type" {
                for at in specs(f, i + 1) {
                    let mut j = at + 1;
                    if f.text(j) == "["
                        && f.text(j + 1) != "]"
                        && f.pair(j).is_some_and(|p| f.text(p + 1) == "[")
                    {
                        j = f.pair(j).unwrap() + 1;
                    }
                    if f.text(j) == "=" {
                        j += 1;
                    }
                    if f.text(j) == "[" && f.text(j + 1) == "]" {
                        types.insert((f.text(1), f.text(at)));
                    }
                }
            }
        }
    }
    for (idx, (path, f)) in files.iter().enumerate() {
        if path.extension().is_some_and(|s| s == "go") && f.src.contains("append") {
            let project = projects.get_mut(f.text(1)).unwrap();
            let name = project.name.clone();
            scan(
                &Source::new(f, &name),
                project,
                settings,
                &types,
                &channels,
                global_slices.contains(f.text(1)),
                &mut out[idx],
            );
        }
    }
}

// None is a legitimate count: the upstream tool still reports a possible
// preallocation but omits a capacity if computing it would repeat work.
type Count = Option<String>;

fn number(n: usize) -> Count {
    Some(n.to_string())
}

fn binary(a: Count, op: char, b: Count) -> Count {
    let (a, b) = (a?, b?);
    if let (Ok(x), Ok(y)) = (a.parse::<i64>(), b.parse::<i64>()) {
        return Some(
            match op {
                '+' => x.checked_add(y)?,
                '-' => x.checked_sub(y)?,
                '*' => x.checked_mul(y)?,
                '/' => x
                    .checked_div(y)?
                    .checked_add(i64::from(x.checked_rem(y)? != 0))?,
                _ => return None,
            }
            .to_string(),
        );
    }
    match op {
        '+' if a == "0" => return Some(b),
        '+' | '-' if b == "0" => return Some(a),
        '*' if a == "1" => return Some(b),
        '*' | '/' if b == "1" => return Some(a),
        '*' if a == "0" || b == "0" => return number(0),
        '/' if b == "0" => return None,
        '+' if b == "1" && a.ends_with(" - 1") => return Some(a[..a.len() - 4].into()),
        '-' if a.ends_with(&format!(" + {b}")) => return Some(a[..a.len() - b.len() - 3].into()),
        _ => {}
    }
    let wrap = |s: String, needed: bool| {
        if needed && (s.contains(" + ") || s.contains(" - ")) {
            format!("({s})")
        } else {
            s
        }
    };
    let a = wrap(a, matches!(op, '*' | '/'));
    let b = wrap(b, true);
    Some(if op == '/' {
        format!("{a} / {b} + 1")
    } else {
        format!("{a} {op} {b}")
    })
}

fn render(s: &str) -> String {
    let src = format!("package p\nvar _ = {s}\n");
    rasp_go::format(&src, rasp_go::Options { simplify: false })
        .ok()
        .and_then(|s| {
            s.split_once("var _ = ")
                .map(|(_, expr)| expr.trim().to_string())
        })
        .unwrap_or_else(|| s.into())
}

fn raw(f: &File<'_>, a: usize, b: usize) -> String {
    (a..b).map(|i| f.text(i)).collect()
}

fn find(f: &File<'_>, mut i: usize, end: usize, what: &[&str]) -> usize {
    while i < end && !what.contains(&f.text(i)) {
        i = f.pair(i).filter(|&j| j > i).unwrap_or(i) + 1;
    }
    i.min(end)
}

fn cheap(f: &File<'_>, start: usize, end: usize) -> bool {
    (start + 1..end).all(|i| {
        f.text(i) != "("
            || !ident(f.text(i - 1))
            || matches!(
                f.text(i - 1),
                "len"
                    | "cap"
                    | "min"
                    | "max"
                    | "real"
                    | "imag"
                    | "complex"
                    | "string"
                    | "int"
                    | "uint"
                    | "int64"
                    | "uint64"
                    | "int32"
                    | "uint32"
                    | "byte"
                    | "rune"
            )
            || (i >= 2 && f.text(i - 2) == "." && f.text(i + 1) == ")")
    })
}

fn length(f: &File<'_>, mut a: usize, mut b: usize) -> Count {
    if a >= b {
        return None;
    }
    if f.text(a) == "["
        && f.text(a + 1) == "]"
        && f.text(a + 3) == "("
        && f.pair(a + 3) == Some(b - 1)
    {
        a += 4;
        b -= 1;
    }
    if f.text(b - 1) == "}" {
        let open = f.pair(b - 1)?;
        if f.text(a) == "[" && f.text(a + 2) == "]" && f.text(a + 1) != "..." {
            return number(f.text(a + 1).parse().ok()?);
        }
        return number(spans(f, open, false).len());
    }
    if f.text(a).starts_with(['"', '\x60']) && a + 1 == b {
        let s = f.text(a);
        let inner = s.get(1..s.len().checked_sub(1)?)?;
        return number(if s.starts_with('"') {
            crate::tags::unescape(inner)?.len()
        } else {
            inner.len()
        });
    }
    if !cheap(f, a, b) {
        return None;
    }
    if f.text(b - 1) == "]" {
        let open = f.pair(b - 1)?;
        let colon = find(f, open + 1, b - 1, &[":"]);
        if colon < b - 1 {
            let stop = find(f, colon + 1, b - 1, &[":"]);
            let high = if colon + 1 < stop {
                raw(f, colon + 1, stop)
            } else {
                format!("len({})", raw(f, a, open))
            };
            return if open + 1 < colon {
                binary(Some(high), '-', Some(raw(f, open + 1, colon)))
            } else {
                Some(high)
            };
        }
    }
    Some(format!("len({})", raw(f, a, b)))
}

fn append_count(f: &File<'_>, args: &[(usize, usize)]) -> Count {
    if args.len() == 2 && f.text(args[1].1 - 1) == "..." {
        length(f, args[1].0, args[1].1 - 1)
    } else {
        number(args.len().saturating_sub(1))
    }
}

fn depends(expr: &str, name: &str) -> bool {
    expr.match_indices(name).any(|(at, _)| {
        let part = |c: char| c.is_alphanumeric() || c == '_';
        !expr[..at].ends_with('.')
            && !expr[..at].ends_with(part)
            && !expr[at + name.len()..].starts_with(part)
            && !expr[at + name.len()..].starts_with('(')
    })
}

// Resolve only the range operand and its receiver, without following
// arbitrary calls in the loop body.
fn operand_type(src: &Source<'_>, project: &mut Project<'_>, a: usize, b: usize) -> String {
    let f = src.f;
    let name = f.text(a);
    let mut scope = Scope::new();
    if !src.imports.contains_key(name) && ident(name) {
        for i in (1..a)
            .rev()
            .filter(|&i| f.text(i) == name && f.text(i - 1) != ".")
        {
            let t = f.text(i + 1);
            let value = if matches!(t, ":=" | "=") {
                src.expr(i + 2, end_of(f, i + 2), &[])
            } else if (ident(t) || t == "*" || t == "[") && f.tokens[i].line == f.tokens[i + 1].line
            {
                Expr::ty(src.value_type(i + 1))
            } else {
                continue;
            };
            scope.insert(name.to_owned(), value);
            break;
        }
    }
    project.resolve(&src.expr(a, b, &[scope])).ty
}

// A missing outer option excludes the entire loop.
fn range_count(
    src: &Source<'_>,
    project: &mut Project<'_>,
    channels: &HashSet<(&str, &str)>,
    a: usize,
    b: usize,
) -> Option<Count> {
    let f = src.f;
    let name = f.text(a);
    if b <= a || b >= 3 && f.text(b - 2) == "." && channels.contains(&(f.text(1), f.text(b - 1))) {
        return None;
    }
    let ty = operand_type(src, project, a, b);
    // A chain of unresolved method calls can return an iterator. Suggesting
    // len on it risks recommending an invalid expression.
    if ty.is_empty()
        && cheap(f, a, b)
        && f.text(b - 1) == ")"
        && (a + 1..b)
            .filter(|&p| f.text(p) == "(" && ident(f.text(p - 1)))
            .take(2)
            .count()
            > 1
    {
        return None;
    }
    if ty.starts_with("iter.Seq")
        || ty.starts_with("fn:")
        || (b > a + 2
            && f.text(b - 1) == ")"
            && f.pair(b - 1)
                .is_some_and(|p| p > 0 && f.text(p - 1).ends_with("Seq"))
            && matches!(src.imports.get(name).copied(), Some("strings" | "bytes")))
    {
        return None;
    }
    if matches!(
        ty.as_str(),
        "int" | "uint" | "int64" | "uint64" | "int32" | "uint32" | "byte" | "rune"
    ) {
        return Some(Some(raw(f, a, b)));
    }
    if a + 1 == b && ident(name) {
        for i in (0..a).rev().filter(|&i| f.text(i) == name) {
            let next = f.text(i + 1);
            if matches!(next, "chan" | "<-" | "func")
                || (next == ":=" && f.text(i + 2) == "make" && f.text(i + 4) == "chan")
            {
                return None;
            }
            if matches!(
                next,
                "int" | "uint" | "uint64" | "int64" | "uint32" | "int32" | "byte" | "rune"
            ) || (matches!(next, ":=" | "=")
                && (f.text(i + 2) == "len"
                    || f.text(i + 2).starts_with(|c: char| c.is_ascii_digit())))
            {
                return Some(Some(name.into()));
            }
            if matches!(next, "[" | ":=" | "=" | "map" | "string") || ident(next) {
                break;
            }
        }
    }
    if name == "append" && f.text(a + 1) == "(" {
        let args = spans(f, a + 1, false);
        if args.len() >= 2 {
            return Some(binary(
                length(f, args[0].0, args[0].1),
                '+',
                append_count(f, &args),
            ));
        }
    }
    if name.starts_with(|c: char| c.is_ascii_digit())
        || matches!(name, "len" | "cap" | "min" | "max" | "int")
        || (a + 1 == b && name.starts_with(char::is_uppercase) && ty.is_empty())
        || (a + 3 == b
            && f.text(a + 1) == "."
            && name.starts_with(char::is_lowercase)
            && src.imports.contains_key(name)
            && ty.is_empty())
    {
        return Some(Some(raw(f, a, b)));
    }
    Some(length(f, a, b))
}

fn for_count(f: &File<'_>, a: usize, b: usize) -> Option<Count> {
    let first = find(f, a, b, &[";"]);
    let second = find(f, first + 1, b, &[";"]);
    if first <= a + 1 || second <= first + 1 || second + 1 >= b {
        return None;
    }
    let name = f.text(a);
    if !matches!(f.text(a + 1), ":=" | "=")
        || f.text(first + 1) != name
        || f.text(second + 1) != name
    {
        return Some(None);
    }
    let op = f.text(first + 2);
    let step = f.text(second + 2);
    let reverse = matches!(step, "--" | "-=");
    if !matches!(op, "<" | "<=" | ">" | ">=" | "!=")
        || !cheap(f, a + 2, first)
        || !cheap(f, first + 3, second)
    {
        return Some(None);
    }
    if (reverse && matches!(op, "<" | "<=")) || (!reverse && matches!(op, ">" | ">=")) {
        return None;
    }
    let mut lower = Some(raw(f, a + 2, first));
    let mut upper = Some(raw(f, first + 3, second));
    if reverse {
        std::mem::swap(&mut lower, &mut upper);
    }
    if matches!(op, "<=" | ">=") {
        upper = binary(upper, '+', number(1));
    }
    let divisor = match step {
        "++" | "--" => number(1),
        "+=" | "-=" => Some(raw(f, second + 3, b)),
        "=" if f.text(second + 3) == name && f.text(second + 4) == "+" => {
            Some(raw(f, second + 5, b))
        }
        _ => return Some(None),
    };
    Some(binary(binary(upper, '-', lower), '/', divisor))
}

fn creation(f: &File<'_>, start: usize, types: &HashSet<(&str, &str)>) -> Count {
    if f.text(start) == "make" && f.text(start + 1) == "(" {
        let args = spans(f, start + 1, false);
        return (args.len() == 2).then(|| raw(f, args[1].0, args[1].1));
    }
    if !(f.text(start) == "[" && f.text(start + 1) == "]"
        || types.contains(&(f.text(1), f.text(start))))
    {
        return None;
    }
    let end = end_of(f, start);
    if end <= start {
        return None;
    }
    match f.text(end - 1) {
        "}" => {
            let open = f.pair(end - 1)?;
            if f.text(open - 1) == "struct" || f.text(open - 1) == "interface" {
                return None;
            }
            number(spans(f, open, false).len())
        }
        ")" if end >= 3 && f.text(end - 2) == "nil" && f.text(end - 3) == "(" => number(0),
        _ => None,
    }
}

struct Slice<'s> {
    at: usize,
    name: &'s str,
    depth: usize,
    initial: String,
    appends: Vec<(usize, Count)>,
    excluded: bool,
    returned: bool,
    detached: bool,
}

impl<'s> Slice<'s> {
    fn new(at: usize, name: &'s str, depth: usize, initial: String) -> Self {
        Self {
            at,
            name,
            depth,
            initial,
            appends: Vec::new(),
            excluded: false,
            returned: false,
            detached: false,
        }
    }

    fn finish(self, f: &File<'_>, out: &mut Vec<Finding>) {
        if self.excluded || self.appends.is_empty() {
            return;
        }
        let capacity = self
            .appends
            .into_iter()
            .try_fold(self.initial, |sum, (_, c)| binary(Some(sum), '+', c));
        let mut msg = format!("Consider preallocating {}", self.name);
        if let Some(expr) = capacity {
            if expr.parse::<i64>().is_ok_and(|n| n <= 0) {
                return;
            }
            msg.push_str(" with capacity ");
            msg.push_str(&render(&expr));
        }
        out.push(f.finding(self.at, "PREALLOC", msg));
    }
}

#[derive(Default)]
struct Frame<'s> {
    open: usize,
    first: usize,
    loop_count: Option<Option<Count>>,
    variables: Vec<&'s str>,
    branch: bool,
    saved: Option<(bool, bool)>,
    switch: bool,
}

fn finish_loop(items: &mut [Slice<'_>], open: usize, count: Option<Count>) {
    for s in items {
        if s.excluded {
            continue;
        }
        let cut = s.appends.partition_point(|(at, _)| *at < open);
        if cut == s.appends.len() {
            continue;
        }
        let Some(times) = &count else {
            s.excluded = true;
            continue;
        };
        if times.as_deref().is_some_and(|expr| depends(expr, s.name)) {
            s.excluded = true;
            continue;
        }
        let sum = s
            .appends
            .drain(cut..)
            .fold(number(0), |acc, (_, n)| binary(acc, '+', n));
        s.appends.push((open, binary(sum, '*', times.clone())));
    }
}

fn scan(
    src: &Source<'_>,
    project: &mut Project<'_>,
    settings: &Value,
    types: &HashSet<(&str, &str)>,
    channels: &HashSet<(&str, &str)>,
    global_slices: bool,
    out: &mut Vec<Finding>,
) {
    let f = src.f;
    let simple = settings["simple"] != false;
    let mut stack = Vec::<Frame>::new();
    let mut items = Vec::<Slice>::new();
    let mut depth = 0usize;
    let (mut returned, mut jump) = (false, false);
    let mut i = 0;
    while i < f.tokens.len() {
        let mut frame = Frame::default();
        let mut open = false;
        match f.text(i) {
            "func" => {
                if let Some(h) = crate::complexity::header(f, i)
                    && f.text(h.body) == "{"
                {
                    frame.saved = Some((returned, jump));
                    returned = false;
                    jump = false;
                    i = h.body;
                    open = true;
                }
            }
            _ if stack.is_empty() => {}
            "for" | "select" | "switch" => {
                let Some(body) = control_body(f, i + 1, f.tokens.len()) else {
                    i += 1;
                    continue;
                };
                if f.text(i) == "for" {
                    let range = find(f, i + 1, body, &["range"]);
                    let last = find(f, i + 1, body, &[":=", "="]);
                    // Upstream walks a loop like an ordinary block when no
                    // outer slices have been declared, including package vars.
                    if last < body && (global_slices || !items.is_empty()) {
                        frame.variables.extend(
                            (i + 1..last).filter_map(|at| ident(f.text(at)).then_some(f.text(at))),
                        );
                    }
                    let count = if items.is_empty() {
                        None
                    } else if range < body {
                        if settings["range-loops"] == false {
                            None
                        } else {
                            range_count(src, project, channels, range + 1, body)
                        }
                    } else if settings["for-loops"] == true {
                        for_count(f, i + 1, body)
                    } else {
                        None
                    };
                    let dependent =
                        (if range < body { range + 1 } else { i + 1 }..body).any(|at| {
                            stack
                                .iter()
                                .any(|frame| frame.variables.contains(&f.text(at)))
                        });
                    if !items.is_empty() {
                        frame.loop_count = Some(if dependent { None } else { count });
                    }
                }
                frame.switch = f.text(i) != "for";
                open = true;
                i = body;
            }
            "{" => {
                open = true;
            }
            "}" => {
                if let Some(last) = stack.pop() {
                    for s in items.drain(last.first..) {
                        if !jump {
                            s.finish(f, out);
                        }
                    }
                    if let Some(count) = last.loop_count {
                        finish_loop(
                            &mut items,
                            last.open,
                            if returned || jump || last.branch {
                                None
                            } else {
                                count
                            },
                        );
                    } else {
                        depth = depth.saturating_sub(1);
                    }
                    if let Some(saved) = last.saved {
                        (returned, jump) = saved;
                    }
                }
            }
            "var" => {
                for at in specs(f, i + 1) {
                    let mut last = at;
                    while f.text(last + 1) == "," && ident(f.text(last + 2)) {
                        last += 2;
                    }
                    let type_start = last + 1;
                    let slice = f.text(type_start) == "[" && f.text(type_start + 1) == "]"
                        || types.contains(&(f.text(1), f.text(type_start)));
                    let eq = find(f, type_start, end_of(f, type_start), &["="]);
                    let mut rhs = eq + 1;
                    for j in (at..=last).step_by(2) {
                        let init = if f.text(eq) == "=" {
                            let c = if f.text(rhs) == "nil" {
                                number(0)
                            } else {
                                creation(f, rhs, types)
                            };
                            rhs = end_of(f, rhs) + 1;
                            c
                        } else if slice {
                            number(0)
                        } else {
                            None
                        };
                        if let Some(init) = init {
                            items.push(Slice::new(at, f.text(j), depth, init));
                        }
                    }
                }
            }
            ":=" | "="
                if i > 0
                    && ident(f.text(i - 1))
                    && (i < 2 || !matches!(f.text(i - 2), "." | "var")) =>
            {
                let mut first = i - 1;
                while first >= 2 && f.text(first - 1) == "," && ident(f.text(first - 2)) {
                    first -= 2;
                }
                if first == 0 || f.text(first - 1) != "var" {
                    let mut rhs = i + 1;
                    let last = end_of(f, rhs);
                    if let Some(fr) = stack.iter_mut().rev().find(|fr| {
                        !fr.variables.is_empty()
                            && (rhs..last).any(|at| fr.variables.contains(&f.text(at)))
                    }) {
                        fr.variables
                            .extend((first..i).step_by(2).map(|at| f.text(at)));
                    }
                    if first + 1 < i && f.text(last) != "," {
                        // A tuple-valued call has no one-to-one source slots.
                        i = last;
                        continue;
                    }
                    for at in (first..i).step_by(2) {
                        let name = f.text(at);
                        if let Some(n) = creation(f, rhs, types) {
                            items.push(Slice::new(first, name, depth, n));
                        } else if let Some(s) = items.iter_mut().rev().find(|s| s.name == name) {
                            if f.text(i) == "=" && f.text(rhs) == "nil" {
                                items.push(Slice::new(first, name, depth, "0".into()));
                            } else if f.text(rhs) != "append" || f.text(rhs + 2) != name {
                                s.excluded = true;
                            }
                        }
                        if at + 2 < i {
                            rhs = end_of(f, rhs) + 1;
                        }
                    }
                }
            }
            "append" if f.text(i + 1) == "(" && f.text(i + 3) == "," => {
                let name = f.text(i + 2);
                if let Some(s) = items.iter_mut().rev().find(|s| s.name == name)
                    && !s.excluded
                {
                    let count = append_count(f, &spans(f, i + 1, false));
                    if s.returned
                        || s.depth != depth
                        || s.detached
                        || count.as_deref().is_some_and(|expr| {
                            depends(expr, name)
                                || stack
                                    .iter()
                                    .any(|fr| fr.variables.iter().any(|&v| depends(expr, v)))
                        })
                    {
                        s.excluded = true;
                    } else {
                        s.detached = !(i >= 2
                            && f.text(i - 2) == name
                            && matches!(f.text(i - 1), "=" | ":="));
                        s.appends.push((i, count));
                    }
                }
            }
            "return" if simple => {
                returned = true;
                for s in &mut items {
                    if !s.appends.is_empty() {
                        s.returned = true;
                    }
                }
            }
            "return" => {
                i = end_of(f, i + 1).saturating_sub(1);
            }
            "break" | "continue" | "goto" | "fallthrough" if simple => {
                if ident(f.text(i + 1)) && f.tokens[i + 1].line == f.tokens[i].line {
                    jump = true;
                } else if let Some(fr) = stack
                    .iter_mut()
                    .rev()
                    .find(|fr| fr.switch || fr.loop_count.is_some())
                {
                    fr.branch = true;
                }
            }
            _ => {}
        }
        if open {
            frame.first = items.len();
            frame.open = i;
            if frame.loop_count.is_none() {
                depth += 1;
            }
            stack.push(frame);
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn messages(src: &str, cfg: Value) -> Vec<String> {
        let files = [(Path::new("example.go"), File::parse(src).unwrap())];
        let mut out = [vec![]];
        check_package(&files, &mut out, &cfg);
        out[0].iter().map(|d| d.message.clone()).collect()
    }

    #[test]
    fn default_and_configured_loops() {
        let src = r#"package p
func F(xs []int, n int) {
    var a []int
    for _, x := range xs {a=append(a,x,x)}
    b := []int{}
    for i:=0; i<n; i++ {b=append(b,i)}
}"#;
        assert_eq!(
            messages(src, Value::Null),
            ["Consider preallocating a with capacity 2 * len(xs)"]
        );
        assert_eq!(
            messages(src, json!({"range-loops":false,"for-loops":true})),
            ["Consider preallocating b with capacity n"]
        );
    }

    #[test]
    fn known_capacity_branches_channels_and_mutations_are_excluded() {
        let src = r#"package p
func F(xs []int, ch chan int) {
    var a []int
    for x:=range ch {a=append(a,x)}
    b := make([]int,0,10)
    b=append(b,1)
    c := []int{}
    if len(xs)>0 {c=append(c,1)}
    var d []int
    for i:=range xs {d=append(d,i);break}
    var e []int
    e=append(e,e...)
}"#;
        assert!(messages(src, Value::Null).is_empty());
        assert_eq!(
            messages(src, json!({"simple":false})),
            ["Consider preallocating d with capacity len(xs)"]
        );
    }

    #[test]
    fn iterators_and_variable_length_rows_do_not_have_fixed_bounds() {
        let src = r#"package p
import "iter"
func Values() iter.Seq[int] {return nil}
func F(rows [][]int) {
    var out []int
    for _, row := range rows {
        selected := row[1:]
        out = append(out, selected...)
    }
    var seq []int
    for v:=range Values(){seq=append(seq,v)}
}"#;
        assert!(messages(src, Value::Null).is_empty());
    }

    #[test]
    fn nested_ranges_and_counted_steps() {
        let src = r#"package p
func F(xs []int) {
    var a []int
    for _, x := range xs { for range 3 { a=append(a,x) } }
    var b []int
    for i:=0; i<9; i+=2 { b=append(b,i) }
}"#;
        assert_eq!(
            messages(src, json!({"for-loops":true})),
            [
                "Consider preallocating a with capacity 3 * len(xs)",
                "Consider preallocating b with capacity 5",
            ]
        );
    }

    #[test]
    fn straight_line_and_sliced_inputs() {
        let src = r#"package p
func F(xs, ys []int) {
    a := make([]int,0)
    a = append(a, xs...)
    a = append(a, ys...)
    b := []int{1}
    for _, x := range xs[1:] { b = append(b,x) }
}"#;
        assert_eq!(
            messages(src, Value::Null),
            [
                "Consider preallocating a with capacity len(xs) + len(ys)",
                "Consider preallocating b with capacity 1 + (len(xs) - 1)"
            ]
        );
    }
}
