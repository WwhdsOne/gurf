//! Spelling tables from golangci/misspell v0.8.0. See THIRD_PARTY_NOTICES.md.
use crate::{File, Finding};
use regex::Regex;
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::Path,
    sync::LazyLock,
};

type Words = HashMap<&'static str, &'static str>;
fn words(data: &'static str) -> Words {
    data.lines()
        .map(|line| line.split_once('\t').unwrap())
        .collect()
}
static COMMON: LazyLock<Words> = LazyLock::new(|| words(include_str!("misspell/main.tsv")));
static US: LazyLock<Words> = LazyLock::new(|| words(include_str!("misspell/us.tsv")));
static UK: LazyLock<Words> = LazyLock::new(|| words(include_str!("misspell/uk.tsv")));

fn entries(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

pub fn warnings(s: &Value) -> Vec<String> {
    let mut warnings = vec![];
    for w in entries(&s["extra-words"]) {
        if ["typo", "correction"].iter().any(|&key| {
            !w[key]
                .as_str()
                .is_some_and(|x| !x.is_empty() && x.chars().all(char::is_alphabetic))
        }) {
            warnings.push(
                "linters.settings.misspell.extra-words requires alphabetic typos and corrections"
                    .into(),
            );
        }
    }
    warnings
}

struct Dictionary {
    regional: Option<&'static Words>,
    ignored: HashSet<String>,
    extra: HashMap<String, String>,
    restricted: bool,
}
impl Dictionary {
    fn new(s: &Value) -> Self {
        let regional = match s["locale"].as_str().map(str::to_ascii_uppercase).as_deref() {
            Some("US") => Some(&*US),
            Some("UK" | "GB") => Some(&*UK),
            _ => None,
        };
        let mut first = HashMap::new();
        let mut extra = HashMap::new();
        for w in entries(&s["extra-words"]) {
            let (Some(key), Some(value)) = (w["typo"].as_str(), w["correction"].as_str()) else {
                continue;
            };
            let key = key.to_lowercase();
            let value = value.to_lowercase();
            first.entry(key.clone()).or_insert_with(|| value.clone());
            extra.insert(key, value);
        }
        // The first matching replacement wins. Upstream verifies the result
        // against the last rule and discards a conflicting correction.
        for (key, value) in &mut extra {
            let original = COMMON
                .get(key.as_str())
                .or_else(|| regional?.get(key.as_str()))
                .copied()
                .unwrap_or(&first[key]);
            if original != value {
                value.clear();
            }
        }
        Self {
            regional,
            ignored: entries(&s["ignore-rules"])
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_ascii_lowercase)
                .collect(),
            extra,
            restricted: s["mode"]
                .as_str()
                .is_some_and(|m| m.eq_ignore_ascii_case("restricted")),
        }
    }
    fn correction(&self, word: &str) -> Option<String> {
        let first = word.as_bytes()[0];
        let upper = word.bytes().any(|b| b.is_ascii_uppercase());
        let all_caps = upper && !word.bytes().any(|b| b.is_ascii_lowercase());
        if upper
            && !all_caps
            && (!first.is_ascii_uppercase()
                || word.as_bytes()[1..].iter().any(u8::is_ascii_uppercase))
        {
            return None;
        }
        let key = if upper {
            Cow::Owned(word.to_ascii_lowercase())
        } else {
            Cow::Borrowed(word)
        };
        if self.ignored.contains(key.as_ref()) {
            return None;
        }
        let replacement = self
            .extra
            .get(key.as_ref())
            .map(String::as_str)
            .or_else(|| self.regional?.get(key.as_ref()).copied())
            .or_else(|| COMMON.get(key.as_ref()).copied())?;
        let mut new = replacement.to_owned();
        if new.is_empty() {
            return None;
        }
        if all_caps {
            new.make_ascii_uppercase();
        } else if upper && let Some(prefix) = new.get_mut(..1) {
            prefix.make_ascii_uppercase();
        }
        (new != word).then_some(new)
    }
    fn check(&self, f: &File<'_>, out: &mut Vec<Finding>) {
        let mut offset = 0;
        for (row, line) in f.src.split_inclusive('\n').enumerate() {
            let mut keep = !self.restricted;
            let start = out.len();
            let mut excluded = None;
            let mut i = 0;
            let bytes = line.as_bytes();
            while i < bytes.len() {
                if bytes[i] == b'\\' && bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase) {
                    i += 2;
                    continue;
                }
                let a = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'\'') {
                    i += 1;
                }
                if a == i {
                    i += 1;
                    continue;
                }
                let word = &line[a..i];
                let Some(new) = self.correction(word) else {
                    continue;
                };
                // Restricted mode selects changed comment lines and then rechecks the original line.
                if !keep {
                    let at = offset + a;
                    let n = f.tokens.partition_point(|t| t.start <= at);
                    keep = n == 0 || f.tokens[n - 1].start + f.tokens[n - 1].text.len() <= at;
                }
                let mask = excluded.get_or_insert_with(|| non_words(line));
                if mask[a] {
                    continue;
                }
                out.push(Finding {
                    line: row + 1,
                    column: a + 1,
                    code: "MISSPELL",
                    message: format!("`{word}` is a misspelling of `{new}`"),
                });
            }
            if !keep && out.len() > start && !self.comment_match(f, offset, offset + line.len()) {
                out.truncate(start);
            }
            offset += line.len();
        }
    }

    // ReplaceGo first checks raw comments for substring matches, then
    // rechecks whole words anywhere on the changed line. Only do the
    // substring pass when a diagnostic outside a comment depends on it.
    fn comment_match(&self, f: &File<'_>, mut start: usize, end: usize) -> bool {
        static LENGTHS: LazyLock<HashSet<usize>> = LazyLock::new(|| {
            COMMON
                .keys()
                .chain(US.keys())
                .chain(UK.keys())
                .map(|s| s.len())
                .collect()
        });
        let matched = |text: &str| {
            let lower = text.to_ascii_lowercase();
            self.extra
                .keys()
                .any(|k| !k.is_empty() && !self.ignored.contains(k) && lower.contains(k))
                || lower.char_indices().any(|(i, ch)| {
                    ch.is_ascii_alphabetic()
                        && LENGTHS.iter().any(|n| {
                            lower.get(i..i + n).is_some_and(|k| {
                                (COMMON.contains_key(k)
                                    || self.regional.is_some_and(|r| r.contains_key(k)))
                                    && !self.ignored.contains(k)
                            })
                        })
                })
        };
        let index = f
            .tokens
            .partition_point(|t| t.start + t.text.len() <= start);
        for t in f.tokens[index..].iter().take_while(|t| t.start < end) {
            if start < t.start && matched(&f.src[start..t.start]) {
                return true;
            }
            start = t.start + t.text.len();
        }
        start < end && matched(&f.src[start..end])
    }
}

// Keep byte offsets intact even when a URL contains non-ASCII characters.
fn non_words(line: &str) -> Vec<bool> {
    static WEB: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:https?|ftp)://(?:-\.)?(?:[^\s/?.#]+\.?)+(?:/\S*)?").unwrap()
    });
    static MAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[a-zA-Z0-9_.%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,6}[^a-zA-Z]").unwrap()
    });
    static HOST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:[a-zA-Z0-9-]+\.)+[a-zA-Z]{2,63}").unwrap());
    let mut mask = vec![false; line.len()];
    for m in WEB.find_iter(line).chain(MAIL.find_iter(line)).chain(
        HOST.find_iter(line)
            .filter(|m| !m.as_str().bytes().any(|c| c.is_ascii_uppercase())),
    ) {
        mask[m.range()].fill(true);
    }
    let b = line.as_bytes();
    for (i, c) in line.bytes().enumerate() {
        if c != b'/' || mask[i] {
            continue;
        }
        let end = match if i == 0 { b'/' } else { b[i - 1] } {
            b'[' => b']',
            b'(' => b')',
            b'/' | b' ' | b'\t' | b'\r' => b' ',
            _ => continue,
        };
        if let Some(n) = b[i..]
            .iter()
            .position(|&c| c == end || c == b'\n' || (end == b' ' && c.is_ascii_whitespace()))
        {
            mask[i..i + n].fill(true);
        }
    }
    mask
}

pub fn check_package(files: &[(&Path, File<'_>)], out: &mut [Vec<Finding>], settings: &Value) {
    let dictionary = Dictionary::new(settings);
    for ((path, f), out) in files.iter().zip(out) {
        if path.extension().is_some_and(|e| e == "go") {
            dictionary.check(f, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn locale_case_and_custom_dictionary() {
        let dict = Dictionary::new(
            &json!({"locale":"UK","extra-words":[{"typo":"exampel","correction":"example"}],"ignore-rules":["TEH"]}),
        );
        for (word, expected) in [
            ("teh", None),
            ("exampel", Some("example")),
            ("Color", Some("Colour")),
            ("COLOUR", None),
            ("EMBEDED", Some("EMBEDDED")),
            ("someEmbeded", None),
        ] {
            assert_eq!(dict.correction(word).as_deref(), expected);
        }
        assert_eq!((COMMON.len(), US.len(), UK.len()), (28096, 1618, 1477));
    }
    #[test]
    fn restricted_preserves_columns_and_url_exclusions() {
        let f=File::parse("package p\nvar a = \"recieve\"\n// 文 Embeded https://example.org/recieve /tmp/recieve recieve.org\n").unwrap();
        let mut out = vec![];
        Dictionary::new(&json!({"mode":"restricted"})).check(&f, &mut out);
        assert_eq!(
            out.iter().map(|x| (x.line, x.column)).collect::<Vec<_>>(),
            [(3, 8)]
        );
    }

    #[test]
    fn conflicting_replacements_do_not_override_the_first_rule() {
        let dict = Dictionary::new(&json!({"extra-words":[
            {"typo":"teh","correction":"custom"},
            {"typo":"wrodtest","correction":"first"},
            {"typo":"Wrodtest","correction":"second"},
            {"typo":"newwrod","correction":"word"}
        ]}));
        assert_eq!(dict.correction("Teh"), None);
        assert_eq!(dict.correction("WRODTEST"), None);
        assert_eq!(dict.correction("Newwrod").as_deref(), Some("Word"));
    }

    #[test]
    fn restricted_rechecks_lines_with_partial_matches_in_comments() {
        let src = "package p\nvar a = \"recieve\" // EmbededValue\nvar b = \"recieve\" // reCieve\nvar c = \"recieve // EmbededValue\"\nvar d = \"recieve\" // concise text\n";
        let mut out = vec![];
        Dictionary::new(&json!({"mode":"restricted"})).check(&File::parse(src).unwrap(), &mut out);
        assert_eq!(out.iter().map(|x| x.line).collect::<Vec<_>>(), [2, 3]);
    }
}
