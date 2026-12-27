//! Exhaustiveness for Go value switches and map literals. Constants are
//! indexed by their declaring scope and compared by value, not spelling.
mod constants;
mod generic;

use crate::{
    File, Finding,
    errcheck::{
        symbols::Project,
        syntax::{Expr, Scope, Source, Step, end_of, ident, specs},
    },
};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

pub fn warnings(settings: &Value) -> Vec<String> {
    settings
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, v)| !match key.as_str() {
            "default-signifies-exhaustive"
            | "default-case-required"
            | "explicit-exhaustive-switch"
            | "explicit-exhaustive-map"
            | "package-scope-only" => v.is_boolean(),
            "ignore-enum-members" | "ignore-enum-types" => {
                v.as_str().is_some_and(|p| Regex::new(p).is_ok())
            }
            "check" => v.as_array().is_some_and(|list| {
                list.iter()
                    .all(|x| matches!(x.as_str(), Some("map" | "switch")))
            }),
            _ => false,
        })
        .map(|(key, _)| format!("unsupported linters.settings.exhaustive.{key} (ignored)"))
        .collect()
}

struct Config<'a> {
    settings: &'a Value,
    members: Option<Regex>,
    types: Option<Regex>,
    switches: bool,
    maps: bool,
}
impl<'a> Config<'a> {
    fn new(settings: &'a Value) -> Self {
        let filter = |key: &str| {
            settings[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .and_then(|s| Regex::new(s).ok())
        };
        let check = |name: &str| {
            settings["check"]
                .as_array()
                .map_or(name == "switch", |list| list.iter().any(|s| s == name))
        };
        Self {
            settings,
            members: filter("ignore-enum-members"),
            types: filter("ignore-enum-types"),
            switches: check("switch"),
            maps: check("map"),
        }
    }
}

#[derive(Default)]
struct Directives {
    ignore: bool,
    enforce: bool,
    require: Option<bool>,
    error: Option<String>,
}
fn directives(f: &File<'_>, at: usize) -> Directives {
    let mut d = Directives::default();
    let before = &f.src[..f.tokens[at].start];
    let mut lines = before.rsplit('\n');
    lines.next();
    for line in lines.take_while(|l| l.trim_start().starts_with("//")) {
        let Some(text) = line.trim_start().strip_prefix("//exhaustive:") else {
            continue;
        };
        let name = text.split([' ', '\t', '\r']).next().unwrap_or("");
        match name {
            "ignore" => d.ignore = true,
            "enforce" => d.enforce = true,
            "ignore-default-case-required" | "enforce-default-case-required" => {
                let require = name.starts_with("enforce");
                if d.require == Some(!require) {
                    d.error=Some("conflicting directives \"ignore-default-case-required\" and \"enforce-default-case-required\"".into());
                    d.require = Some(true);
                } else {
                    d.require = Some(require);
                }
            }
            _ => d.error = Some(format!("invalid directive {name:?}")),
        }
    }
    if d.ignore && d.enforce {
        d.error = Some("conflicting directives \"ignore\" and \"enforce\"".into());
    }
    d
}

// Follow a chain of qualified type declarations. Re-entering the same
// declaration is a cycle even when the actual type arguments have changed.
#[derive(Default)]
struct TypePath {
    seen: HashSet<String>,
    bytes: usize,
}
impl TypePath {
    fn visit(&mut self, name: &str, args: &[String]) -> bool {
        let mut cost = name.len().saturating_add(size_of::<String>());
        for arg in args {
            cost = cost
                .saturating_add(arg.len())
                .saturating_add(size_of::<String>());
        }
        self.bytes = self.bytes.saturating_add(cost);
        self.bytes <= 4 * 1024 * 1024 && self.seen.insert(name.into())
    }
}

#[derive(Default)]
struct Enums {
    package: String,
    generic: generic::Types,
    types: HashSet<String>,
    aliases: HashMap<String, String>,
    maps: HashMap<String, String>,
    order: HashMap<String, Vec<String>>,
    constants: HashMap<String, (String, String)>,
}
impl Enums {
    fn new(package: &str) -> Self {
        Self {
            package: package.into(),
            ..Self::default()
        }
    }
    fn canonical<'a>(&'a self, mut name: &'a str) -> &'a str {
        let mut path = TypePath::default();
        while let Some(target) = self.aliases.get(name) {
            if !path.visit(name, &[]) {
                return "";
            }
            name = target;
        }
        name
    }
    fn add(&mut self, name: &str, ty: &str, val: String) {
        if name == "_" || self.constants.contains_key(name) {
            return;
        }
        if self.types.contains(ty) {
            self.order.entry(ty.into()).or_default().push(name.into());
        }
        self.constants.insert(name.into(), (ty.into(), val));
    }

    // Defer constants until every file in the scope has contributed its
    // type declarations, aliases and initializers.
    fn index<'a>(
        &mut self,
        s: &Source<'a>,
        start: usize,
        end: usize,
        declarations: &mut constants::Declarations<'a>,
    ) {
        let f = s.f;
        let mut i = start;
        while i < end {
            if f.text(i) == "const" {
                declarations.collect(f, i, end);
            } else if f.text(i) == "type" && !directives(f, i).ignore {
                for at in specs(f, i + 1) {
                    if at >= end || !ident(f.text(at)) || directives(f, at).ignore {
                        continue;
                    }
                    self.generic.declaration(s, at);
                    let name = f.text(at);
                    let head = if f.text(at + 1) == "[" {
                        f.pair(at + 1).unwrap() + 1
                    } else {
                        at + 1
                    };
                    let alias = f.text(head) == "=";
                    let base = head + usize::from(alias);
                    // A parameterized declaration has its own template.
                    // Only an alias can denote an existing named enum.
                    if head != at + 1
                        && (!alias
                            || !ident(f.text(base))
                            || matches!(f.text(base), "map" | "struct" | "interface" | "func"))
                    {
                        continue;
                    }
                    if f.text(base) == "map" && f.text(base + 1) == "[" {
                        self.maps.insert(name.into(), s.ty(base + 2).0);
                    } else if alias && f.text(base) != "interface" {
                        let target = if f.text(base + 1) == "." {
                            s.ty(base).0
                        } else {
                            f.text(base).into()
                        };
                        self.aliases.insert(name.into(), target);
                    } else if ident(f.text(base))
                        && !matches!(
                            f.text(base),
                            "bool"
                                | "complex64"
                                | "complex128"
                                | "struct"
                                | "interface"
                                | "func"
                                | "chan"
                        )
                    {
                        self.types.insert(name.into());
                    }
                }
            }
            i = f.pair(i).filter(|&p| p > i).unwrap_or(i) + 1;
        }
    }

    // Public enum constants from the Go standard library, in API order.
    // Keep aliases together. No GOROOT or Go installation is required.
    fn standard(path: &str) -> Option<Self> {
        let groups: &[(&str, &str)] = match path {
            "reflect" => &[
                (
                    "Kind",
                    "Invalid Bool Int Int8 Int16 Int32 Int64 Uint Uint8 Uint16 Uint32 Uint64 Uintptr Float32 Float64 Complex64 Complex128 Array Chan Func Interface Map Pointer|Ptr Slice String Struct UnsafePointer",
                ),
                ("ChanDir", "RecvDir SendDir BothDir"),
                ("SelectDir", "SelectSend SelectRecv SelectDefault"),
            ],
            "time" => &[
                (
                    "Duration",
                    "Nanosecond Microsecond Millisecond Second Minute Hour",
                ),
                (
                    "Month",
                    "January February March April May June July August September October November December",
                ),
                (
                    "Weekday",
                    "Sunday Monday Tuesday Wednesday Thursday Friday Saturday",
                ),
            ],
            "log/slog" => &[
                ("Level", "LevelDebug LevelInfo LevelWarn LevelError"),
                (
                    "Kind",
                    "KindAny KindBool KindDuration KindFloat64 KindInt64 KindString KindTime KindUint64 KindGroup KindLogValuer",
                ),
            ],
            "math/big" => &[
                ("Accuracy", "Below Exact Above"),
                (
                    "RoundingMode",
                    "ToNearestEven ToNearestAway ToZero AwayFromZero ToNegativeInf ToPositiveInf",
                ),
            ],
            _ => return None,
        };
        let mut data = Self::new(path.rsplit('/').next().unwrap());
        for &(ty, names) in groups {
            data.types.insert(ty.into());
            let basic = match (path, ty) {
                ("reflect", "Kind") => "uint",
                ("time", "Duration") => "int64",
                ("math/big", "Accuracy") => "int8",
                ("math/big", "RoundingMode") => "uint8",
                _ => "int",
            };
            data.generic.bases.insert(ty.into(), basic.into());
            for (index, group) in names.split_whitespace().enumerate() {
                let n = index as i64;
                let value = match ty {
                    "Month" | "ChanDir" | "SelectDir" => n + 1,
                    "Accuracy" => n - 1,
                    "Level" => (n - 1) * 4,
                    "Duration" => [
                        1,
                        1000,
                        1_000_000,
                        1_000_000_000,
                        60_000_000_000,
                        3_600_000_000_000,
                    ][index],
                    _ => n,
                };
                for name in group.split('|') {
                    data.add(name, ty, value.to_string());
                }
            }
        }
        Some(data)
    }

    fn imported(dir: &Path, path: &str) -> Option<Self> {
        if let Some(data) = Self::standard(path) {
            return Some(data);
        }
        let root = crate::modules::package_dir(dir, path)?;
        let src: Vec<_> = crate::go_build::dependency_sources(&root)
            .ok()?
            .filter(|t| t.contains("const") || t.contains("type "))
            .collect();
        let parsed: Vec<_> = src
            .iter()
            .filter_map(|t| File::parse(t).ok())
            .filter(|f| f.text(0) == "package")
            .collect();
        let mut data = Self::new(parsed.first()?.text(1));
        let mut declarations = constants::Declarations::default();
        for f in &parsed {
            if f.text(1) == data.package {
                data.index(&Source::new(f, path), 2, f.tokens.len(), &mut declarations);
            }
        }
        declarations.resolve(&mut data);
        Some(data)
    }
}

type Span = (usize, usize);

struct Site {
    at: usize,
    map: bool,
    ty: String,
    fallback: bool,
    cases: Vec<Span>,
    default: bool,
}

fn collect_cases(f: &File<'_>, body: usize, map: bool) -> (Vec<Span>, bool) {
    let end = f.pair(body).unwrap();
    let mut i = body + 1;
    let mut cases = Vec::new();
    let mut default = false;
    while i < end {
        if !map && f.text(i) == "default" {
            default = true;
        }
        if map || f.text(i) == "case" {
            i += usize::from(!map);
            let mut start = i;
            while i < end && f.text(i) != ":" {
                if f.text(i) == "," {
                    cases.push((start, i));
                    start = i + 1;
                }
                i = f.pair(i).filter(|&p| p > i).unwrap_or(i) + 1;
            }
            if i > start {
                cases.push((start, i));
            }
            if map {
                while i < end && f.text(i) != "," {
                    i = f.pair(i).filter(|&p| p > i).unwrap_or(i) + 1;
                }
            }
        }
        i = f.pair(i).filter(|&p| p > i).unwrap_or(i) + 1;
    }
    (cases, default)
}

fn qualified<'a>(
    s: &Source<'a>,
    (mut a, mut b): Span,
    mut conversion: impl FnMut(usize, usize) -> bool,
) -> Option<(&'a str, &'a str)> {
    let f = s.f;
    // Literal values do not discharge a named member. Parentheses and
    // conversions of a named constant do.
    while a < b && f.text(b - 1) == ")" {
        let open = f.pair(b - 1)?;
        if open < a || open > a && !conversion(a, open) {
            return None;
        }
        a = open + 1;
        b -= 1;
    }
    if b == a + 1 && ident(f.text(a)) {
        Some((s.pkg, f.text(a)))
    } else if b == a + 3 && f.text(a + 1) == "." {
        Some((*s.imports.get(f.text(a))?, f.text(a + 2)))
    } else {
        None
    }
}

struct Lookup<'a> {
    dir: &'a Path,
    data: Enums,
    imported: HashMap<String, Enums>,
    blocks: Vec<(usize, Enums)>,
    params: HashMap<String, Vec<String>>,
    param_end: Option<usize>,
}
impl Lookup<'_> {
    fn conversion(&mut self, s: &Source<'_>, a: usize, open: usize) -> bool {
        let f = s.f;
        let open = if open > a && f.text(open - 1) == "]" {
            f.pair(open - 1).unwrap()
        } else {
            open
        };
        let (path, name) = if open == a + 1 {
            (s.pkg, f.text(a))
        } else if open == a + 3
            && f.text(a + 1) == "."
            && let Some(&path) = s.imports.get(f.text(a))
        {
            (path, f.text(a + 2))
        } else {
            return false;
        };
        if generic::basic(name).is_some() || self.params.contains_key(&format!("{path}.{name}")) {
            return true;
        }
        let data = self.get(s.pkg, path, name);
        data.types.contains(name) || data.aliases.contains_key(name)
    }

    // A conversion to a type parameter has the constraint of the target,
    // not that of its argument. Calls and selectors use the shared index.
    fn value(&self, s: &Source<'_>, a: usize, b: usize, scopes: &[Scope]) -> Expr {
        if !self.params.is_empty()
            && b > a + 2
            && s.f.text(a + 1) == "("
            && s.f.pair(a + 1) == Some(b - 1)
        {
            let ty = format!("{}.{}", s.pkg, s.f.text(a));
            if self.params.contains_key(&ty) {
                return Expr::ty(ty);
            }
        }
        s.expr(a, b, scopes)
    }

    fn get(&mut self, local: &str, path: &str, name: &str) -> &Enums {
        if path == local {
            return self
                .blocks
                .iter()
                .rev()
                .find_map(|(_, block)| {
                    (block.types.contains(name) || block.constants.contains_key(name))
                        .then_some(block)
                })
                .unwrap_or(&self.data);
        }
        self.imported
            .entry(path.into())
            .or_insert_with(|| Enums::imported(self.dir, path).unwrap_or_default())
    }

    fn report(&mut self, s: &Source<'_>, site: Site, cfg: &Config<'_>, out: &mut Vec<Finding>) {
        let f = s.f;
        let d = directives(f, site.at);
        if let Some(e) = d.error {
            out.push(f.finding(
                site.at,
                "EXHAUSTIVE",
                format!("failed to parse directives: {e}"),
            ));
        }
        let explicit = cfg.settings[if site.map {
            "explicit-exhaustive-map"
        } else {
            "explicit-exhaustive-switch"
        }] == true;
        if (explicit && !d.enforce) || (!explicit && d.ignore) {
            return;
        }
        if site.default && cfg.settings["default-signifies-exhaustive"] == true {
            return;
        }

        let mut found = HashSet::new();
        let mut inferred = None;
        for span in site.cases {
            let Some((path, name)) = qualified(s, span, |a, b| self.conversion(s, a, b)) else {
                continue;
            };
            let data = self.get(s.pkg, path, name);
            let Some((ty, value)) = data.constants.get(name) else {
                continue;
            };
            found.insert(value.clone());
            if site.ty.is_empty() && site.fallback && data.order.contains_key(ty) {
                let guess = format!("{path}.{ty}");
                if inferred.as_ref().is_some_and(|t| t != &guess) {
                    return;
                }
                inferred = Some(guess);
            }
        }
        let ty = inferred.unwrap_or(site.ty);
        let Some(types) = self.composing(s.pkg, &ty) else {
            return;
        };
        let mut labels = Vec::new();
        let mut positions = HashMap::new();
        let mut missing = Vec::<String>::new();
        for full in types {
            let Some((path, ty)) = full.rsplit_once('.') else {
                return;
            };
            let data = self.get(s.pkg, path, ty);
            labels.push(format!("{}.{ty}", data.package));
            if cfg.types.as_ref().is_some_and(|r| r.is_match(&full)) {
                continue;
            }
            for name in &data.order[ty] {
                let value = &data.constants[name].1;
                if found.contains(value)
                    || path != s.pkg && !name.starts_with(char::is_uppercase)
                    || cfg
                        .members
                        .as_ref()
                        .is_some_and(|r| r.is_match(&format!("{path}.{name}")))
                {
                    continue;
                }
                let pos = *positions.entry(value.clone()).or_insert_with(|| {
                    missing.push(String::new());
                    missing.len() - 1
                });
                if !missing[pos].is_empty() {
                    missing[pos].push('|');
                }
                missing[pos].push_str(&format!("{}.{name}", data.package));
            }
        }
        let label = labels.join("|");
        if !site.map
            && !site.default
            && d.require
                .unwrap_or(cfg.settings["default-case-required"] == true)
        {
            out.push(f.finding(
                site.at,
                "EXHAUSTIVE",
                format!("missing default case in switch of type {label}"),
            ));
            return;
        }
        if !missing.is_empty() {
            let what = if site.map {
                "keys in map of key type"
            } else {
                "cases in switch of type"
            };
            out.push(f.finding(
                site.at,
                "EXHAUSTIVE",
                format!("missing {what} {label}: {}", missing.join(", ")),
            ));
        }
    }
}

fn switch(
    s: &Source<'_>,
    at: usize,
    p: &mut Project<'_>,
    scopes: &[Scope],
    db: &mut Lookup<'_>,
) -> Option<Site> {
    let f = s.f;
    let body = crate::gocritic::body(f, at + 1, true)?;
    let mut start = at + 1;
    let mut i = start;
    while i < body {
        if f.text(i) == ";" {
            start = i + 1;
        }
        i = f.pair(i).filter(|&p| p > i).unwrap_or(i) + 1;
    }
    if start >= body || f.text(body.saturating_sub(2)) == "type" {
        return None;
    }
    if (start..body).any(|j| {
        matches!(
            f.text(j),
            "==" | "!=" | "&&" | "||" | ">" | "<" | "<=" | ">="
        )
    }) {
        return None;
    }
    let (cases, default) = collect_cases(f, body, false);
    let expr = db.value(s, start, body, scopes);
    let mut ty = p.resolve(&expr).ty;
    // A conversion or an enum constant can itself be the switch tag,
    // including on an empty switch with no cases to infer from.
    if ty.is_empty() {
        let mut end = if f.text(body - 1) == ")" {
            f.pair(body - 1)?
        } else {
            body
        };
        if end > start && end < body && f.text(end - 1) == "]" {
            end = f.pair(end - 1)?;
        }
        if let Some((path, name)) = qualified(s, (start, end), |a, b| db.conversion(s, a, b)) {
            let data = db.get(s.pkg, path, name);
            let canonical = data.canonical(name);
            if end < body && data.order.contains_key(canonical) {
                ty = format!("{path}.{canonical}");
            } else if end == body
                && let Some((kind, _)) = data.constants.get(name)
                && data.order.contains_key(kind)
            {
                ty = format!("{path}.{kind}");
            }
        }
    }
    if ty.is_empty()
        && f.text(start + 1) == "("
        && f.pair(start + 1) == Some(body - 1)
        && matches!(f.text(start), "any" | "int" | "uint" | "string" | "float64")
    {
        return None;
    }
    let fallback = ty.is_empty()
        && (start + 1 != body
            || !scopes.iter().rev().any(|m| {
                m.get(f.text(start))
                    .is_some_and(|e| e.base.is_empty() && e.steps.is_empty())
            }));
    Some(Site {
        at,
        map: false,
        ty,
        fallback,
        cases,
        default,
    })
}

fn map_literal(s: &Source<'_>, at: usize, db: &mut Lookup<'_>) -> Option<Site> {
    let f = s.f;
    let (ty, mut body) = if f.text(at) == "map" && f.text(at + 1) == "[" {
        let close = f.pair(at + 1)?;
        (s.ty(at + 2).0, s.ty(close + 1).1)
    } else if f.text(at + 1) == "{"
        && let Some(key) = db.data.maps.get(f.text(at))
    {
        (key.clone(), at + 1)
    } else if db.data.generic.has_template(f.text(at))
        || (f.text(at + 1) == "." && f.text(at + 3) == "[")
    {
        db.map_key(s, at)?
    } else {
        return None;
    };
    if matches!(f.text(body), "interface" | "struct") && f.text(body + 1) == "{" {
        body = f.pair(body + 1)? + 1;
    }
    if f.text(body) != "{" || f.text(body + 1) == "}" || !ty.contains('.') {
        return None;
    }
    let (cases, default) = collect_cases(f, body, true);
    Some(Site {
        at,
        map: true,
        ty,
        fallback: false,
        cases,
        default,
    })
}

fn scan(
    s: &Source<'_>,
    p: &mut Project<'_>,
    db: &mut Lookup<'_>,
    cfg: &Config<'_>,
    out: &mut Vec<Finding>,
) {
    let f = s.f;
    // Go infers generic arguments from typed constants as well as variables.
    let mut constants = Scope::new();
    for (ty, names) in &db.data.order {
        for name in names {
            constants.insert(name.clone(), Expr::ty(format!("{}.{ty}", s.pkg)));
        }
    }
    let mut scopes = vec![constants];
    let mut opens = Vec::<usize>::new();
    let mut i = 2;
    while i < f.tokens.len() {
        if db.param_end == Some(i) {
            db.params.clear();
            db.param_end = None;
        }
        match f.text(i) {
            "func"
                if let Some(fun) = s.function(i)
                    && f.text(fun.body) == "{" =>
            {
                let mut scope = Scope::new();
                let ret = f.pair(fun.params).unwrap() + 1;
                for group in fun
                    .receiver
                    .into_iter()
                    .chain([fun.params])
                    .chain((f.text(ret) == "(").then_some(ret))
                {
                    for (name, ty) in s.fields(group) {
                        if !name.is_empty() {
                            scope.insert(name.into(), Expr::ty(ty));
                        }
                    }
                }
                db.enter(s, &fun);
                i = fun.body;
                scopes.push(scope);
                opens.push(i);
            }
            "{" => {
                scopes.push(Scope::new());
                opens.push(i);
            }
            "}" => {
                if let Some(open) = opens.pop() {
                    scopes.pop();
                    if db.blocks.last().is_some_and(|(b, _)| *b == open) {
                        db.blocks.pop();
                    }
                }
            }
            "type"
                if cfg.settings["package-scope-only"] != true
                    && f.text(i - 1) != "("
                    && let Some(&open) = opens.last()
                    && db.blocks.last().is_none_or(|(b, _)| *b != open) =>
            {
                let mut data = Enums::new(f.text(1));
                let mut declarations = constants::Declarations::default();
                data.index(s, open + 1, f.pair(open).unwrap(), &mut declarations);
                declarations.resolve(&mut data);
                db.blocks.push((open, data));
            }
            "var" if !opens.is_empty() => {
                for at in specs(f, i + 1) {
                    let expr = if f.text(at + 1) == "=" {
                        db.value(s, at + 2, end_of(f, at + 2), &scopes)
                    } else {
                        Expr::ty(s.ty(at + 1).0)
                    };
                    scopes.last_mut().unwrap().insert(f.text(at).into(), expr);
                }
            }
            ":=" => {
                let mut first = i - 1;
                while first >= 2 && f.text(first - 1) == "," && ident(f.text(first - 2)) {
                    first -= 2;
                }
                let range = f.text(i + 1) == "range";
                let mut start = i + 1 + usize::from(range);
                let mut end = end_of(f, start);
                let multi = f.text(end) == ",";
                if range && end > start && f.text(end - 1) == "}" {
                    end = f.pair(end - 1).unwrap();
                }
                let mut bindings = Scope::new();
                for (slot, n) in (first..i).step_by(2).enumerate() {
                    let mut expr = db.value(s, start, end, &scopes);
                    if range && slot == 1 {
                        expr.steps.push(Step::Index);
                    } else if !multi {
                        expr = expr.slot(slot);
                    }
                    bindings.insert(f.text(n).into(), expr);
                    if multi && f.text(end) == "," {
                        start = end + 1;
                        end = end_of(f, start);
                    }
                }
                scopes.last_mut().unwrap().extend(bindings);
            }
            "switch" if cfg.switches => {
                if let Some(site) = switch(s, i, p, &scopes, db) {
                    db.report(s, site, cfg, out);
                }
            }
            _ if cfg.maps => {
                if let Some(site) = map_literal(s, i, db) {
                    db.report(s, site, cfg, out);
                }
            }
            _ => {}
        }
        i += 1;
    }
}

pub fn check_package(files: &[(&Path, File<'_>)], out: &mut [Vec<Finding>], settings: &Value) {
    let cfg = Config::new(settings);
    let mut groups = HashMap::<_, Vec<usize>>::new();
    for (i, (path, f)) in files.iter().enumerate() {
        if f.text(0) == "package" && path.extension().is_some_and(|s| s == "go") {
            groups
                .entry((path.parent().unwrap_or(Path::new(".")), f.text(1)))
                .or_default()
                .push(i);
        }
    }
    for ((dir, pkg), mut ids) in groups {
        if !cfg.maps && !ids.iter().any(|&i| files[i].1.src.contains("switch")) {
            continue;
        }
        ids.sort_by_key(|&i| files[i].0);
        let mut p = Project::new(dir, pkg);
        let name = p.name.clone();
        let mut db = Lookup {
            dir,
            data: Enums::new(pkg),
            imported: HashMap::new(),
            blocks: Vec::new(),
            params: HashMap::new(),
            param_end: None,
        };
        let mut declarations = constants::Declarations::default();
        let mut sources = Vec::new();
        for i in ids {
            let mut s = Source::new(&files[i].1, &name);
            p.resolve_imports(&mut s);
            p.local.index(&s);
            db.data.index(&s, 2, s.f.tokens.len(), &mut declarations);
            sources.push((i, s));
        }
        declarations.resolve(&mut db.data);
        for (i, s) in sources {
            if cfg.maps || s.f.src.contains("switch") {
                scan(&s, &mut p, &mut db, &cfg, &mut out[i]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn scan(body: &str, cfg: Value) -> Vec<Finding> {
        let a = File::parse(
            "package colors\ntype Shade uint8\nconst (Red Shade = iota; Blue; Green; Lime = Green)",
        )
        .unwrap();
        let src = format!("package colors\n{body}");
        let files = [
            (Path::new("a.go"), a),
            (Path::new("b.go"), File::parse(&src).unwrap()),
        ];
        let mut out = [vec![], vec![]];
        check_package(&files, &mut out, &cfg);
        std::mem::take(&mut out[1])
    }
    #[test]
    fn aliases_cover_values_and_follow_declaration_order() {
        let rows = scan(
            "func pick(x Shade){ switch x {case Blue:}; switch x {case Red, Blue, Lime:} }",
            Value::Null,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].message,
            "missing cases in switch of type colors.Shade: colors.Red, colors.Green|colors.Lime"
        );
    }

    #[test]
    fn deep_map_aliases_constraints_and_unsigned_bases() {
        use std::fmt::Write;
        let mut src = String::new();
        for i in 0..256 {
            let next = i + 1;
            writeln!(src,"type Lookup{i}[K comparable] = Lookup{next}[K]\ntype Set{i} Set{next}\ntype Kind{i} Kind{next}").unwrap();
        }
        src.push_str(
            r#"
type Lookup256[K comparable] map[K]int
type Set256 interface{ Shade|Kind0 }
type Kind256 uint8
const (Last Kind0=255; Also = ^Kind0(0))
var a=Lookup0[Shade]{Red:1}
func f[T Set0](v T){ switch v {case T(Blue):} }
"#,
        );
        let rows = scan(&src, json!({"check":["switch","map"]}));
        assert_eq!(rows.len(), 2);
        assert!(
            rows[0]
                .message
                .ends_with("colors.Blue, colors.Green|colors.Lime")
        );
        assert!(rows[1].message.ends_with("colors.Last|colors.Also"));
    }

    #[test]
    fn cyclic_type_paths_stop_without_hiding_other_findings() {
        let rows = scan(
            r#"
type A[T comparable] = B[T]
type B[T comparable] = A[T]
type S U
type U S
var broken=A[Shade]{Blue:1}
func f[T S](x T){switch x{}}
var valid=map[Shade]int{Red:1}"#,
            json!({"check":["switch","map"]}),
        );
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0]
                .message
                .starts_with("missing keys in map of key type colors.Shade")
        );
    }

    #[test]
    fn parenthesized_conversion_types_and_values() {
        let rows = scan(
            "type Kind int; type Alias = Kind; const(A Kind=1; B Kind=2; C=(Kind)(3); D=((Alias))((1+2),)); func f(v Kind){switch v{case A,B:}}",
            Value::Null,
        );
        assert_eq!(rows.len(), 1);
        assert!(rows[0].message.ends_with("colors.C|colors.D"));
    }

    #[test]
    fn constant_expressions_use_a_bounded_heap_stack() {
        let src = format!(
            "const Mirror = {}Blue\nconst Total Shade = {}2{}\nconst Alias = {}0{}\n\
             func f(s Shade){{switch s{{case Alias,Mirror,Total:}}}}",
            "^".repeat(8000),
            "0 + (".repeat(5000),
            ")".repeat(5000),
            "Shade(".repeat(5000),
            ")".repeat(5000),
        );
        let rows = scan(&src, Value::Null);
        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn long_string_lengths_use_actual_byte_counts() {
        let src = format!(
            r#"const blob = "{}"
               const First = Shade(len(blob)-70000)
               const Second = Shade(len(blob+blob)-139999)
               func f(s Shade){{switch s{{case First,Second,Green:}}}}"#,
            "a".repeat(70000)
        );
        let rows = scan(&src, Value::Null);
        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn large_pending_operands_leave_budget_for_later_declarations() {
        // A tiny source can otherwise suspend hundreds of MiB of clones
        // before evaluating even the first concatenation.
        let src = format!(
            r#"const chunk = "{}"
               const oversized = {}chunk{}
               const Next Shade = 1
               func f(s Shade){{switch s{{case Red,Next,Green:}}}}"#,
            "x".repeat(70000),
            "chunk + (".repeat(2048),
            ")".repeat(2048)
        );
        let rows = scan(&src, Value::Null);
        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn thousands_of_forward_references_and_a_cycle_do_not_recurse() {
        use std::fmt::Write;
        let mut src = String::from("const (Alias Shade = n0; ");
        for i in 0..4096 {
            write!(src, "n{i}=n{}; c{i}=c{};", i + 1, i + 1).unwrap();
        }
        src.push_str("n4096=2; c4096=c0); func f(x Shade){switch x{case Red,Blue,Green:}}");
        assert!(scan(&src, Value::Null).is_empty());
    }

    #[test]
    fn implicit_iota_reuses_expensive_literals_without_sharing_ordinals() {
        use std::fmt::Write;
        let mut src = String::from("const (X0 = iota + 0x1p2000000/0x1p2000000;");
        for i in 1..=4096 {
            write!(src, "X{i};").unwrap();
        }
        src.push_str(
            "); const Last = Shade(X4096-4096); func f(s Shade){switch s {case Red,Last,Green:}}",
        );
        let rows = scan(&src, Value::Null);
        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn wide_to_integer_rounding_is_limited_to_the_last_four_bits() {
        let rows = scan(
            r#"
const unit = 0x1p2000000 / 0x1p2000000
const tiny = 1e-1000000000
const Low = Shade(unit - 15*0x1p-512)
const High = Shade(unit + 15*0x1p-511)
const Shifted = Shade((unit - 0x1p-512)<<500 - (1<<500))
const Exact = Shade((tiny + 0x1p500 + 0x1p-100 - 0x1p500)*0x1p100)
func f(s Shade) { switch s { case Shifted,Blue,Green: } }
"#,
            Value::Null,
        );
        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn large_real_exponents_keep_precision_when_cancelled() {
        let rows = scan(
            r#"
const large = 1e1000000
const unit = Shade(large/large)
const none = Shade(0x1p12000 + 1 - 0x1p12000)
const pair = Shade((0x1p2147483646 / 0x1p2147483645))
func f(x Shade){switch x {case none,unit,pair:}}"#,
            Value::Null,
        );
        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn large_intermediates_can_cancel_before_conversion() {
        let rows = scan(
            r#"
const big = 1 << 501
const A = Shade(big + 1 - big)
const B = Shade((big | 2) % big)
const C = Shade((big ^ big) >> 255)
func choose(x Shade) {switch x {case A,B,C:}}
"#,
            Value::Null,
        );
        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn exact_untyped_fractions_and_typed_rounding() {
        let rows = scan(
            r#"
type Rate float64
const (A Rate = 1.0/3; B Rate = 0x1.5555555555555p-2; C Rate = .1+.2; D Rate=3e-1)
const (Unit = Shade((1.0/3)*3); Zero = Shade(1/3))
func choose(x Rate, y Shade) {switch x {case C:};switch y {case Unit,Zero,Green:}}
"#,
            Value::Null,
        );
        assert_eq!(rows.len(), 1);
        assert!(rows[0].message.ends_with("colors.A|colors.B"));
    }

    #[test]
    fn single_precision_rounding_is_applied_after_typed_operations() {
        let rows = scan(
            r#"
type Tick float32
const (A Tick = 1<<24; B = A+1; C = Tick(16777218); D = Tick(16777219); E Tick = 16777217.0000000000000001)
func choose(t Tick) {switch t {case C,D:}}
"#,
            Value::Null,
        );
        assert_eq!(
            rows[0].message,
            "missing cases in switch of type colors.Tick: colors.A|colors.B"
        );
    }

    #[test]
    fn forward_values_keep_declaration_order_across_files() {
        let first=File::parse("package p\nconst (First = Next; More = Flag(1 << (shift+1)))\nfunc use(v Flag){switch v{}}").unwrap();
        let second=File::parse("package p\ntype Flag uint64\nconst (shift=62; Next Flag=1<<shift; High Flag=0x8000_0000_0000_0000)").unwrap();
        let files = [(Path::new("z.go"), second), (Path::new("a.go"), first)];
        let mut out = [vec![], vec![]];
        check_package(&files, &mut out, &Value::Null);
        assert_eq!(
            out[1][0].message,
            "missing cases in switch of type p.Flag: p.First|p.Next, p.More|p.High"
        );
    }

    #[test]
    fn nested_iota_and_typed_complement() {
        let rows = scan(
            r#"
type Rights uint8
const (
    R Rights = 1 << (2*iota + 1)
    W
    X
    Y
    All = ^Rights(0)
    Combined = R | W |
        X | Y
    Other = All &^ Combined
)
const ( Two Rights = 2; Eight Rights = 8; Alt Rights = 85; Every Rights = 255 )
func show(r Rights){switch r{case R,W,X,Y,Combined,Alt,Every:}}"#,
            Value::Null,
        );
        assert!(rows.is_empty(), "{rows:?}");
    }

    #[test]
    fn text_and_rune_values_normalize_under_named_conversions() {
        let rows = scan(
            r#"
type Word string
const (A = Word("no" + "w"); B Word = "n\x6fw"; C Word = "later")
type Symbol uint8
const (Slash Symbol = '/'; Next = Symbol(uint8(Slash)+1); Zero Symbol = '0')
func show(w Word, s Symbol){switch w {case C:};switch s{case Slash,Next:}}"#,
            Value::Null,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].message,
            "missing cases in switch of type colors.Word: colors.A|colors.B"
        );
    }

    #[test]
    fn unsupported_or_cyclic_expressions_do_not_hide_other_members() {
        let rows = scan(
            "type Fault int;const (A Fault = B; B Fault = A; C Fault = 4; D Fault = 1<<2000; E Fault = 3/0);func show(f Fault){switch f{case A:}}",
            Value::Null,
        );
        assert_eq!(rows.len(), 1);
        assert!(rows[0].message.contains("colors.C"));
        assert!(rows[0].message.contains("colors.B"));
    }
    #[test]
    fn default_and_ignore_comments_are_independent() {
        let rows = scan(
            "func pick(x Shade){\n//exhaustive:ignore\nswitch x {case Red:}\nswitch x {default:}\nswitch x {case Red, Blue, Lime:} }",
            json!({"default-signifies-exhaustive":true,"default-case-required":true}),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].message,
            "missing default case in switch of type colors.Shade"
        );
    }
    #[test]
    fn explicit_maps_and_filters() {
        let rows = scan(
            "var a = map[Shade]int{Blue: 10}\n//exhaustive:enforce\nvar b = map[Shade]int{Red: 0}",
            json!({"check":["map"],"explicit-exhaustive-map":true,"ignore-enum-members":"Blue$"}),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].message,
            "missing keys in map of key type colors.Shade: colors.Green|colors.Lime"
        );
    }

    #[test]
    fn range_multiple_assignments_and_empty_switches() {
        let rows = scan(
            "func pick(i int){ _,x := i, Red; switch x{case Lime:}; for _,y := range []Shade{Red}{ switch y {case Green:} }; switch Shade(i){} }",
            Value::Null,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].message, rows[1].message);
        assert!(
            rows[2]
                .message
                .ends_with("colors.Red, colors.Blue, colors.Green|colors.Lime")
        );
    }

    #[test]
    fn only_members_in_the_type_scope_count() {
        let src = "func pick(t any){ switch t {case Red:}; type Local string; const (Small Local = \"s\"; Large Local = \"l\"); var z Local; switch z {case Small:} }";
        let rows = scan(src, Value::Null);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].message,
            "missing cases in switch of type colors.Local: colors.Large"
        );
        assert!(scan(src, json!({"package-scope-only":true})).is_empty());
    }

    #[test]
    fn check_named_map_literals_but_skip_empty_maps() {
        let src = "type Palette map[Shade]string\nvar a=Palette{}\nvar b=Palette{Blue:\"blue\", Green:\"green\"}";
        let rows = scan(src, json!({"check":["map"]}));
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].message,
            "missing keys in map of key type colors.Shade: colors.Red"
        );
    }

    #[test]
    fn nested_constraints_deduplicate_terms_and_share_values() {
        let rows = scan(
            r#"
type Other byte
const (First Other = 0; Last Other = 3)
type Hue = Shade
type Pair interface { ~uint8; Hue | Other }
type Repeated interface { Pair | interface { Hue } }
func choose[K, V Repeated](k K, v V) {
    switch v { case V(Blue): }
    _ = map[K]bool{K(Other(First)): true}
}"#,
            json!({"check":["switch","map"]}),
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].message,
            "missing cases in switch of type colors.Shade|colors.Other: colors.Red|colors.First, colors.Green|colors.Lime, colors.Last"
        );
        assert_eq!(
            rows[1].message,
            "missing keys in map of key type colors.Shade|colors.Other: colors.Blue, colors.Green|colors.Lime, colors.Last"
        );
    }

    #[test]
    fn generic_constraints_skip_open_named_or_mixed_enum_types() {
        let rows = scan(
            r#"
type Tag string
const A Tag="a"
type Plain uint8
func one[T ~uint8](v T) {switch v {case T(Red):}}
func two[T Shade | Plain](v T) {switch v {case T(Blue):}}
func three[T Shade | Tag](v T) {switch v {}}
func four[T Shade | string](v T) {switch v {}}
"#,
            Value::Null,
        );
        assert_eq!(rows.len(), 1);
        assert!(rows[0].message.contains("colors.Shade: colors.Red"));
    }

    #[test]
    fn generic_results_receivers_and_aliases_are_substituted_at_the_use_site() {
        let rows = scan(
            r#"
type Box[T Shade] struct{ Color T }
type Table[T Shade] map[T]int
type Codes[K Shade] = Table[K]
func (b Box[E]) show(){ switch b.Color {case E(Blue):} }
func pick[T Shade](v T) T {return v}
func use(b Box[Shade], value Shade) {
    switch b.Color {case Blue:}
    switch pick[Shade](value) {case Blue:}
    selected := pick(value)
    switch selected {case Blue:}
    _=Codes[Shade]{Blue: 2}
}"#,
            json!({"check":["switch","map"]}),
        );
        assert_eq!(rows.len(), 5);
        assert!(rows.iter().all(|r| {
            r.message
                .ends_with("colors.Shade: colors.Red, colors.Green|colors.Lime")
        }));
    }

    #[test]
    fn equal_computed_values_across_unions_form_one_missing_group() {
        let rows = scan(
            r#"
type Flag byte
const ( Read Flag = 1 << iota; Write )
func pick[T Flag | Shade](v T){switch v{case T(Write):}}
"#,
            Value::Null,
        );
        assert_eq!(
            rows[0].message,
            "missing cases in switch of type colors.Flag|colors.Shade: colors.Read|colors.Blue, colors.Red"
        );
    }

    #[test]
    fn a_function_result_is_not_a_constant_conversion() {
        let rows = scan(
            r#"
func identity(v Shade) Shade { return v }
func f[T Shade](v T){switch v{case T(identity(Red)): case T(Blue):}}
"#,
            Value::Null,
        );
        assert_eq!(
            rows[0].message,
            "missing cases in switch of type colors.Shade: colors.Red, colors.Green|colors.Lime"
        );
    }

    #[test]
    fn instantiated_aliases_in_keys_cases_and_initializers() {
        let rows = scan(
            r#"
type Pigment[V any] = Shade
const Also = Pigment[int](Green)
func f(s Pigment[int]){
    switch s { case Pigment[int](Red), Blue, Also: }
    _=map[Pigment[int]]int{Also:1}
}"#,
            json!({"check":["switch","map"]}),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].message,
            "missing keys in map of key type colors.Shade: colors.Red, colors.Blue"
        );
    }

    #[test]
    fn derived_constraint_interfaces_and_distinct_named_non_enums() {
        let rows = scan(
            r#"
type Original interface{Shade}
type Closed Original
type Derived Shade
func f[K Closed](v K){ switch v {case K(Red):} }
func g[K Derived](v K){ switch v {case K(Red):} }"#,
            Value::Null,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].message,
            "missing cases in switch of type colors.Shade: colors.Blue, colors.Green|colors.Lime"
        );
    }

    #[test]
    fn string_escapes_preserve_bytes_but_rune_conversions_encode_utf8() {
        let rows = scan(
            r#"type Kind string
const (
    Raw Kind = "\xff"
    Oct Kind = "\377"
    UTF Kind = "ÿ"
    Joined Kind = "\xc3" + "\xbf"
    UC Kind = "\u00ff"
    Rune = Kind('\xff')
)
type Size int
const (
    One Size = 1
    Two Size = 2
    RawLength = Size(len("\xff"))
    OctLength = Size(len("\377"))
    UTFLength = Size(len("ÿ"))
)
func pick(k Kind, n Size) {
    switch k {case Raw:}
    switch n {case One:}
    switch k {case Oct, Joined:}
}"#,
            Value::Null,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].message,
            "missing cases in switch of type colors.Kind: colors.UTF|colors.Joined|colors.UC|colors.Rune"
        );
        assert_eq!(
            rows[1].message,
            "missing cases in switch of type colors.Size: colors.Two|colors.UTFLength"
        );
    }
}
