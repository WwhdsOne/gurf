use crate::{File, Finding, gocritic::enabled};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub const CHECKS: &[&str] = &[
    "typeSwitchVar",
    "sloppyLen",
    "badCall",
    "dupSubExpr",
    "mapKey",
    "offBy1",
    "codegenComment",
    "unslice",
    "exitAfterDefer",
];

pub fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    if enabled(settings, "codegenComment")
        && let Some(issue) = codegen_comment(f)
    {
        out.push(issue);
    }
    let types = enabled(settings, "typeSwitchVar");
    let length = enabled(settings, "sloppyLen");
    let calls = enabled(settings, "badCall");
    let duplicates = enabled(settings, "dupSubExpr");
    let keys = enabled(settings, "mapKey");
    let indices = enabled(settings, "offBy1") && f.src.contains("Index");
    let unslice = enabled(settings, "unslice");
    let exits = enabled(settings, "exitAfterDefer")
        && f.src.contains("defer")
        && (f.src.contains("Exit") || f.src.contains("Fatal"));
    for (i, t) in f.tokens.iter().enumerate() {
        match t.text {
            "map" if keys && at(f, i + 1, &["[", "string", "]"]) => map_keys(f, i + 4, out),
            "Index" if indices && i >= 5 && f.text(i - 1) == "." && f.text(i + 1) == "(" => {
                index_slice(f, i, out);
            }
            "func" if exits && let Some(issue) = exit_after_defer(f, i) => out.push(issue),
            "[" if unslice && i > 0 && at(f, i + 1, &[":", "]"]) && known_slice(f, i - 1) => {
                let name = f.text(i - 1);
                let raw = &f.src[f.tokens[i - 1].start..f.tokens[i + 2].start + 1];
                out.push(f.finding(
                    i - 1,
                    "GOCRITIC",
                    format!("unslice: could simplify {raw} to {name}"),
                ));
            }
            "switch"
                if types
                    && let Some(count) = type_switch(f, i)
                    && count > 0 =>
            {
                let noun = if count == 1 { "case" } else { "cases" };
                out.push(f.finding(
                    i,
                    "GOCRITIC",
                    format!(
                        "typeSwitchVar: {count} {noun} can benefit from type switch with assignment"
                    ),
                ));
            }
            "len"
                if length
                    && f.text(i + 1) == "("
                    && let Some(msg) = sloppy_len(f, i) =>
            {
                out.push(f.finding(i, "GOCRITIC", msg))
            }
            "append" | "Replace" | "SplitN" | "Join"
                if calls
                    && f.text(i + 1) == "("
                    && let Some((at, msg)) = bad_call(f, i) =>
            {
                out.push(f.finding(at, "GOCRITIC", format!("badCall: {msg}")))
            }
            "||" | "&&" | "|" | "&" | "^" | "<" | ">" | "&^" | "%" | "==" | "!=" | "<=" | ">="
            | "/" | "-"
                if duplicates && i >= 2 && f.text(i - 1) == f.text(i + 1) && duplicate(f, i) =>
            {
                out.push(f.finding(
                    i - 1,
                    "GOCRITIC",
                    format!(
                        "dupSubExpr: suspicious identical LHS and RHS for `{}` operator",
                        t.text
                    ),
                ))
            }
            _ => {}
        }
    }
}

fn index_slice(f: &File<'_>, i: usize, out: &mut Vec<Finding>) {
    if !["strings", "bytes"]
        .iter()
        .any(|p| f.import(p, p) == Some(f.text(i - 2)))
    {
        return;
    }
    let Some(end) = f.pair(i + 1) else { return };
    let name = f.text(i + 2);
    if f.text(i + 3) != "," {
        return;
    }
    let (start, suggestion) = if (at(f, i - 5, &[name, "[", ":"]) && f.text(end + 1) == "]")
        || (at(f, i - 4, &[name, "["]) && at(f, end + 1, &[":", "]"]))
    {
        (
            i - if f.text(i - 3) == ":" { 5 } else { 4 },
            "Index()+1".to_owned(),
        )
    } else if f.text(i - 3) == ":=" {
        let index = f.text(i - 4);
        let next = end + 3 + usize::from(f.text(end + 1) == ";");
        if !matches!(f.text(next - 1), "=" | ":=") || !at(f, next, &[name, "["]) {
            return;
        }
        if at(f, next + 2, &[index, ":", "]"]) {
            (next, format!("{name}[{index}+1:]"))
        } else if at(f, next + 2, &[":", index, "]"]) {
            (next, format!("{name}[:{index}+1]"))
        } else {
            return;
        }
    } else {
        return;
    };
    out.push(f.finding(
        start,
        "GOCRITIC",
        format!("offBy1: Index() can return -1; maybe you wanted to do {suggestion}"),
    ));
}

fn map_keys(f: &File<'_>, mut i: usize, out: &mut Vec<Finding>) {
    while matches!(f.text(i), "*" | "[") {
        i = f.pair(i).unwrap_or(i) + 1;
    }
    if f.text(i + 1) == "." {
        i += 2;
    }
    let mut open = i + 1;
    if matches!(f.text(i), "interface" | "struct") && f.text(open) == "{" {
        open = f.pair(open).unwrap() + 1;
    }
    if f.text(open) != "{" {
        return;
    }
    let entries = crate::gocritic::arguments(f, open);
    if entries.len() < 2 {
        return;
    }
    let mut names = std::collections::HashSet::new();
    let mut spaced = None;
    let mut space_count = 0;
    for (key, _) in entries {
        if f.text(key + 1) != ":" {
            continue;
        }
        let raw = f.text(key);
        if raw.starts_with(['"', '`']) && raw.contains(' ') {
            let value = &raw[1..raw.len() - 1];
            space_count += 1;
            if value != " "
                && ((value.starts_with(' ') && !value.starts_with("  "))
                    || (value.ends_with(' ') && !value.ends_with("  ")))
            {
                spaced = Some(key);
            }
        } else if raw.starts_with(char::is_alphabetic) && !names.insert(raw) {
            out.push(f.finding(
                key,
                "GOCRITIC",
                format!("mapKey: suspicious duplicate {raw} key"),
            ));
        }
    }
    if let Some(key) = spaced
        && space_count == 1
    {
        out.push(f.finding(
            key,
            "GOCRITIC",
            format!("mapKey: suspicious whitespace in {} key", f.text(key)),
        ));
    }
}

// A full slice is meaningful for arrays. Only accept an explicit string or
// slice declaration in the same function, never a field or inferred type.
fn known_slice(f: &File<'_>, at: usize) -> bool {
    let name = f.text(at);
    if at == 0 || f.text(at - 1) == "." || !name.starts_with(char::is_alphabetic) {
        return false;
    }
    let mut j = at;
    while j > 1 {
        j -= 1;
        match f.text(j) {
            "}" => j = f.pair(j).unwrap(),
            "func" => break,
            s if s == name && f.text(j - 1) != "." => {
                let mut ty = j + 1;
                while f.text(ty) == "," && f.text(ty + 1).starts_with(char::is_alphabetic) {
                    ty += 2;
                }
                if f.text(ty) == ":=" || f.text(j - 1) == "range" {
                    return false;
                }
                if matches!(f.text(j - 1), "var" | "(" | ",") {
                    if f.text(ty) == "string" || (f.text(ty) == "[" && f.text(ty + 1) == "]") {
                        return true;
                    }
                    if matches!(f.text(ty), "[" | "*")
                        || f.text(ty).starts_with(char::is_alphabetic)
                        || f.text(j - 1) == "var"
                    {
                        return false;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

// Return the body of a declaration (including methods), or of a literal
// while skipping nested closures. Stop on function types without a body.
fn function_body(f: &File<'_>, i: usize, literal: bool) -> Option<usize> {
    let mut j = i + 1;
    if !literal {
        if f.text(j) == "(" {
            j = f.pair(j)? + 1;
        }
        if !f.text(j).starts_with(char::is_alphabetic) {
            return None;
        }
        j += 1;
        if f.text(j) == "[" {
            j = f.pair(j)? + 1;
        }
    }
    if f.text(j) != "(" {
        return None;
    }
    j = f.pair(j)? + 1;
    while f.tokens.get(j)?.line == f.tokens[j - 1].line {
        match f.text(j) {
            "{" => return Some(j),
            "(" | "[" => j = f.pair(j)? + 1,
            "interface" | "struct" if f.text(j + 1) == "{" => j = f.pair(j + 1)? + 1,
            "*" | "." => j += 1,
            name if name.starts_with(char::is_alphabetic) => j += 1,
            _ => break,
        }
    }
    None
}

fn deferred(f: &File<'_>, i: usize) -> Option<(usize, String)> {
    let mut j = i + 1;
    if f.text(j) == "func" {
        let body = function_body(f, j, true)?;
        let end = f.pair(body)? + 1;
        if f.text(end) != "(" {
            return None;
        }
        let sig = f.src[f.tokens[j].start..f.tokens[body].start].trim();
        return Some((f.pair(end)?, format!("defer {sig}{{...}}(...)")));
    }
    while f.text(j + 1) == "." {
        j += 2;
    }
    if f.text(j + 1) != "(" {
        return None;
    }
    let end = f.pair(j + 1)?;
    let call = &f.src[f.tokens[i + 1].start..f.tokens[end].start + 1];
    (!call.contains('\n')).then(|| (end, format!("defer {call}")))
}

fn exit_after_defer(f: &File<'_>, i: usize) -> Option<Finding> {
    let body = function_body(f, i, false)?;
    let end = f.pair(body)?;
    let mut j = body + 1;
    let mut latest = None;
    while j < end {
        match f.text(j) {
            "func" => j = f.pair(function_body(f, j, true)?)?,
            "defer" => {
                let (last, summary) = deferred(f, j)?;
                latest = Some(summary);
                j = last;
            }
            "else" if latest.is_some() => {
                if f.text(j + 1) != "{" {
                    return None;
                }
                j = f.pair(j + 1)?;
            }
            pkg @ ("os" | "log")
                if latest.is_some()
                    && f.text(j - 1) != "."
                    && f.text(j + 1) == "."
                    && f.text(j + 3) == "("
                    && matches!(
                        (pkg, f.text(j + 2)),
                        ("os", "Exit") | ("log", "Fatal" | "Fatalf" | "Fatalln")
                    )
                    && f.import(pkg, pkg) == Some(pkg) =>
            {
                if (i..j).any(|k| f.text(k) == pkg && f.text(k + 1) != "." && f.text(k - 1) != ".")
                {
                    return None;
                }
                return Some(f.finding(
                    j,
                    "GOCRITIC",
                    format!(
                        "exitAfterDefer: {pkg}.{} will exit, and `{}` will not run",
                        f.text(j + 2),
                        latest?
                    ),
                ));
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn codegen_comment(f: &File<'_>) -> Option<Finding> {
    if f.text(0) != "package" {
        return None;
    }
    static COMMENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s:/\*.*?\*/)|//[^\n]*").unwrap());
    static GENERATED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)this (?:file|code) (?:was|is) (?:auto(?:matically)? )?generated|code in this file (?:was|is) auto(?:matically)? generated|generated (?:file|code) - do not edit").unwrap()
    });
    let head = &f.src[..f.tokens[0].start];
    let mut end = 0;
    let mut candidate = None;
    for m in COMMENT.find_iter(head) {
        if head[end..m.start()].matches('\n').count() > 1 {
            candidate = None;
        }
        if candidate.is_none() && GENERATED.is_match(m.as_str()) {
            candidate = Some(m.start());
        }
        end = m.end();
    }
    let pos = candidate?;
    if head[end..].matches('\n').count() != 1 {
        return None;
    }
    Some(Finding {
        line: head[..pos].matches('\n').count() + 1,
        column: pos + 1 - head[..pos].rfind('\n').map_or(0, |n| n + 1),
        code: "GOCRITIC",
        message: "codegenComment: comment should match `Code generated .* DO NOT EDIT.` regexp"
            .into(),
    })
}

fn at(f: &File<'_>, i: usize, parts: &[&str]) -> bool {
    parts.iter().enumerate().all(|(n, t)| f.text(i + n) == *t)
}

// A single named switch operand and single-type clauses allow matching the
// repeated assertion without guessing the value of a function call.
fn type_switch(f: &File<'_>, i: usize) -> Option<usize> {
    if !at(f, i + 2, &[".", "(", "type", ")", "{"]) {
        return None;
    }
    let name = f.text(i + 1);
    let end = f.pair(i + 6)?;
    let mut count = 0;
    let mut j = i + 7;
    while j < end {
        let clause = j;
        j += 1;
        while j < end && !matches!(f.text(j), "case" | "default") {
            if matches!(f.text(j), "(" | "[" | "{") {
                j = f.pair(j)?;
            }
            j += 1;
        }
        if f.text(clause) != "case" {
            continue;
        }
        let Some(colon) = (clause + 1..j).find(|&k| matches!(f.text(k), ":" | ",")) else {
            continue;
        };
        if f.text(colon) != ":" {
            continue;
        }
        let ty = &f.tokens[clause + 1..colon];
        for n in colon + 1..j {
            // Give up on ambiguous bindings in this clause.
            if f.text(n) == "func" {
                break;
            }
            if f.text(n) != name || f.text(n - 1) == "." {
                continue;
            }
            if matches!(f.text(n - 1), "var" | "const") || matches!(f.text(n + 1), ":=" | ",") {
                break;
            }
            if at(f, n + 1, &[".", "("])
                && f.text(n + 3 + ty.len()) == ")"
                && ty
                    .iter()
                    .enumerate()
                    .all(|(k, t)| t.text == f.text(n + 3 + k))
            {
                count += 1;
                break;
            }
        }
    }
    Some(count)
}

fn isolated(f: &File<'_>, first: usize, last: usize) -> bool {
    (first == 0
        || matches!(
            f.text(first - 1),
            "if" | "for"
                | "return"
                | "case"
                | "switch"
                | "("
                | "["
                | ","
                | ":"
                | ";"
                | "="
                | ":="
                | "&&"
                | "||"
        ))
        && f.tokens.get(last + 1).is_none_or(|t| {
            t.line > f.tokens[last].line
                || matches!(
                    t.text,
                    ")" | "]" | "}" | "{" | "," | ":" | ";" | "&&" | "||"
                )
        })
}

fn sloppy_len(f: &File<'_>, i: usize) -> Option<String> {
    let close = f.pair(i + 1)?;
    if f.text(close + 2) != "0" || !isolated(f, i, close + 2) {
        return None;
    }
    let raw = &f.src[f.tokens[i].start..f.tokens[close + 2].start + 1];
    let arg = f.src[f.tokens[i + 1].start + 1..f.tokens[close].start]
        .trim()
        .trim_end_matches(',')
        .trim_end();
    match f.text(close + 1) {
        ">=" => Some(format!("sloppyLen: {raw} is always true")),
        "<" => Some(format!("sloppyLen: {raw} is always false")),
        "<=" => Some(format!("sloppyLen: {raw} can be len({arg}) == 0")),
        _ => None,
    }
}

fn bad_call(f: &File<'_>, i: usize) -> Option<(usize, &'static str)> {
    let name = f.text(i);
    if name == "append" {
        if i > 0
            && (matches!(f.text(i - 1), "." | "func")
                || (f.text(i - 1) == ")"
                    && f.pair(i - 1)
                        .is_some_and(|p| p > 0 && f.text(p - 1) == "func")))
        {
            return None;
        }
    } else {
        if i < 2 || f.text(i - 1) != "." || (i >= 3 && f.text(i - 3) == ".") {
            return None;
        }
        let pkg = Some(f.text(i - 2));
        let known = if name == "Join" {
            f.import("path/filepath", "filepath") == pkg
        } else {
            f.import("strings", "strings") == pkg || f.import("bytes", "bytes") == pkg
        };
        if !known {
            return None;
        }
    }
    let end = f.pair(i + 1)?;
    let mut start = i + 2;
    let mut n = 0;
    let mut j = start;
    while j < end {
        match f.text(j) {
            "(" | "[" | "{" => j = f.pair(j)?,
            "..." => return None,
            "," if j + 1 < end => {
                n += 1;
                start = j + 1;
            }
            _ => {}
        }
        j += 1;
    }
    if start >= end {
        return None;
    }
    match (name, n + 1) {
        ("append", 1) => Some((i, "no-op append call, probably missing arguments")),
        ("Join", 1) => Some((i - 2, "suspicious Join on 1 argument")),
        ("SplitN", 3) | ("Replace", 4)
            if f.text(start) == "0" && matches!(f.text(start + 1), "," | ")") =>
        {
            Some((start, "suspicious arg 0, probably meant -1"))
        }
        _ => None,
    }
}

// Restrict to plain, side-effect-free identifiers. The upstream checker
// exempts floats for comparisons, subtraction and division (NaN, infinity).
fn duplicate(f: &File<'_>, i: usize) -> bool {
    let name = f.text(i - 1);
    if !name.starts_with(char::is_alphabetic) || !isolated(f, i - 1, i + 1) {
        return false;
    }
    // Logical operators associate to the left and && binds more tightly.
    if (f.text(i) == "&&" && f.text(i - 2) == "&&")
        || (f.text(i) == "||" && (matches!(f.text(i - 2), "||" | "&&") || f.text(i + 2) == "&&"))
    {
        return false;
    }
    if !matches!(f.text(i), "==" | "!=" | "<=" | ">=" | "/" | "-") {
        return true;
    }
    for k in (1..i - 1).rev() {
        if f.text(k) == "func" {
            break;
        }
        if f.text(k) != name || f.text(k - 1) == "." {
            continue;
        }
        if f.text(k + 1) == ":=" {
            return false;
        }
        if !matches!(f.text(k - 1), "var" | "(" | ",") {
            continue;
        }
        let mut ty = k + 1;
        while f.text(ty) == "," {
            ty += 2;
        }
        if matches!(
            f.text(ty),
            "int"
                | "int8"
                | "int16"
                | "int32"
                | "int64"
                | "uint"
                | "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "uintptr"
                | "byte"
                | "rune"
                | "string"
                | "any"
                | "bool"
        ) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn issues(src: &str, settings: Value) -> Vec<(usize, usize, String)> {
        let f = File::parse(src).unwrap();
        let mut out = vec![];
        check(&f, &mut out, &settings);
        out.into_iter()
            .map(|x| {
                assert_eq!(x.code, "GOCRITIC");
                (x.line, x.column, x.message)
            })
            .collect()
    }

    #[test]
    fn index_slices_and_map_keys() {
        let source = r#"package p
import s "strings"
func f(x, k string, y any) {
 _ = x[:s.Index(x, k)]
 _ = x[s.Index(k, x):]
 i := s.Index(x, k)
 tail := x[i:]
 _ = map[string]any{" name":tail, "name":y}
 _ = map[string]int{" a":1, " b":2}
 _ = map[string]int{k:1, k:2}
 _ = y == y
}"#;
        let found = issues(source, json!({}));
        assert_eq!(
            found.iter().map(|x| x.0).collect::<Vec<_>>(),
            [4, 7, 8, 10, 11]
        );
        assert!(
            issues(
                source,
                json!({"disabled-checks":["dupSubExpr","offBy1","mapKey"]})
            )
            .is_empty()
        );
    }

    #[test]
    fn count_one_assertion_per_single_type_case() {
        let src = r#"package p
func f(x any) {
 switch x.(type) {
 case *pkg.T: print(x.(*pkg.T))
 case int: print(x.(int),x.(int))
 case bool,string: print(x.(bool))
 }
 switch y:=x.(type) {case int:print(x.(int),y)}
 switch x.(type) {case string: {var x any; print(x.(string))}}
}"#;
        assert_eq!(
            issues(src, Value::Null),
            [(
                3,
                2,
                "typeSwitchVar: 2 cases can benefit from type switch with assignment".into()
            )]
        );
        assert!(issues(src, json!({"disabled-tags":["style"]})).is_empty());
    }

    #[test]
    fn suspicious_lengths_require_a_complete_comparison() {
        let src = r#"package p
func test(x []int){
 if len(x) <= 0 {return}
 if 1+len(x) <= 0 {return}
 if len(x) <= 0+1 {return}
 if len(x) >= 0 && len(x) < 0 {return}
 if cap(x) <= 0 {return}
}"#;
        assert_eq!(
            issues(src, Value::Null),
            [
                (3, 5, "sloppyLen: len(x) <= 0 can be len(x) == 0".into()),
                (6, 5, "sloppyLen: len(x) >= 0 is always true".into()),
                (6, 20, "sloppyLen: len(x) < 0 is always false".into())
            ]
        );
    }

    #[test]
    fn bad_calls_ignore_spreads_and_nested_commas() {
        let src = r#"package p
import (s "strings"; "path/filepath")
func f(x []string){
 x = append(x[:len(x)-1])
 x = append(x, fn(1,2))
 _ = filepath.Join(x...)
 _ = filepath.Join("dir")
 _ = s.SplitN("k","=",0)
 _ = other.Replace("k","v","a",0)
}"#;
        assert_eq!(
            issues(src, Value::Null),
            [
                (
                    4,
                    6,
                    "badCall: no-op append call, probably missing arguments".into()
                ),
                (7, 6, "badCall: suspicious Join on 1 argument".into()),
                (8, 23, "badCall: suspicious arg 0, probably meant -1".into())
            ]
        );
        assert!(issues(src, json!({"disabled-checks":["badCall"]})).is_empty());
    }

    #[test]
    fn method_declarations_and_chained_binary_expressions_are_not_calls_or_duplicates() {
        let src = r#"package p
type list []int
func (v list) append(n int) {}
func f(x,y bool){
 if y && x && x {}
 if x || x && y {}
}"#;
        assert!(issues(src, Value::Null).is_empty());
    }

    #[test]
    fn duplicate_operands_skip_float_and_side_effects() {
        let src = r#"package p
func f(x float64){
 var a,b uint64
 b = (a - a) / b
 b = b + a - a
 b = a - a * b
 x = x - x
 if x != x {}
 if next() == next() {}
}"#;
        assert_eq!(
            issues(src, Value::Null),
            [(
                4,
                7,
                "dupSubExpr: suspicious identical LHS and RHS for `-` operator".into()
            )]
        );
    }

    #[test]
    fn full_slices_need_an_explicit_slice_or_string_type() {
        let src = r#"package p
func trim[T any](v []T, buf [32]byte) []T {
 var s string
 _ = s[:]
 _ = v[:0]
 _ = buf[:]
 _ = []byte{1}[:]
 _ = other.v[:]
 {
  v := [2]int{}
  _ = v[:]
 }
 return v[:]
}"#;
        assert_eq!(
            issues(src, Value::Null),
            [
                (4, 6, "unslice: could simplify s[:] to s".into()),
                (13, 9, "unslice: could simplify v[:] to v".into())
            ]
        );
        assert!(issues(src, json!({"disabled-tags":["style"]})).is_empty());
    }

    #[test]
    fn report_the_first_exit_after_a_defer_in_a_named_function() {
        let src = r#"package p
import ("log";"os")
func one() {
 defer lock.Unlock()
 if bad {
  log.Fatalf("bad")
 }
 os.Exit(2)
}
func (t *T) two() {
 defer func() { _ = t.Close() }()
 os.Exit(3)
}"#;
        assert_eq!(
            issues(src, Value::Null),
            [
                (
                    6,
                    3,
                    "exitAfterDefer: log.Fatalf will exit, and `defer lock.Unlock()` will not run"
                        .into()
                ),
                (
                    12,
                    2,
                    "exitAfterDefer: os.Exit will exit, and `defer func(){...}(...)` will not run"
                        .into()
                )
            ]
        );
        assert!(issues(src, json!({"disabled-tags":["diagnostic"]})).is_empty());
    }

    #[test]
    fn defer_does_not_cross_closures_or_enter_an_else_branch() {
        let src = r#"package p
import "os"
func f() {
 if bad { os.Exit(2) }
 if good { defer close() } else { os.Exit(3) }
 defer os.Exit(4)
 _ = func() { os.Exit(5) }
}
func g() {
 go func(){ defer close(); os.Exit(5) }()
 os.Exit(6)
}"#;
        assert!(issues(src, Value::Null).is_empty());
    }

    #[test]
    fn codegen_only_in_attached_package_docs() {
        let d = "// Package p\n// This file was generated by tool\n";
        let src = format!("{d}package p");
        assert_eq!(
            issues(&src, Value::Null),
            [(
                2,
                1,
                "codegenComment: comment should match `Code generated .* DO NOT EDIT.` regexp"
                    .into()
            )]
        );
        assert!(issues(&format!("{d}\npackage p"), Value::Null).is_empty());
        assert!(
            issues(
                "// Code generated by tool. DO NOT EDIT.\npackage p",
                Value::Null
            )
            .is_empty()
        );
    }
}
