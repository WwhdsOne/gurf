use crate::{File, Finding};
use serde_json::Value;

const CHECKS: &[&str] = &[
    "ifElseChain",
    "elseif",
    "singleCaseSwitch",
    "captLocal",
    "assignOp",
    "appendAssign",
    "commentFormatting",
    "deprecatedComment",
    "sloppyTypeAssert",
    "unlambda",
    "wrapperFunc",
];

pub(crate) fn enabled(v: &Value, name: &str) -> bool {
    let tag = match name {
        "appendAssign" | "deprecatedComment" | "sloppyLen" | "badCall" | "dupSubExpr"
        | "mapKey" | "offBy1" | "codegenComment" | "exitAfterDefer" | "sloppyTypeAssert" => {
            "diagnostic"
        }
        _ => "style",
    };
    let contains = |key: &str, item: &str| {
        v[key]
            .as_array()
            .is_some_and(|list| list.iter().any(|s| s == item))
    };
    // All checks currently implemented here are on by default. Exclusions win.
    (v["disable-all"] != true || contains("enabled-checks", name) || contains("enabled-tags", tag))
        && !contains("disabled-checks", name)
        && !contains("disabled-tags", tag)
}

pub fn warnings(v: &Value) -> Vec<String> {
    if v.is_null() {
        return vec![];
    }
    let Some(options) = v.as_object() else {
        return vec!["linters.settings.gocritic must be an object".into()];
    };
    let mut out = vec![];
    let mut warn = |key: String| out.push(format!("unsupported linters.settings.gocritic.{key}"));
    for (key, value) in options {
        match key.as_str() {
            "enable-all" if value == true => {
                warn("enable-all includes upstream-only checks".into())
            }
            "enable-all" | "disable-all" if value.is_boolean() => {}
            "enabled-checks" | "disabled-checks" | "enabled-tags" | "disabled-tags"
                if value.is_array() =>
            {
                let names = if key.ends_with("tags") {
                    &["style", "diagnostic"][..]
                } else {
                    CHECKS
                };
                for item in value.as_array().unwrap() {
                    if !item.as_str().is_some_and(|s| {
                        names.contains(&s)
                            || (key.ends_with("checks")
                                && crate::critic_checks::CHECKS.contains(&s))
                    }) {
                        warn(format!("{key} entry {item}"));
                    }
                }
            }
            "settings" if value.is_object() => {
                for (name, params) in value.as_object().unwrap() {
                    let Some(params) = params.as_object() else {
                        warn(format!("settings.{name}"));
                        continue;
                    };
                    for (param, val) in params {
                        let supported = match (name.as_str(), param.as_str()) {
                            ("ifElseChain", "minThreshold") => val.is_u64(),
                            ("elseif", "skipBalanced") => val.is_boolean(),
                            ("captLocal", "paramsOnly") => val == true,
                            _ => false,
                        };
                        if !supported {
                            warn(format!("settings.{name}.{param}"));
                        }
                    }
                }
            }
            _ => warn(key.clone()),
        }
    }
    out
}

pub fn check(f: &File<'_>, out: &mut Vec<Finding>, v: &Value) {
    crate::critic_checks::check(f, out, v);
    let on = |name| enabled(v, name);
    let settings = &v["settings"];
    let threshold = settings["ifElseChain"]["minThreshold"]
        .as_u64()
        .unwrap_or(2);
    let balanced = settings["elseif"]["skipBalanced"].as_bool().unwrap_or(true);
    let comments_on = on("commentFormatting");
    let deprecated = on("deprecatedComment");
    if comments_on || deprecated {
        comments(f, out, comments_on, deprecated);
    }
    let mut visited = std::collections::HashSet::new();
    let identical = on("sloppyTypeAssert");
    let lambdas = on("unlambda");
    let wrappers = on("wrapperFunc");
    for (i, t) in f.tokens.iter().enumerate() {
        match t.text {
            "." if identical
                && f.text(i + 1) == "("
                && i > 0
                && identical_assertion(f, i - 1) == Some(true) =>
            {
                out.push(f.finding(
                    i - 1,
                    "GOCRITIC",
                    "sloppyTypeAssert: type assertion from/to types are identical".to_owned(),
                ))
            }
            "if" if on("ifElseChain")
                && !visited.contains(&i)
                && chain(f, i, &mut visited).is_some_and(|n| n >= threshold) =>
            {
                out.push(f.finding(
                    i,
                    "GOCRITIC",
                    "ifElseChain: rewrite if-else to switch statement",
                ))
            }
            "else"
                if on("elseif")
                    && only_if(f, i + 1)
                    && !(balanced
                        && i > 0
                        && f.pair(i - 1).is_some_and(|start| only_if(f, start))) =>
            {
                out.push(f.finding(
                    i + 1,
                    "GOCRITIC",
                    "elseif: can replace 'else {if cond {}}' with 'else if cond {}'",
                ))
            }
            "switch"
                if on("singleCaseSwitch")
                    && let Some(msg) = single_switch(f, i) =>
            {
                out.push(f.finding(i, "GOCRITIC", format!("singleCaseSwitch: {msg}")))
            }
            "func" => {
                if on("captLocal") {
                    parameters(f, i, out);
                }
                if lambdas && let Some(msg) = unlambda(f, i) {
                    out.push(f.finding(i, "GOCRITIC", msg));
                }
            }
            "Replace" | "SplitN" | "Map" | "Index" | "IndexAny" | "IndexRune" | "HandlerFunc"
            | "Add" | "Truncate"
                if wrappers
                    && i >= 2
                    && f.text(i - 1) == "."
                    && f.text(i + 1) == "("
                    && let Some(msg) = wrapper(f, i - 2) =>
            {
                out.push(f.finding(i - 2, "GOCRITIC", msg));
            }
            "=" | ":="
                if i > 0
                    && f.text(i + 1) == "append"
                    && f.text(i + 2) == "("
                    && on("appendAssign")
                    && mismatched_append(f, i) =>
            {
                out.push(f.finding(
                    i + 1,
                    "GOCRITIC",
                    "appendAssign: append result not assigned to the same slice",
                ))
            }
            "=" if i > 0
                && on("assignOp")
                && let Some((start, msg)) = assign_op(f, i) =>
            {
                out.push(f.finding(start, "GOCRITIC", msg))
            }
            _ => {}
        }
    }
}

fn source<'a>(f: &File<'a>, start: usize, last: usize) -> &'a str {
    &f.src[f.tokens[start].start..f.tokens[last].start + f.text(last).len()]
}

// Token ranges of comma-separated arguments, including grouped parameter
// declarations. Skip commas inside expressions and composite literals.
pub(crate) fn arguments(f: &File<'_>, open: usize) -> Vec<(usize, usize)> {
    let mut args = vec![];
    let mut start = open + 1;
    let mut i = start;
    let end = f.pair(open).unwrap();
    while i <= end {
        if i == end || f.text(i) == "," {
            if start < i {
                args.push((start, i - 1));
            }
            start = i + 1;
        } else if let Some(close) = f.pair(i) {
            i = close;
        }
        i += 1;
    }
    args
}

pub(crate) fn binding(f: &File<'_>, name: &str, before: usize) -> Option<usize> {
    let mut j = before;
    while j > 0 {
        j -= 1;
        if f.text(j) == "}" {
            j = f.pair(j)?;
            // A completed literal's parameter names no longer shadow imports.
            let mut k = j;
            while k > 0 && (ident(f.text(k - 1)) || matches!(f.text(k - 1), "." | "*")) {
                k -= 1;
            }
            if k > 0
                && f.text(k - 1) == ")"
                && let Some(args) = f.pair(k - 1)
                && args > 0
                && f.text(args - 1) == "func"
            {
                j = args - 1;
            }
        } else if f.text(j) == name && j > 0 && f.text(j - 1) != "." && f.text(j + 1) == "," {
            // A grouped declaration binds every name to the type after the last one.
            let mut last = j;
            while f.text(last + 1) == "," && ident(f.text(last + 2)) {
                last += 2;
            }
            if f.text(last + 1) == ":="
                || (matches!(f.text(j - 1), "(" | "," | "var")
                    && (ident(f.text(last + 1)) || matches!(f.text(last + 1), "*" | "[")))
            {
                return Some(last);
            }
        } else if f.text(j) == name
            && j > 0
            && f.text(j - 1) != "."
            && (matches!(f.text(j - 1), "var" | "const" | "type")
                || matches!(f.text(j + 1), ":=" | "func" | "*" | "[")
                || (matches!(f.text(j - 1), "(" | ",") && ident(f.text(j + 1))))
        {
            return Some(j);
        } else if f.text(j) == "func"
            && (ident(f.text(j + 1))
                || (f.text(j + 1) == "("
                    && f.pair(j + 1)
                        .is_some_and(|end| ident(f.text(end + 1)) && f.text(end + 2) == "(")))
        {
            break;
        }
    }
    None
}

pub(crate) fn identical_assertion(f: &File<'_>, at: usize) -> Option<bool> {
    let end = f.pair(at + 2)?;
    if !ident(f.text(at)) || at == 0 || f.text(at - 1) == "." || f.text(at + 3) == "type" {
        return None;
    }
    let decl = binding(f, f.text(at), at)?;
    let mut ty = decl + 1;
    if matches!(f.text(ty), "=" | ":=") {
        let map = f.text(ty + 1);
        if !ident(map) || f.text(ty + 2) != "[" {
            return None;
        }
        let close = f.pair(ty + 2)?;
        if !statement_end(f, close) {
            return None;
        }
        let var = if let Some(local) = binding(f, map, decl) {
            local
        } else {
            // Only consider package-level map declarations outside the function.
            let mut j = decl;
            loop {
                j = j.checked_sub(1)?;
                if f.text(j) == "}" {
                    j = f.pair(j)?;
                } else if f.text(j) == map && j > 0 && f.text(j - 1) == "var" {
                    break j;
                }
            }
        };
        if f.text(var + 1) != "map" || f.text(var + 2) != "[" {
            return None;
        }
        ty = f.pair(var + 2)? + 1;
    }
    let len = end - (at + 3);
    if !matches!(len, 1 | 3)
        || !ident(f.text(ty))
        || (len == 3 && f.text(ty + 1) != ".")
        || matches!(f.text(ty + len), "." | "[" | "(")
    {
        return None;
    }
    Some((0..len).all(|i| f.text(ty + i) == f.text(at + 3 + i)))
}

fn wrapper(f: &File<'_>, i: usize) -> Option<String> {
    let name = f.text(i);
    if !ident(name) || (i > 0 && f.text(i - 1) == ".") {
        return None;
    }
    let method = f.text(i + 2);
    let end = f.pair(i + 3)?;
    let args = arguments(f, i + 3);
    let arg = |n: usize| args.get(n).map(|&(a, b)| source(f, a, b)).unwrap_or("");
    let local = binding(f, name, i);
    let imported = |pkg: &'static str| f.import(pkg, pkg.rsplit('/').next().unwrap());
    let replacement = if matches!(method, "Add" | "Truncate") {
        let (pkg, ty, value, new) = if method == "Add" {
            ("sync", "WaitGroup", "-1", "WaitGroup.Done")
        } else {
            ("bytes", "Buffer", "0", "Buffer.Reset")
        };
        if args.len() != 1 || arg(0) != value {
            return None;
        }
        let j = local? + 1;
        let k = j + usize::from(f.text(j) == ":=");
        if Some(f.text(k)) != imported(pkg) || f.text(k + 1) != "." || f.text(k + 2) != ty {
            return None;
        }
        new.to_owned()
    } else if local.is_some() {
        return None;
    } else if method == "HandlerFunc"
        && imported("net/http") == Some(name)
        && arg(0) == format!("{name}.NotFound")
    {
        "http.NotFoundHandler".to_owned()
    } else {
        let pkg = ["strings", "bytes"]
            .into_iter()
            .find(|s| imported(s) == Some(name))?;
        let minus_one = |n| args.len() == n && arg(n - 1) == "-1";
        let new = match method {
            "Replace" if minus_one(4) => "ReplaceAll",
            "SplitN"
                if minus_one(3)
                    && (pkg == "strings" || (arg(0) == "b" && arg(1) == r#"[]byte(".")"#)) =>
            {
                "Split"
            }
            "Map" if args.len() == 2 => {
                let (p, func) = arg(0).split_once('.')?;
                if imported("unicode") != Some(p)
                    || !(func == "ToTitle"
                        || pkg == "bytes" && matches!(func, "ToLower" | "ToUpper"))
                {
                    return None;
                }
                func
            }
            "Index" | "IndexAny" | "IndexRune"
                if args.len() == 2
                    && (f.text(end + 1) == ">=" && f.text(end + 2) == "0"
                        || f.text(end + 1) == "!="
                            && f.text(end + 2) == "-"
                            && f.text(end + 3) == "1") =>
            {
                return Some(format!(
                    "wrapperFunc: suggestion: {pkg}.Contains{}({}, {})",
                    &method[5..],
                    arg(0),
                    arg(1)
                ));
            }
            _ => return None,
        };
        format!("{pkg}.{new}")
    };
    let call = snippet(source(f, i, end));
    Some(format!("wrapperFunc: use {replacement} method in `{call}`"))
}

// ruleguard limits each interpolated expression independently.
fn snippet(text: &str) -> std::borrow::Cow<'_, str> {
    if text.len() > 100 {
        format!(
            "{}<...>{}",
            &text[..text.floor_char_boundary(47)],
            &text[text.ceil_char_boundary(text.len() - 48)..]
        )
        .into()
    } else {
        text.into()
    }
}

fn unlambda(f: &File<'_>, i: usize) -> Option<String> {
    if f.text(i + 1) != "(" {
        return None;
    }
    let result = f.pair(i + 1)? + 1;
    let mut body = result;
    while matches!(f.text(body), "*" | "." | "[" | "(") || ident(f.text(body)) {
        body = f.pair(body).unwrap_or(body) + 1;
    }
    let item = body + 2;
    if result == body || f.text(body) != "{" || f.text(body + 1) != "return" || !ident(f.text(item))
    {
        return None;
    }
    let target = f.text(item);
    let qualified = f.text(item + 1) == ".";
    let call = item + 1 + 2 * usize::from(qualified);
    if f.text(call) != "(" {
        return None;
    }
    let end = f.pair(call)?;
    let last = f.pair(body)?;
    if end + 1 + usize::from(f.text(end + 1) == ";") != last || binding(f, target, i).is_some() {
        return None;
    }
    let params = arguments(f, i + 1);
    let args = arguments(f, call);
    if params.len() != args.len() {
        return None;
    }
    for (&(param, _), &(a, b)) in params.iter().zip(&args) {
        if f.text(param) != f.text(a)
            || f.text(param) == target
            || b != a + usize::from(f.text(param + 1) == "...")
            || (b != a && f.text(b) != "...")
        {
            return None;
        }
    }
    let ret = source(f, result, body - 1);
    if qualified {
        // Method values and function fields can capture mutable state. Only
        // consider selectors on actual package imports.
        let path = f
            .tokens
            .iter()
            .take_while(|t| !matches!(t.text, "func" | "type" | "const" | "var"))
            .enumerate()
            .find_map(|(j, tok)| {
                if !tok.text.starts_with(['"', '`']) {
                    return None;
                }
                let path = tok.text.trim_matches(['"', '`']);
                let default = path.rsplit('/').next()?;
                ((default == target || j > 0 && f.text(j - 1) == target)
                    && f.import(path, default) == Some(target))
                .then_some(path)
            })?;
        // Without export data, constructors with optional arguments and
        // interface conversions are especially likely to change the signature.
        let external = path.split('/').next()?.contains('.');
        if path == "fmt"
            || matches!(ret, "any" | "interface{}")
            || external
                && (params.len() > 1 || params.is_empty() && ret != "error" || ret.starts_with('('))
        {
            return None;
        }
    } else if let Some(decl) = (1..f.tokens.len())
        .find(|&j| f.text(j) == target && f.text(j - 1) == "func" && f.text(j + 1) == "(")
    {
        let declared = arguments(f, decl + 1);
        let returns = f.pair(decl + 1)? + 1;
        if params.len() != declared.len()
            || !(0..body - result).all(|n| f.text(result + n) == f.text(returns + n))
            || f.text(returns + body - result) != "{"
        {
            return None;
        }
        let types = |list: &[(usize, usize)]| {
            let mut ty = "";
            list.iter()
                .rev()
                .map(|&(a, b)| {
                    if a < b {
                        ty = source(f, a + 1, b);
                    }
                    ty
                })
                .collect::<Vec<_>>()
        };
        if types(&params) != types(&declared) {
            return None;
        }
    } else if !target.starts_with(char::is_uppercase) || !params.is_empty() || ret != "error" {
        return None;
    }
    let callee = source(f, item, call - 1);
    let src = format!("package p\nvar _ = {}\n", source(f, i, last));
    let formatted = rasp_go::format(&src, rasp_go::Options { simplify: false }).ok()?;
    let literal = formatted.split_once("var _ = ")?.1.trim();
    Some(format!("unlambda: replace `{literal}` with `{callee}`"))
}

// Skip grouped expressions in headers. An initializer disqualifies the entire if chain.
pub(crate) fn body(f: &File<'_>, mut j: usize, allow_init: bool) -> Option<usize> {
    loop {
        match f.text(j) {
            "{" => return Some(j),
            "(" | "[" => j = f.pair(j)? + 1,
            ";" if !allow_init => return None,
            "" | "}" | "func" | "struct" | "interface" => return None,
            _ => j += 1,
        }
    }
}

fn chain(
    f: &File<'_>,
    mut i: usize,
    visited: &mut std::collections::HashSet<usize>,
) -> Option<u64> {
    let mut count = 0;
    loop {
        let after = f.pair(body(f, i + 1, false)?)? + 1;
        if f.text(after) != "else" {
            return Some(count);
        }
        count += 1;
        i = after + 1;
        if f.text(i) != "if" {
            return Some(count);
        }
        visited.insert(i);
    }
}

fn only_if(f: &File<'_>, open: usize) -> bool {
    f.text(open) == "{"
        && f.text(open + 1) == "if"
        && body(f, open + 2, false)
            .and_then(|j| f.pair(j))
            .is_some_and(|end| f.pair(open) == Some(end + 1 + usize::from(f.text(end + 1) == ";")))
}

fn single_switch(f: &File<'_>, i: usize) -> Option<&'static str> {
    let start = body(f, i + 1, true)?;
    let end = f.pair(start)?;
    let mut j = start + 2;
    let mut header = true;
    while j < end {
        match f.text(j) {
            "case" | "default" | "break" => return None,
            "," if header => return None,
            ":" => header = false,
            "(" | "[" => j = f.pair(j)?,
            "switch" | "for" | "select" if !header => j = f.pair(body(f, j + 1, true)?)?,
            _ => {}
        }
        j += 1;
    }
    match f.text(start + 1) {
        "case" => Some("should rewrite switch statement to if statement"),
        "default" => Some("found switch with default case only"),
        _ => None,
    }
}

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_alphabetic())
}

fn parameters(f: &File<'_>, i: usize, out: &mut Vec<Finding>) {
    let mut name = i + 1;
    let receiver = f.text(name) == "(";
    if receiver {
        name = f.pair(name).unwrap() + 1;
    }
    if !ident(f.text(name)) {
        return;
    }
    let mut args = name + 1;
    if f.text(args) == "[" {
        args = f.pair(args).unwrap() + 1;
    }
    if f.text(args) != "(" {
        return;
    }
    let results = f.pair(args).unwrap() + 1;
    let body = if f.text(results) == "(" {
        f.pair(results).unwrap() + 1
    } else {
        results
    };
    if matches!(f.text(body), "" | ";" | "}") {
        return;
    }
    for open in [i + 1, args, results] {
        if f.text(open) != "(" {
            continue;
        }
        let end = f.pair(open).unwrap();
        let mut pending = vec![];
        let mut start = open + 1;
        let mut j = start;
        while j <= end {
            if j == end || f.text(j) == "," {
                if ident(f.text(start))
                    && start < j
                    && f.text(start + 1) != "."
                    && !matches!(
                        f.text(start),
                        "func" | "chan" | "map" | "struct" | "interface"
                    )
                {
                    if f.text(start).starts_with(char::is_uppercase) {
                        pending.push(start);
                    }
                    if start + 1 < j
                        && !(f.text(start + 1) == "[" && f.pair(start + 1) == Some(j - 1))
                    {
                        for idx in pending.drain(..) {
                            out.push(f.finding(
                                idx,
                                "GOCRITIC",
                                format!("captLocal: `{}' should not be capitalized", f.text(idx)),
                            ));
                        }
                    }
                } else {
                    pending.clear();
                }
                start = j + 1;
            } else if matches!(f.text(j), "[" | "(" | "{") {
                j = f.pair(j).unwrap();
            }
            j += 1;
        }
    }
}

// Recognize only simple identifiers and selectors. In particular, array slice
// expressions used as temporary buffers must not trigger appendAssign.
fn lhs(f: &File<'_>, i: usize) -> Option<usize> {
    let mut j = i.checked_sub(1)?;
    if !ident(f.text(j)) || f.text(j) == "_" {
        return None;
    }
    while j >= 2 && f.text(j - 1) == "." && ident(f.text(j - 2)) {
        j -= 2;
    }
    if j > 0 && matches!(f.text(j - 1), "." | "," | "var" | "const" | "*") {
        return None;
    }
    Some(j)
}

fn mismatched_append(f: &File<'_>, i: usize) -> bool {
    let Some(start) = lhs(f, i) else { return false };
    let arg = i + 3;
    let mut j = arg;
    if !ident(f.text(arg)) {
        return false;
    }
    while f.text(j + 1) == "." && ident(f.text(j + 2)) {
        j += 2;
    }
    if f.text(j + 1) != ","
        || (j + 1 - arg == i - start && (start..i).all(|n| f.text(n) == f.text(arg + n - start)))
    {
        return false;
    }
    let end = f.pair(i + 2).unwrap();
    if !statement_end(f, end) {
        return false;
    }
    // x = append(prefix, x...) prepends elements intentionally.
    if (f.text(end - 1) == "..." || (end > 1 && f.text(end - 2) == "..."))
        && (start..i).all(|n| f.text(n) == f.text(j + 2 + n - start))
    {
        return false;
    }
    true
}

fn statement_end(f: &File<'_>, end: usize) -> bool {
    f.tokens
        .get(end + 1)
        .is_none_or(|next| next.line > f.tokens[end].line || matches!(next.text, ";" | "}"))
}

fn assign_op(f: &File<'_>, i: usize) -> Option<(usize, String)> {
    // Limit indexed assignments to constant subscripts. Evaluating a call
    // twice on the left and right may have observable side effects.
    let indexed = i >= 4
        && f.text(i - 1) == "]"
        && f.text(i - 3) == "["
        && f.text(i - 2).starts_with(|c: char| c.is_ascii_digit());
    let start = lhs(f, if indexed { i - 3 } else { i })?;
    if !(start..i).all(|j| f.text(j) == f.text(i + 1 + j - start)) {
        return None;
    }
    let op = i + 1 + i - start;
    let sign = f.text(op);
    if !matches!(
        sign,
        "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>" | "&^"
    ) {
        return None;
    }
    let mut end = op + 1;
    let value = f.text(end);
    if value.is_empty() {
        return None;
    }
    while f.text(end + 1) == "." && ident(f.text(end + 2)) {
        end += 2;
    }
    if f.text(end + 1) == "(" {
        end = f.pair(end + 1)?;
    }
    if !statement_end(f, end) {
        return None;
    }
    let dst = snippet(source(f, start, i - 1));
    let rhs = source(f, op + 1, end);
    if rhs.contains('\n') {
        return None;
    }
    let original = snippet(source(f, start, end));
    let rhs = snippet(rhs);
    let fix = if rhs == "1" && matches!(sign, "+" | "-") {
        format!("{dst}{sign}{sign}")
    } else {
        format!("{dst} {sign}= {rhs}")
    };
    Some((
        start,
        format!("assignOp: replace `{original}` with `{fix}`"),
    ))
}

fn line_comment<'a>(mut s: &'a str, in_block: &mut bool) -> Option<&'a str> {
    loop {
        if !*in_block {
            s = s.trim_start();
            if let Some(text) = s.strip_prefix("//") {
                return Some(text);
            }
            s = s.strip_prefix("/*")?;
            *in_block = true;
        }
        s = s.split_once("*/")?.1;
        *in_block = false;
    }
}

// Only examine gaps between tokens; raw strings may contain Go-looking comments.
fn comments(f: &File<'_>, out: &mut Vec<Finding>, formatting: bool, deprecated: bool) {
    let mut start = 0;
    let mut line = 1;
    let mut declaration_end = 0;
    for j in 0..=f.tokens.len() {
        let end = f.tokens.get(j).map_or(f.src.len(), |t| t.start);
        let gap = &f.src[start..end];
        if gap.contains("//") {
            let mut in_block = false;
            let mut group = false;
            let mut reported = false;
            let mut prev = false;
            let mut doc_warn = None;
            let mut last = 0;
            for (offset, raw) in gap.lines().enumerate() {
                let Some(text) = line_comment(raw, &mut in_block) else {
                    group = false;
                    continue;
                };
                if !group {
                    reported = false;
                    prev = false;
                    doc_warn = None;
                }
                let column = if offset == 0 {
                    start - f.src[..start].rfind('\n').map_or(0, |p| p + 1)
                } else {
                    0
                } + raw.len()
                    - text.len()
                    - 1;
                last = line + offset;
                let finding = |msg: &str| Finding {
                    line: last,
                    column,
                    code: "GOCRITIC",
                    message: msg.into(),
                };
                if formatting && !reported && needs_space(text) {
                    out.push(finding(
                        "commentFormatting: put a space between `//` and comment text",
                    ));
                    reported = true;
                }
                group = offset != 0 || start == 0;
                let s = text.trim();
                if deprecated && group && doc_warn.is_none() {
                    if prev && s.starts_with("Deprecated: ") {
                        doc_warn = Some(finding(
                            "deprecatedComment: `Deprecated: ` notices should be in a dedicated paragraph, separated from the rest",
                        ));
                    } else if let Some(prefix) = s.get(..12)
                        && prefix != "Deprecated: "
                        && prefix.eq_ignore_ascii_case("Deprecated: ")
                    {
                        doc_warn = Some(finding(&format!(
                            "deprecatedComment: use `Deprecated: ` (note the casing) instead of `{prefix}`"
                        )));
                    }
                }
                prev = !s.is_empty();
            }
            if let Some(w) = doc_warn
                && (matches!(f.text(j), "func" | "type" | "var" | "const")
                    || (j < declaration_end && ident(f.text(j))))
                && f.tokens[j].line == last + 1
            {
                out.push(w);
            }
        }
        if let Some(t) = f.tokens.get(j) {
            if matches!(t.text, "var" | "const" | "type") && f.text(j + 1) == "(" {
                declaration_end = f.pair(j + 1).unwrap();
            }
            start = t.start + t.text.len();
            line = t.line
                + if t.text.starts_with('`') {
                    t.text.matches('\n').count()
                } else {
                    0
                };
        }
    }
}

fn needs_space(s: &str) -> bool {
    if s.len() < 2
        || s.starts_with(char::is_whitespace)
        || s.starts_with(['/', '+', '#', '-', '!'])
        || s.eq_ignore_ascii_case("nolint")
    {
        return false;
    }
    if s.split_once(':').is_some_and(|(k, _)| {
        !k.is_empty()
            && k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    }) {
        return false;
    }
    ![
        "line /",
        "nolint ",
        "noinspection ",
        "region",
        "endregion",
        "<editor-fold",
        "</editor-fold>",
        "export ",
    ]
    .iter()
    .any(|p| s.get(..p.len()).is_some_and(|v| v.eq_ignore_ascii_case(p)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reports(src: &str, settings: Value) -> Vec<(usize, usize, String)> {
        let file = File::parse(src).unwrap();
        let mut out = vec![];
        check(&file, &mut out, &settings);
        out.sort_by_key(|f| (f.line, f.column));
        out.into_iter()
            .map(|f| {
                assert_eq!(f.code, "GOCRITIC");
                (f.line, f.column, f.message)
            })
            .collect()
    }

    #[test]
    fn identical_assertions_use_the_declared_type_in_scope() {
        let src = r#"package p
import "io"
var readers map[string]io.Reader
func f(r io.Reader){
    _ = r.(io.Reader)
    var x = readers["x"]
    _ = x.(io.Reader)
    _ = x.(io.Closer)
    if r := read(); r != nil { _ = r.(io.Reader) }
    switch r.(type) {}
}
"#;
        let settings = json!({"disable-all":true,"enabled-checks":["sloppyTypeAssert"]});
        assert!(warnings(&settings).is_empty());
        let result = reports(src, settings);
        assert_eq!(
            result.iter().map(|(l, c, _)| (*l, *c)).collect::<Vec<_>>(),
            [(5, 9), (7, 9)]
        );
        assert!(result[0].2.starts_with("sloppyTypeAssert:"));
        assert!(reports(src, json!({"disabled-tags":["diagnostic"]})).is_empty());
    }

    #[test]
    fn grouped_parameters_shadow_outer_declarations_and_method_names() {
        let src = r#"package p
func (s S) apply(fn func(k string) bool) {
    visit(func(k, value any) { _ = k.(string) })
    visit(func(a, b Reader) { _ = a.(Reader) })
}"#;
        let result = reports(
            src,
            json!({"disable-all":true,"enabled-checks":["sloppyTypeAssert"]}),
        );
        assert_eq!(result.iter().map(|(l, _, _)| *l).collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn chains_and_switches_follow_the_statement_structure() {
        let src = r#"package p
func f(a,b,c bool) {
 if a {} else if b {} else {}
 if a {} else if b {}
 if a {} else if b {} else if x:=c; x {}
 if a {} else { if b {} }
 if a { if b {} } else { if c {} }
 if a {} else { if b {} else {} }
 switch {case a: f(a,b,c)}
 switch {case a,b: f(a,b,c)}
 switch {case a: if b {break}}
}"#;
        assert_eq!(
            reports(src, Value::Null),
            [
                (
                    3,
                    2,
                    "ifElseChain: rewrite if-else to switch statement".into()
                ),
                (
                    6,
                    15,
                    "elseif: can replace 'else {if cond {}}' with 'else if cond {}'".into()
                ),
                (
                    9,
                    2,
                    "singleCaseSwitch: should rewrite switch statement to if statement".into()
                ),
            ]
        );
        let settings = json!({"disable-all":true,"enabled-checks":["ifElseChain"],
            "settings":{"ifElseChain":{"minThreshold":3}}});
        assert!(reports(src, settings).is_empty());
    }

    #[test]
    fn block_comments_do_not_hide_real_line_comments() {
        let src = r#"package p
/**
//inside
*/

//软删除
var x = 1
/* //inside */ /* two */ //outside
var y = 2

//another /* not a block
var z = 3
//last
"#;
        let actual = reports(src, Value::Null);
        assert_eq!(
            actual.iter().map(|d| (d.0, d.1)).collect::<Vec<_>>(),
            [(6, 1), (8, 26), (11, 1), (13, 1)]
        );
        assert!(actual.iter().all(|d| d.2.starts_with("commentFormatting:")));
    }

    #[test]
    fn assignments_abbreviate_source_and_operand_separately() {
        let src = r#"package p
func f() {
   jwt = jwt + fmt.Sprintf("\n rest.WithJwtTransition(serverCtx.Config.%s.PrevSecret,serverCtx.Config.%s.Secret),", g.jwtTrans, g.jwtTrans)
}"#;
        assert_eq!(reports(src, Value::Null),[(3,4,r#"assignOp: replace `jwt = jwt + fmt.Sprintf("\n rest.WithJwtTransit<...>Ctx.Config.%s.Secret),", g.jwtTrans, g.jwtTrans)` with `jwt += fmt.Sprintf("\n rest.WithJwtTransition(serverCt<...>Ctx.Config.%s.Secret),", g.jwtTrans, g.jwtTrans)`"#.into())]);
    }

    #[test]
    fn comments_are_grouped_and_strings_are_ignored() {
        let src = "package p\n//Bad\n//Bad too\n// Deprecated: stop\nfunc f() {}\n//go:generate cmd\nvar x = `//quoted\n//inside`\n/* //block */\n";
        let out = reports(src, Value::Null);
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0],
            (
                2,
                1,
                "commentFormatting: put a space between `//` and comment text".into()
            )
        );
        assert!(out[1].2.starts_with("deprecatedComment:"));
    }

    #[test]
    fn named_parameters_and_results_only() {
        let src = "package p\nfunc (r *T) F(IN, Out int, x *T) (E error) { return nil }\nfunc g(T, *T) {}\ntype F func(X int)";
        let out = reports(src, Value::Null);
        assert_eq!(out.len(), 3);
        assert_eq!(
            out[0],
            (2, 15, "captLocal: `IN' should not be capitalized".into())
        );
    }

    #[test]
    fn assignment_targets_and_append_idioms() {
        let src = r#"package p
func f(x,y []int, n int) {
 x = append(y, n)
 x = append(x[:0], y...)
 x = append(y, x...)
 _ = append(y,n)
 n = n + 1
 n = n + 2 + 3
 n = 2 + n
}"#;
        assert_eq!(
            reports(src, Value::Null),
            [
                (
                    3,
                    6,
                    "appendAssign: append result not assigned to the same slice".into()
                ),
                (7, 2, "assignOp: replace `n = n + 1` with `n++`".into()),
            ]
        );
        let cfg = json!({"disabled-tags":["style"],"disabled-checks":["appendAssign"]});
        assert!(reports(src, cfg).is_empty());
    }

    #[test]
    fn initializer_interrupts_a_chain_and_an_index_can_be_assignable() {
        let src = r#"package p
var (
 // Old was renamed.
 // Deprecated: call New.
 Old = New
)
func f(a,b,c bool, x []int) {
 if a {} else if t:=b; t {} else if b {} else if c {} else {}
 x[0] = x[0] - 32
 x[next()] = x[next()] - 32
}"#;
        let r = reports(src, Value::Null);
        assert_eq!(r.len(), 3);
        assert!(r[0].2.starts_with("deprecatedComment:"));
        assert_eq!(
            r[1],
            (
                8,
                34,
                "ifElseChain: rewrite if-else to switch statement".into()
            )
        );
        assert_eq!(
            r[2],
            (
                9,
                2,
                "assignOp: replace `x[0] = x[0] - 32` with `x[0] -= 32`".into()
            )
        );
    }

    #[test]
    fn unsupported_options_are_visible() {
        assert!(warnings(&Value::Null).is_empty());
        let cfg = json!({"enabled-checks":["notImplemented"],"settings":{"elseif":{"foo":true}}});
        let ws = warnings(&cfg).join(" ");
        assert!(ws.contains("notImplemented") && ws.contains("foo"));
    }

    #[test]
    fn unlambda_matches_signature_and_argument_order() {
        let src = r#"package p
import s "strings"
func direct(x, y int) int { return x + y }
func use(fn func(int) int){
 _ = func(x,y int)int{return direct(x,y)}
 _ = func(x,y int)int{return direct(y,x)}
 _ = func(x,y int)any{return direct(x,y)}
 _ = func(s string) int {return len(s)}
 _ = func(i int) int {return fn(i)}
 _ = func(value string) string {
    return s.TrimSpace(value)
 }
 _ = func(value string) any {return s.TrimSpace(value)}
}"#;
        let opts = json!({"disable-all":true,"enabled-checks":["unlambda"]});
        assert!(warnings(&opts).is_empty());
        assert_eq!(reports(src, opts), [
            (5,6,"unlambda: replace `func(x, y int) int { return direct(x, y) }` with `direct`".into()),
            (10,6,"unlambda: replace `func(value string) string {\n\treturn s.TrimSpace(value)\n}` with `s.TrimSpace`".into()),
        ]);
    }

    #[test]
    fn wrapper_func_preserves_call_spelling_and_checks_imports() {
        let src = r#"package p
import ( s "strings"; "bytes"; "sync" )
func use(x string, wg sync.WaitGroup) {
 _ = s.Replace(x," ","",-1)
 _ = s.Replace(x," ","",1)
 _ = s.IndexRune(x,'a') != -1
 _ = bytes.Replace(nil, nil, nil, -1)
 wg.Add(-1)
}
func other(s Other, wg Fake) {
 _ = s.Replace("","","",-1)
 wg.Add(-1)
}"#;
        let opts = json!({"disable-all":true,"enabled-checks":["wrapperFunc"]});
        assert!(warnings(&opts).is_empty());
        assert_eq!(reports(src,opts),[
            (4,6,"wrapperFunc: use strings.ReplaceAll method in `s.Replace(x,\" \",\"\",-1)`".into()),
            (6,6,"wrapperFunc: suggestion: strings.ContainsRune(x, 'a')".into()),
            (7,6,"wrapperFunc: use bytes.ReplaceAll method in `bytes.Replace(nil, nil, nil, -1)`".into()),
            (8,2,"wrapperFunc: use WaitGroup.Done method in `wg.Add(-1)`".into()),
        ]);
        assert!(reports(src, json!({"disabled-tags":["style"]})).is_empty());
    }

    #[test]
    fn imported_calls_with_unknown_optional_parameters_are_not_equivalent() {
        let src = r#"package p
import ("example.org/factory"; "example.org/check"; "fmt"; "strings")
var a = func() *factory.Client { return factory.Default() }
var b = func() Store { return factory.New() }
var c = func(t *T, a, b string) bool { return check.Equal(t, a, b) }
var d = func(s string) string { return fmt.Sprint(s) }
var e = func(s string, t string) bool { return strings.HasPrefix(s, t) }
var f = func() error { return factory.Clean() }"#;
        let rows = reports(src, Value::Null);
        assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), [7, 8]);
    }
}
