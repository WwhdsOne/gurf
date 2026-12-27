//! Native checks for the supported subset of revive. Package docs and type
//! names are shared between files. Other analyses use each file's tokens.
use crate::{File, Finding};
use regex::Regex;
use serde_json::Value;
use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    path::Path,
};

const RULES: &[&str] = &[
    "increment-decrement",
    "range",
    "error-strings",
    "package-comments",
    "exported",
    "unused-parameter",
    "var-naming",
    "receiver-naming",
    "redefines-builtin-id",
    "error-return",
    "context-as-argument",
    "indent-error-flow",
    "superfluous-else",
    "blank-imports",
    "dot-imports",
    "var-declaration",
    "error-naming",
    "empty-block",
    "unreachable-code",
    "unexported-return",
    "context-keys-type",
];

struct Rules<'a> {
    base: bool,
    selected: HashMap<&'a str, &'a Value>,
    confidence: f64,
    allow_unused: Option<Regex>,
}

impl<'a> Rules<'a> {
    fn new(s: &'a Value) -> Self {
        let mut cfg = Self {
            base: s["enable-all-rules"] == true
                || s["enable-default-rules"] == true
                || (s["disable-all-rules"] != true && s["rules"].is_null()),
            selected: s["rules"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| Some((v["name"].as_str()?, v)))
                .collect(),
            confidence: s["confidence"].as_f64().filter(|&v| v > 0.).unwrap_or(0.8),
            allow_unused: None,
        };
        cfg.allow_unused = cfg.args("unused-parameter")[0]["allowRegex"]
            .as_str()
            .and_then(|s| Regex::new(s).ok());
        cfg
    }

    fn on(&self, rule: &str) -> bool {
        self.selected
            .get(rule)
            .map_or(self.base, |x| x["disabled"] != true)
    }
    fn args(&self, rule: &str) -> &Value {
        self.selected
            .get(rule)
            .map_or(&Value::Null, |x| &x["arguments"])
    }
    fn option(&self, key: &str) -> bool {
        self.args("exported")
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == key))
    }
}

fn supports_arguments(name: &str, args: &Value) -> bool {
    let Some(a) = args.as_array() else {
        return false;
    };
    if a.is_empty() {
        return true;
    }
    match name {
        "exported" => a.iter().all(|v| {
            matches!(
                v.as_str(),
                Some(
                    "disableChecksOnConstants"
                        | "disableChecksOnVariables"
                        | "disableChecksOnTypes"
                        | "disableChecksOnFunctions"
                        | "disableChecksOnMethods"
                        | "checkPrivateReceivers"
                        | "disableStutteringCheck"
                        | "sayRepetitiveInsteadOfStutters"
                )
            )
        }),
        "error-strings" => a.iter().all(|v| {
            v.as_str()
                .and_then(|s| s.trim().split_once('.'))
                .is_some_and(|(pkg, func)| ident(pkg) && ident(func))
        }),
        "var-naming" => {
            a.len() <= 3
                && a.iter().take(2).all(Value::is_array)
                && a.get(2).is_none_or(|v| {
                    v.as_array().is_some_and(|list| {
                        list.len() <= 1
                            && list.iter().all(|opts| {
                                opts.as_object().is_some_and(|o| {
                                    o.keys().all(|k| {
                                        matches!(
                                            k.as_str(),
                                            "upperCaseConst" | "skipInitialismNameChecks"
                                        )
                                    })
                                })
                            })
                    })
                })
        }
        _ => {
            a.len() == 1
                && a[0].as_object().is_some_and(|o| {
                    o.iter().all(|(k, v)| match (name, k.as_str()) {
                        ("unused-parameter", "allowRegex") => {
                            v.as_str().is_some_and(|expr| Regex::new(expr).is_ok())
                        }
                        ("context-as-argument", "allowTypesBefore") => v.is_string(),
                        ("receiver-naming", "maxLength") => v.is_u64(),
                        ("dot-imports", "allowedPackages") => v.is_array(),
                        _ => false,
                    })
                })
        }
    }
}

pub fn warnings(s: &Value) -> Vec<String> {
    let mut out = vec![];
    let mut warn =
        |k: String| out.push(format!("unsupported linters.settings.revive.{k} (ignored)"));
    if let Some(o) = s.as_object() {
        for k in o.keys() {
            if !matches!(
                k.as_str(),
                "rules"
                    | "enable-all-rules"
                    | "enable-default-rules"
                    | "disable-all-rules"
                    | "confidence"
                    | "severity"
            ) {
                warn(k.clone());
            }
        }
    }
    for (i, r) in s["rules"].as_array().into_iter().flatten().enumerate() {
        let name = r["name"].as_str().unwrap_or("");
        if !RULES.contains(&name) {
            warn(format!("rules[{i}].name '{name}'"));
            continue;
        }
        for k in r.as_object().into_iter().flat_map(|o| o.keys()) {
            if matches!(k.as_str(), "name" | "disabled" | "severity") {
                continue;
            }
            if k == "arguments" && supports_arguments(name, &r[k]) {
                continue;
            }
            warn(format!("rules[{i}].{k}"));
        }
    }
    out
}

pub fn check_package(files: &[(&Path, File<'_>)], out: &mut [Vec<Finding>], settings: &Value) {
    let cfg = Rules::new(settings);
    let go121 = OnceCell::new();
    let mut packages: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, (path, f)) in files.iter().enumerate() {
        if path.extension().is_some_and(|s| s == "go")
            && f.text(0) == "package"
            && !f.text(1).is_empty()
            && !(f.src.contains("// Code generated ")
                && f.src.lines().any(|s| {
                    s.strip_prefix("// Code generated ")
                        .is_some_and(|s| s.ends_with(" DO NOT EDIT."))
                }))
        {
            packages.entry(f.text(1)).or_default().push(i);
        }
    }
    for (pkg, indexes) in packages {
        if cfg.on("package-comments") {
            package_docs(files, out, &indexes, pkg, &cfg);
        }
        let mut sort = HashMap::<&str, u8>::new();
        let mut local_types = HashSet::new();
        for &i in &indexes {
            let f = &files[i].1;
            let mut depth = 0;
            for (j, t) in f.tokens.iter().enumerate() {
                match t.text {
                    "{" => depth += 1,
                    "}" => depth -= 1,
                    _ => {}
                }
                if depth != 0 {
                    continue;
                }
                if t.text == "type" {
                    let mut record = |k| {
                        if ident(f.text(k)) && !public(f.text(k)) && f.text(k + 1) != "=" {
                            local_types.insert(f.text(k));
                        }
                    };
                    if f.text(j + 1) == "(" {
                        for (k, _) in parts(f, j + 2, f.pair(j + 1).unwrap(), false) {
                            record(k);
                        }
                    } else {
                        record(j + 1);
                    }
                }
                if t.text != "func" || f.text(j + 1) != "(" {
                    continue;
                }
                let name = f.pair(j + 1).unwrap() + 1;
                let flag = match f.text(name) {
                    "Len" => 1,
                    "Less" => 2,
                    "Swap" => 4,
                    _ => continue,
                };
                let (_, ty) = receiver(f, j + 1);
                *sort.entry(f.text(ty)).or_default() |= flag;
            }
        }
        for &i in &indexes {
            let (path, f) = &files[i];
            let dst = &mut out[i];
            let mut old = vec![];
            let extra = cfg
                .args("error-strings")
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            crate::style::check_for_run(f, &mut old, cfg.confidence, extra);
            dst.extend(old.into_iter().filter(|v| match v.code {
                "STYLE001" => cfg.on("increment-decrement") && cfg.confidence <= 0.8,
                "STYLE002" => cfg.on("range"),
                "STYLE003" => cfg.on("error-strings") && cfg.confidence <= 0.8,
                _ => false,
            }));
            Analyzer {
                f,
                cfg: &cfg,
                out: dst,
                test: is_test(path),
                sort: &sort,
                local_types: &local_types,
                receivers: HashMap::new(),
                path,
                go121: &go121,
            }
            .run();
        }
    }
}

// The later built-ins exist only for modules targeting Go 1.21 or newer.
// Do not look for go.mod until a declaration could actually shadow one.
fn supports_min_max(path: &Path) -> Option<bool> {
    let (root, _) = crate::composites::module_root(path.parent()?)?;
    let src = std::fs::read_to_string(root.join("go.mod")).ok()?;
    src.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        if words.next()? != "go" {
            return None;
        }
        let mut v = words.next()?.split('.');
        Some(
            (
                v.next()?.parse::<u32>().ok()?,
                v.next()?.parse::<u32>().ok()?,
            ) >= (1, 21),
        )
    })
}

fn is_test(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|s| s.to_string_lossy().ends_with("_test.go"))
}

#[derive(Clone, Copy)]
struct Doc<'s> {
    line: usize,
    column: usize,
    text: &'s str,
}

// Only a contiguous, preceding comment group belongs to a declaration.
fn doc<'s>(f: &File<'s>, at: usize) -> Option<Doc<'s>> {
    let token = f.tokens[at];
    let before = &f.src[..token.start];
    let (mut head, indent) = before.rsplit_once('\n')?;
    if !indent.trim().is_empty() {
        return None;
    }
    let mut line = token.line;
    let mut first = "";
    let mut column = 1;
    loop {
        let (rest, last) = head.rsplit_once('\n').unwrap_or(("", head));
        let text = if let Some(text) = last.trim_start().strip_prefix("//") {
            column = last.len() - last.trim_start().len() + 1;
            head = rest;
            if text.split_once(':').is_some_and(|(k, _)| {
                !k.is_empty()
                    && k.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            }) {
                ""
            } else {
                text.trim()
            }
        } else if let Some(block) = head.trim_end_matches([' ', '\r', '\t']).strip_suffix("*/") {
            let Some((prev, comment)) = block.rsplit_once("/*") else {
                break;
            };
            let (rest, indent) = prev.rsplit_once('\n').unwrap_or(("", prev));
            if !indent.trim().is_empty() {
                break;
            }
            column = indent.len() + 1;
            head = rest;
            line -= comment.matches('\n').count();
            comment.trim().lines().next().unwrap_or("")
        } else {
            break;
        };
        line -= 1;
        if !text.is_empty() {
            first = if text.starts_with("Deprecated: ") {
                ""
            } else {
                text
            };
        }
    }
    (line < token.line).then_some(Doc {
        line,
        column,
        text: first,
    })
}

fn package_docs(
    files: &[(&Path, File<'_>)],
    out: &mut [Vec<Finding>],
    indexes: &[usize],
    pkg: &str,
    cfg: &Rules<'_>,
) {
    let prefix = format!("Package {pkg} ");
    let mut missing = false;
    let mut found = false;
    for &i in indexes {
        let (path, f) = &files[i];
        if let Some(d) = doc(f, 0) {
            found = true;
            if !is_test(path) && pkg != "main" && !d.text.is_empty() && !d.text.starts_with(&prefix)
            {
                out[i].push(Finding {
                    code: "REVIVE.package-comments",
                    line: d.line,
                    column: d.column,
                    message: format!("package comment should be of the form \"{prefix}...\""),
                });
            }
        } else if !is_test(path) {
            let before = &f.src[..f.tokens[0].start];
            if cfg.confidence <= 0.9
                && before
                    .trim_end()
                    .lines()
                    .rev()
                    .take_while(|l| l.trim_start().starts_with("//"))
                    .any(|l| l.trim_start_matches('/').trim_start().starts_with(&prefix))
            {
                out[i].push(Finding {
                    code: "REVIVE.package-comments",
                    line: before.trim_end().lines().count() + 1,
                    column: 1,
                    message: "package comment is detached; there should be no blank lines between it and the package statement".into(),
                });
            } else {
                missing = true;
            }
        }
    }
    if !found
        && missing
        && let Some(&i) = indexes.iter().min_by_key(|&&i| files[i].0)
    {
        out[i].push(files[i].1.finding(
            0,
            "REVIVE.package-comments",
            "should have a package comment",
        ));
    }
}

struct Analyzer<'a, 's> {
    path: &'a Path,
    go121: &'a OnceCell<bool>,
    f: &'a File<'s>,
    cfg: &'a Rules<'a>,
    out: &'a mut Vec<Finding>,
    test: bool,
    sort: &'a HashMap<&'s str, u8>,
    local_types: &'a HashSet<&'s str>,
    receivers: HashMap<&'s str, &'s str>,
}

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_alphabetic() || c == '_')
}
fn public(s: &str) -> bool {
    s.starts_with(char::is_uppercase)
}

fn receiver(f: &File<'_>, open: usize) -> (Option<usize>, usize) {
    let mut ty = open + 1;
    let name = if ident(f.text(ty)) && (f.text(ty + 1) == "*" || ident(f.text(ty + 1))) {
        ty += 1;
        Some(open + 1)
    } else {
        None
    };
    (name, ty + usize::from(f.text(ty) == "*"))
}

// Split at the current nesting level only. A newline acts as a semicolon
// after tokens which can finish a Go declaration or field.
fn parts(f: &File<'_>, start: usize, end: usize, commas: bool) -> Vec<(usize, usize)> {
    let (mut a, mut i) = (start, start);
    let mut result = vec![];
    while i < end {
        if matches!(f.text(i), "(" | "[" | "{") {
            i = f.pair(i).unwrap();
        }
        if (commas && f.text(i) == ",") || (!commas && f.text(i) == ";") {
            if a < i {
                result.push((a, i));
            }
            a = i + 1;
        } else if !commas
            && i + 1 < end
            && f.tokens[i + 1].line > f.tokens[i].line
            && !matches!(
                f.text(i),
                "," | "."
                    | "="
                    | "+"
                    | "-"
                    | "*"
                    | "/"
                    | "|"
                    | "&"
                    | "^"
                    | "<<"
                    | ">>"
                    | "||"
                    | "&&"
                    | "~"
                    | "chan"
            )
        {
            result.push((a, i + 1));
            a = i + 1;
        }
        i += 1;
    }
    if a < end {
        result.push((a, end));
    }
    result
}

fn field_type(f: &File<'_>, start: usize, end: usize) -> usize {
    if start + 1 >= end
        || !ident(f.text(start))
        || matches!(
            f.text(start),
            "func" | "struct" | "interface" | "map" | "chan"
        )
        || f.text(start + 1) == "."
        || f.text(start + 1).starts_with(['"', '`'])
        || (f.text(start + 1) == "[" && f.pair(start + 1) == Some(end - 1))
    {
        start
    } else {
        start + 1
    }
}

struct Field {
    start: usize,
    ty: usize,
    end: usize,
}

fn params(f: &File<'_>, p: usize) -> Vec<Field> {
    let mut fields = vec![];
    let mut start = p + 1;
    let end = f.pair(p).unwrap();
    let spans = parts(f, start, end, true);
    let named = spans.iter().any(|&(a, b)| field_type(f, a, b) > a);
    for (a, b) in spans {
        let ty = field_type(f, a, b);
        if named && a == ty && b == a + 1 {
            continue;
        }
        fields.push(Field { start, ty, end: b });
        start = b + 1;
    }
    fields
}

impl<'s> Analyzer<'_, 's> {
    fn run(&mut self) {
        let f = self.f;
        let mut depth = 0;
        let mut declarations = Vec::new();
        for (i, t) in f.tokens.iter().enumerate() {
            match t.text {
                "{" => depth += 1,
                "}" => depth -= 1,
                "(" if i > 0 && matches!(f.text(i - 1), "var" | "const" | "type") => {
                    declarations.push((f.pair(i).unwrap(), depth));
                }
                ")" if declarations.last() == Some(&(i, depth)) => {
                    declarations.pop();
                }
                "func" => self.function(i),
                "import" => self.imports(i),
                "context"
                    if f.text(i + 1) == "."
                        && f.text(i + 2) == "WithValue"
                        && f.text(i + 3) == "("
                        && self.cfg.on("context-keys-type")
                        && f.import("context", "context") == Some("context")
                        && let Some((_, "built-in type string")) =
                            crate::staticcheck::context_key(f, i + 3) =>
                {
                    self.out.push(f.finding(
                        i,
                        "REVIVE.context-keys-type",
                        "should not use basic type string as key in context.WithValue",
                    ));
                }
                "if" | "for" if i == 0 || f.text(i - 1) != "else" => self.flow(i),
                "log"
                    if i > 0
                        && !matches!(f.text(i - 1), "." | ":" | "defer" | "go")
                        && f.text(i + 1) == "."
                        && matches!(f.text(i + 2), "Fatal" | "Fatalf" | "Fatalln")
                        && f.text(i + 3) == "("
                        && self.cfg.on("unreachable-code") =>
                {
                    let end = f.pair(i + 3).unwrap();
                    if f.tokens.get(end + 1).is_some_and(|n| {
                        n.line > f.tokens[end].line
                            && !matches!(n.text, "}" | "case" | "default" | "return")
                            && f.text(end + 2) != ":"
                    }) {
                        self.out.push(f.finding(
                            i,
                            "REVIVE.unreachable-code",
                            "unreachable code after this statement",
                        ));
                    }
                }
                "interface" if f.text(i + 1) == "{" && self.cfg.on("var-naming") => {
                    for (a, b) in parts(f, i + 2, f.pair(i + 1).unwrap(), false) {
                        if f.text(a + 1) != "(" {
                            continue;
                        }
                        let result = f.pair(a + 1).unwrap() + 1;
                        for (p, label) in [
                            (a + 1, "interface method parameter"),
                            (result, "interface method result"),
                        ] {
                            if p < b && f.text(p) == "(" {
                                for fld in params(f, p) {
                                    for n in (fld.start..fld.ty).step_by(2) {
                                        self.name(n, label);
                                    }
                                }
                            }
                        }
                    }
                }
                "type" | "var" | "const" if f.text(i + 1) != ")" => self.declaration(i, depth == 0),
                "struct" if f.text(i + 1) == "{" => {
                    for (a, b) in parts(f, i + 2, f.pair(i + 1).unwrap(), false) {
                        let mut last = a;
                        while last + 1 < b && f.text(last + 1) == "," {
                            last += 2;
                        }
                        if field_type(f, last, b) > last {
                            for n in (a..=last).step_by(2) {
                                self.name(n, "struct field");
                            }
                        }
                    }
                }
                ":=" | "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<="
                | ">>=" | "&^="
                    if i > 0 =>
                {
                    let mut start = i - 1;
                    while start >= 2 && f.text(start - 1) == "," && ident(f.text(start - 2)) {
                        start -= 2;
                    }
                    if t.text != ":="
                        && (depth == 0
                            || declarations.last().is_some_and(|&(_, d)| d == depth)
                            || (start > 0
                                && f.tokens[start - 1].line == f.tokens[start].line
                                && !matches!(
                                    f.text(start - 1),
                                    "{" | ";" | ":" | "if" | "for" | "switch"
                                )))
                    {
                        continue;
                    }
                    for n in (start..i).step_by(2) {
                        if n > 0 && matches!(f.text(n - 1), "." | "var" | "const" | "type") {
                            continue;
                        }
                        if t.text == ":=" {
                            self.name(
                                n,
                                if f.text(i + 1) == "range" {
                                    "range var"
                                } else {
                                    "var"
                                },
                            );
                        }
                        if f.text(i + 1) != "range" {
                            self.builtin(n, start);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn imports(&mut self, i: usize) {
        let f = self.f;
        let group = f.text(i + 1) == "(";
        let mut j = i + 1 + usize::from(group);
        let end = if group { f.pair(i + 1).unwrap() } else { j + 1 };
        let mut prev_blank = None;
        while j < end {
            let alias = f.text(j);
            if !matches!(alias, "_" | ".") {
                j += 1;
                continue;
            }
            let path = f.text(j + 1).trim_matches(['"', '`']);
            let line = f.tokens[j].line;
            if alias == "."
                && self.cfg.on("dot-imports")
                && !self.cfg.args("dot-imports")[0]["allowedPackages"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|p| p == path))
            {
                self.out
                    .push(f.finding(j, "REVIVE.dot-imports", "should not use dot imports"));
            }
            if alias == "_" && !self.test && f.text(1) != "main" && self.cfg.on("blank-imports") {
                if prev_blank != Some(line - 1)
                    && !(path == "embed" && f.src.contains("//go:embed "))
                    && doc(f, j).is_none()
                    && !f.src[f.tokens[j].start..]
                        .lines()
                        .next()
                        .is_some_and(|s| s.contains("//") || s.contains("/*"))
                {
                    self.out.push(f.finding(
                        j,
                        "REVIVE.blank-imports",
                        "a blank import should be only in a main or test package, or have a comment justifying it",
                    ));
                }
                prev_blank = (path != "embed").then_some(line);
            }
            j += 2;
        }
    }

    fn variable(&mut self, a: usize, b: usize, top: bool) {
        let f = self.f;
        let name = f.text(a);
        let mut eq = a + 1;
        while eq < b && f.text(eq) != "=" {
            if f.tokens[eq].line != f.tokens[a].line || matches!(f.text(eq), ";" | "}" | ")") {
                return;
            }
            if matches!(f.text(eq), "(" | "[" | "{") {
                eq = f.pair(eq).unwrap();
            }
            eq += 1;
        }
        let rhs = eq + 1;
        if rhs >= b {
            return;
        }
        if top
            && self.cfg.confidence <= 0.9
            && self.cfg.on("error-naming")
            && f.text(rhs + 1) == "."
            && f.text(rhs + 3) == "("
            && matches!(
                (f.text(rhs), f.text(rhs + 2)),
                ("fmt", "Errorf") | ("errors", "New")
            )
        {
            let prefix = if public(name) { "Err" } else { "err" };
            if !name.starts_with(prefix) {
                self.out.push(f.finding(
                    a,
                    "REVIVE.error-naming",
                    format!("error var {name} should have name of the form {prefix}Foo"),
                ));
            }
        }
        let signed = matches!(f.text(rhs), "+" | "-") && f.text(rhs + 1).parse::<i64>().is_ok();
        let last = rhs + usize::from(signed);
        if eq == a + 1
            || !self.cfg.on("var-declaration")
            || f.tokens.get(last + 1).is_some_and(|t| {
                t.line == f.tokens[last].line && !matches!(t.text, ";" | "}" | ")")
            })
        {
            return;
        }
        let typ = f.text(a + 1);
        let val = f.text(rhs);
        if val == "nil"
            || (!matches!(typ, "any" | "interface")
                && matches!(
                    val,
                    "0" | "0." | "0.0" | "0i" | "\"\"" | "``" | r"'\x00'" | r"'\000'"
                ))
        {
            if self.cfg.confidence <= 0.9 {
                self.out.push(f.finding(
                    rhs,
                    "REVIVE.var-declaration",
                    format!(
                        "should drop = {val} from declaration of var {name}; it is the zero value"
                    ),
                ));
            }
        } else if self.cfg.confidence <= 0.8
            && ((typ == "string" && val.starts_with(['"', '`']))
                || (typ == "int" && (signed || val.parse::<i64>().is_ok()))
                || (typ == "bool" && matches!(val, "true" | "false")))
        {
            self.out.push(f.finding(
                a + 1,
                "REVIVE.var-declaration",
                format!("should omit type {typ} from declaration of var {name}; it will be inferred from the right-hand side"),
            ));
        }
    }

    fn flow(&mut self, mut i: usize) {
        let f = self.f;
        let mut init = false;
        let mut prior_falls_through = false;
        loop {
            let mut j = i + 1;
            while f.text(j) != "{" {
                match f.text(j) {
                    "(" | "[" => j = f.pair(j).unwrap(),
                    "" | "}" | "func" | "struct" | "interface" => return,
                    ":=" => init = true,
                    _ => (),
                }
                j += 1;
            }
            let end = f.pair(j).unwrap();
            if end == j + 1 && self.cfg.on("empty-block") {
                let range = (i + 1..j).find(|&k| f.text(k) == "range");
                if (f.text(i) == "if"
                    || (range != Some(i + 1) && f.text(j - 1) != ")" && f.text(j - 1) != "]"))
                    && !matches!(f.text(end + 1), "." | "[" | ")" | "==" | "!=")
                {
                    self.out.push(f.finding(
                        if range.is_some() { i } else { j },
                        "REVIVE.empty-block",
                        "this block is empty, you can remove it",
                    ));
                }
            }
            if f.text(i) != "if" || f.text(end + 1) != "else" {
                return;
            }
            let last = parts(f, j + 1, end, false).last().map_or(j, |&(a, _)| a);
            let reason = match f.text(last) {
                "return" => "a return statement".to_string(),
                "break" | "continue" | "goto" => format!("a {} statement", f.text(last)),
                "panic" if f.text(last + 1) == "(" => "call to panic function".into(),
                pkg @ ("log" | "os")
                    if f.text(last + 1) == "."
                        && matches!(
                            f.text(last + 2),
                            "Exit"
                                | "Fatal"
                                | "Fatalf"
                                | "Fatalln"
                                | "Panic"
                                | "Panicf"
                                | "Panicln"
                        ) =>
                {
                    format!("call to {pkg}.{} function", f.text(last + 2))
                }
                _ => {
                    prior_falls_through = true;
                    String::new()
                }
            };
            i = end + 2;
            if f.text(i) == "if" {
                continue;
            }
            if f.text(i) != "{" {
                return;
            }
            if f.text(i + 1) == "}" && self.cfg.on("empty-block") {
                self.out.push(f.finding(
                    i,
                    "REVIVE.empty-block",
                    "this block is empty, you can remove it",
                ));
            }
            let (rule, code) = if f.text(last) == "return" {
                ("indent-error-flow", "REVIVE.indent-error-flow")
            } else {
                ("superfluous-else", "REVIVE.superfluous-else")
            };
            if !prior_falls_through && self.cfg.on(rule) {
                let tail = if init {
                    " (move short variable declaration to its own line if necessary)"
                } else {
                    ""
                };
                self.out.push(f.finding(
                    i,
                    code,
                    format!(
                        "if block ends with {reason}, so drop this else and outdent its block{tail}"
                    ),
                ));
            }
            return;
        }
    }

    fn importable(&self) -> bool {
        !self.test && self.f.text(1) != "main" && self.cfg.on("exported")
    }

    fn declaration(&mut self, i: usize, top: bool) {
        let f = self.f;
        let kind = f.text(i);
        let group = f.text(i + 1) == "(";
        let specs = if group {
            parts(f, i + 2, f.pair(i + 1).unwrap(), false)
        } else {
            vec![(i + 1, f.tokens.len())]
        };
        let outer = doc(f, i).filter(|d| !d.text.is_empty());
        let mut missing = false;
        for (a, b) in specs {
            if !ident(f.text(a)) {
                continue;
            }
            let mut last = a;
            if kind != "type" {
                while last + 2 < b && f.text(last + 1) == "," && ident(f.text(last + 2)) {
                    last += 2;
                }
            }
            for n in (a..=last).step_by(2) {
                self.name(n, kind);
                self.builtin(n, i);
            }
            if kind == "var" && last == a && f.text(a) != "_" {
                self.variable(a, b, top);
            }
            if !top || !self.importable() {
                continue;
            }
            let inner = if group {
                doc(f, a).filter(|d| !d.text.is_empty())
            } else {
                None
            };
            if kind == "type" {
                self.exported(kind, a, a, None, inner.or(outer), false);
                self.stutter(a, "type");
            } else if let Some(n) = (a + 2..=last).step_by(2).find(|&n| public(f.text(n))) {
                self.out.push(f.finding(
                    a,
                    "REVIVE.exported",
                    format!(
                        "exported {kind} {} should have its own declaration",
                        f.text(n)
                    ),
                ));
            } else if public(f.text(a)) && !(group && outer.is_some()) {
                if inner.is_none() && outer.is_none() {
                    if missing {
                        continue;
                    }
                    missing = true;
                }
                self.exported(kind, a, a, None, inner.or(outer), group);
            }
        }
    }

    fn function(&mut self, i: usize) {
        let f = self.f;
        let Some((name, p)) = signature(f, i) else {
            return;
        };
        let recv = name.filter(|&n| n > i + 1).map(|_| receiver(f, i + 1));
        let inputs = params(f, p);
        let result = f.pair(p).unwrap() + 1;
        let results = if f.text(result) == "(" {
            params(f, result)
        } else {
            vec![]
        };
        let kind = if recv.is_some() { "method" } else { "func" };
        if let Some(n) = name {
            let symbol = f.text(n);
            let test = self.test
                && ["Test", "Benchmark", "Fuzz", "Example"]
                    .iter()
                    .any(|prefix| symbol.starts_with(prefix));
            if !test {
                self.name(n, kind);
            }
            if let Some((Some(id), ty)) = recv {
                self.receiver_name(i, f.text(id), f.text(ty));
            }
            if recv.is_none() {
                self.builtin(n, i);
            }
            if !self.test
                && f.text(1) != "main"
                && self.cfg.on("unexported-return")
                && self.cfg.confidence <= 0.8
                && public(symbol)
                && recv.is_none_or(|(_, ty)| public(f.text(ty)))
            {
                let types = if results.is_empty() {
                    vec![result]
                } else {
                    results.iter().map(|r| r.ty).collect()
                };
                for pos in types {
                    let mut j = pos;
                    while f.text(j) == "*" || (f.text(j) == "[" && f.text(j + 1) == "]") {
                        j += if f.text(j) == "*" { 1 } else { 2 };
                    }
                    if self.local_types.contains(f.text(j)) && !matches!(f.text(j + 1), "." | "[") {
                        let typ = format!(
                            "{}{}.{}",
                            &f.src[f.tokens[pos].start..f.tokens[j].start],
                            f.text(1),
                            f.text(j)
                        );
                        self.out.push(f.finding(
                            pos,
                            "REVIVE.unexported-return",
                            format!("exported {kind} {symbol} returns unexported type {typ}, which can be annoying to use"),
                        ));
                        break;
                    }
                }
            }
            if self.importable() {
                self.exported(
                    if recv.is_some() { "method" } else { "function" },
                    n,
                    i,
                    recv.map(|(_, ty)| f.text(ty)),
                    doc(f, i),
                    false,
                );
                if recv.is_none() {
                    self.stutter(n, "func");
                }
            }
            if !test && self.cfg.on("var-naming") {
                for (label, group) in [("parameter", &inputs), ("result", &results)] {
                    for field in group {
                        for j in (field.start..field.ty).step_by(2) {
                            self.name(j, &format!("{kind} {label}"));
                        }
                    }
                }
            }
            if self.cfg.confidence <= 0.9
                && self.cfg.on("error-return")
                && results.len() > 1
                && results
                    .iter()
                    .any(|r| f.text(r.ty) == "error" && r.ty + 1 == r.end)
                && results.last().is_some_and(|r| f.text(r.ty) != "error")
            {
                self.out.push(f.finding(
                    i,
                    "REVIVE.error-return",
                    "error should be the last type when returning multiple items",
                ));
            }
            if self.cfg.confidence <= 0.9 && self.cfg.on("context-as-argument") {
                let before = self.cfg.args("context-as-argument")[0]["allowTypesBefore"].as_str();
                for pair in inputs.windows(2) {
                    let (prev, field) = (&pair[0], &pair[1]);
                    if f.text(field.ty) == "context"
                        && f.text(field.ty + 1) == "."
                        && f.text(field.ty + 2) == "Context"
                    {
                        let prev_type = &f.src[f.tokens[prev.ty].start..f.tokens[prev.end].start];
                        if prev_type.trim() == "context.Context"
                            || before.is_some_and(|s| s.split(',').any(|x| x == prev_type.trim()))
                        {
                            continue;
                        }
                        self.out.push(f.finding(
                            field.start,
                            "REVIVE.context-as-argument",
                            "context.Context should be the first parameter of a function",
                        ));
                        break;
                    }
                }
            }
        }
        for field in inputs.iter().chain(&results) {
            for n in (field.start..field.ty).step_by(2) {
                self.builtin(n, n);
            }
        }
        if !self.cfg.on("unused-parameter")
            || !inputs.iter().any(|a| a.start < a.ty)
            || (name.is_none() && i > 0 && matches!(f.text(i - 1), "]" | ")" | "*" | "type"))
        {
            return;
        }
        let Some(body) = function_body(f, result) else {
            return;
        };
        let end = f.pair(body).unwrap();
        let mut unused: HashSet<_> = inputs
            .iter()
            .flat_map(|p| (p.start..p.ty).step_by(2).map(|n| f.text(n)))
            .collect();
        unused.remove("_");
        let mut blocks = Vec::new();
        let mut shadowed = HashMap::new();
        for j in body + 1..end {
            let key = f.text(j);
            if key == "{" {
                blocks.push(f.pair(j).unwrap());
            } else if key == "}" {
                blocks.pop();
            } else if f.text(j - 1) != "."
                && unused.contains(key)
                && !shadowed.get(key).is_some_and(|&close| j < close)
            {
                // A short declaration in a nested block creates a local name.
                // Its right side is evaluated before that name enters scope.
                let mut a = j;
                while a > body + 2 && f.text(a - 1) == "," && ident(f.text(a - 2)) {
                    a -= 2;
                }
                let mut op = j + 1;
                while f.text(op) == "," && ident(f.text(op + 1)) {
                    op += 2;
                }
                if let Some(&close) = blocks.last()
                    && f.text(op) == ":="
                    && (matches!(f.text(a - 1), "{" | ";")
                        || f.tokens[a - 1].line < f.tokens[a].line)
                    && !parts(f, op + 1, close, false)
                        .first()
                        .is_some_and(|&(start, end)| {
                            (start..end).any(|k| f.text(k) == key && f.text(k - 1) != ".")
                        })
                {
                    shadowed.insert(key, close);
                } else {
                    unused.remove(key);
                }
            }
            if unused.is_empty() {
                return;
            }
        }
        for field in inputs {
            for n in (field.start..field.ty).step_by(2) {
                let key = f.text(n);
                if !unused.contains(key)
                    || f.src[f.tokens[n].start..]
                        .lines()
                        .next()
                        .is_some_and(|s| s.contains("//revive:disable-line:unused-parameter"))
                    || self
                        .cfg
                        .allow_unused
                        .as_ref()
                        .is_some_and(|re| re.is_match(key))
                {
                    continue;
                }
                let hint = self
                    .cfg
                    .allow_unused
                    .as_ref()
                    .map_or_else(|| "as _".into(), |r| format!("to match {r}"));
                self.out.push(f.finding(
                    n,
                    "REVIVE.unused-parameter",
                    format!("parameter '{key}' seems to be unused, consider removing or renaming it {hint}"),
                ));
            }
        }
    }

    fn exported(
        &mut self,
        kind: &str,
        id: usize,
        at: usize,
        recv: Option<&str>,
        docs: Option<Doc<'_>>,
        group: bool,
    ) {
        let f = self.f;
        let name = f.text(id);
        if !public(name) {
            return;
        }
        let skip = match kind {
            "type" => "disableChecksOnTypes",
            "var" => "disableChecksOnVariables",
            "const" => "disableChecksOnConstants",
            "function" => "disableChecksOnFunctions",
            _ => "disableChecksOnMethods",
        };
        if self.cfg.option(skip) {
            return;
        }
        if let Some(ty) = recv
            && ((!public(ty) && !self.cfg.option("checkPrivateReceivers"))
                || matches!(
                    name,
                    "Error" | "Read" | "ServeHTTP" | "String" | "Write" | "Unwrap"
                )
                || (matches!(name, "Len" | "Less" | "Swap") && self.sort.get(ty) == Some(&7)))
        {
            return;
        }
        let label = recv.map_or_else(|| name.into(), |ty| format!("{ty}.{name}"));
        let Some(d) = docs.filter(|d| !d.text.is_empty()) else {
            let block = if group && kind == "const" {
                " (or a comment on this block)"
            } else {
                ""
            };
            self.out.push(f.finding(
                at,
                "REVIVE.exported",
                format!("exported {kind} {label} should have comment{block} or be unexported"),
            ));
            return;
        };
        let mut line = d.text;
        if kind == "type" {
            for article in ["A", "An", "The", "This"] {
                if article != name
                    && let Some(tail) = line.strip_prefix(article).and_then(|s| s.strip_prefix(' '))
                {
                    line = tail;
                    break;
                }
            }
        }
        if line.strip_prefix(name).is_some_and(|t| t.starts_with(' ')) {
            return;
        }
        let article = if kind == "type" {
            " (with optional leading article)"
        } else {
            ""
        };
        let mut hint = String::new();
        if let Some((word, _)) = line.split_once(' ')
            && word.eq_ignore_ascii_case(name)
        {
            let reason = if word.chars().skip(1).eq(name.chars().skip(1)) {
                "to match its exported status"
            } else {
                "by using its correct casing"
            };
            hint = format!(" {reason}, not \"{word} ...\"");
        } else if self.cfg.confidence > 0.8 {
            return;
        }
        self.out.push(Finding {
            line: d.line,
            column: d.column,
            code: "REVIVE.exported",
            message: format!("comment on exported {kind} {label} should be of the form \"{name} ...\"{article}{hint}"),
        });
    }

    fn stutter(&mut self, id: usize, kind: &str) {
        let pkg = self.f.text(1);
        let name = self.f.text(id);
        if self.cfg.confidence > 0.8 || !public(name) || self.cfg.option("disableStutteringCheck") {
            return;
        }
        if let Some((prefix, rest)) = name.split_at_checked(pkg.len())
            && prefix.eq_ignore_ascii_case(pkg)
            && (public(rest) || rest.starts_with('_'))
        {
            let wording = if self.cfg.option("sayRepetitiveInsteadOfStutters") {
                "is repetitive"
            } else {
                "stutters"
            };
            self.out.push(self.f.finding(
                id,
                "REVIVE.exported",
                format!("{kind} name will be used as {pkg}.{name} by other packages, and that {wording}; consider calling this {rest}"),
            ));
        }
    }

    fn receiver_name(&mut self, i: usize, name: &'s str, ty: &'s str) {
        if !self.cfg.on("receiver-naming") {
            return;
        }
        let limit = self.cfg.args("receiver-naming")[0]["maxLength"].as_u64();
        let msg = if name == "_" {
            "receiver name should not be an underscore, omit the name if it is unused".into()
        } else if matches!(name, "this" | "self") {
            r#"receiver name should be a reflection of its identity; don't use generic names such as "this" or "self""#.into()
        } else if let Some(n) = limit
            && name.len() > n as usize
        {
            format!("receiver name {name} is longer than {n} characters")
        } else if let Some(prev) = self.receivers.get(ty)
            && *prev != name
        {
            format!(
                "receiver name {name} should be consistent with previous receiver name {prev} for {ty}"
            )
        } else {
            self.receivers.insert(ty, name);
            return;
        };
        self.out
            .push(self.f.finding(i, "REVIVE.receiver-naming", msg));
    }

    fn builtin(&mut self, i: usize, blame: usize) {
        if !self.cfg.on("redefines-builtin-id") {
            return;
        }
        let s = self.f.text(i);
        let kind = match s {
            "min" | "max" | "clear"
                if !self
                    .go121
                    .get_or_init(|| supports_min_max(self.path).unwrap_or(true)) =>
            {
                return;
            }
            "append" | "cap" | "close" | "complex" | "copy" | "delete" | "imag" | "len"
            | "make" | "new" | "panic" | "print" | "println" | "real" | "recover" | "clear"
            | "max" | "min" => "function",
            "bool" | "byte" | "comparable" | "complex128" | "complex64" | "error" | "float32"
            | "float64" | "int" | "int8" | "int16" | "int32" | "int64" | "rune" | "string"
            | "uint" | "uint8" | "uint16" | "uint32" | "uint64" | "uintptr" | "any" => "type",
            _ => return,
        };
        self.out.push(self.f.finding(
            blame,
            "REVIVE.redefines-builtin-id",
            format!("redefinition of the built-in {kind} {s}"),
        ));
    }

    fn name(&mut self, i: usize, kind: &str) {
        let s = self.f.text(i);
        if !self.cfg.on("var-naming")
            || matches!(s, "_" | "LastInsertId" | "kWh")
            || s.chars().all(char::is_lowercase)
        {
            return;
        }
        let args = self.cfg.args("var-naming");
        let caps = s
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if kind == "const" && caps && args[2][0]["upperCaseConst"] == true {
            return;
        }
        let (confidence, msg) = if caps && s.len() > 5 && s.contains('_') {
            (0.8, "don't use ALL_CAPS in Go names; use CamelCase".into())
        } else {
            let fix = proper_name(s, args);
            if s == fix {
                return;
            }
            if s.len() > 2 && s.chars().skip(1).any(|c| c == '_') {
                (
                    0.9,
                    format!("don't use underscores in Go names; {kind} {s} should be {fix}"),
                )
            } else {
                (0.8, format!("{kind} {s} should be {fix}"))
            }
        };
        if self.cfg.confidence <= confidence {
            self.out.push(self.f.finding(i, "REVIVE.var-naming", msg));
        }
    }
}

pub(crate) fn signature(f: &File<'_>, i: usize) -> Option<(Option<usize>, usize)> {
    let mut p = i + 1;
    if f.text(p) == "(" {
        let candidate = f.pair(p).unwrap() + 1;
        if ident(f.text(candidate)) && f.text(candidate) != "func" && f.text(candidate + 1) == "(" {
            p = candidate;
        }
    }
    let name = if ident(f.text(p)) {
        let n = p;
        p += 1;
        if f.text(p) == "[" {
            p = f.pair(p).unwrap() + 1;
        }
        Some(n)
    } else {
        None
    };
    if f.text(p) != "(" {
        return None;
    }
    Some((name, p))
}

pub(crate) fn parameter_names(f: &File<'_>, p: usize) -> impl Iterator<Item = usize> {
    params(f, p)
        .into_iter()
        .flat_map(|field| (field.start..field.ty).step_by(2))
}

pub(crate) fn function_body(f: &File<'_>, mut j: usize) -> Option<usize> {
    while f.tokens.get(j)?.line == f.tokens[j - 1].line {
        match f.text(j) {
            "{" => return Some(j),
            "(" | "[" => j = f.pair(j)? + 1,
            "struct" | "interface" if f.text(j + 1) == "{" => j = f.pair(j + 1)? + 1,
            "." | "*" | "<-" => j += 1,
            s if ident(s) => j += 1,
            _ => return None,
        }
    }
    None
}

fn proper_name(s: &str, args: &Value) -> String {
    const INITIALS: &[&str] = &[
        "ACL", "API", "ASCII", "CPU", "CSS", "DNS", "EOF", "GUID", "HTML", "HTTP", "HTTPS", "ID",
        "IDS", "IP", "JSON", "LHS", "QPS", "RAM", "RHS", "RPC", "SLA", "SMTP", "SQL", "SSH", "TCP",
        "TLS", "TTL", "UDP", "UI", "UID", "UUID", "URI", "URL", "UTF8", "VM", "XML", "XMPP",
        "XSRF", "XSS",
    ];
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(first) = it.next() {
        let mut word = String::from(first);
        let mut prev = first;
        while let Some(&next) = it.peek() {
            if next == '_' || (prev.is_lowercase() && !next.is_lowercase()) {
                break;
            }
            word.push(next);
            prev = next;
            it.next();
        }
        let upper = word.to_uppercase();
        let listed = |i: usize| {
            args[i]
                .as_array()
                .is_some_and(|items| items.iter().any(|v| v == &upper))
        };
        if args[2][0]["skipInitialismNameChecks"] != true
            && (INITIALS.contains(&upper.as_str()) || listed(1))
            && !listed(0)
        {
            if out.is_empty() && first.is_lowercase() {
                out.push_str(&upper.to_lowercase());
            } else if upper == "IDS" {
                out.push_str("IDs");
            } else {
                out.push_str(&upper);
            }
        } else if !out.is_empty() && word.to_lowercase() == word {
            out.extend(first.to_uppercase());
            out.push_str(&word[first.len_utf8()..]);
        } else {
            out.push_str(&word);
        }
        if it.peek() == Some(&'_') {
            while it.peek() == Some(&'_') {
                it.next();
            }
            if prev.is_ascii_digit() && it.peek().is_some_and(char::is_ascii_digit) {
                out.push('_');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(src: &[(&str, &str)], v: Value) -> Vec<(String, Finding)> {
        let files: Vec<_> = src
            .iter()
            .map(|(path, s)| (Path::new(path), File::parse(s).unwrap()))
            .collect();
        let mut out: Vec<Vec<Finding>> = files.iter().map(|_| vec![]).collect();
        check_package(&files, &mut out, &v);
        out.into_iter()
            .enumerate()
            .flat_map(|(i, items)| {
                items
                    .into_iter()
                    .map(move |item| (src[i].0.to_owned(), item))
            })
            .collect()
    }

    #[test]
    fn comments_are_checked_across_a_package() {
        let src = [
            ("two.go", "package lib\nfunc Exported(){}"),
            (
                "one.go",
                "// Package lib documents it.\npackage lib\n// Thing is public.\ntype Thing int",
            ),
        ];
        let r = run(&src, Value::Null);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].1.code, "REVIVE.exported");
        assert_eq!(
            r[0].1.message,
            "exported function Exported should have comment or be unexported"
        );
        let r = run(&[("z.go", "package p"), ("a.go", "package p")], Value::Null);
        assert_eq!(
            (r.len(), r[0].0.as_str(), r[0].1.code),
            (1, "a.go", "REVIVE.package-comments")
        );
    }

    #[test]
    fn names_are_linted_by_declaration_kind() {
        let src = "package p\ntype HttpClient struct { UserId int }\nfunc (r *HttpClient) GetUrl(user_id string) { ipAddr := user_id; print(ipAddr) }";
        let r = run(&[("x.go", src)], json!({"rules":[{"name":"var-naming"}]}));
        assert_eq!(
            r.iter()
                .map(|(_, f)| f.message.as_str())
                .collect::<Vec<_>>(),
            [
                "type HttpClient should be HTTPClient",
                "struct field UserId should be UserID",
                "method GetUrl should be GetURL",
                "don't use underscores in Go names; method parameter user_id should be userID"
            ]
        );
    }

    #[test]
    fn unused_parameters_in_declarations_and_literals() {
        let src = "package p\nfunc f(a,b int, x string){\n _ = func(ignored int){print(a)}\n print(v.x)\n}\nfunc g(int,string){}";
        let r = run(
            &[("f.go", src)],
            json!({"rules":[{"name":"unused-parameter"}]}),
        );
        assert_eq!(
            r.iter()
                .map(|(_, f)| (f.line, f.column))
                .collect::<Vec<_>>(),
            [(2, 10), (2, 17), (3, 11)]
        );
    }

    #[test]
    fn comments_are_located_at_the_doc_or_the_declaration() {
        let src = "package p\n// Bad docs\nfunc (t *T) ReadURL() {}\nconst (\n A=1\n B=2\n)\nfunc (u private) Exposed() {}";
        let r = run(&[("f.go", src)], json!({"rules":[{"name":"exported"}]}));
        assert_eq!(
            r.iter()
                .map(|(_, f)| (f.line, f.column))
                .collect::<Vec<_>>(),
            [(2, 1), (5, 2)]
        );
        assert_eq!(
            r[1].1.message,
            "exported const A should have comment (or a comment on this block) or be unexported"
        );
    }

    #[test]
    fn conditional_branches_and_scoped_initializers() {
        let src = "package p\nfunc f(b bool) {\n if x:=b; x { return } else {print(1)}\n if b {print(1)} else if b {return} else {print(2)}\n if b {panic(1)} else {print(2)}\n}";
        let r = run(
            &[("p.go", src)],
            json!({"rules":[{"name":"indent-error-flow"},{"name":"superfluous-else"}]}),
        );
        assert_eq!(r.len(), 2);
        assert!(
            r[0].1
                .message
                .ends_with("(move short variable declaration to its own line if necessary)")
        );
        assert_eq!(r[1].1.code, "REVIVE.superfluous-else");
    }

    #[test]
    fn imports_and_inferred_variables() {
        let src = "package p\nimport (\n _ \"pkg/x\"\n _ \"pkg/y\"\n . \"pkg/z\"\n)\nvar k int = 0\nvar Token = errors.New(\"bad\")";
        let rules = json!({"rules":[{"name":"blank-imports"},{"name":"dot-imports"},{"name":"var-declaration"},{"name":"error-naming"}]});
        let r = run(&[("p.go", src)], rules);
        assert_eq!(
            r.iter().map(|(_, f)| f.line).collect::<Vec<_>>(),
            [3, 5, 7, 8]
        );
    }

    #[test]
    fn generated_files_are_not_selected_to_report_package_docs() {
        let src = [
            (
                "a.pb.go",
                "// Code generated by a tool. DO NOT EDIT.\npackage p",
            ),
            ("b.go", "package p"),
        ];
        let r = run(&src, Value::Null);
        assert_eq!((r.len(), r[0].0.as_str()), (1, "b.go"));
    }

    #[test]
    fn local_types_and_assignments_follow_their_own_scopes() {
        let src = [
            ("a.go", "package p\ntype (\n local struct{}\n Public int\n)"),
            (
                "b.go",
                "package p\nfunc New() (*local,error) {\n var n int = -1\n if n == 1 {\n len = n\n }\n return nil,nil\n}",
            ),
        ];
        let rules = json!({"rules":[{"name":"var-declaration"},{"name":"redefines-builtin-id"},{"name":"unexported-return"}]});
        let r = run(&src, rules);
        assert_eq!(
            r.iter().map(|(_, f)| (f.line, f.code)).collect::<Vec<_>>(),
            [
                (2, "REVIVE.unexported-return"),
                (3, "REVIVE.var-declaration"),
                (5, "REVIVE.redefines-builtin-id"),
            ]
        );
    }

    #[test]
    fn nested_short_declarations_can_shadow_parameters() {
        let src = "package p\nfunc f(err error){\n if ok {\n a, err := g()\n print(a, err)\n }\n}\nfunc g(err error) { if ok { x,err := f(err); print(x,err) } }";
        let r = run(
            &[("a.go", src)],
            json!({"rules":[{"name":"unused-parameter"}]}),
        );
        assert_eq!(r.iter().map(|(_, f)| f.line).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn fatal_allows_required_returns_and_does_not_scan_case_clauses() {
        let src = "package p\nfunc f() string {\n switch x {\n default:\n log.Fatal(1)\n os.Exit(1)\n }\n log.Fatal(2)\n return \"\"\n}";
        let r = run(
            &[("a.go", src)],
            json!({"rules":[{"name":"unreachable-code"}]}),
        );
        assert!(r.is_empty());
    }

    #[test]
    fn grouped_declarations_are_not_assignments() {
        let src = "package p\nfunc f(){\n const (\n len = 2\n cap = 3\n )\n}";
        let r = run(
            &[("f.go", src)],
            json!({"rules":[{"name":"redefines-builtin-id"}]}),
        );
        assert_eq!(r.iter().map(|(_, v)| v.line).collect::<Vec<_>>(), [3, 3]);
    }

    #[test]
    fn configurable_style_checks_keep_confidence_and_custom_functions() {
        let src = "package p\nfunc check() {\n errors.New(\"GitHub issue\")\n errors.New(\"Invalid key\")\n custom.Fail(\"bad.\")\n}";
        let cfg = json!({"confidence":0.6,"rules":[{"name":"error-strings","arguments":["custom.Fail"]}]});
        assert!(warnings(&cfg).is_empty());
        let r = run(&[("a.go", src)], cfg);
        assert_eq!(
            r.iter().map(|(_, f)| (f.line, f.code)).collect::<Vec<_>>(),
            [(4, "STYLE003"), (5, "STYLE003")]
        );
    }

    #[test]
    fn explicit_rule_options_are_checked() {
        let cfg = json!({"rules":[
            {"name":"context-as-argument","arguments":[{"allowTypesBefore":"*testing.T"}]},
            {"name":"unused-parameter","arguments":[{"allowRegex":"^_"}]},
            {"name":"exported","arguments":["futureOption"]},
        ]});
        let src = "package p\nfunc test(_t *testing.T,_ctx context.Context){}\nfunc other(_n int,_ctx context.Context){}";
        assert_eq!(warnings(&cfg).len(), 1);
        let r = run(&[("a.go", src)], cfg);
        assert_eq!(r.iter().map(|(_, f)| f.line).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn old_style_codes_keep_compatible_run_messages() {
        let r = run(
            &[("f.go", "package p\nfunc f(){count += 1}")],
            json!({"rules":[{"name":"increment-decrement"}]}),
        );
        assert_eq!(
            (r[0].1.code, r[0].1.message.as_str()),
            ("STYLE001", "should replace count += 1 with count++")
        );
    }
}
