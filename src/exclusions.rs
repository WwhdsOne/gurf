use regex::{Regex, RegexSet};
use serde_json::Value;

enum Generated {
    Strict,
    Lax,
    Disable,
}

pub struct Exclusions {
    generated: Generated,
    paths: RegexSet,
    except: RegexSet,
    rules: Vec<Rule>,
}

#[derive(Default)]
struct Rule {
    linters: Vec<String>,
    path: Option<Regex>,
    except: Option<Regex>,
    text: Option<Regex>,
    source: Option<Regex>,
}

fn keys(v: &Value, allowed: &[&str]) -> Result<(), String> {
    let map = v.as_object().ok_or("expected an exclusions mapping")?;
    if let Some(key) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(format!("unknown exclusion key {key:?}"));
    }
    Ok(())
}

fn list<'a>(v: &'a Value, key: &str) -> Result<&'a [Value], String> {
    match v.get(key) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        _ => Err(format!("{key} must be a list")),
    }
}

fn strings<'a>(v: &'a Value, key: &str) -> Result<Vec<&'a str>, String> {
    list(v, key)?
        .iter()
        .map(|item| {
            item.as_str()
                .ok_or_else(|| format!("{key} must contain only strings"))
        })
        .collect()
}

impl Rule {
    fn parse(v: &Value) -> Result<Self, String> {
        keys(v, &["linters", "path", "path-except", "text", "source"])?;
        let pattern = |key: &str| match v.get(key) {
            None => Ok(None),
            Some(Value::String(s)) if s.is_empty() => Ok(None),
            Some(Value::String(s)) => Regex::new(s).map(Some).map_err(|e| format!("{key}: {e}")),
            _ => Err(format!("{key} must be a regex string")),
        };
        let rule = Self {
            linters: strings(v, "linters")?
                .into_iter()
                .map(str::to_owned)
                .collect(),
            path: pattern("path")?,
            except: pattern("path-except")?,
            text: pattern("text")?,
            source: pattern("source")?,
        };
        if rule.path.is_some() && rule.except.is_some() {
            return Err("path and path-except are mutually exclusive".into());
        }
        let conditions = [
            !rule.linters.is_empty(),
            rule.path.is_some() || rule.except.is_some(),
            rule.text.is_some(),
            rule.source.is_some(),
        ];
        if conditions.into_iter().filter(|&x| x).count() < 2 {
            return Err(
                "at least two of linters, path/path-except, text, source are required".into(),
            );
        }
        Ok(rule)
    }
}

impl Exclusions {
    pub fn parse(value: &Value) -> Result<Self, String> {
        if !value.is_null() {
            keys(
                value,
                &[
                    "generated",
                    "warn-unused",
                    "presets",
                    "paths",
                    "paths-except",
                    "rules",
                ],
            )?;
        }
        if value.get("warn-unused").is_some_and(|v| !v.is_boolean()) {
            return Err("warn-unused must be a boolean".into());
        }
        let generated = match value.get("generated") {
            None => Generated::Strict,
            Some(mode) => match mode.as_str() {
                Some("strict") => Generated::Strict,
                Some("lax") => Generated::Lax,
                Some("disable") => Generated::Disable,
                _ => return Err("generated must be strict, lax or disable".into()),
            },
        };
        let paths = |key| RegexSet::new(strings(value, key)?).map_err(|e| format!("{key}: {e}"));
        let mut rules = Vec::new();
        for (i, v) in list(value, "rules")?.iter().enumerate() {
            rules.push(Rule::parse(v).map_err(|e| format!("rules[{i}]: {e}"))?);
        }
        for name in strings(value, "presets")? {
            for &(linter, pattern) in preset(name)? {
                rules.push(Rule {
                    linters: vec![linter.to_owned()],
                    text: Some(Regex::new(pattern).map_err(|e| e.to_string())?),
                    ..Rule::default()
                });
            }
        }
        Ok(Self {
            generated,
            paths: paths("paths")?,
            except: paths("paths-except")?,
            rules,
        })
    }

    pub fn skip(
        &self,
        path: &str,
        linter: &str,
        message: &str,
        line: &str,
        generated: bool,
    ) -> bool {
        (generated && !matches!(self.generated, Generated::Disable))
            || self.paths.is_match(path)
            || (!self.except.is_empty() && !self.except.is_match(path))
            || self.rules.iter().any(|r| {
                (r.linters.is_empty() || r.linters.iter().any(|s| s == linter))
                    && r.path.as_ref().is_none_or(|p| p.is_match(path))
                    && r.except.as_ref().is_none_or(|p| !p.is_match(path))
                    && r.text.as_ref().is_none_or(|p| p.is_match(message))
                    && r.source.as_ref().is_none_or(|p| p.is_match(line))
            })
    }

    pub fn generated(&self, src: &str) -> bool {
        if matches!(self.generated, Generated::Disable) {
            return false;
        }
        let mut rest = src.trim_start_matches('\u{feff}');
        loop {
            rest = rest.trim_start();
            let n = if rest.starts_with("//") {
                rest.find('\n').unwrap_or(rest.len())
            } else if let Some(block) = rest.strip_prefix("/*") {
                let Some(end) = block.find("*/") else {
                    return false;
                };
                end + 4
            } else {
                return false;
            };
            let comment = &rest[..n];
            rest = &rest[n..];
            if matches!(self.generated, Generated::Strict) {
                if comment.lines().any(|line| {
                    line.strip_suffix('\r')
                        .unwrap_or(line)
                        .strip_prefix("// Code generated ")
                        .is_some_and(|s| s.ends_with(" DO NOT EDIT."))
                }) {
                    return true;
                }
            } else if !comment.starts_with("//go:") {
                let text = comment.to_ascii_lowercase();
                if [
                    "code generated",
                    "do not edit",
                    "autogenerated file",
                    "* generated by: swagger codegen ",
                ]
                .iter()
                .any(|s| text.contains(s))
                {
                    return true;
                }
            }
        }
    }
}

// golangci-lint v2.14.0, pkg/result/processors/exclusion_presets.go.
fn preset(name: &str) -> Result<&'static [(&'static str, &'static str)], String> {
    match name {
        "comments" => Ok(&[
            ("staticcheck", "ST1000|ST1020|ST1021|ST1022"),
            (
                "revive",
                r#"exported (.+) should have comment( \(or a comment on this block\))? or be unexported|package comment should be of the form "(.+)..."|comment on exported (.+) should be of the form "(.+)..."|should have a package comment"#,
            ),
        ]),
        "std-error-handling" => Ok(&[(
            "errcheck",
            r"(?i)Error return value of .((os\.)?std(out|err)\..*|.*Close|.*Flush|os\.Remove(All)?|.*print(f|ln)?|os\.(Un)?Setenv). is not checked",
        )]),
        "common-false-positives" => Ok(&[(
            "gosec",
            "G103: Use of unsafe calls should be audited|G204: Subprocess launched with variable|G304: Potential file inclusion via variable",
        )]),
        "legacy" => Ok(&[
            (
                "govet",
                "possible misuse of unsafe.Pointer|should have signature",
            ),
            ("staticcheck", "SA4011"),
            (
                "gosec",
                "G104|(G301|G302|G307): Expect (directory permissions to be 0750|file permissions to be 0600) or less",
            ),
        ]),
        _ => Err(format!("unknown exclusion preset {name:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn paths_take_precedence_over_allowlist() {
        let e = Exclusions::parse(&json!({
            "paths": [r"docs/docs\.go$", r"_msgp\.go"],
            "paths-except": ["^internal/", "^cmd/"]
        }))
        .unwrap();
        let skip = |name| e.skip(name, "errcheck", "", "", false);
        assert!(skip("internal/docs/docs.go"));
        assert!(skip("cmd/x_msgp.go"));
        assert!(skip("pkg/x.go"));
        assert!(!skip("internal/docs/docsXgo"));
        assert!(!skip("cmd/main.go"));
    }

    #[test]
    fn each_rule_is_a_conjunction() {
        let e = Exclusions::parse(&json!({"rules":[
            {"linters":["errcheck","revive"],"path-except":r"_test\.go$", "source":"(?i)fmt.Fprintf?"},
            {"linters":["staticcheck"],"path":r"(helpers|fieldname)\.go", "text":"SA1019: .*VisitAll"}
        ]})).unwrap();
        assert!(e.skip("app.go", "errcheck", "", "fmt.Fprint(out)", false));
        assert!(!e.skip("app_test.go", "revive", "", "fmt.Fprintf(out)", false));
        assert!(!e.skip("app.go", "errcheck", "fmt.Fprintf", "file.Close()", false));
        assert!(e.skip("helpers.go", "staticcheck", "SA1019: a.VisitAll", "", false));
        assert!(!e.skip("helpers.go", "revive", "SA1019: a.VisitAll", "", false));
    }

    #[test]
    fn generated_header_only() {
        let strict = Exclusions::parse(&Value::Null).unwrap();
        let lax = Exclusions::parse(&json!({"generated":"lax"})).unwrap();
        let off = Exclusions::parse(&json!({"generated":"disable"})).unwrap();
        let src = "//go:build linux\r\n\r\n// Code generated by mockgen. DO NOT EDIT.\r\npackage p";
        assert!(strict.generated(src));
        assert!(lax.generated(src));
        assert!(!off.generated(src));
        assert!(!strict.generated("// Code generated by mockgen. DO NOT EDIT\npackage p"));
        assert!(lax.generated("/* AutoGenerated File by easyjson */\npackage p"));
        assert!(!lax.generated("//go:generate echo DO NOT EDIT\npackage p"));
        assert!(!lax.generated("package p\n// Code generated by foo. DO NOT EDIT."));
        assert!(strict.skip("x.go", "unused", "", "", true));
        assert!(!off.skip("x.go", "unused", "", "", true));
    }

    #[test]
    fn presets_only_match_their_linter() {
        let e = Exclusions::parse(&json!({"presets":[
            "comments", "common-false-positives", "std-error-handling", "legacy"
        ]}))
        .unwrap();
        for (linter, msg) in [
            ("revive", "should have a package comment"),
            ("errcheck", "Error return value of `f.Close` is not checked"),
            ("gosec", "G204: Subprocess launched with variable"),
            ("staticcheck", "SA4011: ineffective break statement"),
        ] {
            assert!(e.skip("x.go", linter, msg, "", false));
            assert!(!e.skip("x.go", "unused", msg, "", false));
        }
        assert!(!e.skip(
            "x.go",
            "errcheck",
            "Error return value of `f.Write` is not checked",
            "",
            false
        ));
    }

    #[test]
    fn invalid_filters_do_not_silence_issues() {
        for value in [
            json!({"rules":[{"path":"foo"}]}),
            json!({"rules":[{"linters":["revive"],"path":"foo","path-except":"bar"}]}),
            json!({"rules":[{"source":"a","text":"b","typo":"c"}]}),
            json!({"paths":["["]}),
            json!({"paths":"a"}),
            json!({"generated":"off"}),
            json!({"presets":["unknown"]}),
        ] {
            assert!(Exclusions::parse(&value).is_err(), "{value}");
        }
    }
}
