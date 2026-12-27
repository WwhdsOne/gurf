//! Exhaustiveness for Go value switches and map literals. Constants are
//! indexed by their declaring scope and compared by value, not spelling.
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
    fs,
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

#[derive(Default)]
struct Enums {
    package: String,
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
        for _ in 0..self.aliases.len() {
            let Some(target) = self.aliases.get(name) else {
                break;
            };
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

    // Type declarations and constants may appear in either order and in
    // separate files. Only inspect declarations directly in this block.
    fn index(&mut self, s: &Source<'_>, start: usize, end: usize, types: bool) {
        let f = s.f;
        let mut i = start;
        while i < end {
            if f.text(i) == if types { "type" } else { "const" } && !directives(f, i).ignore {
                let mut previous = None;
                for (ordinal, at) in specs(f, i + 1).into_iter().enumerate() {
                    if at >= end || !ident(f.text(at)) {
                        continue;
                    }
                    let ignored = directives(f, at).ignore;
                    if types {
                        let name = f.text(at);
                        let alias = f.text(at + 1) == "=";
                        let base = at + 1 + usize::from(alias);
                        if f.text(base) == "map" && f.text(base + 1) == "[" {
                            let ty = s.ty(base + 2).0;
                            self.maps.insert(name.into(), ty);
                        } else if !ignored && alias {
                            self.aliases.insert(name.into(), f.text(base).into());
                        } else if !ignored
                            && ident(f.text(base))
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
                    } else {
                        let mut last = at;
                        while f.text(last + 1) == "," && last + 2 < end {
                            last += 2;
                        }
                        let stop = end_of(f, last);
                        if last + 1 < stop || f.text(stop) == "=" {
                            previous = (f.text(stop) == "=").then_some((last + 1, stop));
                        }
                        let Some((ty, eq)) = previous else { continue };
                        if ignored {
                            continue;
                        }
                        let mut expr = eq + 1;
                        for n in (at..=last).step_by(2) {
                            if expr >= end {
                                break;
                            }
                            let tail = end_of(f, expr);
                            let explicit = if ty < eq { f.text(ty) } else { "" };
                            let (inferred, value) = self.constant(f, expr, tail, ordinal);
                            let name = if explicit.is_empty() {
                                inferred
                            } else {
                                self.canonical(explicit).to_owned()
                            };
                            self.add(f.text(n), &name, value);
                            expr = tail + 1;
                        }
                    }
                }
            }
            i = f.pair(i).filter(|&p| p > i).unwrap_or(i) + 1;
        }
    }
    fn constant(
        &self,
        f: &File<'_>,
        mut a: usize,
        mut b: usize,
        ordinal: usize,
    ) -> (String, String) {
        let mut ty = String::new();
        if f.text(a + 1) == "(" && f.pair(a + 1) == Some(b - 1) {
            ty = self.canonical(f.text(a)).into();
            a += 2;
            b -= 1;
        }
        let mut value = String::new();
        for i in a..b {
            let word = f.text(i);
            if word == "iota" {
                value.push_str(&ordinal.to_string());
            } else if let Some((named, raw)) = self.constants.get(word) {
                if ty.is_empty() {
                    ty.clone_from(named);
                }
                // Only aliases need textual substitution. Expanding every
                // occurrence in an expression can grow exponentially.
                value.push_str(if a + 1 == b { raw } else { word });
            } else {
                value.push_str(word);
            }
        }
        if let Some(num) = crate::goconst::integer(&value) {
            value = num.to_string();
        } else if let Some(raw) = value.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
            value = format!("{raw:?}");
        }
        (ty, value)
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
            for group in names.split_whitespace() {
                for name in group.split('|') {
                    data.add(name, ty, group.into());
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
        let mut files = Vec::new();
        for entry in fs::read_dir(root).ok()?.flatten() {
            let filename = entry.file_name();
            let Some(name) = filename.to_str() else {
                continue;
            };
            if !name.starts_with(['.', '_'])
                && name.ends_with(".go")
                && !name.ends_with("_test.go")
                && entry.file_type().is_ok_and(|t| t.is_file())
            {
                files.push(entry.path());
            }
        }
        files.sort();
        let src: Vec<_> = files
            .iter()
            .filter_map(|p| fs::read_to_string(p).ok())
            .filter(|t| t.contains("const") || t.contains("type "))
            .collect();
        let parsed: Vec<_> = src
            .iter()
            .filter_map(|t| File::parse(t).ok())
            .filter(|f| f.text(0) == "package")
            .collect();
        let mut data = Self::new(parsed.first()?.text(1));
        for types in [true, false] {
            for f in &parsed {
                if f.text(1) == data.package {
                    data.index(&Source::new(f, path), 2, f.tokens.len(), types);
                }
            }
        }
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

fn qualified<'a>(s: &Source<'a>, (mut a, mut b): Span) -> Option<(&'a str, &'a str)> {
    let f = s.f;
    // Literal values do not discharge a named member. Parentheses and
    // conversions of a named constant do.
    while a < b && f.text(b - 1) == ")" {
        let open = f.pair(b - 1)?;
        if open < a || open - a > 3 || !matches!(open - a, 0 | 1 | 3) {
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
}
impl Lookup<'_> {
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
            let Some((path, name)) = qualified(s, span) else {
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
        let Some((path, ty)) = ty.rsplit_once('.') else {
            return;
        };
        let data = self.get(s.pkg, path, ty);
        let ty = data.canonical(ty);
        let Some(order) = data.order.get(ty) else {
            return;
        };
        let label = format!("{}.{ty}", data.package);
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
        if cfg
            .types
            .as_ref()
            .is_some_and(|r| r.is_match(&format!("{path}.{ty}")))
        {
            return;
        }
        let mut positions = HashMap::new();
        let mut missing = Vec::<String>::new();
        for name in order {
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
            let pos = *positions.entry(value).or_insert_with(|| {
                missing.push(String::new());
                missing.len() - 1
            });
            if !missing[pos].is_empty() {
                missing[pos].push('|');
            }
            missing[pos].push_str(&format!("{}.{name}", data.package));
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
    let mut ty = p.resolve(&s.expr(start, body, scopes)).ty;
    // A conversion or an enum constant can itself be the switch tag,
    // including on an empty switch with no cases to infer from.
    if ty.is_empty() {
        let end = if f.text(body - 1) == ")" {
            f.pair(body - 1)?
        } else {
            body
        };
        if let Some((path, name)) = qualified(s, (start, end)) {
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

fn map_literal(s: &Source<'_>, at: usize, data: &Enums) -> Option<Site> {
    let f = s.f;
    let (ty, mut body) = if f.text(at) == "map" && f.text(at + 1) == "[" {
        let close = f.pair(at + 1)?;
        (s.ty(at + 2).0, s.ty(close + 1).1)
    } else if f.text(at + 1) == "{" {
        (data.maps.get(f.text(at))?.clone(), at + 1)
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
    let mut scopes = vec![Scope::new()];
    let mut opens = Vec::<usize>::new();
    let mut i = 2;
    while i < f.tokens.len() {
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
                for types in [true, false] {
                    data.index(s, open + 1, f.pair(open).unwrap(), types);
                }
                db.blocks.push((open, data));
            }
            "var" if !opens.is_empty() => {
                for at in specs(f, i + 1) {
                    let expr = if f.text(at + 1) == "=" {
                        s.expr(at + 2, end_of(f, at + 2), &scopes)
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
                    let mut expr = s.expr(start, end, &scopes);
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
                if let Some(site) = map_literal(s, i, &db.data) {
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
        };
        let mut sources = Vec::new();
        for i in ids {
            let mut s = Source::new(&files[i].1, &name);
            p.resolve_imports(&mut s);
            p.local.index(&s);
            db.data.index(&s, 2, s.f.tokens.len(), true);
            sources.push((i, s));
        }
        for (_, s) in &sources {
            db.data.index(s, 2, s.f.tokens.len(), false);
        }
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
}
