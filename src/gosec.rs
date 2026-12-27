//! Unchecked errors and permission masks. G104 shares call resolution with errcheck.
use crate::{File, Finding};
use serde_json::Value;

pub const RULES: &[&str] = &["G104", "G301", "G302", "G306", "G307"];
pub fn severity(code: &str) -> &'static str {
    if code == "G104" { "low" } else { "medium" }
}
fn list(s: &Value) -> impl Iterator<Item = &str> + Clone {
    s.as_array().into_iter().flatten().filter_map(Value::as_str)
}

pub fn warnings(settings: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if settings["concurrency"].as_u64().is_some_and(|n| n > 0) {
        out.push("linters.settings.gosec.concurrency (Gurf uses run.concurrency)".into());
    }
    if list(&settings["includes"]).next().is_none() {
        out.push(format!(
            "gosec uses the native subset {}. Set includes explicitly to run in strict mode",
            RULES.join(", ")
        ));
    }
    for id in list(&settings["includes"]).filter(|id| !RULES.contains(id)) {
        out.push(format!(
            "unsupported linters.settings.gosec.includes entry '{id}'"
        ));
    }
    for (k, v) in settings["config"].as_object().into_iter().flatten() {
        let code = k.to_ascii_uppercase();
        if k == "global" && v.is_object() {
            for opt in v.as_object().into_iter().flat_map(|o| o.keys()) {
                if !matches!(opt.as_str(), "audit" | "nosec") {
                    out.push(format!(
                        "unsupported linters.settings.gosec.config.global.{opt}"
                    ));
                }
            }
            continue;
        }
        let supported = match code.as_str() {
            "G104" => v.as_object().is_some_and(|m| {
                m.values().all(|names| {
                    names
                        .as_array()
                        .is_some_and(|a| a.iter().all(Value::is_string))
                })
            }),
            id => RULES.contains(&id) && configured_mode(v).is_some(),
        };
        if !supported {
            out.push(format!("unsupported linters.settings.gosec.config.{k}"));
        }
    }
    out
}

pub fn enabled(settings: &Value, code: &str) -> bool {
    // All five rules have high confidence upstream.
    let mut included = list(&settings["includes"]);
    let severity_ok = match settings["severity"].as_str() {
        Some("high") => false,
        Some("medium") => severity(code) != "low",
        _ => true,
    };
    severity_ok
        && (included.clone().next().is_none() || included.any(|id| id == code))
        && !list(&settings["excludes"]).any(|id| id == code)
}
fn option(s: &Value, key: &str) -> bool {
    let v = &s["config"]["global"][key];
    v == true || matches!(v.as_str(), Some("true" | "enabled" | "1"))
}
pub fn audit(settings: &Value) -> bool {
    option(settings, "audit")
}

fn rule<'a>(s: &'a Value, id: &str) -> &'a Value {
    s["config"]
        .get(id)
        .or_else(|| s["config"].get(id.to_ascii_lowercase()))
        .unwrap_or(&Value::Null)
}

fn suppressed(f: &File<'_>, at: usize, code: &str, s: &Value) -> bool {
    if option(s, "nosec") {
        return false;
    }
    let pos = f.tokens[at].start;
    let line = f.src[..pos].rfind('\n').map_or(0, |i| i + 1);
    let end = pos + f.src[pos..].find('\n').unwrap_or(f.src.len() - pos);
    let prev = f.src[..line]
        .trim_end_matches(['\n', '\r'])
        .lines()
        .next_back()
        .unwrap_or("");
    let leading = if prev.trim_start().starts_with("//") {
        prev
    } else {
        ""
    };
    let inline = &f.src[line..end];
    for (text, base) in [(inline, Some(line)), (leading, None)] {
        for (offset, _) in text.match_indices("#nosec") {
            let prefix = &text[..offset];
            if !prefix.contains("//") && !prefix.contains("/*") {
                continue;
            }
            if let Some(start) = base {
                let idx = f.tokens.partition_point(|t| t.start <= start + offset);
                if idx > 0 && f.tokens[idx - 1].start + f.text(idx - 1).len() > start + offset {
                    continue;
                }
            }
            let mut ids = text[offset + 6..].split_whitespace().take_while(|id| {
                id.len() == 4 && id.starts_with('G') && id[1..].bytes().all(|b| b.is_ascii_digit())
            });
            if ids.clone().next().is_none() || ids.any(|id| id == code) {
                return true;
            }
        }
    }
    false
}

pub fn unchecked(
    f: &File<'_>,
    out: &mut Vec<Finding>,
    settings: &Value,
    at: usize,
    start: usize,
    open: usize,
    full: &str,
) {
    if open >= start + 3 && f.text(open - 2) == "." {
        let name = f.text(open - 1);
        let owner = if let Some((ty, _)) = full.rsplit_once('.')
            && ty.starts_with('(')
        {
            ty.trim_matches(['(', ')', '*'])
        } else {
            f.text(open - 3)
        };
        if matches!(
            (owner, name),
            (
                "fmt",
                "Print" | "Printf" | "Println" | "Fprint" | "Fprintf" | "Fprintln"
            ) | (
                "strings.Builder" | "bytes.Buffer",
                "Write" | "WriteByte" | "WriteRune" | "WriteString"
            ) | ("io.PipeWriter", "CloseWithError")
                | ("hash.Hash", "Write")
                | ("os", "Unsetenv")
                | ("rand", "Read")
        ) || list(&rule(settings, "G104")[owner]).any(|v| v == name)
        {
            return;
        }
    }
    if !suppressed(f, at, "G104", settings) {
        out.push(f.finding(at, "G104", "Errors unhandled"));
    }
}

fn parse_mode(raw: &str) -> Option<u32> {
    u32::try_from(crate::goconst::integer(raw)?).ok()
}

fn configured_mode(v: &Value) -> Option<u32> {
    v.as_str()
        .and_then(parse_mode)
        .or_else(|| u32::try_from(v.as_u64()?).ok())
}

pub fn permissions(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    if !RULES[1..].iter().any(|id| enabled(settings, id)) {
        return;
    }
    let os = f.import("os", "os");
    let ioutil = f.import("io/ioutil", "ioutil");
    if os.is_none() && ioutil.is_none() {
        return;
    }
    let mut function = 0;
    for (i, t) in f.tokens.iter().enumerate() {
        if t.text == "func" {
            function = i;
        }
        if f.text(i + 1) != "." || f.text(i + 3) != "(" {
            continue;
        }
        let name = f.text(i + 2);
        let (code, kind, default) = match name {
            "Mkdir" | "MkdirAll" if Some(t.text) == os => ("G301", "directory", 0o750),
            "OpenFile" | "Chmod" if Some(t.text) == os => ("G302", "file", 0o600),
            "WriteFile" if Some(t.text) == os || Some(t.text) == ioutil => {
                ("G306", "WriteFile", 0o600)
            }
            "Create" if Some(t.text) == os => ("G307", "file", 0o666),
            _ => continue,
        };
        if !enabled(settings, code)
            || (function..i).any(|n| f.text(n) == t.text && f.text(n + 1) == ":=")
        {
            continue;
        }
        let max = configured_mode(rule(settings, code)).unwrap_or(default);
        let actual = if code == "G307" {
            0o666
        } else if let Some(&(a, b)) = crate::gocritic::arguments(f, i + 3).last() {
            let (lit, last) = crate::goconst::number(f, a);
            if last == b
                && let Some(mode) = parse_mode(lit)
            {
                mode
            } else if b == a + 2
                && Some(f.text(a)) == os
                && f.text(a + 1) == "."
                && f.text(b) == "ModePerm"
            {
                0o777
            } else {
                continue;
            }
        } else {
            continue;
        };
        if (actual & !max) != 0 && !suppressed(f, i, code, settings) {
            let tail = if code == "G307" {
                " but os.Create used with default permissions 0666"
            } else {
                ""
            };
            out.push(f.finding(
                i,
                code,
                format!("Expect {kind} permissions to be 0{max:o} or less{tail}"),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn permission_masks_compare_bits_and_respect_scoped_directives() {
        let f = File::parse(
            r#"package demo
import "os"
func F(path string) {
    os.Mkdir(path, 0o701)
    os.Mkdir(path, 0750)
    os.WriteFile(path,nil,0644) // #nosec G306
    os.WriteFile(path,nil,0644) // #nosec G302
    os.Chmod(path, 0x180)
}"#,
        )
        .unwrap();
        let mut out = vec![];
        permissions(&f, &mut out, &json!({}));
        assert_eq!(
            out.iter().map(|d| (d.line, d.code)).collect::<Vec<_>>(),
            [(4, "G301"), (7, "G306")]
        );
    }

    #[test]
    fn selection_and_severity() {
        let s = json!({"includes":["G104","G301","G306"],"excludes":["G306"],"severity":"medium"});
        assert!(
            !enabled(&s, "G104")
                && enabled(&s, "G301")
                && !enabled(&s, "G306")
                && !enabled(&s, "G302")
        );
        assert!(warnings(&s).is_empty());
        assert!(!warnings(&Value::Null).is_empty());
        assert!(!warnings(&json!({"includes":["G999"]})).is_empty());
        let settings = json!({"includes":["G104","G301"],"concurrency":1,
            "config":{"G301":{"mode":"0700"},"G104":{"os":"ReadFile"}}});
        assert_eq!(warnings(&settings).len(), 3);
    }
}
