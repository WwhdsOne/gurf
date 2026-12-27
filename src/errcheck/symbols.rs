//! Package names, result slots, field types and promoted methods.
//! Only inspect source already present on disk. Bodies of imported functions
//! are skipped and never interpreted.
use super::syntax::{
    Expr, MAX_OPERAND_BYTES, MAX_OPERANDS, Operands, Source, Step, callback, end_of, ident, spans,
    specs,
};
use super::{File, HashMap, Path};
mod generics;
mod promotion;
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

struct Function {
    inputs: Vec<String>,
    signature: Signature,
}

fn inputs(s: &Source<'_>, open: usize) -> Vec<String> {
    s.fields(open).into_iter().map(|(_, ty)| ty).collect()
}

#[derive(Default)]
pub(crate) struct Package {
    name: String,
    funcs: HashMap<String, Function>,
    values: HashMap<String, Expr>,
    embedded: HashMap<String, Vec<String>>,
    interfaces: HashSet<String>,
    aliases: HashMap<String, String>,
    shapes: HashMap<String, String>,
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
                    Function {
                        inputs: vec![],
                        signature: Signature {
                            full: name.into(),
                            results: types.split(',').map(String::from).collect(),
                        },
                    },
                );
            }
        }
    }
    api
});

impl Package {
    fn method(&mut self, ty: &str, name: &str, inputs: Vec<String>, results: Vec<String>) {
        let (receiver, args) = parts(ty);
        let key = format!("{}.{name}", receiver.trim_start_matches('*'));
        if !args.is_empty() {
            let names = list(args).map(str::to_owned).collect();
            self.parameters.insert(key.clone(), Parameters { names });
        }
        let full = format!("({receiver}).{name}");
        if name == "Error" && inputs.is_empty() && results == ["string"] {
            self.errors.insert(receiver.to_owned());
        }
        self.funcs.insert(
            key,
            Function {
                inputs,
                signature: Signature { full, results },
            },
        );
    }

    fn record(&mut self, s: &Source<'_>, i: usize) {
        let f = s.f;
        let ty = format!("{}.{}", s.pkg, f.text(i));
        let mut body = i + 1;
        if f.text(body) == "[" && ident(f.text(body + 1)) && f.text(body + 2) != "]" {
            self.parameters
                .insert(ty.clone(), Parameters::declared(s, body));
            body = f.pair(body).unwrap() + 1;
        }
        if f.text(body) == "=" {
            self.aliases.insert(ty, s.ty(body + 1).0);
            return;
        }
        if matches!(f.text(body), "func" | "[" | "map") {
            self.shapes.insert(ty, s.ty(body).0);
            return;
        }
        if !matches!(f.text(body), "interface" | "struct") || f.text(body + 1) != "{" {
            return;
        }
        if f.text(body) == "interface" {
            self.interfaces.insert(ty.clone());
        }
        for (start, mut end) in spans(f, body + 1, true) {
            if f.text(end - 1).starts_with(['"', '`']) {
                end -= 1;
            }
            if f.text(body) == "interface" && f.text(start + 1) == "(" {
                let (results, _) = s.results(f.pair(start + 1).unwrap() + 1);
                self.method(&ty, f.text(start), inputs(s, start + 1), results);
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
                                self.method(ty, name, inputs(s, fun.params), fun.results);
                            }
                        } else {
                            let full = format!("{}.{name}", s.pkg);
                            if f.text(fun.name + 1) == "[" {
                                self.parameters
                                    .insert(full.clone(), Parameters::declared(s, fun.name + 1));
                            }
                            self.funcs.insert(
                                full.clone(),
                                Function {
                                    inputs: inputs(s, fun.params),
                                    signature: Signature {
                                        full,
                                        results: fun.results,
                                    },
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

#[derive(Clone, Eq, PartialEq, Hash)]
enum Dependency {
    // The root expression and package index keep these shared Arc-backed
    // operands alive for this resolution. Never reuse this cache across calls.
    Input(*const Expr),
    Binding(String),
}

#[derive(Default)]
struct Evaluation {
    operands: HashMap<Dependency, String>,
    needed: Option<(Dependency, Expr)>,
    visits: usize,
}

impl Evaluation {
    fn get(&mut self, key: Dependency, expr: &Expr) -> Option<String> {
        if expr.steps.is_empty() {
            return Some(expr.base.clone());
        }
        if let Some(ty) = self.operands.get(&key) {
            return Some(ty.clone());
        }
        self.needed = Some((key, expr.clone()));
        None
    }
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
        if ty == "error" {
            return true;
        }
        // errcheck tests named results and pointers, but skips direct
        // aliases. A pointer to an alias still has the target's method set.
        let (base, _) = parts(ty);
        let Some((pkg, _)) = base.rsplit_once('.') else {
            return false;
        };
        if ty.starts_with("**")
            || (!ty.starts_with('*') && self.api(pkg).aliases.contains_key(base))
        {
            return false;
        }
        let Some((owner, pointer)) = self.owner(ty, "Error") else {
            return false;
        };
        if owner == "error" {
            return !ty.starts_with('*') || self.unalias(ty.to_owned()) != "*error";
        }
        let (name, _) = parts(&owner);
        let Some((pkg, _)) = name.rsplit_once('.') else {
            return false;
        };
        let api = self.api(pkg);
        api.errors.contains(name) || pointer && api.errors.contains(&format!("*{name}"))
    }

    fn unalias(&mut self, ty: String) -> String {
        self.expand(ty, false)
    }

    // Retain named types for identity and method resolution. Only expand
    // a defined map, slice or function when using its underlying shape.
    fn expand(&mut self, mut ty: String, underlying: bool) -> String {
        use super::syntax::MAX_TYPE_BYTES;
        if ty.starts_with('@') || ty.starts_with("fn:") {
            return ty;
        }
        // Normalize generic definitions before substituting their actuals.
        // A[T] = B[B[T]] expands B's template once, regardless of how many
        // copies are reached. Re-entry into an active definition is a cycle.
        let mut templates = HashMap::<String, String>::new();
        let mut active = HashSet::new();
        let mut pending = Vec::<(String, String, Bindings)>::new();
        let mut budget = 256 * 1024;
        loop {
            if ty.is_empty() || ty.len() > MAX_TYPE_BYTES || ty.len() > budget {
                return String::new();
            }
            budget -= ty.len();
            let base = ty.trim_start_matches(['*', '[', ']']);
            let (name, args) = parts(base);
            if let Some((pkg, _)) = name.rsplit_once('.') {
                let api = self.api(pkg);
                let shape = underlying && pending.is_empty() && base == ty;
                if let Some(target) = api
                    .aliases
                    .get(name)
                    .or_else(|| if shape { api.shapes.get(name) } else { None })
                {
                    let bind = api
                        .parameters
                        .get(name)
                        .map_or_else(Bindings::default, |p| p.bind(args));
                    let prefix = ty.len() - base.len();
                    if let Some(template) = templates.get(name) {
                        let replacement = bind.apply(template);
                        if replacement.is_empty() {
                            return String::new();
                        }
                        ty.replace_range(prefix.., &replacement);
                    } else {
                        if !active.insert(name.to_owned()) {
                            return String::new();
                        }
                        pending.push((name.to_owned(), ty[..prefix].to_owned(), bind));
                        ty = target.clone();
                    }
                    continue;
                }
            }
            let Some((name, mut prefix, bind)) = pending.pop() else {
                return ty;
            };
            active.remove(&name);
            let replacement = bind.apply(&ty);
            if replacement.is_empty() {
                return String::new();
            }
            templates.insert(name, ty);
            prefix.push_str(&replacement);
            ty = prefix;
        }
    }

    fn member(
        &mut self,
        ty: &str,
        name: &str,
        inputs: Option<&Operands>,
        eval: &mut Evaluation,
    ) -> Option<Value> {
        let (name, explicit) = parts(name);
        let package = ty.starts_with('@');
        let owner;
        let (prefix, args) = if package {
            (&ty[1..], "")
        } else {
            owner = self.owner(ty, name)?.0;
            parts(&owner)
        };
        let pkg = if package {
            prefix
        } else {
            prefix.rsplit_once('.')?.0
        };
        let api = self.api(pkg);
        let key = format!("{prefix}.{name}");
        let params = api
            .parameters
            .get(&key)
            .or_else(|| api.parameters.get(prefix));
        let mut bindings = params.map_or_else(Bindings::default, |p| {
            p.bind(if package { explicit } else { args })
        });
        if let Some(function) = api.funcs.get(&key) {
            let mut sig = function.signature.clone();
            let ty = if inputs.is_none() {
                bindings.apply(&callback(&function.inputs, &sig.results))
            } else {
                String::new()
            };
            if let Some(inputs) = inputs
                && package
                && params.is_some()
                && inputs.len() != 0
            {
                for (pattern, input) in function.inputs.clone().iter().zip(inputs.iter()) {
                    if !bindings.needs(pattern) {
                        continue;
                    }
                    let actual = eval.get(Dependency::Input(std::ptr::from_ref(input)), input)?;
                    if !actual.is_empty() {
                        bindings.infer(pattern, actual, |t| self.expand(t, true));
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
            Some(Value {
                ty,
                signature: Some(sig),
            })
        } else if let Some(mut expr) = api.values.get(&key).cloned() {
            expr.base = bindings.apply(&expr.base);
            let mut ty = eval.get(Dependency::Binding(key), &expr)?;
            if package && !explicit.is_empty() {
                ty = self.indexed(ty)?;
            }
            Some(Value {
                ty,
                signature: None,
            })
        } else {
            None
        }
    }

    fn indexed(&mut self, ty: String) -> Option<String> {
        let base = self.expand(ty, true);
        if let Some(item) = base.strip_prefix("[]") {
            return Some(item.to_owned());
        }
        let (kind, args) = parts(&base);
        if kind != "map" {
            return None;
        }
        Some(list(args).nth(1)?.to_owned())
    }

    // Resolve demands in postorder. A parent resumes with cached operand
    // types. This also breaks cycles through package-level initializers.
    fn evaluate(&mut self, root: &Expr, eval: &mut Evaluation) -> Option<Value> {
        let mut stack = Vec::<(Dependency, Expr)>::new();
        let mut active = HashSet::new();
        let mut bytes = MAX_OPERAND_BYTES;
        let mut work = MAX_OPERAND_BYTES;
        eval.visits = 1;
        loop {
            let node = stack.last().map_or(root, |(_, expr)| expr);
            // Charge retries as well as distinct visits for wide generic calls.
            let arity = match node.steps.first() {
                Some(Step::Arguments(args)) => args.len(),
                _ => 0,
            };
            work = work.checked_sub(1 + node.steps.len() + arity)?;
            let result = self.evaluate_ready(node, eval);
            if let Some((key, expr)) = eval.needed.take() {
                if eval.visits >= MAX_OPERANDS || !active.insert(key.clone()) {
                    return None;
                }
                bytes = bytes.checked_sub(expr.storage())?;
                eval.visits += 1;
                stack.push((key, expr));
            } else if let Some((key, _)) = stack.pop() {
                active.remove(&key);
                let ty = result.map(|v| v.ty).unwrap_or_default();
                bytes = bytes.checked_sub(ty.len())?;
                eval.operands.insert(key, ty);
            } else {
                return result;
            }
        }
    }

    fn evaluate_ready(&mut self, expr: &Expr, eval: &mut Evaluation) -> Option<Value> {
        let mut ty = expr.base.clone();
        let mut signature = None;
        let empty = Operands::default();
        let mut inputs = &empty;
        for step in &expr.steps {
            signature = None;
            match step {
                Step::Arguments(args) => {
                    inputs = args;
                    continue;
                }
                Step::Address => ty.insert(0, '*'),
                Step::Dereference => {
                    if !ty.starts_with('*') {
                        ty = self.unalias(ty);
                    }
                    ty = ty.strip_prefix('*')?.to_owned();
                }
                Step::Index => ty = self.indexed(ty)?,
                Step::Field(name) => ty = self.member(&ty, name, None, eval)?.ty,
                Step::Call(name, n) => {
                    let v = if name.is_empty() {
                        Value {
                            ty,
                            signature: None,
                        }
                    } else {
                        self.member(&ty, name, Some(inputs), eval)?
                    };
                    inputs = &empty;
                    let sig = if let Some(sig) = v.signature {
                        sig
                    } else {
                        let ty = self.expand(v.ty, true);
                        let raw = ty.strip_prefix("fn:")?;
                        let results = if let Some(args) =
                            raw.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
                        {
                            parts(list(args).nth(1)?).1
                        } else {
                            raw
                        };
                        Signature {
                            full: String::new(),
                            results: if results.is_empty() {
                                vec![]
                            } else {
                                list(results).map(String::from).collect()
                            },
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
            .evaluate(expr, &mut Evaluation::default())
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
    fn alias_inference_descends_into_maps_slices_and_pointers() {
        let d = r#"package p
type Node[T any] struct { Value T; Next *Node[T] }
type Ref[T any] = *Node[T]
type Series[T any] = map[string][]Ref[T]
type Root[T any] = Ref[Series[T]]
type ID uint
func Read[T any](x *Node[map[string][]*Node[T]]) T { panic(0) }
func Back[T any](x *Node[Ref[T]]) T { panic(0) }
var head Root[error]
var old *Node[*Node[ID]]"#;
        assert_eq!(inspect(d, "Read(head.Next.Next)").ty, "error");
        assert_eq!(inspect(d, "Back(old)").ty, "p.ID");
    }

    #[test]
    fn long_alias_and_promotion_paths_terminate_on_cycles() {
        let mut d = String::from(
            "package p; type N0[T any] struct{Value T}; func(n N0[T]) Read()T{return n.Value}; type V0[T any] = N48[T];",
        );
        for i in 1..=48 {
            let prev = i - 1;
            d.push_str(&format!(
                "type N{i}[T any] struct{{*N{prev}[T]}}; type V{i}[T any] = V{prev}[T];"
            ));
        }
        d.push_str("var item V48[error]; type Loop[T any]=*Loop[T]; var invalid Loop[int]");
        assert_eq!(inspect(&d, "item.Read()").ty, "error");
        assert!(inspect(&d, "invalid").ty.is_empty());
    }

    #[test]
    fn nested_type_arguments_survive_beyond_callback_depth_limit() {
        let nest = |inner: &str| format!("{}{}{}", "Cell[".repeat(52), inner, "]".repeat(52));
        let d = format!(
            "package p; type Cell[T any] struct{{V T}}; func Leaf[T any](v {}) T {{panic(0)}}; var root {}",
            nest("T"),
            nest("error")
        );
        assert_eq!(inspect(&d, "Leaf(root)").ty, "error");
    }

    #[test]
    fn recursive_pointer_does_not_hide_promoted_error() {
        let d = r#"package p
type Reason struct{}
func (Reason) Error() string {return ""}
type Failure struct{ *Failure; Reason }
type Bare struct{ *Bare }
type Mask struct{ *Failure }
func (Mask) Error(n int) string {return ""}"#;
        let mut project = Project::new(Path::new(""), "p");
        let f = File::parse(d).unwrap();
        project.local.index(&Source::new(&f, "p"));
        assert!(project.is_error("*p.Failure"));
        assert!(!project.is_error("*p.Bare"));
        assert!(!project.is_error("*p.Mask"));
    }

    #[test]
    fn wide_lookup_handles_duplicates_and_direct_matches_before_children() {
        let mut d =
            String::from("package p; type Tip struct {error}; func(Tip) Read()error{return nil};");
        for i in 0..1200 {
            d.push_str(&format!("type Member{i} struct{{}};"));
        }
        d.push_str("type Wide struct{");
        for i in 0..1200 {
            d.push_str(&format!("Member{i};"));
        }
        d.push_str("Tip}; type Outer struct{Wide;Tip};var x Wide;var y Outer");
        assert_eq!(inspect(&d, "x.Read()").ty, "error");
        assert_eq!(inspect(&d, "y.Read()").ty, "error");
    }

    #[test]
    fn repeated_promotions_are_ambiguous_but_alias_pointer_is_an_error() {
        let d = r#"package p
type Cause[T any] struct{error}
type Link[A any] = Cause[[]A]
type Legacy = Link[int]
type First struct{Legacy}
type Second struct{Legacy}
type Conflict struct{First; Second}
type Selected struct{First; Legacy}"#;
        let mut project = Project::new(Path::new(""), "p");
        let f = File::parse(d).unwrap();
        project.local.index(&Source::new(&f, "p"));
        assert!(!project.is_error("p.Conflict"));
        assert!(project.is_error("p.Selected"));
        assert!(project.is_error("*p.Legacy"));
        assert!(!project.is_error("p.Legacy"));
    }

    #[test]
    fn expanding_alias_templates_avoids_repeated_instantiation() {
        let mut d = String::from("package p; type Wrap0[T any]=[]T;");
        for i in 1..=10 {
            let prev = i - 1;
            d.push_str(&format!("type Wrap{i}[T any]=Wrap{prev}[Wrap{prev}[T]];"));
        }
        d.push_str(
            "var labels Wrap10[uint]; type Broken[T any]=Broken[[]T]; var invalid Broken[int]",
        );
        assert_eq!(
            inspect(&d, "labels").ty,
            format!("{}uint", "[]".repeat(1024))
        );
        assert!(inspect(&d, "invalid").ty.is_empty());
    }

    #[test]
    fn merged_interface_paths_preserve_a_single_method() {
        let d = "package p;type Store interface {Save()error};type A interface{Store};type B interface{Store};type Both interface{A;B};var client Both";
        assert_eq!(inspect(d, "client.Save()").ty, "error");
    }

    #[test]
    fn nested_single_argument_inference_scans_the_wrappers_once() {
        let nested = |x: &str| format!("{}{}{}", "Cell[".repeat(1024), x, "]".repeat(1024));
        let d = format!(
            "package p;type Cell[T any] struct{{V T}};func Get[T any](x {})T{{panic(0)}};var arg {}",
            nested("T"),
            nested("error")
        );
        assert_eq!(inspect(&d, "Get(arg)").ty, "error");
    }

    #[test]
    fn infers_function_parameters_and_tuple_results() {
        let d = r#"package p
func Lookup(n uint64) (string,error) {panic(0)}
func Try[A,B any](v A, fn func(A)(B,error)) (B,error){panic(0)}
func Input[A any](fn func(A)(string,error)) A {panic(0)}
func Bind[T any](fn func() T) func() T {return fn}
var id uint64"#;
        assert_eq!(
            inspect(d, "Try(id, Lookup)").signature.unwrap().results,
            ["string", "error"]
        );
        assert_eq!(inspect(d, "Input(Lookup)").ty, "uint64");
        assert_eq!(
            inspect(d, "Bind(func() error { return nil })()").ty,
            "error"
        );
        assert_eq!(inspect(d, "Bind(func() uint { return 1 })()").ty, "uint");
    }

    #[test]
    fn nested_containers_keep_callback_slots_and_named_types() {
        let d = r#"package p
type Job[T any] func() (T,error)
type ID uint64
type Queue[T any] map[ID][]Job[T]
type Ready = Queue[string]
var q Ready
func Key[K comparable,V any](m map[K][]V) K {panic(0)}
func Head[K comparable,V any](m map[K][]V) V {panic(0)}
var work map[string][]func()(int,error)"#;
        assert_eq!(inspect(d, "Key(q)").ty, "p.ID");
        assert_eq!(
            inspect(d, "q[1][0]()").signature.unwrap().results,
            ["string", "error"]
        );
        assert_eq!(
            inspect(d, "Head(work)()").signature.unwrap().results,
            ["int", "error"]
        );
        assert!(inspect(d, "q[1]()").signature.is_none());
    }

    #[test]
    fn nested_callback_parsing_respects_the_type_size_budget() {
        let d = format!("package p; var task {}int", "func() ".repeat(3000));
        assert!(inspect(&d, "task").ty.len() < 1024);
        let d = format!(
            "package p; var task {}int{}",
            "func(a,b,c,d ".repeat(14),
            ")".repeat(14)
        );
        assert!(inspect(&d, "task").ty.len() <= 16_384);
        assert!(callback(&["a".repeat(9000)], &["b".repeat(9000)]).is_empty());
    }

    #[test]
    fn callback_fields_method_values_and_closures_keep_their_own_results() {
        let code = r#"package p
type Op[A,B any] func(A) B
func (op Op[X,Y]) Call(x X) Y {return op(x)}
type Stage[A,B any] struct {Run Op[A,B]; Test func(A)bool}
func (s Stage[I,O]) Apply(v I) O {return s.Run(v)}
func Run[A,B any](in A, f func(A)B) B {return f(in)}
func Named[A,B any](in A, f Op[A,B]) B {return f(in)}
func process(s Stage[int,error], valid Stage[int,bool], queue []Op[int,error]) {
    Run(1,s.Run)
    Run(1,s.Test)
    Run(1,s.Apply)
    Run(1,valid.Apply)
    Named(1,s.Apply)
    Named(1,func(n int) error {return s.Apply(n)})
    Named(1,func(n int) bool {return s.Apply(n) == nil})
    Run(1,func(n int) bool {return s.Run(n) == nil})
    Run(1,queue[0].Call)
    Run(1,func()func(int)error {return s.Apply}())
    saved := s.Apply
    saved(1)
    Run(1,func(n int)func()error { return func() error {return s.Apply(n)} })
}"#;
        let mut findings = vec![];
        super::super::check(&File::parse(code).unwrap(), &mut findings);
        assert_eq!(
            findings.iter().map(|f| f.line).collect::<Vec<_>>(),
            [9, 11, 13, 14, 17, 18, 20]
        );
    }

    #[test]
    fn explicit_generic_function_values_do_not_consume_ordinary_indices() {
        let code = r#"package p
func Echo[T any](v T) T {return v}
func Apply[A,B any](v A, fn func(A)B) B {return fn(v)}
var table []func() error
func process(e error, idx int, local []func()int) {
    cb := Echo[error]
    cb(e)
    Apply(e, Echo[error])
    count := Echo[int]
    count(1)
    Apply(1, Echo[int])
    run := table[idx]
    run()
    table[0]()
    local[idx]()
}"#;
        let mut findings = vec![];
        super::super::check(&File::parse(code).unwrap(), &mut findings);
        assert_eq!(
            findings.iter().map(|f| f.line).collect::<Vec<_>>(),
            [7, 8, 13, 14]
        );
    }

    #[test]
    fn unary_operands_bind_right_to_left_around_groups_and_selectors() {
        let src = r#"package p

func Echo[T any](v T) T { return v }

type Item struct {
	Value *error
}

type Reference = *error

func Check(e error, p *error, pp **error, item *Item, alias Reference, n *uint) {
	Echo(*p)
	Echo(**pp)
	Echo(*&e)
	Echo(&*p)
	Echo(*(*pp))
	Echo(*&*p)
	Echo(*item.Value)
	Echo(*(*item).Value)
	Echo(*alias)
	Echo(*&p)
}"#;
        let mut out = vec![];
        super::super::check(&File::parse(src).unwrap(), &mut out);
        assert_eq!(
            out.iter().map(|d| d.line).collect::<Vec<_>>(),
            [12, 13, 14, 16, 17, 18, 19, 20]
        );
        let defs = "package p;func Echo[T any](v T)T{return v};var n *uint";
        assert_eq!(inspect(defs, "Echo(*n)").ty, "uint");
        assert_eq!(inspect(defs, "Echo(&*n)").ty, "*uint");
        assert_eq!(inspect(defs, "Echo(*&n)").ty, "*uint");
    }

    #[test]
    fn shared_generic_operands_are_evaluated_once_per_level() {
        let f = File::parse("package p; func Pick[A,B,C any](a A,b B,c C) A {return a}").unwrap();
        let mut project = Project::new(Path::new(""), "p");
        project.local.index(&Source::new(&f, "p"));
        let call = File::parse("Pick(x,x,x)").unwrap();
        let source = Source::new(&call, "p");
        let mut scope = Scope::from([("x".into(), Expr::ty("error".into()))]);
        for _ in 0..MAX_OPERANDS {
            let expr = source.expr(0, call.tokens.len(), std::slice::from_ref(&scope));
            scope.insert("x".into(), expr);
        }
        let mut eval = Evaluation::default();
        let value = project.evaluate(&scope["x"], &mut eval).unwrap();
        assert_eq!(value.ty, "error");
        assert_eq!(eval.visits, MAX_OPERANDS);
        let over = source.expr(0, call.tokens.len(), &[scope]);
        assert!(
            project
                .evaluate(&over, &mut Evaluation::default())
                .is_none()
        );
    }

    #[test]
    fn repeated_inputs_share_storage_without_merging_selectors_or_result_slots() {
        let f = File::parse(
            "package p; type Node struct {Next *Node; Err error; Count uint};
             func Pair[A,B,C any](a A,b B,c C)(C,B,A){return c,b,a};
             func First[T any](v T,rest ...T)T{return v}",
        )
        .unwrap();
        let mut project = Project::new(Path::new(""), "p");
        project.local.index(&Source::new(&f, "p"));
        let mut scope = Scope::from([("head".into(), Expr::ty("*p.Node".into()))]);
        let parse = |code: &str, scope: &Scope| {
            let f = File::parse(code).unwrap();
            Source::new(&f, "p").expr(0, f.tokens.len(), std::slice::from_ref(scope))
        };
        let node = parse(&format!("head{}", ".Next".repeat(100)), &scope);
        scope.insert("node".into(), node);
        let wide = format!("First({})", "node,".repeat(128));
        assert_eq!(project.resolve(&parse(&wide, &scope)).ty, "*p.Node");
        // Reusing an operand saves storage but still costs one argument position.
        let over = format!("First({})", "node,".repeat(MAX_OPERANDS + 1));
        assert_ne!(project.resolve(&parse(&over, &scope)).ty, "*p.Node");
        let pair = parse("Pair(node.Err,node.Count,node.Err)", &scope);
        scope.insert("e".into(), pair.clone());
        scope.insert("n".into(), pair.slot(1));
        let mixed = parse("Pair(e,n,e)", &scope);
        assert_eq!(
            project.resolve(&mixed).signature.unwrap().results,
            ["error", "uint", "error"]
        );
    }

    #[test]
    fn deeply_nested_calls_globals_and_cycles_use_a_bounded_worklist() {
        let mut d = String::from("package p;func Relay[T any](v T)T{return v};var v0 error;");
        for i in 1..=100 {
            d.push_str(&format!("var v{i} = Relay(v{});", i - 1));
        }
        d.push_str("var other uint; var a=Relay(b); var b=Relay(a)");
        let nested =
            |name: &str, depth| format!("{}{}{}", "Relay(".repeat(depth), name, ")".repeat(depth));
        assert_eq!(inspect(&d, &nested("v100", 512)).ty, "error");
        assert_eq!(inspect(&d, &nested("other", 512)).ty, "uint");
        assert!(inspect(&d, "a").ty.is_empty());
        assert_ne!(inspect(&d, &nested("v0", 4000)).ty, "error");
    }
}
