use crate::{File, Finding, tags};
use serde_json::Value;
use std::path::Path;

const INITIALISMS: &str = "ACL API ASCII CPU CSS DNS EOF GUID HTML HTTP HTTPS ID IP JSON LHS QPS RAM RHS RPC SLA SMTP SQL SSH TCP TLS TTL UDP UI UID UUID URI URL UTF8 VM XML XMPP XSRF XSS";

struct Rule<'a> {
    key: &'a str,
    case: &'a str,
    options: &'a Value,
}

fn rules<'a>(cfg: &'a Value, selected: &'a Value) -> Vec<Rule<'a>> {
    let mut rules = vec![];
    for (key, default) in [("json", "camel"), ("yaml", "camel"), ("header", "header")] {
        rules.push(Rule {
            key,
            case: default,
            options: &Value::Null,
        });
    }
    // Overrides merge each map separately. Extended rules win even over a
    // simple rule declared in the more specific package.
    for section in ["rules", "extended-rules"] {
        for (key, v) in [cfg, selected]
            .iter()
            .filter_map(|v| v[section].as_object())
            .flatten()
        {
            rules.retain(|rule| rule.key != key);
            let (case, options) = if section == "rules" {
                (v, &Value::Null)
            } else {
                (&v["case"], v)
            };
            if let Some(case) = case.as_str().filter(|s| !s.is_empty()) {
                rules.push(Rule { key, case, options });
            }
        }
    }
    rules
}

impl Rule<'_> {
    fn diagnostic(&self, raw: &str, field: &str, use_field: bool) -> Option<String> {
        let key = self.key;
        if !raw.contains(key) {
            return None;
        }
        let value = tags::value(raw, key)?;
        let mut parts = value.split(',');
        let got = parts.next()?;
        if got == "-"
            || (key == "xml" && got.contains(['>', ':']))
            || parts.any(|flag| flag == "inline" || key == "json" && flag == "embed")
        {
            return None;
        }
        let got = if got.is_empty() { field } else { got };
        let want = self.convert(if use_field { field } else { got })?;
        (want != got).then(|| format!("{key}({}): got '{got}' want '{want}'", self.case))
    }

    fn initialism(&self, upper: &str) -> bool {
        if let Some(enabled) = self.options["initialism-overrides"]
            .as_object()
            .into_iter()
            .flatten()
            .find(|(key, _)| key.eq_ignore_ascii_case(upper))
            .and_then(|(_, v)| v.as_bool())
        {
            return enabled;
        }
        if self.options["extra-initialisms"] == true {
            match upper {
                "AMQP" | "DB" | "GID" | "RTP" | "SIP" | "TS" => return true,
                "LHS" | "RHS" => return false,
                _ => {}
            }
        }
        self.case.starts_with("go") && INITIALISMS.split_ascii_whitespace().any(|s| s == upper)
    }

    fn convert(&self, text: &str) -> Option<String> {
        if self.options.is_null() {
            match self.case {
                "upper" => return Some(text.to_uppercase()),
                "lower" => return Some(text.to_lowercase()),
                "camel" | "pascal" | "snake" | "kebab" | "upperSnake" | "header" | "goCamel"
                | "goPascal" | "goSnake" | "goKebab" => {}
                _ => return None,
            }
        }
        let case = self
            .case
            .strip_prefix("go")
            .unwrap_or(self.case)
            .to_ascii_lowercase();
        let sep = match case.as_str() {
            "snake" | "uppersnake" => "_",
            "kebab" | "header" => "-",
            "camel" | "pascal" | "upper" | "lower" => "",
            _ => return None,
        };
        let mut result = String::new();
        let text = text.trim();
        let mut chars = text.char_indices().peekable();
        let (mut start, mut prev) = (0, '\0');
        // Split HTTPServer before S, and keep version numbers like 1.2 together.
        while let Some((i, c)) = chars.next() {
            let next = chars.peek().map_or('\0', |&(_, c)| c);
            let sep_char = matches!(c, '-' | '_')
                || c.is_whitespace()
                || (c == '.' && !(prev.is_numeric() && next.is_numeric()));
            let boundary = c.is_uppercase()
                && (prev.is_lowercase() || prev.is_uppercase() && next.is_lowercase())
                || (prev.is_numeric() && !c.is_numeric() && !c.is_lowercase() && c != '.');
            if sep_char || boundary {
                if start < i {
                    self.push(&mut result, &text[start..i], &case, sep);
                }
                start = if sep_char { i + c.len_utf8() } else { i };
            }
            prev = c;
        }
        if start < text.len() {
            self.push(&mut result, &text[start..], &case, sep);
        } else if !result.is_empty() && self.options.is_null() && !self.case.starts_with("go") {
            result.push_str(sep);
        }
        Some(result)
    }

    fn push(&self, result: &mut String, word: &str, case: &str, sep: &str) {
        let first = result.is_empty();
        if !first {
            result.push_str(sep);
        }
        if matches!(case, "upper" | "uppersnake")
            || (!(first && case == "camel")
                && (self.case.starts_with("go") || !self.options.is_null())
                && self.initialism(&word.to_uppercase()))
        {
            result.push_str(&word.to_uppercase());
        } else if matches!(case, "pascal" | "header") || (case == "camel" && !first) {
            let mut chars = word.chars();
            result.extend(chars.next().unwrap().to_uppercase());
            result.push_str(&chars.as_str().to_lowercase());
        } else {
            result.push_str(&word.to_lowercase());
        }
    }
}

pub fn warnings(settings: &Value) -> Vec<String> {
    let cfg = &settings["case"];
    let mut warnings = vec![];
    validate(cfg, false, &mut warnings);
    for item in cfg["overrides"].as_array().into_iter().flatten() {
        validate(item, true, &mut warnings);
    }
    warnings
}

fn validate(cfg: &Value, is_override: bool, warnings: &mut Vec<String>) {
    for key in cfg.as_object().into_iter().flat_map(|m| m.keys()) {
        let known = match key.as_str() {
            "rules" | "extended-rules" | "ignored-fields" | "use-field-name" => true,
            "overrides" => !is_override,
            "pkg" | "ignore" => is_override,
            _ => false,
        };
        if !known {
            let prefix = if is_override { "overrides." } else { "" };
            warnings.push(format!(
                "unsupported linters.settings.tagliatelle.case.{prefix}{key} (ignored)"
            ));
        }
    }
    for rule in rules(cfg, &Value::Null) {
        if rule.convert("").is_none() {
            warnings.push(format!(
                "unsupported tagliatelle case '{}' for {} (ignored)",
                rule.case, rule.key
            ));
        }
    }
}

fn package_override<'a>(file: &File<'_>, dir: &Path, cfg: &'a Value) -> Option<&'a Value> {
    let overrides = cfg["overrides"].as_array().filter(|v| !v.is_empty())?;
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    }
    .canonicalize()
    .ok()?;
    let (root, module) = crate::composites::module_root(&dir)?;
    let mut package = module.clone();
    for component in dir.strip_prefix(root).ok()?.iter() {
        package.push('/');
        package.push_str(component.to_str()?);
    }
    if file.text(0) == "package" && file.text(1).ends_with("_test") {
        package.push_str("_test");
    }
    // Upstream uses a radix tree over import paths. The prefix is textual
    // (api matches api2), and the module basename denotes its root.
    overrides
        .iter()
        .filter_map(|item| {
            let pkg = item["pkg"].as_str()?;
            let mut parts = module.split('/').collect::<Vec<_>>();
            if parts.last() != Some(&pkg) {
                for segment in pkg.split('/') {
                    match segment {
                        "." | "" => {}
                        ".." => {
                            parts.pop();
                        }
                        _ => parts.push(segment),
                    }
                }
            }
            let key = parts.join("/");
            package.starts_with(&key).then_some((key.len(), item))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, item)| item)
}

#[cfg(test)]
fn check(file: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    check_in_package(file, out, settings, Path::new("."));
}

pub fn check_in_package(file: &File<'_>, out: &mut Vec<Finding>, settings: &Value, dir: &Path) {
    let cfg = &settings["case"];
    let selected = package_override(file, dir, cfg);
    if selected.is_some_and(|v| v["ignore"] == true) {
        return;
    }
    let rules = rules(cfg, selected.unwrap_or(&Value::Null));
    let active = selected.unwrap_or(cfg);
    let use_field = active["use-field-name"] == true;
    let ignored = active["ignored-fields"]
        .as_array()
        .filter(|v| !v.is_empty())
        .or_else(|| cfg["ignored-fields"].as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();
    // Unlike validator, tagliatelle also checks unexported and embedded fields.
    for (i, t) in file.tokens.iter().enumerate() {
        if t.text != "struct" || file.text(i + 1) != "{" {
            continue;
        }
        let end = file.pair(i + 1).unwrap();
        let mut start = i + 2;
        let mut j = start;
        while j < end {
            let raw = file.text(j);
            if raw.starts_with('`') && j > start {
                let mut n = start + usize::from(file.text(start) == "*");
                while file.text(n + 1) == "," {
                    n += 2;
                }
                if file.text(n + 1) == "." {
                    n += 2;
                }
                let field = file.text(n);
                if !ignored.iter().any(|v| v == field) {
                    for rule in &rules {
                        if let Some(message) = rule.diagnostic(raw, field, use_field) {
                            out.push(file.finding(j, "TAGLIATELLE", message));
                        }
                    }
                }
            }
            if matches!(raw, "{" | "[" | "(") {
                j = file.pair(j).unwrap();
            }
            let last = file.tokens[j];
            j += 1;
            if last.text == ";"
                || (file.tokens[j].line > last.line
                    && !matches!(
                        last.text,
                        "," | "." | "*" | "<-" | "map" | "chan" | "struct" | "interface" | "func"
                    ))
            {
                start = j;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lint(src: &str, cfg: Value) -> Vec<Finding> {
        let f = File::parse(src).unwrap();
        let mut out = vec![];
        check(&f, &mut out, &cfg);
        out
    }

    #[test]
    fn defaults_match_tagliatelle_on_empty_private_and_embedded_fields() {
        let src = r#"package p
type Payload struct {
    UserID int `json:"user_id,omitempty"`
    private int `yaml:"HTTPServerID"`
    *other.Part `header:"x-request-id"`
    Empty string `json:",omitempty"`
    Meta int `json:"-,omitempty" yaml:",inline" xml:"wrong_tag"`
    Fields int `json:"skip_this,embed"`
}"#;
        let out = lint(src, Value::Null);
        assert_eq!(
            (out[0].code, out[0].line, out[0].column),
            ("TAGLIATELLE", 3, 16)
        );
        assert_eq!(
            out.iter().map(|d| d.message.as_str()).collect::<Vec<_>>(),
            [
                "json(camel): got 'user_id' want 'userId'",
                "yaml(camel): got 'HTTPServerID' want 'httpServerId'",
                "header(header): got 'x-request-id' want 'X-Request-Id'",
                "json(camel): got 'Empty' want 'empty'",
            ]
        );
    }

    #[test]
    fn custom_rules_merge_with_defaults_and_prefer_the_last_field_name() {
        let cfg = json!({"case": {
            "rules":{"json":"goCamel","env":"upperSnake","xml":"snake"},
            "use-field-name":true,"ignored-fields":["Skip"]
        }});
        let src = r#"package p
type T struct {
    UserID string `json:"userId"`
    A, APIKey string `env:"wrong"`
    Foo string `yaml:"bar"`
    Skip int `json:"no_lint"`
    XMLName int `xml:"root>someTag"`
}"#;
        let out = lint(src, cfg);
        assert_eq!(
            out.iter().map(|d| d.message.as_str()).collect::<Vec<_>>(),
            [
                "json(goCamel): got 'userId' want 'userID'",
                "env(upperSnake): got 'wrong' want 'API_KEY'",
                "yaml(camel): got 'bar' want 'foo'",
            ]
        );
    }

    #[test]
    fn extended_rules_override_simple_rules() {
        let cfg = json!({"case":{"rules":{"json":"snake"},"extended-rules":{
            "json":{"case":"goCamel","extra-initialisms":true,"initialism-overrides":{"id":false,"rpc":true}}
        }}});
        let out = lint(
            "package p; type T struct { V int `json:\"first_id_db_rpc\"` }",
            cfg,
        );
        assert_eq!(
            out[0].message,
            "json(goCamel): got 'first_id_db_rpc' want 'firstIdDBRPC'"
        );
        assert!(warnings(&Value::Null).is_empty());
        assert!(!warnings(&json!({"case":{"unknown":true}})).is_empty());
    }

    #[test]
    fn package_overrides_match_the_longest_import_prefix_in_the_nearest_module() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("go.mod"), "module example.org/shop/v2").unwrap();
        let cfg = json!({"case": {
            "use-field-name":true, "ignored-fields":["Skip"],
            "extended-rules":{"yaml":{"case":"goCamel"}},
            "overrides":[
                {"pkg":"api","rules":{"json":"snake","yaml":"snake"}},
                {"pkg":"api_test","rules":{"json":"pascal"}},
                {"pkg":"./api/sub","ignore":true},
                {"pkg":"models","use-field-name":true,"ignored-fields":["Foo"],
                 "extended-rules":{"yaml":{"case":"header"}}},
                {"pkg":"v3","ignore":true}
            ]
        }});
        let lint = |dir: &str, package: &str| {
            let path = root.path().join(dir);
            std::fs::create_dir_all(&path).unwrap();
            let src = format!(
                r#"package {package}
type T struct {{
    UserID string `json:"user-Key" yaml:"custom_id"`
    Skip string `json:"skip-key"`
    Foo string `json:"foo-key"`
}}"#
            );
            let mut out = vec![];
            check_in_package(&File::parse(&src).unwrap(), &mut out, &cfg, &path);
            out.into_iter().map(|d| d.message).collect::<Vec<_>>()
        };
        assert!(warnings(&cfg).is_empty());
        assert_eq!(
            lint("", "shop")[0],
            "json(camel): got 'user-Key' want 'userId'"
        );
        assert_eq!(
            lint("api", "api"),
            [
                "json(snake): got 'user-Key' want 'user_key'",
                "yaml(goCamel): got 'custom_id' want 'customID'",
                "json(snake): got 'foo-key' want 'foo_key'",
            ]
        );
        assert_eq!(
            lint("api", "api_test")[0],
            "json(pascal): got 'user-Key' want 'UserKey'"
        );
        assert_eq!(lint("api2", "api2"), lint("api", "api"));
        assert!(lint("api/sub", "sub").is_empty());
        assert_eq!(
            lint("models", "models"),
            [
                "json(camel): got 'user-Key' want 'userId'",
                "yaml(header): got 'custom_id' want 'User-Id'",
                "json(camel): got 'skip-key' want 'skip'",
            ]
        );
        std::fs::write(root.path().join("api/go.mod"), "module example.org/shop/v3").unwrap();
        assert!(lint("api", "api").is_empty());
        assert_eq!(lint("api/models", "models"), lint("models", "models"));
    }
}
