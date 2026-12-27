//! Import and API policies. The call checks use package identity, including aliases.
use super::{enabled, rule, suppressed};
use crate::{File, Finding, gocritic::arguments, staticcheck};
use serde_json::Value;

fn import_rule(path: &str, local: &str) -> Option<&'static str> {
    Some(match path {
        "net/http/pprof" if local == "_" => "G108",
        "crypto/md5" => "G501",
        "crypto/des" => "G502",
        "crypto/rc4" => "G503",
        "net/http/cgi" => "G504",
        "crypto/sha1" => "G505",
        "golang.org/x/crypto/md4" => "G506",
        "golang.org/x/crypto/ripemd160" => "G507",
        _ => return None,
    })
}

fn message(code: &str) -> &'static str {
    match code {
        "G102" => "Binds to all network interfaces",
        "G103" => "Use of unsafe calls should be audited",
        "G106" => "Use of ssh InsecureIgnoreHostKey should be audited",
        "G108" => "Profiling endpoint is automatically exposed on /debug/pprof",
        "G111" => "Potential directory traversal",
        "G112" => {
            "Potential Slowloris Attack because ReadHeaderTimeout is not configured in the http.Server"
        }
        "G114" => "Use of net/http serve function that has no support for setting timeouts",
        "G116" => {
            "Potential Trojan Source vulnerability via use of bidirectional text control characters"
        }
        "G203" => {
            "The used method does not auto-escape HTML. This can potentially lead to 'Cross-site Scripting' vulnerabilities, in case the attacker controls the input."
        }
        "G303" => "File creation in shared tmp directory without using ioutil.Tempfile",
        "G401" | "G405" => "Use of weak cryptographic primitive",
        "G403" => "RSA keys should be at least 2048 bits",
        "G404" => {
            "Use of weak random number generator (math/rand or math/rand/v2 instead of crypto/rand)"
        }
        "G406" => "Use of deprecated weak cryptographic primitive",
        "G501" => "Blocklisted import crypto/md5: weak cryptographic primitive",
        "G502" => "Blocklisted import crypto/des: weak cryptographic primitive",
        "G503" => "Blocklisted import crypto/rc4: weak cryptographic primitive",
        "G504" => {
            "Blocklisted import net/http/cgi: Go versions < 1.6.3 are vulnerable to Httpoxy attack: (CVE-2016-5386)"
        }
        "G505" => "Blocklisted import crypto/sha1: weak cryptographic primitive",
        "G506" => {
            "Blocklisted import golang.org/x/crypto/md4: deprecated and weak cryptographic primitive"
        }
        "G507" => {
            "Blocklisted import golang.org/x/crypto/ripemd160: deprecated and weak cryptographic primitive"
        }
        _ => unreachable!("no policy message for {code}"),
    }
}

fn rand_api(path: &str, name: &str) -> bool {
    matches!(
        name,
        "New"
            | "ExpFloat64"
            | "Float32"
            | "Float64"
            | "Int"
            | "NormFloat64"
            | "Perm"
            | "Shuffle"
            | "Uint32"
            | "Uint64"
    ) || match path {
        "math/rand" => matches!(
            name,
            "Read" | "Int31" | "Int31n" | "Int63" | "Int63n" | "Intn"
        ),
        "math/rand/v2" => matches!(
            name,
            "Int32"
                | "Int32N"
                | "Int64"
                | "Int64N"
                | "IntN"
                | "N"
                | "Uint"
                | "Uint32N"
                | "Uint64N"
                | "UintN"
        ),
        _ => false,
    }
}

fn bind_all(f: &File<'_>, arg: (usize, usize)) -> bool {
    let (i, end) = arg;
    if i != end {
        return false;
    }
    let mut text = f.text(i);
    if crate::errcheck::syntax::ident(text) {
        let Some(at) = (0..i)
            .rev()
            .find(|&k| f.text(k) == text && matches!(f.text(k + 1), "=" | ":="))
        else {
            return false;
        };
        text = f.text(at + 2);
    }
    if !text.starts_with(['"', '`']) {
        return false;
    }
    let s = text.trim_matches(['"', '`']);
    s.starts_with(':') || s.starts_with("0.0.0.0")
}

fn temp_dir(f: &File<'_>, mut at: usize) -> bool {
    // For concatenation and Join, only the first component selects the directory.
    while f.text(at + 1) == "."
        && f.text(at + 3) == "("
        && f.text(at + 2) == "Join"
        && (f.import("path/filepath", "filepath") == Some(f.text(at))
            || f.import("path", "path") == Some(f.text(at)))
    {
        at += 4;
    }
    let raw = f.text(at);
    if raw.starts_with(['"', '`']) {
        let path = raw.trim_matches(['"', '`']);
        return ["/tmp", "/var/tmp", "/usr/tmp"].iter().any(|p| {
            path.strip_prefix(p)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
    }
    f.import("os", "os") == Some(raw)
        && f.text(at + 1) == "."
        && f.text(at + 2) == "TempDir"
        && f.text(at + 3) == "("
}

fn call_rule(f: &File<'_>, at: usize, path: &str) -> Option<&'static str> {
    let name = f.text(at + 2);
    let open = at + 3;
    Some(match (path, name) {
        ("unsafe", "Pointer" | "String" | "StringData" | "Slice" | "SliceData") => "G103",
        ("golang.org/x/crypto/ssh", "InsecureIgnoreHostKey") => "G106",
        ("net/http", "ListenAndServe" | "ListenAndServeTLS" | "Serve" | "ServeTLS") => "G114",
        ("crypto/md5" | "crypto/sha1", "New" | "Sum") => "G401",
        ("crypto/des", "NewCipher" | "NewTripleDESCipher") | ("crypto/rc4", "NewCipher") => "G405",
        ("golang.org/x/crypto/md4" | "golang.org/x/crypto/ripemd160", "New") => "G406",
        ("math/rand" | "math/rand/v2", _) if rand_api(path, name) => "G404",
        ("net" | "crypto/tls", "Listen") if bind_all(f, *arguments(f, open).get(1)?) => "G102",
        ("crypto/rsa", "GenerateKey") => {
            let &(i, end) = arguments(f, open).get(1)?;
            let (value, last) = crate::goconst::number(f, i);
            if last != end || crate::goconst::integer(value)? >= 2048 {
                return None;
            }
            "G403"
        }
        ("html/template", "CSS" | "HTML" | "HTMLAttr" | "JS" | "JSStr" | "Srcset" | "URL") => {
            let &(i, end) = arguments(f, open).first()?;
            if i == end && f.text(i).starts_with(['"', '`', '\'']) {
                return None;
            }
            "G203"
        }
        ("os", "Create" | "WriteFile") | ("io/ioutil", "WriteFile") if temp_dir(f, open + 1) => {
            "G303"
        }
        _ => return None,
    })
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let mut report = |at: usize, code: &'static str| {
        if enabled(settings, code) && !suppressed(f, at, code, settings) {
            out.push(f.finding(at, code, message(code)));
        }
    };
    if f.text(0) == "package"
        && enabled(settings, "G116")
        && f.src.contains([
            '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}',
            '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
        ])
    {
        report(0, "G116");
    }
    let imports = staticcheck::imports(f);
    for &(i, local, path) in &imports {
        if let Some(code) = import_rule(path, local) {
            report(i - usize::from(f.text(i - 1) == local), code);
        }
    }
    let pattern = rule(settings, "G111")["pattern"]
        .as_str()
        .and_then(|p| regex::Regex::new(p).ok());
    for (i, t) in f.tokens.iter().enumerate() {
        if f.text(i + 1) != "." || (i > 0 && f.text(i - 1) == ".") {
            continue;
        }
        let name = f.text(i + 2);
        if f.text(i + 3) == "(" && enabled(settings, "G111") {
            let lit = f.text(i + 4);
            if lit.starts_with(['"', '`', '\''])
                && f.text(i + 5) == ")"
                && pattern.as_ref().map_or_else(
                    || t.text == "http" && name == "Dir" && lit == "\"/\"",
                    |r| r.is_match(&format!("{}.{name}({lit})", t.text)),
                )
            {
                report(i, "G111");
            }
        }
        let Some(&(_, _, path)) = imports.iter().find(|(_, local, _)| *local == t.text) else {
            continue;
        };
        let code = match f.text(i + 3) {
            "(" => call_rule(f, i, path),
            "{" if path == "net/http" && name == "Server" => {
                (!arguments(f, i + 3).iter().any(|&(k, _)| {
                    matches!(f.text(k), "ReadTimeout" | "ReadHeaderTimeout") && f.text(k + 1) == ":"
                }))
                .then_some("G112")
            }
            _ => None,
        };
        if let Some(code) = code
            && !staticcheck::shadowed(f, i)
        {
            report(i, code);
        }
    }
}
