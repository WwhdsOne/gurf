//! Native source policy checks. G104 shares call resolution with errcheck.
use crate::{File, Finding};
use serde_json::Value;

mod archive;
mod callbacks;
mod calls;
mod config;
mod flow;
mod http_policy;
mod inputs;
mod literals;
mod messages;
mod policy;
mod values;
mod walk;
pub(crate) use values::conversion;

pub const RULES: &[&str] = &[
    "G101", "G102", "G103", "G104", "G106", "G107", "G108", "G109", "G110", "G111", "G112", "G113",
    "G114", "G115", "G116", "G117", "G118", "G119", "G120", "G121", "G122", "G123", "G124", "G201",
    "G202", "G203", "G204", "G301", "G302", "G303", "G304", "G305", "G306", "G307", "G401", "G402",
    "G403", "G404", "G405", "G406", "G408", "G501", "G502", "G503", "G504", "G505", "G506", "G507",
    "G601", "G602", "G701", "G702", "G703", "G704", "G705", "G706", "G707", "G708", "G709", "G710",
];
const MASKS: &[&str] = &["G301", "G302", "G306", "G307"];
const PENDING: &[&str] = &["G407"];

pub fn severity(code: &str, message: &str) -> &'static str {
    match code {
        "G103" | "G104" | "G602" | "G706" => "low",
        "G101" | "G108" | "G109" | "G113" | "G115" | "G116" | "G119" | "G121" | "G122" | "G123"
        | "G404" | "G408" | "G701" | "G702" | "G703" | "G704" | "G707" | "G708" | "G709" => "high",
        "G402" if !matches!(message, config::PREFER | config::MAY_PREFER) => "high",
        "G118" if message != flow::CANCEL => "high",
        _ => "medium",
    }
}

fn confidence(code: &str, message: &str) -> &'static str {
    match code {
        "G101" | "G112" | "G203" => "low",
        "G107" | "G109" | "G110" | "G111" | "G115" | "G116" | "G117" | "G122" | "G404" | "G601" => {
            "medium"
        }
        "G118" if message == flow::BACKGROUND => "medium",
        "G118" if message == flow::LOOP => "low",
        "G119" if message == calls::HEADER => "medium",
        "G402" if matches!(message, config::MAY_SKIP | config::MAY_PREFER) => "low",
        _ => "high",
    }
}

fn meets(value: &str, minimum: &Value) -> bool {
    match minimum.as_str() {
        Some("high") => value == "high",
        Some("medium") => value != "low",
        _ => true,
    }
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
        let pending = PENDING
            .iter()
            .copied()
            .filter(|id| !list(&settings["excludes"]).any(|excluded| excluded == *id))
            .collect::<Vec<_>>();
        if !pending.is_empty() {
            out.push(format!("gosec has no native checks for {}. Select rules with includes or excludes before using strict mode", pending.join(", ")));
        }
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
            "G101" => v.as_object().is_some_and(|m| {
                m.iter().all(|(key, value)| match key.as_str() {
                    "pattern" => value.as_str().is_some_and(|s| regex::Regex::new(s).is_ok()),
                    "ignore_entropy" => value.is_boolean(),
                    "entropy_threshold" | "per_char_threshold" => value
                        .as_str()
                        .is_some_and(|s| s.parse::<f64>().is_ok_and(|n| n.is_finite() && n >= 0.0)),
                    "truncate" | "min_entropy_length" => {
                        value.as_str().is_some_and(|s| s.parse::<usize>().is_ok())
                    }
                    _ => false,
                })
            }),
            "G104" => v.as_object().is_some_and(|m| {
                m.values().all(|names| {
                    names
                        .as_array()
                        .is_some_and(|a| a.iter().all(Value::is_string))
                })
            }),
            "G111" | "G117" => v.as_object().is_some_and(|m| {
                m.iter().all(|(k, v)| {
                    k == "pattern" && v.as_str().is_some_and(|p| regex::Regex::new(p).is_ok())
                })
            }),
            id => MASKS.contains(&id) && configured_mode(v).is_some(),
        };
        if !supported {
            out.push(format!("unsupported linters.settings.gosec.config.{k}"));
        }
    }
    out
}

pub fn enabled(settings: &Value, code: &str) -> bool {
    enabled_for(settings, code, "")
}
fn enabled_for(settings: &Value, code: &str, message: &str) -> bool {
    let mut included = list(&settings["includes"]);
    meets(severity(code, message), &settings["severity"])
        && meets(confidence(code, message), &settings["confidence"])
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

pub(crate) fn rule<'a>(s: &'a Value, id: &str) -> &'a Value {
    s["config"]
        .get(id)
        .or_else(|| s["config"].get(id.to_ascii_lowercase()))
        .unwrap_or(&Value::Null)
}

pub(crate) fn suppressed(f: &File<'_>, at: usize, code: &str, s: &Value) -> bool {
    if f.nosec.is_empty() || option(s, "nosec") {
        return false;
    }
    let line = f.tokens[at].line;
    for comment in &f.nosec {
        if comment.line > line {
            break;
        }
        let text = comment.text;
        let directive = text
            .strip_prefix("//gosec:disable")
            .filter(|tail| tail.is_empty() || tail.starts_with(' '))
            .or_else(|| {
                text[2..]
                    .trim_end_matches("*/")
                    .lines()
                    .find_map(|l| l.trim_start().strip_prefix("#nosec"))
            });
        let Some(tail) = directive else { continue };
        let rules = tail.split("--").next().unwrap().trim();
        if !rules.is_empty()
            && rules != "block"
            && !rules
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|s| s == code)
        {
            continue;
        }
        if comment.line == line {
            return true;
        }
        let next = f.tokens.partition_point(|t| t.start < comment.start);
        if next == f.tokens.len() || (next > 0 && f.tokens[next - 1].line == comment.line) {
            continue;
        }
        let end = comment.line + text.matches('\n').count();
        if f.tokens[next].line != end + 1 {
            continue;
        }
        if f.tokens[next].line == line {
            return true;
        }
        if f.text(next) == "func"
            && let Some((_, params)) = crate::revive::signature(f, next)
            && let Some(body) = crate::revive::function_body(f, f.pair(params).unwrap() + 1)
            && at < f.pair(body).unwrap()
        {
            return true;
        }
        let mut i = next;
        while i < at && f.tokens[i].line == end + 1 {
            if let Some(close) = f.pair(i).filter(|&close| close > i) {
                if at <= close {
                    return true;
                }
                i = close;
            }
            i += 1;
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

pub fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let mut includes = list(&settings["includes"]);
    if includes.clone().next().is_none()
        || includes
            .any(|id| !matches!(id, "G104" | "G115" | "G117" | "G601") && !MASKS.contains(&id))
    {
        if enabled(settings, "G101") {
            literals::check(f, out, settings);
        }
        messages::check(f, out, settings);
        policy::check(f, out, settings);
        calls::check(f, out, settings);
        config::check(f, out, settings);
        flow::check(f, out, settings);
        values::check(f, out, settings);
    }
    permissions(f, out, settings);
}

// Go 1.22 introduced a separate iteration variable for each pass.
pub fn legacy_range(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    for (i, token) in f.tokens.iter().enumerate() {
        if token.text != "range"
            || i < 3
            || !matches!(f.text(i - 1), ":=" | "=")
            || f.text(i - 3) != ","
            || f.text(i - 2) == "_"
        {
            continue;
        }
        let name = f.text(i - 2);
        let Some(open) = crate::ineffassign::control_body(f, i + 1, f.tokens.len()) else {
            continue;
        };
        let end = f.pair(open).unwrap();
        let mut j = open + 1;
        // Walk until the loop variable is shadowed. A nested declaration
        // hides it only to the end of the enclosing block.
        let mut blocks = vec![end];
        while j < end {
            if f.text(j) == "{" {
                blocks.push(f.pair(j).unwrap());
            } else if f.text(j) == "}" {
                blocks.pop();
            } else if f.text(j) == name && (f.text(j + 1) == ":=" || f.text(j - 1) == "var") {
                j = blocks.last().copied().unwrap_or(end);
                if j == end {
                    break;
                }
                continue;
            } else if f.text(j) == "&"
                && f.text(j + 1) == name
                && !matches!(f.text(j + 2), "[" | "(")
                && matches!(f.text(j - 1), "(" | "=" | ":=" | "," | "{" | ":" | "<-")
                && !suppressed(f, j, "G601", settings)
            {
                out.push(f.finding(j, "G601", "Implicit memory aliasing in for loop."));
            }
            j += 1;
        }
    }
}

fn permissions(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    if !MASKS.iter().any(|id| enabled(settings, id)) {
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
    fn codes(src: &str, settings: Value) -> Vec<(usize, &'static str)> {
        let file = File::parse(src).unwrap();
        let mut out = Vec::new();
        check(&file, &mut out, &settings);
        out.into_iter().map(|f| (f.line, f.code)).collect()
    }

    #[test]
    fn message_policies_respect_receiver_types_limits_and_overwrites() {
        let src = r#"package p
import ("bufio"; x "encoding/xml"; "io"; "text/template")
func show(r *bufio.Reader, s *bufio.Scanner, view *template.Template, other *Example) {
 x.NewDecoder(r)
 x.NewDecoder(io.LimitReader(r, 8))
 label := s.Text()
 other.Parse(label)
 view.Parse(label)
 label = "title"
 view.Parse(label)
}"#;
        let settings = json!({"includes":["G708", "G709"]});
        assert_eq!(codes(src, settings), [(4, "G709"), (8, "G708")]);
    }

    #[test]
    fn destination_checks_do_not_inspect_unrelated_arguments() {
        let src = r#"package p
import ("bufio"; h "net/http"; "context")
func sample(s *bufio.Scanner, ctx context.Context) {
 label := s.Text()
 h.NewRequest(label, "", nil)
 h.NewRequestWithContext(ctx, "GET", label, nil)
 h.NewRequest("GET", label, nil) // #nosec G704
}"#;
        assert_eq!(codes(src, json!({"includes":["G704"]})), [(6, "G704")]);
    }

    #[test]
    fn log_messages_observe_loop_carried_values_but_ignore_structured_fields() {
        let src = r#"package p
import ("log"; "log/slog"; "os"; "strconv")
func show(n int) {
 label := "sample"
 for i := 0; i < n; i++ {
  log.Print(label)
  label = os.Getenv("SAMPLE_LABEL")
 }
 slog.Debug("sample", "label", label)
 log.Print(strconv.Quote(label))
 slog.Debug(label)
 label = "done"
 log.Print(label)
}"#;
        let mut settings = json!({"includes":["G706"]});
        assert_eq!(codes(src, settings.clone()), [(6, "G706"), (11, "G706")]);
        settings["severity"] = json!("medium");
        assert!(codes(src, settings).is_empty());
    }

    #[test]
    fn url_and_file_inputs_respect_grouped_parameters_and_confidence() {
        let src = r#"package p
import ("net/http"; "os"; fp "path/filepath")
var global = "sample"
func inspect(a, b string) {
 http.Get(global)
 http.Get("sample")
 a = fp.Clean(a)
 os.Open(a)
 os.Open(b)
 os.Open(fp.Join("base", a))
 os.Open(b) // #nosec G304
}"#;
        let mut cfg = json!({"includes":["G107","G304"]});
        assert_eq!(codes(src, cfg.clone()), [(5, "G107"), (9, "G304")]);
        cfg["confidence"] = json!("high");
        assert_eq!(codes(src, cfg), [(9, "G304")]);
    }

    #[test]
    fn api_rules_distinguish_request_signatures_and_receiver_identity() {
        let src = r#"package sample
import h "net/http"
func regular(r *h.Request) {
 r.Header.Set("Cookie","")
 r.ParseMultipartForm(64)
}
func redirect(next *h.Request, history []*h.Request) {
 next.Header = history[0].Header.Clone()
 h := next.Header
 h.Add("Authorization","")
 next.Header.Set("X-Sample","")
}"#;
        assert_eq!(
            codes(src, json!({"includes":["G119","G120"]})),
            [(5, "G120"), (8, "G119"), (10, "G119")]
        );
        assert_eq!(
            codes(src, json!({"includes":["G119"],"confidence":"high"})),
            [(8, "G119")]
        );
    }

    #[test]
    fn command_arguments_skip_context_and_resolve_local_strings() {
        let src = r#"package sample
import ("context"; proc "os/exec")
func f(ctx context.Context, name string) {
 const command = "sample-renderer"
 label:="sample"
 _=proc.CommandContext(ctx,command,label)
 _=proc.CommandContext(ctx,command,name)
 _=proc.Command(command,name) // #nosec G204
}"#;
        assert_eq!(codes(src, json!({"includes":["G204"]})), [(7, "G204")]);
    }

    #[test]
    fn config_rules_follow_types_and_filter_individual_fields() {
        let src = r#"package sample
import t "crypto/tls"
func f(flag bool, review Review) {
 _ = t.Config{MinVersion:t.VersionTLS11}
 _ = t.Config{PreferServerCipherSuites:false}
 _ = t.Config{InsecureSkipVerify:flag}
 _ = t.Config{MaxVersion:t.VersionTLS12} // #nosec G402
 var v t.Config
 v.VerifyPeerCertificate=review
 v.SessionTicketsDisabled=true
 _ = t.Config{VerifyPeerCertificate:review}
}"#;
        assert_eq!(
            codes(src, json!({"severity":"high","confidence":"high"})),
            [(4, "G402"), (11, "G123")]
        );
        assert_eq!(
            codes(src, json!({"includes":["G402"]})),
            [(4, "G402"), (5, "G402"), (6, "G402")]
        );
        assert_eq!(codes(src, json!({"includes":["G123"]})), [(11, "G123")]);
    }

    #[test]
    fn pattern_constants_are_expanded_without_mistaking_a_prefix_for_the_whole() {
        let src = r#"package p
import h "net/http"
const base = "/"
const page = base + "landing"
const loop = loop + loop
func f(c *h.CrossOriginProtection) {
 c.AddInsecureBypassPattern(page)
 c.AddInsecureBypassPattern(base + "*")
 c.AddInsecureBypassPattern(loop)
 { c:=local{}; c.AddInsecureBypassPattern("/") }
}"#;
        assert_eq!(codes(src, json!({"includes":["G121"]})), [(8, "G121")]);
    }

    #[test]
    fn slice_initializers_and_reader_origins_are_scoped() {
        let src = r#"package p
import ("compress/gzip"; "io")
func f(r io.Reader, input []int) {
    var a []int = []int{7}
    _ = a[0]
    _ = a[1]
    a = input
    _ = a[2]
    x,_ := gzip.NewReader(r)
    io.Copy(io.Discard,x)
    {x := r; io.Copy(io.Discard,x)}
    io.CopyN(io.Discard,x,64)
}"#;
        let mut all = codes(src, json!({"includes":["G110","G602"]}));
        all.sort();
        assert_eq!(all, [(6, "G602"), (10, "G110")]);
        assert_eq!(codes(src, json!({"confidence":"high"})), [(6, "G602")]);
    }

    #[test]
    fn context_filters_apply_per_diagnostic() {
        let src = r#"package p
import (c "context"; "time")
func task(ctx c.Context) {
    child, _ := c.WithCancel(ctx)
    go work(c.TODO())
    for { work(child); time.Sleep(time.Second) }
}
func other(cb func(c.Context)) { go cb(c.TODO()) }"#;
        assert_eq!(codes(src, json!({"confidence":"high"})), [(4, "G118")]);
        assert_eq!(
            codes(src, json!({"severity":"high"})),
            [(5, "G118"), (6, "G118")]
        );
        assert_eq!(
            codes(src, json!({"severity":"high","confidence":"medium"})),
            [(5, "G118")]
        );
        assert!(codes(src, json!({"excludes":["G118"]})).is_empty());
    }

    #[test]
    fn narrowing_tracks_the_original_variable() {
        let src = r#"package p
import s "strconv"
func read(text string) {
    n, _ := s.Atoi(text)
    n, _ = s.Atoi(text)
    if n < 1 { n := 0; _ = int16(n) }
    _ = int32(n)
    _ = int16(n) // #nosec G109
    _ = int8(n)
}
func unrelated(n int) { _ = int32(n) }"#;
        assert_eq!(codes(src, json!({})), [(7, "G109")]);
    }

    #[test]
    fn cookie_fields_are_local_to_one_value() {
        let src = r#"package p
import h "net/http"
func sample() {
    x := &h.Cookie{Name:"x", Secure:true, HttpOnly:true}
    { x := new(h.Cookie); x.SameSite = h.SameSiteStrictMode }
    x.SameSite = h.SameSiteLaxMode
    _ = &h.Cookie{}
    _ = &h.Cookie{Secure:true, HttpOnly:true}
}"#;
        assert_eq!(codes(src, json!({})), [(5, "G124"), (8, "G124")]);
    }

    #[test]
    fn distinguishes_severity_from_confidence() {
        let src = "package p\nimport (\"net/http\"; alias \"math/rand/v2\"; _ \"net/http/pprof\")\nfunc run(){\n _=http.Server{}\n _=alias.Int()\n}";
        let mut cfg = json!({"includes":["G108","G112","G404"]});
        assert_eq!(
            codes(src, cfg.clone()),
            [(2, "G108"), (4, "G112"), (5, "G404")]
        );
        cfg["severity"] = json!("high");
        assert_eq!(codes(src, cfg.clone()), [(2, "G108"), (5, "G404")]);
        cfg["confidence"] = json!("high");
        assert_eq!(codes(src, cfg), [(2, "G108")]);
    }

    #[test]
    fn directional_controls_report_once_per_file_at_package() {
        let src = "// comment\npackage p\n// \u{200e}\u{202a}\u{202c}\n";
        assert_eq!(codes(src, json!({})), [(2, "G116")]);
        assert!(codes(src, json!({"confidence":"high"})).is_empty());
        assert!(codes("package p\n// 中文 \u{03c0}", json!({})).is_empty());
    }

    #[test]
    fn directives_apply_to_comments_and_scopes_only() {
        let src = r#"package p
import d "crypto/md5"
func f() {
 _=d.New() // #nosec G401
 _=d.New() // note #nosec G401
 _=d.New() // #nosec G102,G106 -- G401
 _=d.New() //gosec:disable G401
 _=d.New() /* #nosec G401 */
 // #nosec G401

 _=d.New()
 _=d.Sum([]byte("// #nosec G401"))
}
// #nosec G401
func g() {
 _=d.New()
}"#;
        let mut cfg = json!({"includes":["G401"]});
        assert_eq!(
            codes(src, cfg.clone()),
            [(5, "G401"), (6, "G401"), (11, "G401"), (12, "G401")]
        );
        cfg["config"] = json!({"global":{"nosec":true}});
        assert_eq!(codes(src, cfg).len(), 8);
    }

    #[test]
    fn invalid_configurations_are_audited() {
        assert!(
            !warnings(&json!({"includes":["G111"],"config":{"G111":{"pattern":"("}}})).is_empty()
        );
        assert!(!warnings(&json!({"includes":["G401"],"config":{"G401":"0755"}})).is_empty());
        let cfg = json!({"includes":["G111"],"config":{"g111":{"pattern":"dir[.]Dir"}}});
        assert!(warnings(&cfg).is_empty());
        assert_eq!(
            codes(
                "package p\nimport dir \"net/http\"\nvar x=dir.Dir(\".\")",
                cfg
            ),
            [(3, "G111")]
        );
    }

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
    fn callback_state_requires_a_write_to_an_outer_binding() {
        let src = r#"package p
import opt "golang.org/x/crypto/ssh"
func f(c *opt.ServerConfig, n int) {
 update := func(){ n++ }
 { update := func(){ n:=0; n++ }; c.PublicKeyCallback = update }
 c.PublicKeyCallback = update
 c.PublicKeyCallback = func(){ println(n) }
 c.PublicKeyCallback = func(){ n++ } // #nosec G408
}"#;
        let cfg = json!({"includes":["G408"],"severity":"high","confidence":"high"});
        assert!(warnings(&cfg).is_empty());
        assert_eq!(codes(src, cfg), [(6, "G408")]);
        assert!(codes(src, json!({"excludes":["G408"]})).is_empty());
    }

    #[test]
    fn rule_inventory_and_exclusion_only_migrations_match_the_schema() {
        let schema: Value = serde_json::from_str(include_str!("../schemas/v2.json")).unwrap();
        let mut known: Vec<_> = RULES.iter().chain(PENDING).copied().collect();
        known.sort_unstable();
        assert_eq!(json!(known), schema["definitions"]["gosec-rules"]["enum"]);
        assert!(warnings(&json!({"excludes":PENDING})).is_empty());
        for rule in PENDING {
            let excluded = PENDING.iter().filter(|id| id != &rule).collect::<Vec<_>>();
            let warnings = warnings(&json!({"excludes":excluded}));
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains(rule));
        }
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
