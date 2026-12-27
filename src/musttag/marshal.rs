//! G117 checks exported field names and serialization tags, never field values.
use super::{Context, File, Finding, JSON, Kind, TOML, Target, XML, YAML, parts};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub(super) struct Policy<'a> {
    settings: &'a Value,
    names: Regex,
}

fn format((path, recv, method): Target<'_>) -> Option<&'static str> {
    match (recv, method) {
        ("", "Marshal") if path != TOML => (),
        ("", "MarshalIndent") if matches!(path, JSON | XML) => (),
        ("Encoder", "Encode") if path != "sigs.k8s.io/yaml" => (),
        _ => return None,
    }
    Some(match path {
        JSON => "json",
        XML => "xml",
        YAML | "gopkg.in/yaml.v2" | "go.yaml.in/yaml/v3" | "sigs.k8s.io/yaml" => "yaml",
        TOML | "github.com/pelletier/go-toml" | "github.com/pelletier/go-toml/v2" => "toml",
        _ => return None,
    })
}

fn textual(f: &File<'_>, mut start: usize, end: usize) -> bool {
    let mut array = false;
    while start < end {
        match f.text(start) {
            "*" => start += 1,
            "[" => {
                array = true;
                start = f.pair(start).unwrap() + 1
            }
            leaf => {
                return start + 1 == end
                    && (leaf == "string" || array && matches!(leaf, "byte" | "uint8"));
            }
        }
    }
    false
}

fn custom_method(f: &File<'_>, at: usize) -> bool {
    (0..at)
        .rev()
        .filter(|&i| f.text(i) == "func" && f.text(i + 1) == "(")
        .any(|i| {
            let name = f.pair(i + 1).unwrap() + 1;
            matches!(
                f.text(name),
                "MarshalJSON"
                    | "MarshalXML"
                    | "MarshalYAML"
                    | "MarshalTOML"
                    | "MarshalText"
                    | "MarshalBSON"
            ) && f.text(name + 1) == "("
                && crate::revive::function_body(f, f.pair(name + 1).unwrap() + 1)
                    .is_some_and(|body| body < at && at < f.pair(body).unwrap())
        })
}

impl<'a> Policy<'a> {
    pub(super) fn new(settings: &'a Value) -> Option<Self> {
        static NAMES: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\b((?:api|access|auth|bearer|client|oauth|private|refresh|session|jwt)[_-]?(?:key|secret|token)s?|password|passwd|pwd|pass|secret|cred|jwt)\b").unwrap()
        });
        let names = match crate::gosec::rule(settings, "G117")["pattern"].as_str() {
            Some(s) if !s.is_empty() => Regex::new(s).ok()?,
            _ => NAMES.clone(),
        };
        Some(Self { settings, names })
    }

    pub(super) fn check(
        &self,
        cx: &Context<'_>,
        at: usize,
        dot: usize,
        call: Target<'_>,
    ) -> Option<Finding> {
        let tag = format(call)?;
        let callsite = cx.f;
        let &(first, end) = parts(callsite, dot + 2, false).first()?;
        let Kind::Struct(f, open) = cx.resolve(first, end) else {
            return None;
        };
        let ty = f.text(open.saturating_sub(2));
        let format = tag.to_ascii_uppercase();
        if (tag != "toml"
            && cx
                .package
                .methods
                .contains(&(ty, format!("Marshal{format}").as_str())))
            || crate::gosec::suppressed(callsite, at, "G117", self.settings)
            || custom_method(callsite, at)
        {
            return None;
        }
        for (start, mut stop) in parts(f, open, true) {
            let key = if f.text(stop - 1).starts_with(['"', '`']) {
                stop -= 1;
                crate::tags::value(f.text(stop), tag).unwrap_or_default()
            } else {
                String::new()
            };
            let key = key.split(',').next().unwrap();
            let mut last = start;
            while f.text(last + 1) == "," {
                last += 2
            }
            if key == "-" || !textual(f, last + 1, stop) {
                continue;
            }
            for k in (start..=last).step_by(2) {
                let field = f.text(k);
                let key = if key.is_empty() { field } else { key };
                if !field.starts_with(char::is_uppercase)
                    || !(self.names.is_match(field) || self.names.is_match(key))
                {
                    continue;
                }
                // Explicit transformations in a composite literal are intentional.
                if callsite.text(end - 1) == "}"
                    && let Some(body) = callsite.pair(end - 1)
                    && parts(callsite, body, false).iter().any(|&(a, b)| {
                        callsite.text(a) == field
                            && callsite.text(a + 1) == ":"
                            && callsite.text(b - 1) == ")"
                    })
                {
                    return None;
                }
                return Some(callsite.finding(at,"G117",format!("Marshaled struct field {field:?} ({format} key {key:?}) matches secret pattern")));
            }
        }
        None
    }
}
