use serde_json::Value;
use std::collections::BTreeSet;

use crate::staticcheck::CHECKS as STATICCHECK;
// The first group comes from rasp-go, the second from our additional passes.
const GOVET: &[&str] = &[
    "appends",
    "assign",
    "atomic",
    "bools",
    "buildtag",
    "defers",
    "directive",
    "nilfunc",
    "stdmethods",
    "structtag",
    "tests",
    "unreachable",
    "unusedresult",
    "composites",
    "lostcancel",
    "printf",
    "sigchanyzer",
    "inline",
];
#[derive(Clone, Debug, Default)]
pub struct Settings {
    disabled: BTreeSet<String>,
    warnings: BTreeSet<String>,
}

impl Settings {
    pub fn parse(value: &Value) -> Result<Self, String> {
        if !value.is_null() && !value.is_object() {
            return Err("linters.settings must be an object".into());
        }
        let mut cfg = Self::default();
        cfg.staticcheck(&value["staticcheck"])?;
        cfg.govet(&value["govet"])?;
        cfg.keys(
            &value["cyclop"],
            "cyclop",
            &["max-complexity", "package-average"],
        )?;
        cfg.keys(&value["nakedret"], "nakedret", &["max-func-lines"])?;
        cfg.keys(&value["dogsled"], "dogsled", &["max-blank-identifiers"])?;
        cfg.keys(&value["gocyclo"], "gocyclo", &["min-complexity"])?;
        cfg.keys(
            &value["whitespace"],
            "whitespace",
            &["multi-if", "multi-func"],
        )?;
        for (name, keys) in [
            ("ineffassign", &["check-escaping-errors"][..]),
            (
                "unused",
                &[
                    "field-writes-are-uses",
                    "post-statements-are-reads",
                    "exported-fields-are-used",
                    "parameters-are-used",
                    "local-variables-are-used",
                    "generated-is-used",
                ],
            ),
        ] {
            cfg.keys(&value[name], name, keys)?;
            for key in keys {
                flag(&value[name], name, key)?;
            }
        }
        cfg.revive(&value["revive"])?;
        cfg.warnings
            .extend(crate::revive::warnings(&value["revive"]));
        Ok(cfg)
    }

    pub fn allows(&self, code: &str) -> bool {
        !self
            .disabled
            .contains(code.strip_suffix("(related information)").unwrap_or(code))
    }

    pub fn warnings(&self) -> Vec<String> {
        self.warnings.iter().cloned().collect()
    }

    fn unsupported(&mut self, option: &str) {
        self.warnings
            .insert(format!("unsupported linters.settings.{option} (ignored)"));
    }

    fn keys(&mut self, v: &Value, path: &str, known: &[&str]) -> Result<(), String> {
        if !v.is_null() {
            let obj = v
                .as_object()
                .ok_or_else(|| format!("linters.settings.{path} must be an object"))?;
            for key in obj.keys().filter(|k| !known.contains(&k.as_str())) {
                self.unsupported(&format!("{path}.{key}"));
            }
        }
        Ok(())
    }

    fn staticcheck(&mut self, v: &Value) -> Result<(), String> {
        self.keys(v, "staticcheck", &["checks"])?;
        if v["checks"].is_null() {
            return Ok(());
        }
        // An explicit list starts empty. Each matching selector overrides earlier ones.
        self.disabled
            .extend(STATICCHECK.iter().map(|s| s.to_string()));
        for check in strings(&v["checks"], "staticcheck.checks")? {
            let selector = check.strip_prefix('-').unwrap_or(check);
            let mut matched = false;
            for &code in STATICCHECK {
                if matches_check(selector, code) {
                    matched = true;
                    if check.starts_with('-') {
                        self.disabled.insert(code.into());
                    } else {
                        self.disabled.remove(code);
                    }
                }
            }
            if !matched {
                self.unsupported(&format!("staticcheck.checks entry '{check}'"));
            }
        }
        Ok(())
    }

    fn govet(&mut self, v: &Value) -> Result<(), String> {
        self.keys(
            v,
            "govet",
            &["enable", "disable", "enable-all", "disable-all"],
        )?;
        let all = flag(v, "govet", "enable-all")?;
        let none = flag(v, "govet", "disable-all")?;
        let enable = strings(&v["enable"], "govet.enable")?;
        let disable = strings(&v["disable"], "govet.disable")?;
        if all && (none || !enable.is_empty()) {
            return Err("govet.enable-all cannot be combined with disable-all or enable".into());
        }
        if none && !disable.is_empty() {
            return Err("govet.disable-all cannot be combined with disable".into());
        }
        for (key, names) in [("enable", &enable), ("disable", &disable)] {
            for name in names.iter().filter(|name| !GOVET.contains(name)) {
                self.unsupported(&format!("govet.{key} entry '{name}'"));
            }
        }
        // All currently implemented analyzers are in golangci-lint's default set.
        for name in GOVET {
            if !enable.contains(name) && (none || disable.contains(name)) {
                self.disabled.insert(format!("VET.{name}"));
            }
        }
        Ok(())
    }

    fn revive(&mut self, v: &Value) -> Result<(), String> {
        if !v.is_null() && !v.is_object() {
            return Err("linters.settings.revive must be an object".into());
        }
        let all = flag(v, "revive", "enable-all-rules")?;
        let defaults = flag(v, "revive", "enable-default-rules")?;
        if flag(v, "revive", "disable-all-rules")? && (all || defaults) {
            return Err("revive.disable-all-rules conflicts with an enabled rule set".into());
        }
        if all {
            self.unsupported("revive.enable-all-rules includes upstream-only rules");
        }
        for (i, rule) in list(&v["rules"], "revive.rules")?.iter().enumerate() {
            let path = format!("revive.rules[{i}]");
            if rule["name"].as_str().is_none_or(str::is_empty) {
                return Err(format!("{path}.name must be a nonempty string"));
            }
            flag(rule, &path, "disabled")?;
        }
        if let Some(c) = v.get("confidence")
            && c.as_f64().is_none_or(|x| !(0.0..=1.0).contains(&x))
        {
            return Err("revive.confidence must be between 0 and 1".into());
        }
        Ok(())
    }
}

fn matches_check(selector: &str, code: &str) -> bool {
    if matches!(selector, "all" | "*") || selector == code {
        return true;
    }
    let Some(prefix) = selector.strip_suffix('*') else {
        return false;
    };
    // S* selects the simple checks only, whereas SA5* is a numeric prefix.
    if prefix.contains(|c: char| c.is_ascii_digit()) {
        code.starts_with(prefix)
    } else {
        prefix == code.trim_end_matches(|c: char| c.is_ascii_digit())
    }
}

fn flag(v: &Value, path: &str, key: &str) -> Result<bool, String> {
    match v.get(key) {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("{path}.{key} must be a boolean")),
    }
}

fn list<'a>(v: &'a Value, path: &str) -> Result<&'a [Value], String> {
    match v {
        Value::Null => Ok(&[]),
        Value::Array(items) => Ok(items),
        _ => Err(format!("{path} must be a list")),
    }
}

fn strings<'a>(v: &'a Value, path: &str) -> Result<Vec<&'a str>, String> {
    list(v, path)?
        .iter()
        .map(|item| {
            item.as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("{path} must contain nonempty strings"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_and_other_linters_are_untouched() {
        for value in [
            Value::Null,
            json!({}),
            json!({"errcheck":{"check-blank":true}}),
        ] {
            let cfg = Settings::parse(&value).unwrap();
            for code in ["SA5008", "QF1012", "VET.printf", "STYLE001", "GIN001"] {
                assert!(cfg.allows(code));
            }
            assert!(cfg.warnings().is_empty());
        }
    }

    #[test]
    fn staticcheck_patterns_are_ordered_and_categories_are_exact() {
        let cfg = Settings::parse(
            &json!({"staticcheck":{"checks":["*", "-S*", "-SA5*", "SA5008", "-QF*"]}}),
        )
        .unwrap();
        assert!(cfg.allows("SA1029"));
        assert!(cfg.allows("SA5008"));
        assert!(!cfg.allows("SA5001"));
        assert!(!cfg.allows("QF1012"));
        assert!(cfg.allows("STYLE002"));
        let only = Settings::parse(&json!({"staticcheck":{"checks":["SA5008"]}})).unwrap();
        assert!(!only.allows("SA1029"));
        assert!(only.allows("SA5008"));
    }

    #[test]
    fn govet_filters_both_native_and_rasp_analyzers() {
        let cfg =
            Settings::parse(&json!({"govet":{"disable-all":true,"enable":["printf","assign"]}}))
                .unwrap();
        assert!(cfg.allows("VET.printf") && cfg.allows("VET.assign"));
        assert!(!cfg.allows("VET.structtag") && !cfg.allows("VET.composites"));
        let cfg = Settings::parse(&json!({"govet":{"enable-all":true,"disable":["lostcancel"]}}))
            .unwrap();
        assert!(!cfg.allows("VET.lostcancel"));
        assert!(cfg.allows("VET.tests"));
    }

    fn style_rules(v: Value) -> Vec<&'static str> {
        let files=[(std::path::Path::new("main.go"),crate::File::parse("package p\nfunc f(n int){n += 1; for i, _ := range a {println(i)};_ = errors.New(\"bad.\")}").unwrap())];
        let mut output = [vec![]];
        crate::revive::check_package(&files, &mut output, &v);
        output[0]
            .iter()
            .map(|f| f.code)
            .filter(|s| s.starts_with("STYLE"))
            .collect()
    }
    #[test]
    fn revive_explicit_rules_override_the_selected_base() {
        assert_eq!(
            style_rules(json!({"rules":[{"name":"range"}]})),
            ["STYLE002"]
        );
        for base in ["enable-all-rules", "enable-default-rules"] {
            assert_eq!(
                style_rules(
                    json!({(base):true,"rules":[{"name":"error-strings","disabled":true}]})
                ),
                ["STYLE001", "STYLE002"]
            );
        }
        assert!(style_rules(json!({"disable-all-rules":true})).is_empty());
    }

    #[test]
    fn explicit_empty_and_negative_only_checks_do_not_implicitly_enable_all() {
        for checks in [json!([]), json!(["-SA5008"])] {
            let cfg = Settings::parse(&json!({"staticcheck":{"checks":checks}})).unwrap();
            assert!(!cfg.allows("SA1029") && !cfg.allows("QF1012"));
            assert!(cfg.allows("VET.printf") && cfg.allows("STYLE002"));
        }
    }

    #[test]
    fn revive_confidence_uses_the_failure_threshold_after_rule_selection() {
        assert_eq!(
            style_rules(json!({"enable-default-rules":true,"confidence":0.9})),
            ["STYLE002"]
        );
        assert_eq!(
            style_rules(json!({"disable-all-rules":true,"rules":[{"name":"error-strings"}]})),
            ["STYLE003"]
        );
    }

    #[test]
    fn warn_about_unsupported_options_and_reject_malformed_values() {
        let cfg = Settings::parse(&json!({
            "staticcheck":{"checks":["all","-ST1000"],"initialisms":["URL"]},
            "govet":{"enable":["shadow"],"settings":{"printf":{"funcs":["mylog"]}}},
            "revive":{"rules":[{"name":"nonexistent-rule"},{"name":"range","arguments":[true]}]}
        }))
        .unwrap();
        let warnings = cfg.warnings().join("\n");
        for name in [
            "ST1000",
            "initialisms",
            "shadow",
            "govet.settings",
            "nonexistent-rule",
            "arguments",
        ] {
            assert!(warnings.contains(name), "{warnings}");
        }
        for value in [
            json!({"govet":{"enable-all":true,"disable-all":true}}),
            json!({"govet":{"disable-all":true,"disable":["printf"]}}),
            json!({"revive":{"rules":[{"disabled":false}]}}),
            json!({"staticcheck":{"checks":"all"}}),
        ] {
            assert!(Settings::parse(&value).is_err());
        }
    }
}
