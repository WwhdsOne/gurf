//! G101 name-based checks only. Never put the literal or the matching name in a finding.
mod entropy;
mod rank;
use super::{rule, suppressed};
use crate::errcheck::syntax::{end_of, ident, spans, specs};
use crate::{File, Finding};
use regex::Regex;
use serde_json::Value;
use std::{collections::HashSet, sync::LazyLock};

const MESSAGE: &str = "Potential hardcoded credentials";

const CODE: &str = "G101";
static DEFAULT_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("(?i)passwd|pass|password|pwd|secret|token|pw|apiKey|bearer|cred").unwrap()
});

struct Policy<'a> {
    pattern: &'a Regex,
    ignore: bool,
    threshold: f64,
    per_char: f64,
    truncate: usize,
    minimum: usize,
}

fn string_body(token: &str) -> Option<&str> {
    let quote = token.chars().next()?;
    if !matches!(quote, '"' | '`') {
        return None;
    }
    token.strip_prefix(quote)?.strip_suffix(quote)
}

// Go's length and truncation settings refer to bytes after unquoting.
// Feed each escape directly into the score, without building a decoded string.
fn decoded(
    body: &str,
    raw: bool,
    min: usize,
    truncate: usize,
    mut feed: impl FnMut(u8),
) -> Option<usize> {
    let mut n = 0;
    let mut bytes = body.bytes();
    while n < truncate.max(min) {
        let Some(b) = bytes.next() else {
            break;
        };
        let mut add = |byte: u8| {
            if n < truncate {
                feed(byte);
            }
            n += 1;
        };
        if raw || b != b'\\' {
            if !raw || b != b'\r' {
                add(b);
            }
            continue;
        }
        match bytes.next()? {
            b'a' => add(7),
            b'b' => add(8),
            b'f' => add(12),
            b'n' => add(10),
            b'r' => add(13),
            b't' => add(9),
            b'v' => add(11),
            c @ (b'\\' | b'"') => add(c),
            c => {
                let (mut code, base, width) = match c {
                    b'x' => (0, 16, 2),
                    b'u' => (0, 16, 4),
                    b'U' => (0, 16, 8),
                    b'0'..=b'7' => (u32::from(c - b'0'), 8, 2),
                    _ => return None,
                };
                for _ in 0..width {
                    code = code * base + char::from(bytes.next()?).to_digit(base)?;
                }
                if width == 2 {
                    add(u8::try_from(code).ok()?);
                } else {
                    char::from_u32(code)?
                        .encode_utf8(&mut [0; 4])
                        .bytes()
                        .for_each(add);
                }
            }
        }
    }
    (n >= min).then_some(n.min(truncate))
}

fn measure(body: &str, raw: bool, min: usize, truncate: usize) -> Option<(f64, usize, f64)> {
    let mut score = entropy::Score::default();
    let n = decoded(body, raw, min, truncate, |b| score.push(b))?;
    let unit = score.per_byte();
    Some((score.bits(n), n, unit))
}

impl Policy<'_> {
    fn accepts(&self, token: &str) -> bool {
        let Some(body) = string_body(token) else {
            return false;
        };
        if self.ignore {
            return true;
        }
        if body.len() < self.minimum {
            return false;
        }
        let raw = token.starts_with('`');
        let Some((entropy, n, unit)) = measure(body, raw, self.minimum, self.truncate) else {
            return false;
        };
        let passes = |bits: f64| {
            bits >= self.threshold
                || (bits >= self.threshold / 2. && bits >= self.per_char * n as f64)
        };
        // Ranking can only lower the estimate. Avoid loading the language
        // index for literals already rejected by the structural checks.
        if !passes(entropy) {
            return false;
        }
        if self.threshold <= 0. {
            return true;
        }
        let mut words = rank::Ranked::default();
        decoded(body, raw, 0, n, |b| words.push(b, unit)).is_some() && passes(words.bits())
    }

    fn composite(&self, f: &File<'_>, open: usize) -> Option<usize> {
        let start = composite_start(f, open)?;
        spans(f, open, false)
            .into_iter()
            .any(|(k, end)| {
                if k + 3 != end || f.text(k + 1) != ":" {
                    return false;
                }
                let key = f.text(k);
                let name = if ident(key) {
                    key
                } else if let Some(body) = string_body(key) {
                    body
                } else {
                    return false;
                };
                self.pattern.is_match(name) && self.accepts(f.text(k + 2))
            })
            .then_some(start)
    }

    fn comparison(&self, f: &File<'_>, op: usize) -> Option<usize> {
        // A selector, concatenation or function call isn't a bare identifier
        // or string, even if its first/last token looks like one.
        let compound = |t: &str| {
            matches!(
                t,
                "." | "+" | "-" | "*" | "/" | "%" | "^" | "&" | "&^" | "|" | "<<" | ">>"
            )
        };
        let at = op.checked_sub(1)?;
        if (at > 0 && compound(f.text(at - 1)))
            || compound(f.text(op + 2))
            || matches!(f.text(op + 2), "[" | "(")
        {
            return None;
        }
        let direct = |name: &str, value: &str| {
            ident(name) && self.pattern.is_match(name) && self.accepts(value)
        };
        let (x, y) = (f.text(at), f.text(op + 1));
        (direct(x, y) || direct(y, x)).then_some(at)
    }
}

// The diagnostic starts at the type of the literal, including a map's key type.
fn composite_start(f: &File<'_>, open: usize) -> Option<usize> {
    let mut i = open.checked_sub(1)?;
    if matches!(f.text(i), "{" | "," | ":") {
        return Some(open);
    }
    if f.text(i) == "]" {
        i = f.pair(i)?.checked_sub(1)?;
    }
    if f.text(i) == "}" {
        i = f.pair(i)?.checked_sub(1)?;
    }
    if !ident(f.text(i)) {
        return None;
    }
    if i >= 2 && f.text(i - 1) == "." {
        i -= 2;
    }
    while i > 0 && f.text(i - 1) == "]" {
        i = f.pair(i - 1)?;
        if i > 0 && f.text(i - 1) == "map" {
            i -= 1;
        }
    }
    Some(i)
}

// A single right-hand expression is eligible only if it is a literal.
// Keep empty entries for nonliteral operands so ValueSpec names stay paired.
fn values<'a>(f: &'a File<'_>, eq: usize) -> impl Iterator<Item = Option<usize>> + 'a {
    let mut next = Some(eq + 1);
    std::iter::from_fn(move || {
        let start = next.take()?;
        let end = end_of(f, start);
        if end <= start {
            return None;
        }
        next = (f.text(end) == ",").then_some(end + 1);
        Some((end == start + 1).then_some(start))
    })
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let cfg = rule(settings, CODE);
    let custom;
    let pattern = if let Some(p) = cfg["pattern"].as_str() {
        let Ok(regex) = Regex::new(p) else {
            return;
        };
        custom = regex;
        &custom
    } else {
        &DEFAULT_PATTERN
    };
    let number = |name: &str| cfg[name].as_str().and_then(|s| s.parse().ok());
    let size = |name: &str| cfg[name].as_str().and_then(|s| s.parse().ok());
    let policy = Policy {
        pattern,
        ignore: cfg["ignore_entropy"] == true,
        threshold: number("entropy_threshold").unwrap_or(80.),
        per_char: number("per_char_threshold").unwrap_or(3.),
        truncate: size("truncate").unwrap_or(16),
        minimum: size("min_entropy_length").unwrap_or(8),
    };
    let mut emit = |i| {
        if !suppressed(f, i, CODE, settings) {
            out.push(f.finding(i, CODE, MESSAGE));
        }
    };
    let mut declarations = HashSet::new();
    for i in 0..f.tokens.len() {
        match f.text(i) {
            "var" | "const" => {
                for first in specs(f, i + 1) {
                    let mut last = first;
                    while f.text(last + 1) == "," && ident(f.text(last + 2)) {
                        last += 2;
                    }
                    if last + 1 >= f.tokens.len() || f.tokens[last].line != f.tokens[last + 1].line
                    {
                        continue;
                    }
                    let eq = end_of(f, last + 1);
                    if f.text(eq) != "=" {
                        continue;
                    }
                    declarations.insert(eq);
                    if (first..=last)
                        .step_by(2)
                        .zip(values(f, eq))
                        .any(|(name, value)| {
                            pattern.is_match(f.text(name))
                                && value.is_some_and(|at| policy.accepts(f.text(at)))
                        })
                    {
                        emit(first);
                    }
                }
            }
            "=" | ":=" if i > 0 && !declarations.contains(&i) => {
                let mut first = i - 1;
                while first >= 2 && f.text(first - 1) == "," && ident(f.text(first - 2)) {
                    first -= 2;
                }
                if first > 0 && matches!(f.text(first - 1), "." | "*") {
                    continue;
                }
                // AssignStmt tests every literal on the right once a name matches.
                if (first..i)
                    .step_by(2)
                    .any(|j| ident(f.text(j)) && pattern.is_match(f.text(j)))
                    && values(f, i).flatten().any(|v| policy.accepts(f.text(v)))
                {
                    emit(first);
                }
            }
            "==" | "!=" => {
                if let Some(at) = policy.comparison(f, i) {
                    emit(at);
                }
            }
            "{" => {
                if let Some(at) = policy.composite(f, i) {
                    emit(at);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn positions(src: &str, config: Value) -> Vec<(usize, usize)> {
        let f = File::parse(src).unwrap();
        let mut out = Vec::new();
        check(&f, &mut out, &json!({"config":{"G101":config}}));
        for row in &out {
            assert_eq!(row.code, "G101");
            assert_eq!(row.message, MESSAGE);
        }
        out.iter().map(|r| (r.line, r.column)).collect()
    }

    #[test]
    fn grouped_declarations_are_paired_but_assignments_check_the_whole_rhs() {
        let src = r#"package p
const (
    token string = "x"
    other, password = "x", token
)
func f(a, pwd string) {
    a, pwd = "x", a
    pwd = "x" + a
    secret := "x" // #nosec G101
    _ = secret
}"#;
        assert_eq!(
            positions(src, json!({"ignore_entropy":true})),
            [(3, 5), (7, 5)]
        );
    }

    #[test]
    fn custom_names_and_direct_operands_only() {
        let src = r#"package p
func f(label string) bool {
    x := Settings{Label: "x", Other: "x"}
    _ = map[string]string{"label":"x"}
    _ = x.Label == "x"
    _ = label == "x" + label
    return "x" != label && label == "x"
}"#;
        assert_eq!(
            positions(src, json!({"pattern":"(?i)^label$", "ignore_entropy":true})),
            [(3, 10), (4, 9), (7, 12), (7, 28)]
        );
    }

    #[test]
    fn minimum_length_and_truncation_count_unquoted_bytes() {
        let src = r#"package p
var token = "\x78"
var pwd = "\170"
var secret = "\u00e9"
var label = "xy"
"#;
        assert_eq!(
            positions(
                src,
                json!({"min_entropy_length":"2", "entropy_threshold":"0"})
            ),
            [(4, 5)]
        );
        let cfg = json!({"min_entropy_length":"1","pattern":"label", "entropy_threshold":"12", "per_char_threshold":"1"});
        assert_eq!(positions(src, cfg.clone()), [(5, 5)]);
        let mut truncated = cfg;
        truncated["truncate"] = json!("1");
        assert!(positions(src, truncated).is_empty());
    }

    #[test]
    fn ordinary_labels_use_frequency_scores_after_go_unquoting() {
        let src = r#"package chart
const (
    LabelFirst = "north east"
    LabelAlso = "\x6eorth east"
    LabelOther = "R2/S4/P9"
)"#;
        let cfg = json!({"pattern":"^Label"});
        assert_eq!(positions(src, cfg), [(5, 5)]);
        let all = json!({"pattern":"^Label","ignore_entropy":true});
        assert_eq!(positions(src, all), [(3, 5), (4, 5), (5, 5)]);
    }

    #[test]
    fn classes_sequences_repetitions_and_dates() {
        let src = r#"package chart
const (
    LabelRow = "A_7.B_5."
    LabelRun = "ABCDEFGHIJKLMNOP"
    LabelDigits = "9876543210"
    LabelDay = "12/03/2017"
    LabelLetter = "aAaAaAaAaAaAaAaA"
)"#;
        assert_eq!(positions(src, json!({"pattern":"^Label"})), [(3, 5)]);
    }

    #[test]
    fn utf8_is_truncated_by_byte_before_classification() {
        let accented = "é".repeat(8);
        let octets = r"\xc3\xa9".repeat(8);
        for n in 0..=16 {
            assert_eq!(
                measure(&accented, true, 8, n),
                measure(&octets, false, 8, n)
            );
        }
        assert!(measure(&accented, true, 8, 9).unwrap().0 > 32.);
        assert!(measure(&accented, true, 8, 16).unwrap().0 < 48.);
        assert_eq!(measure("é", true, 3, 2), None);
    }

    #[test]
    fn sampling_uses_constant_space_even_with_an_unbounded_truncate_option() {
        let text = "z".repeat(1 << 20);
        let (bits, len, _) = measure(&text, true, 8, usize::MAX).unwrap();
        assert_eq!(len, text.len());
        assert!(bits < 26.);
        assert_eq!(
            measure(&text, true, 8, 16),
            measure(&text[..16], true, 8, 16)
        );
    }

    #[test]
    fn default_and_configured_length_checks() {
        let src = r#"package p
var password = "x"
var label = "x"
var Token = "xxxxxxxxxxxxxxxx"
"#;
        assert!(positions(src, Value::Null).is_empty());
        assert_eq!(
            positions(
                src,
                json!({"min_entropy_length":"1","entropy_threshold":"0"})
            ),
            [(2, 5), (4, 5)]
        );
        assert!(positions(src, json!({"pattern":"[","ignore_entropy":true})).is_empty());
    }
}
