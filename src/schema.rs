//! Offline configuration decoding and validation against upstream's pinned schemas.
use serde_json::{Map, Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use yaml_rust2::{Yaml, YamlLoader};

pub fn discover(first: &Path) -> Option<PathBuf> {
    let path = if first.ends_with("...") {
        first.parent().unwrap_or(Path::new("."))
    } else {
        first
    };
    let abs = std::path::absolute(path).ok()?;
    let start = if abs.is_dir() { &abs } else { abs.parent()? };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for dir in std::iter::once(Path::new("."))
        .chain(start.ancestors())
        .chain(home.as_deref())
    {
        for name in [
            ".golangci.json",
            ".golangci.toml",
            ".golangci.yaml",
            ".golangci.yml",
        ] {
            let p = dir.join(name);
            if p.is_file() {
                return std::path::absolute(p).ok();
            }
        }
    }
    None
}

fn decode(y: Yaml) -> Result<Value, String> {
    Ok(match y {
        Yaml::Integer(v) => v.into(),
        Yaml::Boolean(v) => v.into(),
        Yaml::String(s) => s.into(),
        Yaml::Real(s) => serde_json::Number::from_f64(s.parse().map_err(|_| "invalid number")?)
            .ok_or("invalid number")?
            .into(),
        Yaml::Null => Value::Null,
        Yaml::Array(a) => Value::Array(a.into_iter().map(decode).collect::<Result<_, _>>()?),
        Yaml::Hash(h) => {
            let mut map = Map::new();
            for (k, v) in h {
                let name = k.into_string().ok_or("expected a string key")?;
                let value = decode(v)?;
                if name == "<<" {
                    let sources = if let Value::Array(arr) = value {
                        arr
                    } else {
                        vec![value]
                    };
                    for source in sources {
                        let Value::Object(m) = source else {
                            return Err("invalid YAML merge".into());
                        };
                        for (k, v) in m {
                            map.entry(k).or_insert(v);
                        }
                    }
                } else {
                    map.insert(name, value);
                }
            }
            Value::Object(map)
        }
        _ => return Err("invalid YAML value".into()),
    })
}

pub fn read(path: &Path, runtime: bool) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut cfg: Value = match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "toml" => toml::from_str(&text).map_err(|e| e.to_string())?,
        "yml" | "yaml" | "json" | "" => {
            let mut docs = YamlLoader::load_from_str(&text).map_err(|e| e.to_string())?;
            if docs.len() != 1 {
                return Err("expected one YAML document".into());
            }
            decode(docs.pop().unwrap())?
        }
        _ => return Err("expected YAML, JSON or TOML configuration".into()),
    };
    // The upstream runner folds misspell options. Its schema verifier does not.
    if runtime {
        for p in ["/linters/settings/misspell", "/linters-settings/misspell"] {
            if let Some(settings) = cfg.pointer_mut(p) {
                if let Some(Value::String(locale)) = settings.get_mut("locale") {
                    locale.make_ascii_uppercase();
                    if locale == "GB" {
                        *locale = "UK".into();
                    }
                }
                if let Some(Value::String(mode)) = settings.get_mut("mode") {
                    mode.make_ascii_lowercase();
                }
            }
        }
    }
    let schema = match cfg.get("version") {
        Some(Value::String(v)) if v == "2" => include_str!("../schemas/v2.json"),
        None if cfg.as_object().is_some_and(|obj| !obj.is_empty()) => {
            include_str!("../schemas/v1.json")
        }
        _ => return Err("expected version: \"2\" or a legacy v1 config without version".into()),
    };
    let schema: Value = serde_json::from_str(schema).map_err(|e| e.to_string())?;
    let validator = jsonschema::validator_for(&schema).map_err(|e| e.to_string())?;
    if let Err(e) = validator.validate(&cfg) {
        return Err(format!("{}: {e}", e.instance_path()));
    }
    Ok(cfg)
}

// Translate legacy keys in memory. Never rewrite configuration on disk.
pub fn upgrade(cfg: &mut Value, warnings: &mut Vec<String>) {
    if cfg.get("version").is_some() {
        return;
    }
    let mut linters = cfg["linters"].clone();
    if linters.is_null() {
        linters = json!({})
    }
    if linters["disable-all"] == true {
        linters["default"] = "none".into()
    }
    if linters["enable-all"] == true {
        linters["default"] = "all".into()
    }
    if linters["fast"] == true || linters.get("presets").is_some() {
        warnings.push("v1 linters.fast / linters.presets".into())
    }
    linters["settings"] = cfg["linters-settings"].clone();
    if let Some(settings) = linters["settings"].as_object_mut() {
        for name in ["gofmt", "goimports", "gofumpt"] {
            let Some(mut options) = settings.remove(name) else {
                continue;
            };
            if name == "goimports" {
                let Some(prefixes) = options["local-prefixes"].as_str().filter(|s| !s.is_empty())
                else {
                    continue;
                };
                // Upstream migrate splits literally, including spaces and trailing commas.
                options["local-prefixes"] = prefixes.split(',').collect::<Vec<_>>().into();
            }
            cfg["formatters"]["settings"][name] = options;
        }
    }
    let mut exclusions = json!({});
    if let Some(issues) = cfg["issues"].as_object() {
        let mut paths = vec![];
        for key in ["exclude-dirs", "exclude-files"] {
            if let Some(a) = issues.get(key).and_then(Value::as_array) {
                paths.extend(a.to_owned())
            }
        }
        if !paths.is_empty() {
            exclusions["paths"] = paths.into()
        }
        if let Some(rules) = issues.get("exclude-rules") {
            exclusions["rules"] = rules.clone()
        }
        if let Some(mode) = issues.get("exclude-generated") {
            exclusions["generated"] = mode.clone()
        }
        for key in [
            "exclude",
            "exclude-use-default",
            "exclude-case-sensitive",
            "include",
            "exclude-dirs-use-default",
        ] {
            if issues.contains_key(key) {
                warnings.push(format!("v1 issues.{key}"))
            }
        }
    }
    linters["exclusions"] = exclusions;
    cfg["linters"] = linters;
    if let Some(output) = cfg.get_mut("output").and_then(Value::as_object_mut) {
        if let Some(formats) = output.remove("formats") {
            let mut mapped = Map::new();
            if let Some(formats) = formats.as_array() {
                for format in formats {
                    let name = format["format"].as_str().unwrap_or("text");
                    let name = match name {
                        "line-number" | "colored-line-number" => "text",
                        "colored-tab" => "tab",
                        value => value,
                    };
                    let path = format["path"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("stdout");
                    mapped.insert(name.into(), json!({"path":path}));
                }
            }
            output.insert("formats".into(), mapped.into());
        }
        for name in output.keys() {
            if !matches!(
                name.as_str(),
                "formats" | "sort-order" | "path-prefix" | "show-stats"
            ) {
                warnings.push(format!("v1 output.{name}"))
            }
        }
    }
    if let Some(severity) = cfg.get_mut("severity").and_then(Value::as_object_mut) {
        if let Some(level) = severity.remove("default-severity") {
            severity.insert("default".into(), level);
        }
        if severity.remove("case-sensitive").is_some() {
            warnings.push("v1 severity.case-sensitive".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_formatter_options_move_separately_from_linter_options() {
        let mut cfg = json!({"linters-settings":{
            "goimports":{"local-prefixes":"a.org/team, b.org/team,c.io,"},
            "gofumpt":{"extra-rules":true,"module-path":"mylib/core"},
            "gofmt":{"simplify":false,"rewrite-rules":[{"pattern":"interface{}","replacement":"any"}]},
            "errcheck":{"check-blank":true}
        }});
        let mut warnings = vec![];
        upgrade(&mut cfg, &mut warnings);
        assert!(warnings.is_empty());
        assert_eq!(
            cfg["linters"]["settings"],
            json!({"errcheck":{"check-blank":true}})
        );
        assert_eq!(
            cfg["formatters"]["settings"],
            json!({
                "goimports":{"local-prefixes":["a.org/team"," b.org/team","c.io",""]},
                "gofumpt":{"extra-rules":true,"module-path":"mylib/core"},
                "gofmt":{"simplify":false,"rewrite-rules":[{"pattern":"interface{}","replacement":"any"}]}
            })
        );
        let mut empty = json!({"linters-settings":{"goimports":{"local-prefixes":""}}});
        upgrade(&mut empty, &mut warnings);
        assert!(empty["formatters"]["settings"]["goimports"].is_null());
    }
}
