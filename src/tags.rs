use regex::Regex;
use std::sync::LazyLock;

// Match reflect.StructTag.Lookup one key at a time, including unrelated quoted tags.
static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\A *([^\x00-\x20":\x7f]+):"((?:[^"\\]|\\.)*)""#).unwrap());

pub fn value(literal: &str, key: &str) -> Option<String> {
    let body = literal.get(1..literal.len().checked_sub(1)?)?;
    let decoded = if literal.starts_with('`') {
        body.replace('\r', "")
    } else {
        unescape(body)?
    };
    let mut rest = decoded.as_str();
    while let Some(tag) = TAG.captures(rest) {
        if &tag[1] == key {
            return unescape(&tag[2]);
        }
        rest = &rest[tag[0].len()..];
    }
    None
}

pub(crate) fn unescape(s: &str) -> Option<String> {
    let mut result = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        result.push(match chars.next()? {
            '\\' => '\\',
            '"' => '"',
            'a' => '\x07',
            'b' => '\x08',
            'f' => '\x0c',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\x0b',
            code => {
                let (mut v, count, base) = match code {
                    'x' => (0, 2, 16),
                    'u' => (0, 4, 16),
                    'U' => (0, 8, 16),
                    c => (c.to_digit(8)?, 2, 8),
                };
                for _ in 0..count {
                    v = v * base + chars.next()?.to_digit(base)?;
                }
                if count == 2 && v > 255 {
                    return None;
                }
                char::from_u32(v)?
            }
        });
    }
    Some(result)
}
