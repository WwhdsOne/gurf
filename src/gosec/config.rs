//! Local Go standard library configuration checks (G121, G123, G402).
use super::{enabled, enabled_for, flow::package, suppressed};
use crate::{
    File, Finding,
    errcheck::syntax::{end_of, ident, specs},
    goconst::{integer, number},
    gocritic::{arguments, binding},
};
use serde_json::Value;
use std::collections::HashMap;

const PATTERN: &str =
    "Overbroad AddInsecureBypassPattern disables cross-origin protections for too many paths";
const PEER: &str = "tls.Config uses VerifyPeerCertificate while session resumption may remain enabled and VerifyConnection is not set; resumed sessions can bypass custom certificate checks";
pub(super) const PREFER: &str = "TLS PreferServerCipherSuites set to false.";
pub(super) const MAY_PREFER: &str = "TLS PreferServerCipherSuites may be set to false.";
pub(super) const MAY_SKIP: &str = "TLS InsecureSkipVerify may be set to true.";

pub(super) struct Source<'a> {
    pub(super) f: &'a File<'a>,
    globals: HashMap<&'a str, (usize, bool)>,
}

impl<'a> Source<'a> {
    pub(super) fn new(f: &'a File<'a>) -> Self {
        let mut globals = HashMap::new();
        let mut i = 0;
        while i < f.tokens.len() {
            if matches!(f.text(i), "const" | "var") {
                for start in specs(f, i + 1) {
                    globals.insert(f.text(start), (start, f.text(i) == "var"));
                }
            }
            i = f.pair(i).filter(|&j| j > i).unwrap_or(i) + 1;
        }
        Self { f, globals }
    }
    pub(super) fn declaration(&self, i: usize) -> Option<usize> {
        let name = self.f.text(i);
        binding(self.f, name, i).or_else(|| self.globals.get(name).map(|g| g.0))
    }
    pub(super) fn global_var(&self, i: usize) -> bool {
        self.globals.get(self.f.text(i)).is_some_and(|g| g.1)
    }
    pub(super) fn init(&self, at: usize) -> usize {
        let f = self.f;
        if ident(f.text(at))
            && let Some(i) = self.declaration(at)
        {
            if matches!(f.text(i + 1), ":=" | "=") {
                return i + 2;
            }
            if f.text(i + 2) == "=" {
                return i + 3;
            }
        }
        at
    }
    fn boolean(&self, at: usize) -> Option<bool> {
        let i = self.init(at);
        let neg = self.f.text(i) == "!";
        if end_of(self.f, i) != i + 1 + usize::from(neg) {
            return None;
        }
        match self.f.text(i + usize::from(neg)) {
            "true" => Some(!neg),
            "false" => Some(neg),
            _ => None,
        }
    }
    fn version(&self, at: usize, tls: &str) -> i64 {
        let i = self.init(at);
        if package(self.f, i, tls) {
            return match self.f.text(i + 2) {
                "VersionTLS10" => 0x301,
                "VersionTLS11" => 0x302,
                "VersionTLS12" => 0x303,
                "VersionTLS13" => 0x304,
                _ => 0,
            };
        }
        if i >= self.f.tokens.len() {
            return 0;
        }
        integer(number(self.f, i).0).unwrap_or_default()
    }
    fn broad_pattern(&self, recv: usize, http: &str) -> Option<usize> {
        let f = self.f;
        let decl = self.declaration(recv)?;
        let mut ty = decl + 1;
        if matches!(f.text(ty), ":=" | "=") {
            ty += 1
        }
        if matches!(f.text(ty), "*" | "&") {
            ty += 1
        } else if f.text(ty) == "new" && f.text(ty + 1) == "(" {
            ty += 2
        }
        if !package(f, ty, http)
            || !matches!(
                f.text(ty + 2),
                "CrossOriginProtection" | "NewCrossOriginProtection"
            )
        {
            return None;
        }
        let open = recv + 3;
        let &(a, b) = arguments(f, open).first()?;
        let pattern = self.string(a, b + 1)?;
        (!pattern.is_empty()
            && matches!(pattern.trim(), "" | "/" | "*" | "/*" | "/**" | ".*" | "/.*"))
        .then_some(open)
    }
    pub(super) fn string(&self, start: usize, end: usize) -> Option<String> {
        let f = self.f;
        let mut pattern = String::new();
        // Charge each expanded token, including repeated references in concatenations.
        let mut pending = Vec::new();
        pending.push(start..end);
        let mut budget = f.tokens.len();
        let mut bytes = f.src.len();
        while let Some(range) = pending.last_mut() {
            let Some(i) = range.next() else {
                pending.pop();
                continue;
            };
            budget = budget.checked_sub(1)?;
            let value = f.text(i);
            if matches!(value, "+" | "(" | ")") {
                continue;
            }
            let init = self.init(i);
            if init != i {
                pending.push(init..end_of(f, init));
                continue;
            }
            bytes = bytes.checked_sub(value.len())?;
            if let Some(raw) = value.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
                pattern.push_str(raw)
            } else {
                pattern.push_str(&crate::tags::unescape(
                    value.strip_prefix('"')?.strip_suffix('"')?,
                )?)
            }
        }
        Some(pattern)
    }
}

#[derive(Default)]
struct Config {
    pointer: bool,
    peer: Option<usize>,
    connection: bool,
    disabled: bool,
}

#[derive(Default)]
struct Versions {
    min: Option<i64>,
    max: Option<i64>,
}

impl Versions {
    fn warning(&self) -> Option<&'static str> {
        if self.min == Some(0) {
            return None;
        }
        if self.min.is_some_and(|v| v < 0x303) {
            return Some("TLS MinVersion too low.");
        }
        if self.max.is_some_and(|v| v != 0 && v < 0x304) {
            return Some("TLS MaxVersion too low.");
        }
        None
    }
}

fn recommended(name: &str) -> bool {
    matches!(
        name,
        "TLS_AES_128_GCM_SHA256"
            | "TLS_AES_256_GCM_SHA384"
            | "TLS_CHACHA20_POLY1305_SHA256"
            | "TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256"
            | "TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256"
            | "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384"
            | "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384"
            | "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305"
            | "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256"
            | "TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305"
            | "TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256"
            | "TLS_DHE_RSA_WITH_AES_128_GCM_SHA256"
            | "TLS_DHE_RSA_WITH_AES_256_GCM_SHA384"
    )
}
impl Config {
    fn field(
        &mut self,
        s: &Source<'_>,
        key: usize,
        tls: &str,
        v: &mut Versions,
    ) -> Option<(usize, String)> {
        let f = s.f;
        let val = key + 2;
        let literal = f.text(key + 1) == ":";
        let present = f.text(val) != "nil";
        match f.text(key) {
            "VerifyPeerCertificate" if present => self.peer = Some(key + usize::from(literal)),
            "VerifyConnection" if present => self.connection = true,
            "SessionTicketsDisabled" => self.disabled = s.boolean(val) == Some(true),
            _ if self.pointer && !literal => (),
            "MinVersion" => v.min = Some(s.version(val, tls)),
            "MaxVersion" => v.max = Some(s.version(val, tls)),
            "InsecureSkipVerify" => match s.boolean(val) {
                Some(true) => return Some((val, "TLS InsecureSkipVerify set to true.".into())),
                None => return Some((val, MAY_SKIP.into())),
                _ => (),
            },
            "PreferServerCipherSuites" => match s.boolean(val) {
                Some(false) => return Some((val, PREFER.into())),
                None => return Some((val, MAY_PREFER.into())),
                _ => (),
            },
            "CipherSuites" if f.text(val) == "[" && f.text(val + 3) == "{" => {
                for (i, end) in arguments(f, val + 3) {
                    if i + 2 == end && f.text(i + 1) == "." && !recommended(f.text(end)) {
                        return Some((i, format!("TLS Bad Cipher Suite: {}", f.text(end))));
                    }
                }
            }
            _ => (),
        }
        None
    }
}

// The declaration position distinguishes identical variable names in different scopes.
fn owner(s: &Source<'_>, i: usize) -> Option<(usize, bool)> {
    let f = s.f;
    let new = i >= 2 && f.text(i - 1) == "(" && f.text(i - 2) == "new";
    let pointer = new || matches!(f.text(i - 1), "&" | "*");
    let start = i.checked_sub(if new { 2 } else { usize::from(pointer) })?;
    if start >= 2 && matches!(f.text(start - 1), "=" | ":=") {
        let lhs = start - 2;
        if f.text(lhs) == "_" {
            return None;
        }
        return Some((
            if f.text(start - 1) == "=" {
                s.declaration(lhs).unwrap_or(lhs)
            } else {
                lhs
            },
            pointer,
        ));
    }
    (start > 0 && ident(f.text(start - 1)) && !matches!(f.text(start - 1), "return" | "type"))
        .then(|| (start - 1, pointer))
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let tls = (enabled(settings, "G402") || enabled(settings, "G123"))
        .then(|| f.import("crypto/tls", "tls"))
        .flatten();
    let http = enabled(settings, "G121")
        .then(|| f.import("net/http", "http"))
        .flatten();
    if tls.is_none() && http.is_none() {
        return;
    }
    let s = Source::new(f);
    let mut configs = std::collections::BTreeMap::<usize, Config>::new();
    let mut versions = Versions::default();
    let mut report = |at, code, msg: &str| {
        if enabled_for(settings, code, msg) && !suppressed(f, at, code, settings) {
            out.push(f.finding(at, code, msg));
        }
    };
    for i in 1..f.tokens.len() {
        if f.text(i + 1) != "." {
            continue;
        }
        if let Some(h) = http
            && f.text(i + 2) == "AddInsecureBypassPattern"
            && f.text(i + 3) == "("
            && let Some(open) = s.broad_pattern(i, h)
        {
            report(open, "G121", PATTERN)
        }
        let Some(tls) = tls else { continue };
        if f.text(i + 2) == "Config" && package(f, i, tls) {
            let (id, pointer) = owner(&s, i).unwrap_or((i, false));
            let config = configs.entry(id).or_default();
            config.pointer = pointer;
            if f.text(i + 3) != "{" {
                continue;
            }
            let mut first = None;
            for (key, _) in arguments(f, i + 3) {
                if f.text(key + 1) == ":" {
                    let issue = config.field(&s, key, tls, &mut versions);
                    first = first.or(issue)
                }
            }
            if let Some((at, msg)) = first {
                report(at, "G402", &msg)
            } else if let Some(msg) = versions.warning() {
                report(i, "G402", msg)
            }
            // v2.14.0 consumes pending version assignments at the next Config literal.
            versions = Versions::default();
        } else if f.text(i + 3) == "="
            && let Some(id) = s.declaration(i)
            && let Some(cfg) = configs.get_mut(&id)
            && let Some((at, msg)) = cfg.field(&s, i + 2, tls, &mut versions)
        {
            report(at, "G402", &msg)
        }
    }
    for cfg in configs.values() {
        if let Some(at) = cfg.peer
            && !cfg.disabled
            && !cfg.connection
        {
            report(at, "G123", PEER)
        }
    }
}
