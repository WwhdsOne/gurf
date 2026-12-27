//! Count direct Go literals per package and separately in production/test files.
//! A lexical frame owns its expression list: commas in nested calls must not
//! extend the surrounding assignment, return statement or composite literal.
use crate::{File, Finding, tags};
use regex::Regex;
use serde_json::Value;
use std::{collections::HashMap, path::Path, sync::LazyLock};

#[derive(Clone, Copy, Default, PartialEq)]
enum Kind {
    Assignment,
    Binary,
    Case,
    Return,
    Call,
    Composite,
    Constant,
    #[default]
    Other,
}
const TYPES: [&str; 6] = [
    "assignment",
    "binary",
    "case",
    "return",
    "call",
    "compositelit",
];

struct Options<'a> {
    min_len: usize,
    threshold: usize,
    numbers: bool,
    min: i64,
    max: i64,
    match_constant: bool,
    duplicates: bool,
    ignore_tests: bool,
    ignore_keys: bool,
    ignored_functions: &'a [Value],
    ignore: Vec<Regex>,
    excluded: [bool; 6],
}

fn values(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
impl<'a> Options<'a> {
    fn new(s: &'a Value) -> Self {
        let list = values(&s["exclude-types"]);
        let mut excluded = TYPES.map(|ty| {
            list.iter()
                .any(|v| v.as_str().is_some_and(|k| k.eq_ignore_ascii_case(ty)))
        });
        if list.is_empty() || (list.len() == 1 && excluded[Kind::Call as usize]) {
            excluded[Kind::Call as usize] = s["ignore-calls"] != false;
        }
        Self {
            min_len: s["min-len"].as_u64().unwrap_or(3) as usize,
            threshold: s["min-occurrences"].as_u64().unwrap_or(3) as usize,
            numbers: s["numbers"] == true,
            min: s["min"].as_i64().unwrap_or(3),
            max: s["max"].as_i64().unwrap_or(3),
            match_constant: s["match-constant"] != false,
            duplicates: s["find-duplicates"] == true,
            ignore_tests: s["ignore-tests"] == true,
            ignore_keys: s["ignore-map-keys"] == true,
            ignored_functions: values(&s["ignore-functions"]),
            ignore: values(&s["ignore-string-values"])
                .iter()
                .filter_map(|v| Regex::new(v.as_str()?).ok())
                .collect(),
            excluded,
        }
    }

    fn ignores(&self, f: &File<'_>, open: usize) -> bool {
        if self.ignored_functions.is_empty() || open == 0 {
            return false;
        }
        let name = f.text(open - 1);
        if open >= 3 && f.text(open - 2) == "." {
            if open >= 4 && f.text(open - 4) == "." {
                return false;
            }
            let full = format!("{}.{name}", f.text(open - 3));
            self.ignored_functions.iter().any(|v| v == &full)
        } else {
            self.ignored_functions.iter().any(|v| v == name)
        }
    }
}

pub fn warnings(s: &Value) -> Vec<String> {
    let mut out = vec![];
    for (k, v) in s.as_object().into_iter().flatten() {
        let supported = match k.as_str() {
            "ignore-tests" | "numbers" | "match-constant" | "find-duplicates" | "ignore-calls"
            | "ignore-map-keys" => v.is_boolean(),
            "min" | "max" => v.is_i64(),
            "min-len" | "min-occurrences" => v.is_u64(),
            "eval-const-expressions" => v == false,
            "exclude-types" => {
                v.is_array()
                    && values(v).iter().all(|x| {
                        x.as_str().is_some_and(|name| {
                            TYPES.iter().any(|ty| ty.eq_ignore_ascii_case(name))
                        })
                    })
            }
            "ignore-string-values" => {
                v.is_array()
                    && values(v)
                        .iter()
                        .all(|x| x.as_str().is_some_and(|r| Regex::new(r).is_ok()))
            }
            "ignore-functions" => v.is_array() && values(v).iter().all(Value::is_string),
            _ => false,
        };
        if !supported {
            out.push(format!(
                "unsupported linters.settings.goconst.{k} (ignored)"
            ));
        }
    }
    out
}

#[derive(Default)]
struct Scope {
    count: usize,
    first: Vec<(usize, usize)>,
    constant: Option<(usize, usize)>,
    duplicates: Vec<(usize, usize)>,
}

pub fn check_package(files: &[(&Path, File<'_>)], out: &mut [Vec<Finding>], settings: &Value) {
    let cfg = Options::new(settings);
    let before = out.iter().map(Vec::len).collect::<Vec<_>>();
    let mut by_value = HashMap::<(&str, Vec<u8>), [Scope; 2]>::new();
    // The first filename and token win, independent of filesystem traversal order.
    let mut order = (0..files.len()).collect::<Vec<_>>();
    order.sort_unstable_by_key(|&i| files[i].0);
    for index in order {
        let (path, f) = &files[index];
        let test = path
            .file_name()
            .is_some_and(|s| s.to_string_lossy().ends_with("_test.go"));
        if f.text(0) != "package"
            || path.extension().is_none_or(|e| e != "go")
            || (test && cfg.ignore_tests)
        {
            continue;
        }
        scan(f, &cfg, |value, at, constant| {
            let scope = &mut by_value.entry((f.text(1), value)).or_default()[usize::from(test)];
            if constant {
                if scope.constant.is_none() {
                    scope.constant = Some((index, at));
                } else if cfg.duplicates {
                    scope.duplicates.push((index, at));
                }
            } else {
                scope.count += 1;
                if scope.first.last().is_none_or(|&(prev, _)| prev != index) {
                    scope.first.push((index, at));
                }
            }
        });
    }
    for ((_, value), scopes) in by_value {
        let production = scopes[0].constant;
        for scope in scopes {
            if let Some((i, at)) = scope.constant
                && !scope.duplicates.is_empty()
            {
                let (path, f) = &files[i];
                let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
                let pos = format!(
                    "{}:{}:{}",
                    path.display(),
                    f.tokens[at].line,
                    f.column(f.tokens[at].start)
                );
                for (index, token) in scope.duplicates {
                    out[index].push(files[index].1.finding(
                        token,
                        "GOCONST",
                        format!("This constant is a duplicate of `{}` at {pos}", f.text(at)),
                    ));
                }
            }
            if scope.count < cfg.threshold || scope.count == 0 {
                continue;
            }
            let tail = if cfg.match_constant
                && let Some((i, at)) = production.or(scope.constant)
            {
                format!("but such constant `{}` already exists", files[i].1.text(at))
            } else {
                "make it a constant".into()
            };
            let msg = format!(
                "string {} has {} occurrences, {tail}",
                quote(&value),
                scope.count
            );
            for (index, at) in scope.first {
                out[index].push(files[index].1.finding(at, "GOCONST", msg.clone()));
            }
        }
    }
    for (findings, start) in out.iter_mut().zip(before) {
        findings[start..].sort_by_key(|x| (x.line, x.column));
    }
}

#[derive(Default)]
struct Frame {
    group: Kind,
    list: Kind,
    declaration: &'static str,
    grouped: bool,
    spec: usize,
    nth: usize,
    skip: bool,
}

impl Frame {
    fn reset(&mut self, next: usize) {
        self.list = Kind::Other;
        if !self.grouped {
            self.declaration = "";
        }
        self.spec = next;
        self.nth = 0;
    }
}

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_alphabetic())
}
pub(crate) fn assignment(s: &str) -> bool {
    matches!(
        s,
        ":=" | "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "&^="
    )
}
fn arithmetic(s: &str) -> bool {
    matches!(
        s,
        "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>" | "&^"
    )
}
fn scan(f: &File<'_>, cfg: &Options<'_>, mut record: impl FnMut(Vec<u8>, usize, bool)) {
    let mut frames = vec![Frame::default()];
    let mut i = 0;
    while i < f.tokens.len() {
        let frame = frames.last_mut().unwrap();
        let prev = if i == 0 { "" } else { f.text(i - 1) };
        let tok = f.tokens[i];
        if i > 0
            && f.tokens[i - 1].line < tok.line
            && (ident(prev)
                || matches!(prev, ")" | "]" | "}" | "++" | "--")
                || prev.starts_with(['"', '`', '\''])
                || prev.starts_with(|c: char| c.is_ascii_digit()))
        {
            frame.reset(i);
        }
        let s = tok.text;
        match s {
            "(" | "[" | "{" => {
                let end = f.pair(i).unwrap();
                let mut nested = Frame {
                    spec: i + 1,
                    skip: frame.skip
                        || (cfg.ignore_keys
                            && frame.group == Kind::Composite
                            && frame.list == Kind::Other
                            && f.text(end + 1) == ":"),
                    ..Frame::default()
                };
                if s == "(" && matches!(prev, "var" | "const" | "import" | "type") {
                    nested.grouped = true;
                    nested.declaration = frame.declaration;
                } else if s == "("
                    && (ident(prev) || matches!(prev, ")" | "]" | "}"))
                    && !matches!(
                        prev,
                        "if" | "for" | "return" | "switch" | "case" | "func" | "select" | "range"
                    )
                    && !cfg.ignores(f, i)
                {
                    nested.group = Kind::Call;
                } else if s == "{" {
                    nested.group = Kind::Composite;
                }
                frames.push(nested);
            }
            ")" | "]" | "}" => {
                frames.pop();
            }
            "const" | "var" | "import" | "type" => {
                frame.declaration = if s == "const" { "const" } else { "declaration" };
                frame.spec = i + 1;
            }
            ";" => frame.reset(i + 1),
            ":" if frame.list == Kind::Case || prev == "default" => frame.reset(i + 1),
            "return" => frame.list = Kind::Return,
            "case" => frame.list = Kind::Case,
            "," => {
                if frame.list == Kind::Constant {
                    frame.nth += 1;
                }
            }
            _ if assignment(s) => {
                frame.nth = 0;
                frame.list = match frame.declaration {
                    "const" => Kind::Constant,
                    "" => Kind::Assignment,
                    _ => Kind::Other,
                };
            }
            _ if !frame.skip
                && (s.starts_with(['"', '`'])
                    || cfg.numbers
                        && (s.starts_with(|c: char| c.is_ascii_digit())
                            || (s == "."
                                && f.text(i + 1).starts_with(|c: char| c.is_ascii_digit())))) =>
            {
                let string = s.starts_with(['"', '`']);
                let (raw, last) = if string { (s, i) } else { number(f, i) };
                let next = f.text(last + 1);
                let at_end = f.tokens.get(last + 1).is_none_or(|t| {
                    t.line > f.tokens[last].line || matches!(t.text, ";" | "}" | "," | ":" | ")")
                });
                let kind = if (matches!(prev, "==" | "!=")
                    && !arithmetic(next)
                    && !matches!(next, "[" | "." | "("))
                    || (matches!(next, "==" | "!=")
                        && !arithmetic(prev)
                        && !matches!(prev, "!" | "<-" | "<" | ">" | "<=" | ">=" | "==" | "!="))
                {
                    Kind::Binary
                } else if frame.list != Kind::Other
                    && at_end
                    && (matches!(prev, "," | "return" | "case") || assignment(prev))
                {
                    frame.list
                } else if frame.list == Kind::Other
                    && frame.declaration.is_empty()
                    && ((frame.group == Kind::Call
                        && matches!(prev, "(" | ",")
                        && matches!(next, "," | ")" | "..."))
                        || (frame.group == Kind::Composite
                            && matches!(prev, "{" | "," | ":")
                            && matches!(next, "," | "}" | ":")
                            && !(cfg.ignore_keys && string && next == ":")))
                {
                    frame.group
                } else {
                    Kind::Other
                };
                let start = i;
                i = last + 1;
                let constant = kind == Kind::Constant;
                if kind == Kind::Other
                    || if constant {
                        !(cfg.match_constant || cfg.duplicates)
                    } else {
                        cfg.excluded[kind as usize]
                    }
                {
                    continue;
                }
                let Some(value) = decode(raw) else {
                    continue;
                };
                let text = String::from_utf8_lossy(&value);
                if (!constant && text.is_empty())
                    || text.chars().count() < cfg.min_len
                    || cfg.ignore.iter().any(|re| re.is_match(&text))
                {
                    continue;
                }
                if !constant
                    && (cfg.min != 0 || cfg.max != 0)
                    && let Some(n) = integer(&text)
                    && ((cfg.min != 0 && n < cfg.min) || (cfg.max != 0 && n > cfg.max))
                {
                    continue;
                }
                let at = if constant {
                    frame.spec + 2 * frame.nth
                } else {
                    start
                };
                if at <= start {
                    record(value, at, constant);
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
}

pub(crate) fn number<'a>(f: &File<'a>, i: usize) -> (&'a str, usize) {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:0[xX][0-9A-Fa-f_]+(?:\.[0-9A-Fa-f_]*)?(?:[pP][+-]?[0-9_]+)?|0[bB][01_]+|0[oO][0-7_]+|(?:[0-9][0-9_]*(?:\.[0-9_]*)?|\.[0-9_]+)(?:[Ee][+-]?[0-9_]+)?)").unwrap()
    });
    let start = f.tokens[i].start;
    let mut last = i;
    let Some(m) = NUMBER.find(&f.src[start..]) else {
        return (f.text(i), i);
    };
    while f
        .tokens
        .get(last + 1)
        .is_some_and(|t| t.start < start + m.end())
    {
        last += 1;
    }
    (m.as_str(), last)
}

// The upstream range filter applies ParseInt(base 0) even to quoted values.
pub(crate) fn integer(s: &str) -> Option<i64> {
    let s = s.strip_prefix('+').unwrap_or(s);
    let (s, negative) = s.strip_prefix('-').map_or((s, false), |s| (s, true));
    if !s.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let (digits, base) = match s.as_bytes() {
        [b'0', b'x' | b'X', ..] => (&s[2..], 16),
        [b'0', b'b' | b'B', ..] => (&s[2..], 2),
        [b'0', b'o' | b'O', ..] => (&s[2..], 8),
        [b'0', ..] => (s, 8),
        _ => (s, 10),
    };
    let n = i64::from_str_radix(&digits.replace('_', ""), base).ok()?;
    Some(if negative { -n } else { n })
}

fn decode(raw: &str) -> Option<Vec<u8>> {
    if raw.starts_with('`') {
        return Some(raw.get(1..raw.len() - 1)?.replace('\r', "").into_bytes());
    }
    if !raw.starts_with('"') {
        return Some(raw.as_bytes().to_vec());
    }
    let mut body = raw.get(1..raw.len() - 1)?;
    // Go's hex and octal escapes encode bytes, including invalid UTF-8.
    let mut out = Vec::with_capacity(body.len());
    while let Some(pos) = body.find('\\') {
        out.extend_from_slice(&body.as_bytes()[..pos]);
        body = &body[pos..];
        let code = body.as_bytes().get(1)?;
        let len = match code {
            b'x' | b'0'..=b'7' => 4,
            b'u' => 6,
            b'U' => 10,
            _ => 2,
        };
        let escape = body.get(..len)?;
        match code {
            b'x' => out.push(u8::from_str_radix(&escape[2..], 16).ok()?),
            b'0'..=b'7' => out.push(u8::from_str_radix(&escape[1..], 8).ok()?),
            _ => out.extend_from_slice(tags::unescape(escape)?.as_bytes()),
        }
        body = &body[len..];
    }
    out.extend_from_slice(body.as_bytes());
    Some(out)
}

fn quote(s: &[u8]) -> String {
    use std::fmt::Write;
    if let Ok(text) = std::str::from_utf8(s) {
        if text.contains('`') {
            return text.into();
        }
        if !text.contains('\u{feff}') && text.bytes().all(|b| (b >= 32 && b != 127) || b == b'\t') {
            return format!("`{text}`");
        }
    }
    let mut out = String::from("\"");
    for chunk in s.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{7}' => out.push_str("\\a"),
                '\u{8}' => out.push_str("\\b"),
                '\u{b}' => out.push_str("\\v"),
                '\u{c}' => out.push_str("\\f"),
                '\\' | '"' => {
                    out.push('\\');
                    out.push(c);
                }
                c if c.is_ascii_control() => write!(&mut out, "\\x{:02x}", c as u32).unwrap(),
                c if c.is_control() || c == '\u{feff}' => {
                    write!(&mut out, "\\u{:04x}", c as u32).unwrap()
                }
                _ => out.push(c),
            }
        }
        for b in chunk.invalid() {
            write!(&mut out, "\\x{b:02x}").unwrap();
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(src: &[(&str, &str)], cfg: Value) -> Vec<(usize, Finding)> {
        let files = src
            .iter()
            .map(|(p, s)| (Path::new(p), File::parse(s).unwrap()))
            .collect::<Vec<_>>();
        let mut out = (0..files.len()).map(|_| Vec::new()).collect::<Vec<_>>();
        check_package(&files, &mut out, &cfg);
        out.into_iter()
            .enumerate()
            .flat_map(|(i, v)| v.into_iter().map(move |f| (i, f)))
            .collect()
    }

    #[test]
    fn scopes_are_counted_separately_with_one_report_per_file() {
        let src = [
            (
                "b.go",
                r#"package p
func b() string { return "trace" }"#,
            ),
            (
                "a.go",
                r#"package p
const Trace = "trace"
var Ignore = "trace"
func a() bool { v:="trace"; return v=="trace" }"#,
            ),
            (
                "a_test.go",
                r#"package p
var rows=[]string{"trace","trace"}"#,
            ),
            (
                "b_test.go",
                r#"package p_test
var rows=[]string{"trace"}"#,
            ),
        ];
        let got = check(&src, Value::Null);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].1.line, got[0].1.column), (2, 26));
        assert_eq!((got[1].1.line, got[1].1.column), (4, 20));
        assert!(got.iter().all(|(_, v)| v.message
            == "string `trace` has 3 occurrences, but such constant `Trace` already exists"));
    }

    #[test]
    fn literals_must_be_direct_operands() {
        let src = r#"package p
func f(s string) string {
    if s=="x" + "abc" || "abc"+s=="def" {return "abc"+"def"}
    println("abc","abc","abc")
    switch s {case "abc","def": return ("abc")}
    return "def"
}"#;
        let got = check(&[("p.go", src)], Value::Null);
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].1.message,
            "string `def` has 3 occurrences, make it a constant"
        );
    }

    #[test]
    fn duplicate_constants_are_sorted_and_scoped_by_file_kind() {
        let src = [
            ("z.go", "package p\nconst Z = \"state\""),
            (
                "a.go",
                "package p\nconst (\n A, B = \"other\", \"state\"\n)",
            ),
            ("z_test.go", "package p\nconst TestState = \"state\""),
        ];
        let got = check(&src, json!({"find-duplicates":true,"match-constant":false}));
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].0, got[0].1.line, got[0].1.column), (0, 2, 7));
        assert!(
            got[0]
                .1
                .message
                .starts_with("This constant is a duplicate of `B` at ")
        );
        assert!(got[0].1.message.ends_with("a.go:3:5"));
    }

    #[test]
    fn ignore_tests_does_not_leak_test_constants_or_counts() {
        let src = [
            (
                "a_test.go",
                "package p\nconst Debug=\"debug\"\nvar tests=[]string{\"debug\",\"debug\",\"debug\"}",
            ),
            (
                "z.go",
                "package p\nvar defaults=[]string{\"debug\",\"debug\",\"debug\"}",
            ),
        ];
        let got = check(&src, json!({"ignore-tests":true}));
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].1.message,
            "string `debug` has 3 occurrences, make it a constant"
        );
        let got = check(&src, Value::Null);
        assert_eq!(got.len(), 2);
        assert!(got[0].1.message.contains("constant `Debug` already exists"));
        assert!(got[1].1.message.ends_with("make it a constant"));
    }

    #[test]
    fn go_byte_escapes_and_numeric_looking_strings() {
        assert_eq!(
            quote(&decode(r#""\xff\x80line\n""#).unwrap()),
            r#""\xff\x80line\n""#
        );
        assert_eq!(quote(&decode(r#""\xe4\xb8\xad""#).unwrap()), "`中`");
        let src = r#"package p
var vals=[]string{"123","123","123","0x3","0x3","0x3"}"#;
        let got = check(&[("p.go", src)], Value::Null);
        assert_eq!(got.len(), 1);
        assert!(got[0].1.message.contains("`0x3`"));
    }

    #[test]
    fn unknown_or_partial_settings_are_audited() {
        let bad =
            json!({"unknown":true,"eval-const-expressions":true,"ignore-string-values":["["]});
        assert_eq!(warnings(&bad).len(), 3);
        let good =
            json!({"ignore-tests":true,"numbers":true,"exclude-types":["Binary","CompositeLit"]});
        assert!(warnings(&good).is_empty());
    }

    #[test]
    fn options_scope_calls_keys_and_number_limits() {
        let src = r#"package p
func f(){ println("key"); save("key","key"); save("skip-id","skip-id","skip-id") }
var m=map[string]int{"key":401,"bar":401,"baz":701}
"#;
        let cfg = json!({"numbers":true,"min":400,"max":499,"ignore-calls":false,"min-occurrences":2,"ignore-map-keys":true,"ignore-functions":["println"],"ignore-string-values":["^skip"]});
        let got = check(&[("p.go", src)], cfg);
        assert_eq!(
            got.iter()
                .map(|(_, v)| v.message.as_str())
                .collect::<Vec<_>>(),
            [
                "string `key` has 2 occurrences, make it a constant",
                "string `401` has 2 occurrences, make it a constant"
            ]
        );
    }
}
