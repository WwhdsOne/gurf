use crate::{File, Finding, tags};
use std::collections::HashSet;

mod additional;
mod simple;
mod symbols;
mod syntax;
mod usage;

fn nil_context(f: &File<'_>, at: usize) -> Finding {
    f.finding(at, "SA1012", "do not pass a nil Context, even if a function permits it; pass context.TODO if you are unsure about which Context to use")
}

pub const CHECKS: &[&str] = &[
    "SA5008", "SA5001", "SA1029", "QF1012", "QF1004", "QF1006", "QF1003", "QF1002", "QF1001",
    "S1003", "S1034", "SA1012", "SA1016", "SA1017", "SA4000", "SA4021", "ST1001", "ST1019",
    "ST1012", "ST1005", "ST1008", "SA1019", "QF1008", "S1023", "S1008", "S1021", "S1011", "S1002",
    "S1040", "SA1006", "SA9003", "SA4006", "SA4010", "SA4004", "SA4009", "SA4011", "QF1010",
    "QF1011", "SA4017",
];

pub fn check_package(
    files: &[(&std::path::Path, File<'_>)],
    out: &mut [Vec<Finding>],
    settings: &crate::settings::Settings,
) {
    symbols::check(files, out);
    if settings.allows("SA4017") {
        crate::ineffassign::interproc::check(files, out);
    }
    usage::check_package(files, out);
    for ((path, file), findings) in files.iter().zip(out) {
        if path.extension().is_some_and(|ext| ext == "go") {
            check(file, findings);
            let test = path.to_string_lossy().ends_with("_test.go");
            syntax::check(file, findings, test);
            simple::check(file, findings, test);
            additional::check(file, findings, test);
            usage::check(file, findings);
        }
    }
}

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_alphabetic())
}

fn raw<'a>(f: &File<'a>, start: usize, end: usize) -> &'a str {
    if start >= end {
        return "";
    }
    &f.src[f.tokens[start].start..f.tokens[end - 1].start + f.text(end - 1).len()]
}

fn seq(f: &File<'_>, i: usize, parts: &[&str]) -> bool {
    parts
        .iter()
        .enumerate()
        .all(|(j, &part)| f.text(i + j) == part)
}

pub(crate) fn imports<'a>(f: &File<'a>) -> Vec<(usize, &'a str, &'a str)> {
    let mut items = vec![];
    let mut i = 2;
    while matches!(f.text(i), "import" | ";") {
        if f.text(i) == ";" {
            i += 1;
            continue;
        }
        i += 1;
        let grouped = f.text(i) == "(";
        let end = if grouped { f.pair(i).unwrap() } else { i + 1 };
        i += usize::from(grouped);
        while i < end {
            if f.text(i) == ";" {
                i += 1;
                continue;
            }
            let explicit = !f.text(i).starts_with(['"', '`']);
            i += usize::from(explicit);
            if !f.text(i).starts_with(['"', '`']) {
                break;
            }
            let path = f.text(i).trim_matches(['"', '`']);
            let mut parts = path.rsplit('/');
            let mut name = parts.next().unwrap();
            if explicit {
                name = f.text(i - 1)
            } else if name
                .strip_prefix('v')
                .is_some_and(|v| v.parse::<usize>().is_ok())
            {
                name = parts.next().unwrap_or(name)
            } else if let Some((base, _)) = name.split_once(".v") {
                name = base;
            }
            items.push((i, name, path));
            i += 1;
        }
        i += usize::from(grouped);
    }
    items
}

pub fn check(file: &File<'_>, out: &mut Vec<Finding>) {
    for (_, ty, tag) in file.fields() {
        if let Some(value) = tags::value(file.text(tag), "json") {
            json_options(&value, |msg| out.push(file.finding(tag, "SA5008", msg)));
            if matches!(file.text(ty), "[" | "map" | "struct" | "interface")
                && value.split(',').skip(1).any(|s| s == "string")
            {
                out.push(file.finding(tag,"SA5008","invalid appearance of `string` tag option; it is only intended for fields of numeric types or pointers to those"));
            }
        }
    }
    let context = file.import("context", "context");
    let fmt = file.import("fmt", "fmt");
    for (i, t) in file.tokens.iter().enumerate() {
        if t.text == "defer"
            && let Some(msg) = deferred_close(file, i)
        {
            out.push(file.finding(i, "SA5001", msg));
        }
        if i < 3 || file.text(i - 1) != "." || file.text(i + 1) != "(" || file.text(i - 3) == "." {
            continue;
        }
        match t.text {
            "WithValue" if context == Some(file.text(i - 2)) && !shadowed(file, i - 2) => {
                if let Some((arg, kind)) = context_key(file, i + 1) {
                    out.push(file.finding(arg, "SA1029", format!("should not use {kind} as key for value; define your own type to avoid collisions")));
                }
            }
            "WriteString"
                if fmt == Some(file.text(i + 2))
                    && file.text(i + 3) == "."
                    && matches!(file.text(i + 4), "Sprint" | "Sprintf" | "Sprintln")
                    && file.text(i + 5) == "("
                    && file.pair(i + 5).map(|n| n + 1) == file.pair(i + 1)
                    && !shadowed(file, i + 2)
                    && writer(file, i - 2) =>
            {
                let name = file.text(i + 4);
                out.push(file.finding(
                    i - 2,
                    "QF1012",
                    format!(
                        "Use fmt.F{}(...) instead of WriteString(fmt.{name}(...))",
                        &name[1..]
                    ),
                ));
            }
            _ => {}
        }
    }
}

pub(crate) fn shadowed(f: &File<'_>, at: usize) -> bool {
    (1..at)
        .rev()
        .take_while(|&j| f.text(j) != "func")
        .any(|j| f.text(j) == f.text(at) && f.text(j - 1) != "." && f.text(j + 1) != ".")
}

// The Go tag was unquoted once already. JSON v2 quoted values have their own escapes.
fn after_quote(value: &str) -> Option<&str> {
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                chars.next()?;
            }
            '\'' => return Some(chars.as_str()),
            _ => {}
        }
    }
    None
}

// Without signature information only match an immediately following error check.
fn deferred_close(f: &File<'_>, i: usize) -> Option<String> {
    if i == 0
        || f.text(i - 1) != ")"
        || f.text(i + 2) != "."
        || f.text(i + 3) != "Close"
        || f.text(i + 4) != "("
        || f.text(i + 5) != ")"
        || f.text(i + 6) != "if"
        || f.text(i + 8) != "!="
        || f.text(i + 9) != "nil"
    {
        return None;
    }
    let open = f.pair(i - 1)?;
    let start = open.checked_sub(1)?;
    let start = if start >= 2 && f.text(start - 1) == "." {
        start - 2
    } else {
        start
    };
    if start < 4
        || !matches!(f.text(start - 1), "=" | ":=")
        || f.text(start - 2) != f.text(i + 7)
        || f.text(start - 3) != ","
        || f.text(start - 4) != f.text(i + 1)
        || (start >= 5 && matches!(f.text(start - 5), "." | ","))
    {
        return None;
    }
    let call = f.tokens[start..open]
        .iter()
        .map(|t| t.text)
        .collect::<String>();
    Some(format!(
        "should check error returned from {call}() before deferring {}.Close()",
        f.text(i + 1)
    ))
}

// Staticcheck scans an identifier first, then recovers at the next comma.
// A nonstandard option such as default=1 can therefore yield several reports.
fn json_options(tag: &str, mut report: impl FnMut(String)) {
    let mut rest = if let Some(name) = tag.strip_prefix('\'') {
        let Some(rest) = after_quote(name) else {
            return;
        };
        rest
    } else {
        &tag[tag.find(',').unwrap_or(tag.len())..]
    };
    let mut seen = HashSet::new();
    let known = [
        "case",
        "embed",
        "inline",
        "unknown",
        "omitzero",
        "omitempty",
        "string",
        "format",
    ];
    while let Some(first) = rest.chars().next() {
        if first == ',' {
            rest = &rest[1..];
            if rest.is_empty() {
                report("malformed `json` tag: invalid trailing ',' character".into());
                break;
            }
        } else {
            report(format!(
                "malformed `json` tag: invalid character {first:?} before next option (expecting ',')"
            ));
        }
        let first = rest.chars().next().unwrap();
        let n = if first == '_' || first.is_alphabetic() {
            rest.find(|c: char| c != '_' && !c.is_alphanumeric())
                .unwrap_or(rest.len())
        } else if first == '\'' {
            return;
        } else {
            report(format!(
                "malformed `json` tag: invalid character {first:?} at start of option (expecting Unicode letter or single quote)"
            ));
            rest.find(',').unwrap_or(rest.len())
        };
        let opt = &rest[..n];
        rest = &rest[n..];
        if matches!(opt, "case" | "format") {
            if let Some(value) = rest.strip_prefix(':') {
                rest = if let Some(quoted) = value.strip_prefix('\'') {
                    let Some(tail) = after_quote(quoted) else {
                        return;
                    };
                    tail
                } else {
                    let n = value.find(',').unwrap_or(value.len());
                    let mode = &value[..n];
                    if opt == "case" && !matches!(mode, "ignore" | "strict") {
                        report(format!(
                            "invalid appearance of unknown `case:{mode}` tag value"
                        ));
                    }
                    &value[n..]
                };
                if opt == "format" && !rest.is_empty() {
                    report("`format` tag option was not specified last".into());
                }
            } else if opt == "case" {
                report("missing value for `case` tag option; specify `case:ignore` or `case:strict` instead".into());
            } else {
                report(format!("missing value for `{opt}` tag option"));
            }
        } else if !known.contains(&opt) {
            let norm = opt.replace('_', "").to_lowercase();
            if known.contains(&norm.as_str()) {
                report(format!(
                    "invalid appearance of `{opt}` tag option; specify `{norm}` instead"
                ));
            } else {
                report(format!("invalid appearance of unknown `{opt}` tag option"));
            }
        }
        if !seen.insert(opt) {
            report(format!("duplicate appearance of `{opt}` tag option"));
        }
    }
    if seen.contains("inline") && seen.contains("unknown") {
        report("field cannot have both `inline` and `unknown` specified".into());
    }
}

pub(crate) fn context_key(file: &File<'_>, open: usize) -> Option<(usize, &'static str)> {
    let mut i = open + 1;
    let end = file.pair(open)?;
    while i < end && file.text(i) != "," {
        i = file.pair(i).unwrap_or(i) + 1;
    }
    let key = i + 1;
    let start = (0..open).rev().find(|&j| file.text(j) == "func")?;
    let matches = |n: usize, parts: &[&str]| {
        parts
            .iter()
            .enumerate()
            .all(|(j, &s)| file.text(n + j) == s)
    };
    let name = file.text(key);
    if matches(key, &["struct", "{", "}", "{", "}", ","]) {
        return Some((key, "empty anonymous struct"));
    }
    // A zero-argument method on this method's own receiver, defined in this file.
    if file.text(key + 1) == "."
        && matches(key + 3, &["(", ")", ","])
        && matches(start + 1, &["(", name])
        && let Some(end) = file.pair(start + 1)
        && end <= start + 5
        && !(start + 3..open).any(|j| matches(j, &[name, ":="]))
    {
        let ty = file.text(end - 1);
        if file.tokens.iter().enumerate().any(|(j, t)| {
            t.text == "func"
                && file.text(j + 1) == "("
                && file.pair(j + 1).is_some_and(|n| {
                    n <= j + 5
                        && matches(
                            n - 1,
                            &[ty, ")", file.text(key + 2), "(", ")", "string", "{"],
                        )
                })
        }) {
            return Some((key, "built-in type string"));
        }
    }
    if file.text(key + 1) != "," {
        return None;
    }
    if file.text(key).starts_with(['"', '`']) {
        return Some((key, "built-in type string"));
    }
    if let Some(j) = (start..open).rev().find(|&j| file.text(j) == name)
        && j > 0
        && matches(j - 1, &["var", name, "struct", "{", "}"])
    {
        return Some((key, "empty anonymous struct"));
    }
    None
}

fn writer(file: &File<'_>, at: usize) -> bool {
    let name = file.text(at);
    for i in (1..at).rev() {
        if file.text(i) == "func" && file.text(i + 1) != "(" {
            break;
        }
        if file.text(i) != name || file.text(i + 1) == "." {
            continue;
        }
        let pkg = match file.text(i + 1) {
            ":=" if file.text(i + 2) == "new" && file.text(i + 3) == "(" => i + 4,
            ":=" | "*" => i + 2,
            _ if file.text(i - 1) == "var" => i + 1,
            _ => continue,
        };
        if file.text(pkg + 1) != "." {
            return false;
        }
        return match file.text(pkg + 2) {
            "Builder" => file.import("strings", "strings") == Some(file.text(pkg)),
            "Buffer" | "NewBuffer" | "NewBufferString" => {
                file.import("bytes", "bytes") == Some(file.text(pkg))
            }
            _ => false,
        };
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(src: &str) -> Vec<&'static str> {
        let file = File::parse(src).unwrap();
        let mut out = Vec::new();
        check(&file, &mut out);
        out.into_iter().map(|f| f.code).collect()
    }

    #[test]
    fn options_follow_staticcheck_json_grammar() {
        let src = r#"package p
type T struct {
    A int `json:",optional,default=5"`
    B int `json:"b,omitzero,omitzero"`
    C string `json:"c,omitEmpty"`
    D int `json:"d,case:missing"`
}"#;
        assert_eq!(codes(src), ["SA5008"; 8]);
    }

    #[test]
    fn standard_tags_and_non_json_options_are_accepted() {
        let src = r#"package p
type T struct {
    A int `json:"a,omitempty,string" yaml:",optional"`
    B string `json:"'a,b',case:ignore,omitzero"`
    C int `json:"-"`
    D int `json:",format:'a,b'"`
    E int `json:"'a\\'b,c',omitempty"`
}"#;
        assert!(codes(src).is_empty());
    }

    #[test]
    fn deferred_close_requires_the_same_resource_and_a_late_error_check() {
        let src = r#"package p
func open() {
    x, err := os.Open("x")
    defer x.Close()
    if err != nil { return }
    y, err := New()
    if err != nil { return }
    defer y.Close()
    z, err := another()
    defer y.Close()
    if err != nil { return }
}"#;
        assert_eq!(codes(src), ["SA5001"]);
    }

    #[test]
    fn keys_can_be_local_empty_structs_and_string_methods() {
        let src = r#"package p
import "context"
func (x T) Key() string { return "key" }
func (x *T) F(ctx context.Context) {
    var key struct{}
    context.WithValue(ctx, key, 1)
    context.WithValue(ctx, x.Key(), 1)
    context.WithValue(ctx, y.Key(), 1)
    context.WithValue(ctx, struct{}{}, 1)
}"#;
        assert_eq!(codes(src), ["SA1029"; 3]);
    }

    #[test]
    fn checks_resolved_calls_only() {
        let src = r#"package p
import (c "context"; s "strings"; f "fmt")
func apply(ctx c.Context) {
    c.WithValue(ctx, "k", 1)
    c.WithValue(ctx, key("k"), 1)
    var b s.Builder
    b.WriteString(f.Sprintf("v=%d", 1))
    other.WriteString(f.Sprintf("v=%d", 1))
}
func shadows(c custom, f custom) {
    var b s.Builder
    c.WithValue(ctx, "k", 1)
    b.WriteString(f.Sprintf("v=%d", 1))
}"#;
        assert_eq!(codes(src), ["SA1029", "QF1012"]);
    }
}
