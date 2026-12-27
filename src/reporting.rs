use crate::run::Issue;
use regex::Regex;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub struct Reporting {
    default: String,
    revive: String,
    revive_levels: std::collections::HashMap<String, String>,
    rules: Vec<Severity>,
    order: Vec<String>,
    prefix: PathBuf,
    absolute: bool,
    json: Option<String>,
    warnings: Vec<String>,
}

fn revive_rule(code: &str) -> &str {
    match code {
        "STYLE001" => "increment-decrement",
        "STYLE002" => "range",
        "STYLE003" => "error-strings",
        _ => code.trim_start_matches("REVIVE."),
    }
}

pub(crate) fn issue_text(linter: &str, code: &str, message: &str) -> String {
    let prefix = match (linter, code) {
        ("staticcheck", _) => code,
        ("gosec", _) => code,
        ("govet", _) => code.trim_start_matches("VET."),
        ("revive", _) => revive_rule(code),
        _ => return message.to_owned(),
    };
    format!("{prefix}: {message}")
}

struct Severity {
    level: String,
    linters: Vec<String>,
    path: Option<Regex>,
    except: Option<Regex>,
    source: Option<Regex>,
    text: Option<Regex>,
}

fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key).map_or(Ok(""), |s| {
        s.as_str().ok_or_else(|| format!("{key} must be a string"))
    })
}

fn strings(v: &Value, key: &str) -> Result<Vec<String>, String> {
    v.get(key).map_or(Ok(vec![]), |a| {
        serde_json::from_value(a.clone()).map_err(|e| format!("{key}: {e}"))
    })
}

impl Severity {
    fn parse(v: &Value) -> Result<Self, String> {
        let level = string(v, "severity")?;
        if level.is_empty() {
            return Err("severity.rules requires a severity".into());
        }
        let regex = |k| {
            let s = string(v, k)?;
            if s.is_empty() {
                Ok(None)
            } else {
                Regex::new(s).map(Some).map_err(|e| format!("{k}: {e}"))
            }
        };
        let rule = Self {
            level: level.into(),
            linters: strings(v, "linters")?,
            path: regex("path")?,
            except: regex("path-except")?,
            source: regex("source")?,
            text: regex("text")?,
        };
        if rule.path.is_some() && rule.except.is_some() {
            return Err("severity rule cannot specify both path and path-except".into());
        }
        if rule.linters.is_empty()
            && rule.path.is_none()
            && rule.except.is_none()
            && rule.source.is_none()
            && rule.text.is_none()
        {
            return Err("severity rule requires at least one condition".into());
        }
        Ok(rule)
    }

    fn matches(&self, i: &Issue<'_>) -> bool {
        (self.linters.is_empty() || self.linters.iter().any(|s| s == i.linter))
            && self.path.as_ref().is_none_or(|r| r.is_match(&i.relative))
            && self
                .except
                .as_ref()
                .is_none_or(|r| !r.is_match(&i.relative))
            && self.source.as_ref().is_none_or(|r| r.is_match(&i.source))
            && self
                .text
                .as_ref()
                .is_none_or(|r| r.is_match(&issue_text(i.linter, &i.code, &i.message)))
    }
}

impl Reporting {
    pub fn parse(config: &Value) -> Result<Self, String> {
        let output = &config["output"];
        let severity = &config["severity"];
        if (!output.is_null() && !output.is_object())
            || (!severity.is_null() && !severity.is_object())
        {
            return Err("output and severity must be mappings".into());
        }
        let default = string(severity, "default")?.to_owned();
        let revive = config["linters"]["settings"]["revive"]["severity"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("warning")
            .to_owned();
        let revive_levels = config["linters"]["settings"]["revive"]["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                Some((
                    r["name"].as_str()?.to_owned(),
                    r["severity"].as_str().filter(|s| !s.is_empty())?.to_owned(),
                ))
            })
            .collect();
        let mut rules = Vec::new();
        if let Some(entries) = severity.get("rules") {
            for entry in entries.as_array().ok_or("severity.rules must be a list")? {
                rules.push(Severity::parse(entry)?);
            }
            if !rules.is_empty() && default.is_empty() {
                return Err("severity.rules requires severity.default".into());
            }
        }
        let mut order = strings(output, "sort-order")?;
        for (index, key) in order.iter().enumerate() {
            if !matches!(key.as_str(), "file" | "linter" | "severity")
                || order[..index].contains(key)
            {
                return Err(format!(
                    "invalid or duplicate output.sort-order key {key:?}"
                ));
            }
        }
        if order.is_empty() {
            order = vec!["linter".into(), "file".into()];
        }
        let absolute = match string(output, "path-mode")? {
            "" => false,
            "abs" => true,
            _ => return Err("output.path-mode must be empty or abs".into()),
        };
        let prefix = PathBuf::from(string(output, "path-prefix")?);
        let mut warnings = Vec::new();
        let mut json = None;
        if let Some(formats) = output.get("formats") {
            for (format, spec) in formats
                .as_object()
                .ok_or("output.formats must be a mapping")?
            {
                if !spec.is_null() && !spec.is_object() {
                    return Err(format!("output.formats.{format} must be a mapping"));
                }
                let dest = match string(spec, "path")? {
                    "" => "stdout",
                    d => d,
                };
                match (format.as_str(), dest) {
                    ("json", "stdout" | "stderr") => json = Some(dest.to_owned()),
                    ("text", "stdout") => (),
                    _ => warnings.push(format!(
                        "unsupported output.formats.{format} destination {dest:?}, skipping"
                    )),
                }
            }
        }
        Ok(Self {
            default,
            revive,
            revive_levels,
            rules,
            order,
            absolute,
            prefix,
            json,
            warnings,
        })
    }

    pub fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }

    fn severity(&self, issue: &Issue<'_>) -> &str {
        let level = self
            .rules
            .iter()
            .find(|r| r.matches(issue))
            .map_or(self.default.as_str(), |r| r.level.as_str());
        match level {
            "" | "@linter" if issue.linter == "revive" => self
                .revive_levels
                .get(revive_rule(&issue.code))
                .unwrap_or(&self.revive),
            "" | "@linter" if issue.linter == "gosec" => {
                crate::gosec::severity(&issue.code, &issue.message)
            }
            "@linter" => "",
            level => level,
        }
    }

    pub fn sort(&self, issues: &mut [Issue<'_>]) {
        fn rank(level: &str) -> (Option<usize>, &str) {
            (
                ["low", "medium", "high", "warning", "error"]
                    .iter()
                    .position(|&s| s == level),
                level,
            )
        }
        issues.sort_by(|a, b| {
            for key in &self.order {
                let order = match key.as_str() {
                    "linter" => a.linter.cmp(b.linter),
                    "severity" => rank(self.severity(a)).cmp(&rank(self.severity(b))),
                    _ => (&a.relative, a.line, a.column).cmp(&(&b.relative, b.line, b.column)),
                };
                if !order.is_eq() {
                    return order;
                }
            }
            std::cmp::Ordering::Equal
        });
    }

    pub fn display_path(&self, path: &Path) -> PathBuf {
        if self.absolute {
            std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
        } else {
            self.prefix.join(path)
        }
    }

    pub fn issue_path(&self, issue: &Issue<'_>) -> PathBuf {
        self.display_path(if self.absolute || issue.relative.is_empty() {
            issue.path
        } else {
            Path::new(&issue.relative)
        })
    }

    fn json_report(&self, issues: &[Issue<'_>]) -> Value {
        let rows: Vec<_> = issues.iter().map(|i| {
            json!({
                "FromLinter": i.linter,
                "Text": issue_text(i.linter, &i.code, &i.message),
                "Severity": self.severity(i),
                "SourceLines": [if i.code == "G101" { "[redacted]" } else { &i.source }],
                "Pos": {"Filename": self.issue_path(i).to_string_lossy(), "Line": i.line, "Column": i.column},
                "ExpectNoLint": i.expected_nolint.is_some(),
                "ExpectedNoLintLinter": i.expected_nolint.as_deref().unwrap_or_default()
            })
        }).collect();
        json!({"Issues":rows, "Report":{}})
    }

    pub fn print_json(&self, issues: &[Issue<'_>]) -> bool {
        let Some(dest) = self.json.as_deref() else {
            return false;
        };
        let report = self.json_report(issues);
        if dest == "stderr" {
            eprintln!("{report}")
        } else {
            println!("{report}")
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(linter: &'static str) -> Issue<'static> {
        Issue {
            path: Path::new("pkg/x.go"),
            expected_nolint: None,
            relative: "pkg/x.go".into(),
            line: 3,
            column: 2,
            code: "TEST".into(),
            linter,
            message: "bad".into(),
            source: "call()".into(),
        }
    }

    #[test]
    fn literal_policy_does_not_echo_the_flagged_source_line() {
        let reporting = Reporting::parse(&json!({})).unwrap();
        let mut finding = issue("gosec");
        finding.code = "G101".into();
        finding.source = "var token = \"placeholder\"".into();
        let report = reporting.json_report(&[finding]);
        assert_eq!(report["Issues"][0]["SourceLines"], json!(["[redacted]"]));
        assert!(!report.to_string().contains("placeholder"));
    }

    #[test]
    fn severity_rules_use_relative_paths_and_first_match() {
        let r = Reporting::parse(&json!({
            "severity":{"default":"error","rules":[
                {"path":"^pkg/","source":"call","linters":["unused"],"severity":"low"},
                {"path-except":"test","text":"^TEST: bad","severity":"high"}
            ]}, "output":{"path-prefix":"src","sort-order":["severity","file"],"formats":{"json":{"path":"stdout"}}}
        })).unwrap();
        let mut issues = [issue("govet"), issue("unused")];
        r.sort(&mut issues);
        assert_eq!(issues[0].linter, "unused");
        let report = r.json_report(&issues);
        assert_eq!(report["Issues"][0]["Pos"]["Filename"], "src/pkg/x.go");
        assert_eq!(report["Issues"][1]["Severity"], "high");
        assert_eq!(report["Issues"][0]["SourceLines"][0], "call()");
        assert_eq!(
            Reporting::parse(&json!({"severity":{"default":"@linter"}}))
                .unwrap()
                .severity(&issue("revive")),
            "warning"
        );
    }

    #[test]
    fn unsupported_destinations_do_not_write_files() {
        let r = Reporting::parse(&json!({"output":{"path-mode":"abs","path-prefix":"ignored",
            "formats":{"json":{"path":"report.json"},"html":{"path":"stdout"}}}}))
        .unwrap();
        assert_eq!(r.warnings().len(), 2);
        assert!(!r.print_json(&[]));
        assert!(r.display_path(Path::new("x.go")).is_absolute());
        assert!(Reporting::parse(&json!({"output":{"sort-order":["file","file"]}})).is_err());
        assert!(
            Reporting::parse(&json!({"severity":{"rules":[{"text":"bad","severity":"high"}]}}))
                .is_err()
        );
    }
}
