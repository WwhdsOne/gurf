//! Source-based unparam. Collect functions and calls across a package before
//! checking parameters and results. Callbacks have an externally fixed signature.
use crate::{File, Finding, gocritic::arguments, revive};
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
        .filter(|(k, v)| k.as_str() != "check-exported" || !v.is_boolean())
        .map(|(k, _)| format!("unsupported linters.settings.unparam.{k} (ignored)"))
        .collect()
}

#[derive(Default)]
struct Function<'s> {
    file: usize,
    name: &'s str,
    display: String,
    at: usize,
    args: usize,
    body: usize,
    end: usize,
    method: bool,
    hidden: bool,
    fixed_params: bool,
    fixed_results: bool,
    calls: Vec<Call>,
}

struct Call {
    file: usize,
    start: usize,
    open: usize,
    args: Vec<(usize, usize)>,
}

type Files<'a, 's> = &'a [(&'a Path, File<'s>)];

pub fn check_package(files: Files<'_, '_>, out: &mut [Vec<Finding>], settings: &Value) {
    let mut packages = HashMap::<_, Vec<usize>>::new();
    for (i, (path, f)) in files.iter().enumerate() {
        if f.text(0) == "package" && path.extension().is_some_and(|e| e == "go") {
            packages.entry(f.text(1)).or_default().push(i);
        }
    }
    for (pkg, indexes) in packages {
        let mut funcs = Vec::new();
        let exported = pkg == "main" || settings["check-exported"] == true;
        let mut interfaces = HashSet::new();
        let mut units = HashSet::new();
        for &file in &indexes {
            let f = &files[file].1;
            for (i, t) in f.tokens.iter().enumerate() {
                if t.text == "interface" && f.text(i + 1) == "{" {
                    let end = f.pair(i + 1).unwrap();
                    let mut j = i + 2;
                    while j < end {
                        if ident(f.text(j)) && f.text(j + 1) == "(" {
                            interfaces.insert(f.text(j));
                        }
                        j = f.pair(j).filter(|&p| p > j).unwrap_or(j) + 1;
                    }
                }
                if t.text == "struct"
                    && i > 0
                    && f.text(i + 1) == "{"
                    && f.text(i + 2) == "}"
                    && ident(f.text(i - 1))
                {
                    units.insert(f.text(i - 1));
                }
            }
            declarations(f, file, exported, &mut funcs);
        }
        calls(files, &indexes, &mut funcs);
        for fun in &funcs {
            if fun.hidden || (fun.method && interfaces.contains(fun.name)) {
                continue;
            }
            let path = files[fun.file].0;
            let f = &files[fun.file].1;
            let dst = &mut out[fun.file];
            if !fun.fixed_params {
                parameters(files, fun, &units, dst);
            }
            if !fun.fixed_results {
                results(files, path, f, fun, &units, dst);
            }
        }
    }
}

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_alphabetic() || c == '_')
}
fn public(s: &str) -> bool {
    s.starts_with(char::is_uppercase)
}

fn declarations<'s>(f: &File<'s>, file: usize, exported: bool, funcs: &mut Vec<Function<'s>>) {
    let header = &f.src[..f.tokens[0].start];
    if header.contains("Code generated") || header.contains("DO NOT EDIT") {
        return;
    }
    let mut parents = Vec::<(usize, String, usize)>::new();
    for (i, t) in f.tokens.iter().enumerate() {
        if t.text != "func" {
            continue;
        }
        while parents.last().is_some_and(|p| p.0 < i) {
            parents.pop();
        }
        let Some((name, args)) = revive::signature(f, i) else {
            continue;
        };
        let Some(body) = revive::function_body(f, f.pair(args).unwrap() + 1) else {
            continue;
        };
        let end = f.pair(body).unwrap();
        if parents.last().is_some_and(|p| p.0 == end) {
            continue;
        }
        let mut fun = Function {
            file,
            args,
            body,
            end,
            ..Function::default()
        };
        if let Some(at) = name {
            fun.name = f.text(at);
            fun.at = at;
            fun.method = f.text(i + 1) == "(";
            if fun.method {
                let mut start = i + 2;
                if ident(f.text(start)) && (ident(f.text(start + 1)) || f.text(start + 1) == "*") {
                    start += 1;
                }
                let ty = f.tokens[start..at - 1]
                    .iter()
                    .map(|t| t.text)
                    .collect::<String>();
                fun.display = format!("({ty}).{}", fun.name);
            } else {
                fun.display = fun.name.into();
            }
            fun.hidden = (!exported && public(fun.name))
                || fun.name == "init"
                || fun.name == "_"
                || f.src[..t.start]
                    .lines()
                    .rev()
                    .take_while(|s| s.trim().starts_with("//"))
                    .any(|s| s.trim().starts_with("//go:linkname "));
        } else if let Some((outer, label, n)) = parents.last_mut() {
            *n += 1;
            fun.display = format!("{label}${n}");
            fun.at = i;
            // A literal passed or returned as a value must keep its signature.
            if f.text(end + 1) != "(" {
                if i >= 2 && f.text(i - 1) == ":=" && ident(f.text(i - 2)) {
                    let local = f.text(i - 2);
                    // A closure may itself be called inside another callback.
                    // Returning that call directly fixes its result signature.
                    fun.fixed_results = (end + 1..*outer).any(|j| {
                        f.text(j) == "return"
                            && f.text(j + 1) == local
                            && f.text(j + 2) == "("
                            && terminated(f, f.pair(j + 2).unwrap())
                    });
                    let mut j = end + 1;
                    while j < *outer {
                        if f.text(j) == "func"
                            && let Some((_, op)) = revive::signature(f, j)
                            && let Some(b) = revive::function_body(f, f.pair(op).unwrap() + 1)
                        {
                            j = f.pair(b).unwrap() + 1;
                            continue;
                        }
                        if f.text(j) == local && f.text(j - 1) != "." && f.text(j + 1) != "(" {
                            fun.hidden = true;
                            break;
                        }
                        j += 1;
                    }
                } else {
                    fun.hidden = true;
                }
            }
        } else {
            continue;
        }
        parents.push((end, fun.display.clone(), 0));
        if !fun.hidden && !dummy(f, body, end) {
            funcs.push(fun);
        }
    }
}

// Empty stubs, trivial returns, panic/logging and placeholder errors are
// deliberately ignored. Actual control flow or non-trivial calls make a body real.
fn dummy(f: &File<'_>, body: usize, end: usize) -> bool {
    let mut j = body + 1;
    while j < end {
        let s = f.text(j);
        if matches!(
            s,
            "if" | "for"
                | "select"
                | "switch"
                | "go"
                | "defer"
                | "func"
                | "<-"
                | "++"
                | "--"
                | "+"
                | "-"
                | "*"
                | "/"
                | "%"
                | "=="
                | "!="
                | "<"
                | ">"
                | "<="
                | ">="
                | "&&"
                | "||"
        ) {
            return false;
        }
        if ident(s) && f.text(j + 1) == "(" && !matches!(s, "return" | "var" | "const") {
            if matches!(s, "panic" | "throw") {
                return true;
            }
            if !(s.starts_with("Print")
                || s.starts_with("print")
                || s.starts_with("Fprint")
                || s == "Errorf"
                || matches!(s, "error" | "Error")
                || (j > 1
                    && f.text(j - 1) == "."
                    && matches!(f.text(j - 2), "log" | "logger" | "errors")))
            {
                return false;
            }
        }
        j += 1;
    }
    true
}

fn calls(files: Files<'_, '_>, indexes: &[usize], funcs: &mut [Function<'_>]) {
    let mut ids = HashMap::<_, Vec<usize>>::new();
    for (id, fun) in funcs.iter().enumerate() {
        if !fun.name.is_empty() {
            ids.entry((fun.name, fun.method)).or_default().push(id);
        }
    }
    for &file in indexes {
        let f = &files[file].1;
        for (i, t) in f.tokens.iter().enumerate().skip(1) {
            let method = f.text(i - 1) == ".";
            let Some(matches) = ids.get(&(t.text, method)) else {
                continue;
            };
            if matches.len() != 1 || f.text(i - 1) == "func" {
                continue;
            }
            let fun = &mut funcs[matches[0]];
            if file == fun.file && i == fun.at {
                continue;
            }
            // Instantiation calls belong to the specialized SSA function, not
            // to the source declaration whose parameters we check.
            if files[fun.file].1.text(fun.at + 1) == "[" {
                continue;
            }
            let mut open = i + 1;
            if f.text(open) == "[" {
                open = f.pair(open).unwrap() + 1;
            }
            let start = if method { i.saturating_sub(2) } else { i };
            if f.text(open) != "(" {
                if start > 0
                    && matches!(
                        f.text(start - 1),
                        "(" | "," | "=" | ":=" | ":" | "return" | "<-" | "{"
                    )
                    && (matches!(f.text(open), ")" | "," | ";" | "}")
                        || f.tokens.get(open).is_none_or(|n| n.line > t.line))
                    && local_literal(f, i, t.text).is_none()
                {
                    fun.hidden = true;
                }
                continue;
            }
            let args = arguments(f, open);
            if args.len() == 1
                && args[0].1 > args[0].0
                && f.text(args[0].1) == ")"
                && arguments(&files[fun.file].1, fun.args).len() > 1
            {
                fun.fixed_params = true;
            }
            let end = f.pair(open).unwrap();
            if forwarded(f, start, end) {
                fun.fixed_results = true;
            }
            fun.calls.push(Call {
                file,
                start,
                open,
                args,
            });
        }
    }
}

fn forwarded(f: &File<'_>, start: usize, end: usize) -> bool {
    if start == 0 || !terminated(f, end) {
        return false;
    }
    if f.text(start - 1) == "return" {
        return true;
    }
    // Returning a stored error after a nil check also forwards the call.
    if start < 3
        || !matches!(f.text(start - 1), "=" | ":=")
        || !ident(f.text(start - 2))
        || matches!(f.text(start - 3), "," | ".")
    {
        return false;
    }
    let name = f.text(start - 2);
    let next = end + 1 + usize::from(f.text(end + 1) == ";");
    let at = if f.text(next) == "if"
        && f.text(next + 1) == name
        && matches!(f.text(next + 2), "!=" | "==")
        && f.text(next + 3) == "nil"
        && f.text(next + 4) == "{"
    {
        next + 5
    } else {
        next
    };
    f.text(at) == "return" && f.text(at + 1) == name && terminated(f, at + 1)
}

fn terminated(f: &File<'_>, i: usize) -> bool {
    f.tokens
        .get(i + 1)
        .is_none_or(|t| matches!(t.text, ";" | "}") || t.line > f.tokens[i].line)
}

fn constant(s: &str) -> Option<String> {
    match s {
        "nil" | "true" | "false" => Some(s.into()),
        s if s.starts_with(['"', '`']) => {
            let body = s.get(1..s.len().checked_sub(1)?)?;
            let decoded = if s.starts_with('`') {
                body.replace('\r', "")
            } else {
                crate::tags::unescape(body)?
            };
            serde_json::to_string(&decoded).ok()
        }
        s => s.parse::<i64>().ok().map(|n| n.to_string()),
    }
}

// Only substitute simple local constants in the enclosing block. Do not
// borrow names from an earlier function or a closed sibling block.
fn local_literal(f: &File<'_>, at: usize, name: &str) -> Option<String> {
    let mut j = at;
    while j > 1 {
        j -= 1;
        match f.text(j) {
            "}" => j = f.pair(j)?,
            "{" => break,
            s if s == name
                && f.text(j - 1) == "const"
                && f.text(j + 1) == "="
                && terminated(f, j + 2) =>
            {
                return constant(f.text(j + 2));
            }
            s if s == name && matches!(f.text(j + 1), ":=" | "=") => return None,
            _ => {}
        }
    }
    None
}

fn same_argument(
    files: Files<'_, '_>,
    fun: &Function<'_>,
    position: usize,
    variadic: bool,
) -> Option<String> {
    if fun.calls.len() < 4 || public(fun.name) {
        return None;
    }
    let mut first = None;
    let mut spelling = None;
    for call in &fun.calls {
        let literal = match call.args.get(position) {
            Some(&(a, b)) if a == b && !variadic => files[call.file].1.text(a),
            None if variadic => "nil",
            _ => return None,
        };
        let value =
            constant(literal).or_else(|| local_literal(&files[call.file].1, call.open, literal))?;
        if first.is_none() {
            first = Some(value);
            spelling = Some(literal);
        } else if first.as_ref() != Some(&value) {
            return None;
        } else if spelling != Some(literal) {
            spelling = None;
        }
    }
    let value = first?;
    if let Some(source) = spelling
        && source != value
    {
        return Some(format!("{source} ({value})"));
    }
    Some(value)
}

fn parameters(
    files: Files<'_, '_>,
    fun: &Function<'_>,
    units: &HashSet<&str>,
    out: &mut Vec<Finding>,
) {
    let f = &files[fun.file].1;
    let params: Vec<_> = revive::parameter_names(f, fun.args).collect();
    if params.is_empty() {
        return;
    }
    let mut unused: HashSet<_> = params.iter().map(|&at| f.text(at)).collect();
    let mut recursion = HashSet::new();
    for call in &fun.calls {
        if call.file == fun.file && call.open > fun.body && call.open < fun.end {
            for ((a, b), &p) in call.args.iter().zip(&params) {
                if a == b && f.text(*a) == f.text(p) {
                    recursion.insert(*a);
                }
            }
        }
    }
    let mut blocks = vec![fun.end];
    let mut shadows = HashMap::new();
    for j in fun.body + 1..fun.end {
        let name = f.text(j);
        if name == "{" {
            blocks.push(f.pair(j).unwrap());
            continue;
        }
        if name == "}" {
            blocks.pop();
            continue;
        }
        if !unused.contains(name)
            || f.text(j - 1) == "."
            || recursion.contains(&j)
            || shadows.get(name).is_some_and(|&end| j < end)
        {
            continue;
        }
        // An unconditional initial overwrite kills the incoming value.
        // Nested short declarations only shadow it in their own block.
        if j == fun.body + 1
            && f.text(j + 1) == "="
            && terminated(f, j + 2)
            && constant(f.text(j + 2)).is_some()
        {
            shadows.insert(name, fun.end);
            continue;
        }
        if blocks.len() > 1 && f.text(j + 1) == ":=" && matches!(f.text(j - 1), "{" | ";") {
            let end = *blocks.last().unwrap();
            let mut k = j + 2;
            while k < end && !terminated(f, k) {
                k += 1;
            }
            if !(j + 2..=k).any(|n| f.text(n) == name) {
                shadows.insert(name, end);
                continue;
            }
        }
        unused.remove(name);
    }
    for (position, &at) in params.iter().enumerate() {
        let name = f.text(at);
        let mut ty = at + 1;
        while f.text(ty) == "," && params.contains(&(ty + 1)) {
            ty += 2;
        }
        if name.starts_with('_')
            || units.contains(f.text(ty))
            || (f.text(ty) == "struct" && f.text(ty + 2) == "}")
        {
            continue;
        }
        let why = if let Some(val) = same_argument(files, fun, position, f.text(ty) == "...") {
            format!("always receives {val}")
        } else if unused.contains(name) {
            "is unused".into()
        } else {
            continue;
        };
        out.push(f.finding(at, "UNPARAM", format!("{} - {name} {why}", fun.display)));
    }
}

fn result_type(f: &File<'_>, path: &Path, at: usize, end: usize) -> String {
    let mut ty = String::new();
    for i in at..end {
        let token = f.text(i);
        if f.text(i + 1) == "." {
            if let Some(pkg) = f
                .tokens
                .iter()
                .enumerate()
                .take_while(|(_, t)| t.start < f.tokens[at].start)
                .filter(|(_, t)| t.text.starts_with(['"', '`']))
                .find_map(|(j, t)| {
                    let p = t.text.trim_matches(['"', '`']);
                    (p.rsplit('/').next() == Some(token) || (j > 0 && f.text(j - 1) == token))
                        .then_some(p)
                })
            {
                ty.push_str(pkg);
                continue;
            }
        } else if ident(token)
            && f.text(i - 1) != "."
            && f.tokens
                .windows(2)
                .any(|p| p[0].text == "type" && p[1].text == token)
            && let Some(dir) = path.parent()
            && let Some((root, module)) = crate::composites::module_root(dir)
        {
            ty.push_str(&module);
            if let Ok(rel) = dir.strip_prefix(root)
                && !rel.as_os_str().is_empty()
            {
                ty.push('/');
                ty.push_str(&rel.to_string_lossy());
            }
            ty.push('.');
        }
        ty.push_str(token);
    }
    ty
}

// Token spans are half-open. Commas inside a call, type or literal do not
// separate return values. Ignore returns within nested closures.
fn returns(f: &File<'_>, fun: &Function<'_>) -> (Vec<Vec<(usize, usize)>>, bool) {
    let mut out = vec![];
    let mut deferred = false;
    let mut i = fun.body + 1;
    while i < fun.end {
        if f.text(i) == "func"
            && let Some((_, args)) = revive::signature(f, i)
            && let Some(b) = revive::function_body(f, f.pair(args).unwrap() + 1)
        {
            i = f.pair(b).unwrap() + 1;
            continue;
        }
        if f.text(i) == "defer" {
            deferred = true;
        }
        if f.text(i) != "return" {
            i += 1;
            continue;
        }
        let mut row = vec![];
        if terminated(f, i) {
            out.push(row);
            i += 1;
            continue;
        }
        let mut start = i + 1;
        i = start;
        while i < fun.end {
            if matches!(f.text(i), "(" | "[" | "{") {
                i = f.pair(i).unwrap();
            }
            if f.text(i) == "," {
                row.push((start, i));
                start = i + 1;
            } else if terminated(f, i)
                && !matches!(
                    f.text(i),
                    "." | "+" | "-" | "*" | "/" | "&&" | "||" | "|" | "&" | "==" | "!="
                )
            {
                row.push((start, i + 1));
                i += 1;
                break;
            }
            i += 1;
        }
        out.push(row);
    }
    (out, deferred)
}

fn local_constant(
    f: &File<'_>,
    fun: &Function<'_>,
    a: usize,
    b: usize,
    units: &HashSet<&str>,
) -> Option<String> {
    if b != a + 1 {
        return None;
    }
    let name = f.text(a);
    if let Some(c) = constant(name) {
        return Some(c);
    }
    if !ident(name) {
        return None;
    }
    let mut value = None;
    for j in fun.body + 1..a {
        if f.text(j) != name || f.text(j - 1) == "." {
            continue;
        }
        match f.text(j + 1) {
            ":=" if value.is_none() && terminated(f, j + 2) => value = constant(f.text(j + 2)),
            ":=" if value.is_none()
                && units.contains(f.text(j + 2))
                && f.text(j + 3) == "{"
                && f.text(j + 4) == "}" =>
            {
                value = Some("nil".to_owned())
            }
            ":=" | "=" | "+=" | "-=" | "++" | "--" => return None,
            _ => (),
        }
    }
    value
}

fn ignored(f: &File<'_>, call: &Call, index: usize) -> bool {
    let i = call.start;
    if i == 0 || !terminated(f, f.pair(call.open).unwrap()) {
        return false;
    }
    if i >= 3
        && f.text(i - 1) == "{"
        && ident(f.text(i - 2))
        && matches!(f.text(i - 3), "]" | "=" | ":=" | "return" | "(" | "," | ":")
    {
        return false;
    }
    if matches!(f.text(i - 1), "{" | ";" | "go" | "defer")
        || f.tokens[i - 1].line < f.tokens[i].line
    {
        return true;
    }
    if matches!(f.text(i - 1), "=" | ":=") && i >= 2 {
        let mut first = i - 2;
        while first >= 2 && f.text(first - 1) == "," && ident(f.text(first - 2)) {
            first -= 2;
        }
        return first + 2 * index < i - 1 && f.text(first + 2 * index) == "_";
    }
    false
}

fn results(
    files: Files<'_, '_>,
    path: &Path,
    f: &File<'_>,
    fun: &Function<'_>,
    units: &HashSet<&str>,
    out: &mut Vec<Finding>,
) {
    let result = f.pair(fun.args).unwrap() + 1;
    if result >= fun.body {
        return;
    }
    let grouped = f.text(result) == "(";
    let spans = if grouped {
        arguments(f, result)
    } else {
        vec![(result, fun.body - 1)]
    };
    let names = if grouped {
        revive::parameter_names(f, result).collect::<HashSet<_>>()
    } else {
        HashSet::new()
    };
    let (rows, deferred) = returns(f, fun);
    if rows.is_empty() {
        return;
    }
    if spans.len() > 1 && rows.iter().all(|row| row.len() == 1) {
        return;
    }
    for (index, (start, end)) in spans.into_iter().enumerate() {
        let named = names.contains(&start);
        let ty = start + usize::from(named);
        let mut same = None;
        if !deferred {
            for row in &rows {
                let val = if row.is_empty()
                    && named
                    && f.text(ty) == "error"
                    && !(fun.body + 1..fun.end).any(|i| f.text(i) == f.text(start))
                {
                    Some("nil".to_owned())
                } else {
                    row.get(index)
                        .and_then(|&(a, b)| local_constant(f, fun, a, b, units))
                };
                if val.is_none() || (same.is_some() && val != same) {
                    same = None;
                    break;
                }
                same = val;
            }
        }
        let fixed = same.filter(|s| s == "nil" || rows.len() > 1);
        let unused = f.text(ty) != "error"
            && fun.calls.len() >= 2
            && fun
                .calls
                .iter()
                .all(|c| ignored(&files[c.file].1, c, index));
        if fixed.is_none() && !unused {
            continue;
        }
        let desc = if named && f.text(start) != "_" {
            f.text(start).to_owned()
        } else {
            format!("{index} ({})", result_type(f, path, ty, end + 1))
        };
        if let Some(v) = fixed {
            out.push(f.finding(
                start,
                "UNPARAM",
                format!("{} - result {desc} is always {v}", fun.display),
            ));
        }
        if unused {
            out.push(f.finding(
                start,
                "UNPARAM",
                format!("{} - result {desc} is never used", fun.display),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn lint(a: &str, b: &str, settings: Value) -> Vec<String> {
        let files = [
            (Path::new("a.go"), File::parse(a).unwrap()),
            (Path::new("b.go"), File::parse(b).unwrap()),
        ];
        let mut out = [vec![], vec![]];
        check_package(&files, &mut out, &settings);
        out.into_iter().flatten().map(|x| x.message).collect()
    }
    #[test]
    fn public_signatures_stubs_and_callbacks() {
        let src = "package p\nfunc Public(a,b int)int{return a+2}\nfunc user(a,b int)int{return a*2}\nfunc stub(a int)int{return 0}\nfunc callback(a,b int)int{return a*3}\nfunc skip(_ctx int,b int)int{return b+1}";
        let other = "package p\nvar F = callback";
        assert_eq!(lint(src, other, Value::Null), ["user - b is unused"]);
        assert_eq!(
            lint(src, other, json!({"check-exported":true})),
            ["Public - b is unused", "user - b is unused"]
        );
    }
    #[test]
    fn recursive_forwarding_and_explicit_blank_assignments() {
        let src = "package p\nfunc count(n,first int)int {if n==0{return 0};return count(n-1,first)+1}\nfunc marked(x int){_=x;do()}";
        assert_eq!(
            lint(src, "package p", Value::Null),
            ["count - first is unused"]
        );
    }
    #[test]
    fn constants_and_result_usage_cross_files() {
        let a = "package p\nfunc size(text string,step int) int {return len(text)+step}\nfunc open() (int,error) {return real(),nil}";
        let b = "package p\nfunc F(){ size(\"a\",2);size(\"b\",2);size(\"c\",2);size(\"d\",2) }";
        assert_eq!(
            lint(a, b, Value::Null),
            [
                "size - step always receives 2",
                "size - result 0 (int) is never used",
                "open - result 1 (error) is always nil"
            ]
        );
    }
    #[test]
    fn closure_and_method_names() {
        let a = "package p\nfunc F(){ f:=func(a,b int)int{return a*2};f(2,3) }\ntype T int\nfunc(t *T) update(name string){do()}";
        assert_eq!(
            lint(a, "package p", Value::Null),
            ["F$1 - b is unused", "(*T).update - name is unused"]
        );
    }
    #[test]
    fn keyed_literal_values_are_reads_and_forwarded_errors_are_fixed() {
        let a = "package p\nfunc parse()int{return call()}\nfunc read()error{work();return nil}";
        let b = "package p\nfunc User()error{ a:=A{X:parse()}; b:=A{Y:parse()}; save(a,b); err:=read(); if err!=nil{return err};return nil }";
        assert!(lint(a, b, Value::Null).is_empty());
    }

    #[test]
    fn generated_linked_and_zero_sized_parameters_are_skipped() {
        let src = "package p\ntype Unit struct{}\nfunc f(x Unit){do()}\n//go:linkname g other.g\nfunc g(y int){do()}";
        let other = "// Code generated by example. DO NOT EDIT.\npackage p\nfunc h(z int){do()}";
        assert!(lint(src, other, Value::Null).is_empty());
        assert!(warnings(&json!({"check-exported":true})).is_empty());
        assert_eq!(warnings(&json!({"unknown":1})).len(), 1);
    }

    #[test]
    fn exported_functions_in_commands_and_nested_forwarding() {
        let src = r#"package main
func Calculate(a,b int) int {return a*2}
func main(){
    split:=func()(int,error){return call(),nil}
    register(func()(int,error){return split()})
}"#;
        assert_eq!(
            lint(src, "package main", Value::Null),
            ["Calculate - b is unused"]
        );
    }

    #[test]
    fn require_four_equal_arguments_and_two_discarded_results() {
        let src = r#"package p
func read(n int)int{return n+1}
func fetch(n int)int{return n+1}
func F(){
    println(read(1),read(1),read(1))
    println(fetch(1),fetch(1),fetch(1),fetch(2))
    fetch(2)
}"#;
        assert!(lint(src, "package p", Value::Null).is_empty());
    }

    #[test]
    fn instantiations_and_unkeyed_elements_are_not_discarded_calls() {
        let a = "package p\nfunc label[T any](v T, k int)int{return k+1}\nfunc key(i int)int{return i*2}";
        let b = "package p\nfunc Use(){label(1,2);label(2,2);label(3,2);label(4,2);_= []int{key(1)};_= []int{key(2)}}";
        assert_eq!(lint(a, b, Value::Null), ["label - v is unused"]);
    }

    #[test]
    fn named_results_and_local_bindings() {
        let a = "package p\nfunc read(n int)(v int,err error){v=n+1;return}\nfunc calc(a,b int)int{b=4;return a+b}\nfunc nested(x,y int)int{if x>0 {y:=x+1; return y};return x-1}";
        assert_eq!(
            lint(a, "package p", Value::Null),
            [
                "read - result err is always nil",
                "calc - b is unused",
                "nested - y is unused"
            ]
        );
    }

    #[test]
    fn local_constant_hides_function_only_within_its_own_scope() {
        let a = "package p\nfunc limit(x int){work()}\nfunc scale(x int)int{return x*2}";
        let b = "package p\nfunc Caller(){ const limit=3; println(scale(limit),scale(limit),scale(limit),scale(limit)) }";
        assert_eq!(
            lint(a, b, Value::Null),
            ["limit - x is unused", "scale - x always receives limit (3)"]
        );
    }

    #[test]
    fn forwarding_calls_fix_signature() {
        let a = "package p\nfunc source()(int,error){return read(),nil}\nfunc dest(a,b int){use(a)}\nfunc F() (int,error){dest(values()); return source()}";
        assert!(lint(a, "package p", Value::Null).is_empty());
    }
}
