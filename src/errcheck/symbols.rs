//! Package names, result slots, field types and promoted methods.
//! Only inspect source already present on disk. Bodies of imported functions
//! are skipped and never interpreted.
use super::syntax::{Expr, Source, Step, end_of, ident, spans, specs};
use super::{File, HashMap, Path};
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, OnceLock},
};

#[derive(Clone, Default)]
pub(crate) struct Signature {
    pub full: String,
    pub results: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Package {
    name: String,
    funcs: HashMap<String, Signature>,
    values: HashMap<String, Expr>,
    embedded: HashMap<String, Vec<String>>,
    aliases: HashMap<String, String>,
    errors: HashSet<String>,
}

static STD: LazyLock<Package> = LazyLock::new(|| {
    let mut api = Package::default();
    for line in include_str!("stdlib.txt")
        .lines()
        .filter(|x| !x.starts_with('#'))
    {
        let mut words = line.split_whitespace();
        let Some(types) = words.next() else { continue };
        for name in words {
            if let Some(key) = name.strip_prefix(['@', '^']) {
                if name.starts_with('^')
                    && let Some((ty, _)) = key.rsplit_once('.')
                {
                    api.embedded
                        .entry(ty.into())
                        .or_default()
                        .push(types.into());
                }
                api.values.insert(key.into(), Expr::ty(types.into()));
            } else {
                let key = name.replace(['(', ')', '*'], "");
                api.funcs.insert(
                    key,
                    Signature {
                        full: name.into(),
                        results: types.split(',').map(String::from).collect(),
                    },
                );
            }
        }
    }
    api
});

impl Package {
    fn method(&mut self, ty: &str, name: &str, no_params: bool, results: Vec<String>) {
        let key = format!("{}.{name}", ty.trim_start_matches('*'));
        let full = format!("({ty}).{name}");
        if name == "Error" && no_params && results == ["string"] {
            self.errors.insert(ty.to_owned());
        }
        self.funcs.insert(key, Signature { full, results });
    }

    fn record(&mut self, s: &Source<'_>, i: usize) {
        let f = s.f;
        let ty = format!("{}.{}", s.pkg, f.text(i));
        let mut body = i + 1;
        if f.text(body) == "[" {
            body = f.pair(body).unwrap() + 1;
        }
        if f.text(body) == "=" {
            self.aliases.insert(ty, s.ty(body + 1).0);
            return;
        }
        if !matches!(f.text(body), "interface" | "struct") || f.text(body + 1) != "{" {
            return;
        }
        for (start, mut end) in spans(f, body + 1, true) {
            if f.text(end - 1).starts_with(['"', '`']) {
                end -= 1;
            }
            if f.text(body) == "interface" && f.text(start + 1) == "(" {
                let (results, _) = s.results(f.pair(start + 1).unwrap() + 1);
                self.method(&ty, f.text(start), f.text(start + 2) == ")", results);
                continue;
            }
            let embed = f.text(start) == "*"
                || start + 1 == end
                || f.text(start + 1) == "."
                || (f.text(start + 1) == "[" && f.pair(start + 1) == Some(end - 1));
            if embed {
                let parent = s.ty(start).0;
                if let Some((_, name)) = parent.rsplit_once('.') {
                    self.values
                        .insert(format!("{ty}.{name}"), Expr::ty(parent.clone()));
                }
                self.embedded.entry(ty.clone()).or_default().push(parent);
            } else {
                let mut j = start;
                while j + 2 < end && f.text(j + 1) == "," {
                    j += 2;
                }
                let field = s.value_type(j + 1);
                for name in (start..=j).step_by(2) {
                    self.values
                        .insert(format!("{ty}.{}", f.text(name)), Expr::ty(field.clone()));
                }
            }
        }
    }

    pub fn index(&mut self, s: &Source<'_>) {
        let f = s.f;
        if self.name.is_empty() {
            self.name = f.text(1).into();
        }
        let mut i = 2;
        while i < f.tokens.len() {
            match f.text(i) {
                "func" => {
                    if let Some(fun) = s.function(i)
                        && ident(f.text(fun.name))
                    {
                        let name = f.text(fun.name);
                        if let Some(receiver) = fun.receiver {
                            if let Some((_, ty)) = s.fields(receiver).first() {
                                self.method(ty, name, f.text(fun.params + 1) == ")", fun.results);
                            }
                        } else {
                            let full = format!("{}.{name}", s.pkg);
                            self.funcs.insert(
                                full.clone(),
                                Signature {
                                    full,
                                    results: fun.results,
                                },
                            );
                        }
                    }
                }
                "type" => {
                    for start in specs(f, i + 1) {
                        self.record(s, start);
                    }
                }
                "var" => {
                    for start in specs(f, i + 1) {
                        let mut last = start;
                        while f.text(last + 1) == "," {
                            last += 2;
                        }
                        let inferred = f.text(last + 1) == "=";
                        let mut rhs = last + 2;
                        for (slot, n) in (start..=last).step_by(2).enumerate() {
                            let expr = if inferred {
                                let end = end_of(f, rhs);
                                let e = s.expr(rhs, end, &[]);
                                if f.text(end) == "," {
                                    rhs = end + 1;
                                    e
                                } else {
                                    e.slot(slot)
                                }
                            } else {
                                Expr::ty(s.value_type(last + 1))
                            };
                            self.values.insert(format!("{}.{}", s.pkg, f.text(n)), expr);
                        }
                    }
                }
                _ => {}
            }
            i = f.pair(i).unwrap_or(i) + 1;
        }
    }

    fn load(path: &Path, name: &str) -> Self {
        let mut package = Package::default();
        let Ok(files) = fs::read_dir(path) else {
            return package;
        };
        for entry in files.flatten() {
            let filename = entry.file_name();
            let Some(filename) = filename.to_str() else {
                continue;
            };
            if filename.starts_with(['.', '_'])
                || !filename.ends_with(".go")
                || filename.ends_with("_test.go")
                || !entry.file_type().is_ok_and(|t| t.is_file())
            {
                continue;
            }
            let Ok(src) = fs::read_to_string(entry.path()) else {
                continue;
            };
            if let Ok(f) = File::parse(&src)
                && f.text(0) == "package"
            {
                package.index(&Source::new(&f, name));
            }
        }
        package
    }
}

type Cached = Arc<OnceLock<Package>>;
// The command scans directories concurrently. Parse a referenced package at
// most once per command, and don't hold the map lock while reading files.
static PACKAGES: LazyLock<Mutex<HashMap<(PathBuf, String), Cached>>> =
    LazyLock::new(Mutex::default);

pub(crate) struct Project<'a> {
    pub local: Package,
    dir: &'a Path,
    pub name: String,
    imports: HashMap<String, Option<Cached>>,
}

#[derive(Default)]
pub(crate) struct Value {
    pub ty: String,
    pub signature: Option<Signature>,
}

impl<'a> Project<'a> {
    pub fn new(dir: &'a Path, pkg: &str) -> Self {
        let mut name = pkg.to_owned();
        if let Ok(abs) = dir.canonicalize()
            && let Some((root, module)) = crate::composites::module_root(&abs)
            && let Ok(suffix) = abs.strip_prefix(root)
        {
            name = if suffix.as_os_str().is_empty() {
                module
            } else {
                format!("{module}/{}", suffix.to_string_lossy().replace('\\', "/"))
            };
            if pkg.ends_with("_test") {
                name.push_str("_test");
            }
        }
        Self {
            local: Package::default(),
            dir,
            name,
            imports: HashMap::new(),
        }
    }

    pub fn resolve_imports(&mut self, s: &mut Source<'_>) {
        // A path component with a hyphen cannot be a Go identifier. Use
        // the actual package clause when its source is available.
        let aliases: Vec<_> = s
            .imports
            .iter()
            .filter(|(key, _)| key.contains('-'))
            .map(|(key, &path)| (key.clone(), path))
            .collect();
        for (key, path) in aliases {
            let name = &self.api(path).name;
            if !name.is_empty() {
                s.imports.remove(&key);
                s.imports.insert(name.clone(), path);
            }
        }
    }

    fn api(&mut self, pkg: &str) -> &Package {
        if pkg == self.name {
            return &self.local;
        }
        if !self.imports.contains_key(pkg) {
            let cached = crate::modules::package_dir(self.dir, pkg).map(|path| {
                let cell = PACKAGES
                    .lock()
                    .unwrap()
                    .entry((path.clone(), pkg.to_owned()))
                    .or_default()
                    .clone();
                cell.get_or_init(|| Package::load(&path, pkg));
                cell
            });
            self.imports.insert(pkg.to_owned(), cached);
        }
        self.imports
            .get(pkg)
            .and_then(Option::as_ref)
            .and_then(|cell| cell.get())
            .unwrap_or(&STD)
    }

    pub fn is_error(&mut self, ty: &str) -> bool {
        if ty == "error" {
            return true;
        }
        if ty.starts_with("[]") {
            return false;
        }
        let Some((pkg, _)) = ty.trim_start_matches('*').rsplit_once('.') else {
            return false;
        };
        let api = self.api(pkg);
        api.errors.contains(ty)
            || api.errors.contains(ty.trim_start_matches('*'))
            || api.aliases.get(ty).is_some_and(|s| s == "error")
    }

    fn member(&mut self, ty: &str, name: &str, depth: usize) -> Option<Value> {
        self.lookup(ty, name, depth, &mut HashSet::new())
    }

    fn lookup(
        &mut self,
        ty: &str,
        name: &str,
        depth: usize,
        seen: &mut HashSet<String>,
    ) -> Option<Value> {
        if depth > 20 || ty.is_empty() {
            return None;
        }
        let prefix = ty.trim_start_matches(['@', '*']);
        let pkg = if ty.starts_with('@') {
            prefix
        } else {
            prefix.rsplit_once('.')?.0
        };
        let api = self.api(pkg);
        let key = format!("{prefix}.{name}");
        if let Some(sig) = api.funcs.get(&key) {
            return Some(Value {
                ty: format!("fn:{}", sig.results.join(",")),
                signature: Some(sig.clone()),
            });
        }
        if let Some(expr) = api.values.get(&key).cloned() {
            let v = self.evaluate(&expr, depth + 1)?;
            return Some(Value {
                ty: v.ty,
                signature: None,
            });
        }
        if !api.embedded.contains_key(prefix) && !api.aliases.contains_key(prefix) {
            return None;
        }
        if !seen.insert(prefix.to_owned()) {
            return None;
        }
        let parents = api.embedded.get(prefix).cloned().unwrap_or_default();
        let alias = api.aliases.get(prefix).cloned();
        for parent in alias.iter().chain(&parents) {
            if let Some(value) = self.lookup(parent, name, depth + 1, seen) {
                return Some(value);
            }
        }
        None
    }

    fn evaluate(&mut self, expr: &Expr, depth: usize) -> Option<Value> {
        if depth > 20 {
            return None;
        }
        let mut ty = expr.base.clone();
        let mut signature = None;
        for step in &expr.steps {
            signature = None;
            match step {
                Step::Address => ty.insert(0, '*'),
                Step::Index => ty = ty.strip_prefix("[]")?.to_owned(),
                Step::Field(name) => ty = self.member(&ty, name, depth)?.ty,
                Step::Call(name, n) => {
                    let v = if name.is_empty() {
                        Value {
                            ty,
                            signature: None,
                        }
                    } else {
                        self.member(&ty, name, depth)?
                    };
                    let sig = if let Some(sig) = v.signature {
                        sig
                    } else {
                        Signature {
                            full: String::new(),
                            results: v
                                .ty
                                .strip_prefix("fn:")?
                                .split(',')
                                .map(String::from)
                                .collect(),
                        }
                    };
                    ty = sig.results.get(*n).cloned().unwrap_or_default();
                    signature = Some(sig);
                }
            }
        }
        Some(Value { ty, signature })
    }

    pub fn resolve(&mut self, expr: &Expr) -> Value {
        self.evaluate(expr, 0).unwrap_or_default()
    }
}
