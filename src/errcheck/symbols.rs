//! Package names, result slots, field types and promoted methods.
//! Only inspect source already present on disk. Bodies of imported functions
//! are skipped and never interpreted.
use super::syntax::{Expr, Source, Step, end_of, ident, spans, specs};
use super::{File, HashMap, Path};
mod generics;
use generics::{Bindings, Parameters, list, parts};
use std::{
    collections::HashSet,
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
    parameters: HashMap<String, Parameters>,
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
        let (receiver, args) = parts(ty);
        let key = format!("{}.{name}", receiver.trim_start_matches('*'));
        if !args.is_empty() {
            let names = list(args).map(str::to_owned).collect();
            self.parameters.insert(
                key.clone(),
                Parameters {
                    names,
                    inputs: vec![],
                },
            );
        }
        let full = format!("({receiver}).{name}");
        if name == "Error" && no_params && results == ["string"] {
            self.errors.insert(receiver.to_owned());
        }
        self.funcs.insert(key, Signature { full, results });
    }

    fn record(&mut self, s: &Source<'_>, i: usize) {
        let f = s.f;
        let ty = format!("{}.{}", s.pkg, f.text(i));
        let mut body = i + 1;
        if f.text(body) == "[" {
            self.parameters
                .insert(ty.clone(), Parameters::declared(s, body));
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
                if let Some((_, name)) = parts(&parent).0.rsplit_once('.') {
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
                            if f.text(fun.name + 1) == "[" {
                                let mut params = Parameters::declared(s, fun.name + 1);
                                params.inputs =
                                    s.fields(fun.params).into_iter().map(|(_, ty)| ty).collect();
                                self.parameters.insert(full.clone(), params);
                            }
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
        let Ok(files) = crate::go_build::dependency_sources(path) else {
            return package;
        };
        for src in files {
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
type PackageKey = (PathBuf, String, Arc<crate::go_build::Target>);
static PACKAGES: LazyLock<Mutex<HashMap<PackageKey, Cached>>> = LazyLock::new(Mutex::default);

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

// Scope copies share Arc-backed argument slices. Their elements stay alive
// in the root expression or the package index for the duration of resolve.
// Include depth because it limits how far member lookup can descend.
#[derive(Default)]
struct Evaluation {
    operands: HashMap<(*const Expr, usize), Option<String>>,
    visits: usize,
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
                    .entry((
                        path.clone(),
                        pkg.to_owned(),
                        crate::go_build::import_target(),
                    ))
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
        self.implements_error(ty, &mut 64)
    }

    fn implements_error(&mut self, ty: &str, remaining: &mut usize) -> bool {
        if *remaining == 0 {
            return false;
        }
        *remaining -= 1;
        if ty == "error" {
            return true;
        }
        // errcheck checks named and pointer results, not an alias declaration
        // itself. Do not erase the signature's spelling when following aliases.
        if ty.starts_with("[]") {
            return false;
        }
        let (named, args) = parts(ty);
        let plain = named.trim_start_matches('*');
        let Some((pkg, _)) = plain.rsplit_once('.') else {
            return false;
        };
        let api = self.api(pkg);
        if api.errors.contains(named) || api.errors.contains(plain) {
            return true;
        }
        let Some(parents) = api.embedded.get(plain) else {
            return false;
        };
        let key = format!("{plain}.Error");
        if api.funcs.contains_key(&key) || api.values.contains_key(&key) {
            return false;
        }
        let bindings = api
            .parameters
            .get(plain)
            .map_or_else(Bindings::default, |p| p.bind(args));
        let parents = parents.clone();
        parents
            .iter()
            .filter(|parent| {
                let parent = self.unalias(bindings.apply(parent));
                self.implements_error(&parent, remaining)
            })
            .take(2)
            .count()
            == 1
    }

    fn unalias(&mut self, mut ty: String) -> String {
        if ty.starts_with('@') || ty.starts_with("fn:") {
            return ty;
        }
        for _ in 0..20 {
            let base = ty.trim_start_matches(['*', '[', ']']);
            let (name, args) = parts(base);
            let Some((pkg, _)) = name.rsplit_once('.') else {
                return ty;
            };
            let api = self.api(pkg);
            let Some(target) = api.aliases.get(name) else {
                return ty;
            };
            let next = api
                .parameters
                .get(name)
                .map_or_else(|| target.clone(), |p| p.bind(args).apply(target));
            if next.is_empty() || next == base {
                return String::new();
            }
            ty.replace_range(ty.len() - base.len().., &next);
        }
        String::new()
    }

    // Search one level of embedded fields at a time. A shallow method
    // shadows deeper promotions regardless of field declaration order.
    fn member(
        &mut self,
        ty: &str,
        name: &str,
        inputs: &[Expr],
        depth: usize,
        eval: &mut Evaluation,
    ) -> Option<Value> {
        let (name, explicit) = parts(name);
        let mut frontier = vec![ty.to_owned()];
        let mut visited = HashSet::new();
        for _ in depth..=20 {
            if frontier.is_empty() || frontier.len() > 512 {
                return None;
            }
            let mut next = Vec::new();
            let mut found = None;
            for ty in frontier {
                let ty = self.unalias(ty);
                let package = ty.starts_with('@');
                let (prefix, args) = parts(ty.trim_start_matches(['@', '*']));
                let pkg = if package {
                    prefix
                } else if let Some((pkg, _)) = prefix.rsplit_once('.') {
                    pkg
                } else {
                    continue;
                };
                if !visited.insert(ty.clone()) {
                    continue;
                }
                let api = self.api(pkg);
                let key = format!("{prefix}.{name}");
                let params = api
                    .parameters
                    .get(&key)
                    .or_else(|| api.parameters.get(prefix));
                let mut bindings = params.map_or_else(Bindings::default, |p| {
                    p.bind(if package { explicit } else { args })
                });
                if let Some(mut sig) = api.funcs.get(&key).cloned() {
                    if found.is_some() {
                        return None;
                    }
                    if let Some(params) = params
                        && !params.inputs.is_empty()
                    {
                        for (pattern, input) in params.inputs.clone().iter().zip(inputs) {
                            if !bindings.needs(pattern) {
                                continue;
                            }
                            let key = (std::ptr::from_ref(input), depth);
                            let actual = if let Some(ty) = eval.operands.get(&key) {
                                ty.clone()
                            } else {
                                let ty = self.evaluate(input, depth + 1, eval).map(|v| v.ty);
                                eval.operands.insert(key, ty.clone());
                                ty
                            };
                            if let Some(actual) = actual {
                                bindings.infer(pattern, &actual, 0);
                                if bindings.needs(pattern) {
                                    bindings.infer(pattern, &self.unalias(actual), 0);
                                }
                            }
                        }
                    }
                    for r in &mut sig.results {
                        *r = bindings.apply(r);
                    }
                    if !package
                        && !args.is_empty()
                        && let Some(at) = sig.full.find(')')
                    {
                        sig.full
                            .insert_str(at, &format!("[{}]", args.replace(',', ", ")));
                    }
                    found = Some(Value {
                        ty: format!("fn:{}", sig.results.join(",")),
                        signature: Some(sig),
                    });
                } else if let Some(mut expr) = api.values.get(&key).cloned() {
                    if found.is_some() {
                        return None;
                    }
                    expr.base = bindings.apply(&expr.base);
                    let ty = self.evaluate(&expr, depth + 1, eval)?.ty;
                    found = Some(Value {
                        ty,
                        signature: None,
                    });
                } else if let Some(parents) = api.embedded.get(prefix) {
                    next.extend(parents.iter().map(|p| bindings.apply(p)));
                }
            }
            if found.is_some() {
                return found;
            }
            frontier = next;
        }
        None
    }

    fn evaluate(&mut self, expr: &Expr, depth: usize, eval: &mut Evaluation) -> Option<Value> {
        if depth > 20 || eval.visits >= 2048 {
            return None;
        }
        eval.visits += 1;
        let mut ty = expr.base.clone();
        let mut signature = None;
        let mut inputs: &[Expr] = &[];
        for step in &expr.steps {
            signature = None;
            match step {
                Step::Arguments(args) => {
                    inputs = args;
                    continue;
                }
                Step::Address => ty.insert(0, '*'),
                Step::Index => ty = self.unalias(ty).strip_prefix("[]")?.to_owned(),
                Step::Field(name) => ty = self.member(&ty, name, &[], depth, eval)?.ty,
                Step::Call(name, n) => {
                    let v = if name.is_empty() {
                        Value {
                            ty,
                            signature: None,
                        }
                    } else {
                        self.member(&ty, name, inputs, depth, eval)?
                    };
                    inputs = &[];
                    let sig = if let Some(sig) = v.signature {
                        sig
                    } else {
                        Signature {
                            full: String::new(),
                            results: list(v.ty.strip_prefix("fn:")?).map(String::from).collect(),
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
        let mut v = self
            .evaluate(expr, 0, &mut Evaluation::default())
            .unwrap_or_default();
        v.ty = self.unalias(v.ty);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::super::syntax::Scope;
    use super::*;

    fn inspect(declarations: &str, expr: &str) -> Value {
        let mut project = Project::new(Path::new(""), "p");
        let f = File::parse(declarations).unwrap();
        project.local.index(&Source::new(&f, "p"));
        let code = format!("package p; var _ = {expr}");
        let f = File::parse(&code).unwrap();
        let source = Source::new(&f, "p");
        project.resolve(&source.expr(6, f.tokens.len(), &[Scope::default()]))
    }

    #[test]
    fn substitutes_renamed_receivers_nested_types_and_result_slots() {
        let d = r#"package p
type Pair[A,B any] struct { Left A; Right B }
func (p *Pair[K,V]) Both() (K,V) {return p.Left,p.Right}
func Make[T any]() Pair[string,Pair[uint,T]]{panic(0)}
var values Pair[int,error]"#;
        assert_eq!(
            inspect(d, "values.Both()").signature.unwrap().results,
            ["int", "error"]
        );
        assert_eq!(inspect(d, "Make[error]().Right.Right").ty, "error");
        assert_eq!(inspect(d, "Make[int]().Right.Right").ty, "int");
    }

    #[test]
    fn resolves_alias_chains_embedded_interfaces_and_nearest_promotion() {
        let d = r#"package p
type Source[T any] interface {Next() T}
type Layer[T any] struct {*Wrapper[T]}
type Wrapper[T any] struct {Source[T]}
type Active = Layer[error]
type Current = Active
type Fresh struct{}
func (Fresh) Next() int {return 0}
type Mix struct { Active; Fresh }
var jobs Current
var chosen Mix"#;
        assert_eq!(inspect(d, "jobs.Next()").ty, "error");
        assert_eq!(inspect(d, "jobs.Wrapper.Source.Next()").ty, "error");
        assert_eq!(inspect(d, "chosen.Next()").ty, "int");
    }

    #[test]
    fn infers_typed_inputs_and_respects_explicit_arguments() {
        let d = r#"package p
type Cell[T any] struct{Value T}
func Wrap[T any](v T) Cell[T]{panic(0)}
func Read[T any](v Cell[T]) T{panic(0)}
func First[T any](values []T) T{panic(0)}
var failure error
var ids []uint64"#;
        assert_eq!(inspect(d, "Read(Wrap(failure))").ty, "error");
        assert_eq!(inspect(d, "Wrap[int](0).Value").ty, "int");
        assert_eq!(inspect(d, "Wrap(uint64(7)).Value").ty, "uint64");
        assert_eq!(inspect(d, "First(ids)").ty, "uint64");
    }

    #[test]
    fn keeps_generic_signature_spellings_and_promotes_embedded_error() {
        let d = r#"package p
type Fault = error
type Problem struct{ error }
type Label struct{ Problem }
type Mask struct{ Problem }
func (Mask) Error(n int) string { return "" }
type Cell[T any] struct{}
func (Cell[V]) Read() V {panic(0)}
func Wrap[T any](v T) Cell[T]{panic(0)}
var failure Fault"#;
        let sig = inspect(d, "Wrap(failure).Read()").signature.unwrap();
        assert_eq!(sig.results, ["p.Fault"]);
        assert_eq!(sig.full, "(p.Cell[p.Fault]).Read");
        let mut project = Project::new(Path::new(""), "p");
        let f = File::parse(d).unwrap();
        project.local.index(&Source::new(&f, "p"));
        assert!(project.is_error("p.Label"));
        assert!(!project.is_error("p.Mask"));
        assert!(!project.is_error("p.Fault"));
    }

    #[test]
    fn recursive_embeds_and_unknown_methods_terminate() {
        let d = "package p; type Link[T any] struct { *Link[T]; Data T }; var item Link[int]";
        assert!(inspect(d, "item.Missing()").signature.is_none());
    }

    #[test]
    fn shared_generic_operands_are_evaluated_once_per_level() {
        let f = File::parse("package p; func Pick[A,B,C any](a A,b B,c C) A {return a}").unwrap();
        let mut project = Project::new(Path::new(""), "p");
        project.local.index(&Source::new(&f, "p"));
        let call = File::parse("Pick(x,x,x)").unwrap();
        let source = Source::new(&call, "p");
        let mut scope = Scope::from([("x".into(), Expr::ty("error".into()))]);
        for _ in 0..16 {
            let expr = source.expr(0, call.tokens.len(), std::slice::from_ref(&scope));
            scope.insert("x".into(), expr);
        }
        let mut eval = Evaluation::default();
        let value = project.evaluate(&scope["x"], 0, &mut eval).unwrap();
        assert_eq!(value.ty, "error");
        assert!(eval.visits <= 1 + 3 * 16);
    }
}
