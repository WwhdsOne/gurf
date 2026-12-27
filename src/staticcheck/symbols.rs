//! Package declarations used for embedded selectors and deprecated APIs.
use super::{ident, imports, seq};
use crate::{File, Finding};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct Type {
    pkg: String,
    name: String,
    pointer: bool,
}

#[derive(Default, Clone)]
struct Member {
    ty: Type,
    embedded: bool,
    deprecated: Option<String>,
}

#[derive(Default)]
struct Index {
    // An empty owner denotes a package-level declaration.
    members: HashMap<String, HashMap<String, Member>>,
    deprecated: Option<String>,
    results: HashMap<String, Vec<Type>>,
    methods: HashSet<(String, String)>,
    old_fields: HashSet<String>,
    string_maps: HashSet<String>,
    context_functions: HashSet<String>,
}

type Names<'a> = HashMap<&'a str, &'a str>;

pub(super) fn check(files: &[(&Path, File<'_>)], out: &mut [Vec<Finding>]) {
    let Some((first, _)) = files.first() else {
        return;
    };
    let dir = first
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut locals = HashMap::<&str, Index>::new();
    let mut packages = HashMap::new();
    let mut requested = HashSet::new();
    let mut middle = HashSet::new();
    let mut called = HashSet::new();
    for (path, f) in files {
        if !path.extension().is_some_and(|e| e == "go") {
            continue;
        }
        locals.entry(f.text(1)).or_default().index(f, "");
        for (_, _, pkg) in imports(f) {
            if pkg.contains('/') || pkg.contains('.') {
                requested.insert(pkg.to_owned());
            }
        }
        for i in 1..f.tokens.len() {
            if f.text(i - 1) != "." {
                continue;
            }
            if matches!(f.text(i + 1), "." | "[") {
                middle.insert(f.text(i));
            }
            if f.text(i + 1) == "(" {
                called.insert(f.text(i));
            }
        }
    }
    // Follow declared result types and embedded fields only where a selector
    // in this package may use them. Avoid walking the entire dependency graph.
    let mut seen = HashSet::new();
    for _ in 0..3 {
        if requested.is_empty() {
            break;
        }
        for path in std::mem::take(&mut requested) {
            if !seen.insert(path.clone()) {
                continue;
            }
            let Some(index) = load(dir, &path) else {
                continue;
            };
            let fields = index
                .members
                .values()
                .flat_map(|m| m.iter())
                .filter(|(k, _)| middle.contains(k.as_str()))
                .map(|(_, v)| &v.ty);
            let results = index
                .results
                .iter()
                .filter(|(k, _)| called.contains(k.as_str()))
                .flat_map(|(_, types)| types);
            for target in fields.chain(results) {
                if target.pkg != path && target.pkg.contains('/') && !seen.contains(&target.pkg) {
                    requested.insert(target.pkg.clone());
                }
            }
            packages.insert(path, index);
        }
    }
    let go = crate::composites::module_root(&std::path::absolute(dir).unwrap_or_default())
        .and_then(|(root, _)| fs::read_to_string(root.join("go.mod")).ok())
        .and_then(|m| {
            m.lines().find_map(|l| {
                l.trim()
                    .strip_prefix("go 1.")?
                    .split('.')
                    .next()?
                    .parse::<u32>()
                    .ok()
            })
        })
        .unwrap_or(u32::MAX);
    for ((path, f), out) in files.iter().zip(out) {
        if let Some(local) = locals.get(f.text(1))
            && path.extension().is_some_and(|e| e == "go")
        {
            Scope {
                local,
                packages: &packages,
            }
            .analyze(f, out, go);
        }
    }
}

fn ty(f: &File<'_>, mut i: usize, pkg: &str, names: &Names<'_>) -> Type {
    if seq(f, i, &["new", "("]) {
        let mut inner = ty(f, i + 2, pkg, names);
        inner.pointer = true;
        return inner;
    }
    if f.text(i) == "map" {
        i += 1;
    }
    while f.text(i) == "[" {
        i = f.pair(i).unwrap() + 1;
    }
    let pointer = matches!(f.text(i), "*" | "&");
    i += usize::from(pointer);
    let mut name = f.text(i);
    if name == "struct" && pkg.is_empty() {
        return Type {
            name: anonymous(f, i),
            pointer,
            ..Default::default()
        };
    }
    let mut package = pkg;
    if f.text(i + 1) == "."
        && let Some(path) = names.get(name)
    {
        package = path;
        name = f.text(i + 2);
    }
    Type {
        pkg: package.into(),
        name: name.into(),
        pointer,
    }
}

fn anonymous(f: &File<'_>, i: usize) -> String {
    format!("@{:p}/{i}", f.src.as_ptr())
}

// Like go/ast.CommentGroup.Text, retain the final newline if this is the
// final paragraph. Staticcheck turns those newlines into spaces.
fn deprecated(f: &File<'_>, i: usize) -> Option<String> {
    if !f.src.contains("Deprecated: ") {
        return None;
    }
    let start = if i == 0 {
        0
    } else {
        f.tokens[i - 1].start + f.text(i - 1).len()
    };
    let end = f.tokens.get(i)?.start;
    let mut gap = &f.src[start..end];
    if i > 0 {
        gap = gap.split_once('\n')?.1;
    }
    if !gap.contains("Deprecated: ") {
        return None;
    }
    let mut lines = gap
        .split('\n')
        .rev()
        .skip(1)
        .map(str::trim_start)
        .map_while(|s| s.strip_prefix("//"))
        .map(|s| s.strip_prefix(' ').unwrap_or(s).trim_end())
        .collect::<Vec<_>>();
    lines.reverse();
    let mut text = lines.join("\n");
    text.push('\n');
    text.split("\n\n")
        .find_map(|p| p.strip_prefix("Deprecated: ").map(|s| s.replace('\n', " ")))
}

fn declarations(f: &File<'_>, open: usize) -> Vec<(usize, usize)> {
    let end = f.pair(open).unwrap();
    let mut items = vec![];
    let mut i = open + 1;
    let mut start = i;
    while i < end {
        i = f.pair(i).unwrap_or(i) + 1;
        let term = f.text(i - 1) == ";";
        if term
            || i == end
            || f.tokens[i].line > f.tokens[i - 1].line
                && !matches!(
                    f.text(i - 1),
                    "," | "." | "*" | "struct" | "interface" | "func" | "="
                )
        {
            if start < i - usize::from(term) {
                items.push((start, i - usize::from(term)));
            }
            start = i;
        }
    }
    items
}

fn names<'a>(f: &File<'a>) -> Names<'a> {
    imports(f)
        .into_iter()
        .filter(|(_, name, _)| !matches!(*name, "_" | "."))
        .map(|(_, n, p)| (n, p))
        .collect()
}

impl Index {
    fn get(&self, owner: &str, member: &str) -> Option<&Member> {
        self.members.get(owner)?.get(member)
    }
    fn insert(&mut self, owner: &str, field: &str, item: Member) {
        if !owner.is_empty() && item.deprecated.is_some() {
            self.old_fields.insert(field.into());
        }
        self.members
            .entry(owner.into())
            .or_default()
            .insert(field.into(), item);
    }
    fn fields(
        &mut self,
        f: &File<'_>,
        pkg: &str,
        names: &Names<'_>,
        owner: &str,
        open: usize,
        has_old: bool,
    ) {
        for (field, mut end) in declarations(f, open) {
            if f.text(end - 1).starts_with(['`', '"']) {
                end -= 1;
            }
            let embedded = field + 1 == end || f.text(field) == "*" || f.text(field + 1) == ".";
            let mut j = field;
            while j + 1 < end && f.text(j + 1) == "," {
                j += 2;
            }
            let target = ty(f, if embedded { field } else { j + 1 }, pkg, names);
            for n in (field..=j).step_by(2) {
                let key = if embedded { &target.name } else { f.text(n) };
                self.insert(
                    owner,
                    key,
                    Member {
                        ty: target.clone(),
                        deprecated: if has_old { deprecated(f, field) } else { None },
                        embedded,
                    },
                );
            }
        }
    }
    fn index(&mut self, f: &File<'_>, pkg: &str) {
        let names = names(f);
        let has_old = f.src.contains("Deprecated: ");
        let doc = |j| if has_old { deprecated(f, j) } else { None };
        if self.deprecated.is_none() {
            self.deprecated = doc(0);
        }
        if pkg.is_empty() {
            for (k, t) in f.tokens.iter().enumerate() {
                if t.text == "struct" && k > 0 && f.text(k + 1) == "{" {
                    let owner = if k >= 2 && f.text(k - 2) == "type" {
                        f.text(k - 1).to_owned()
                    } else {
                        anonymous(f, k)
                    };
                    self.fields(f, pkg, &names, &owner, k + 1, has_old);
                }
            }
        }
        let mut i = 0;
        while i < f.tokens.len() {
            match f.text(i) {
                "func" => {
                    let mut name = i + 1;
                    let owner = if f.text(name) == "(" {
                        let end = f.pair(name).unwrap();
                        name = end + 1;
                        f.text(end - 1)
                    } else {
                        ""
                    };
                    let mut open = name + 1;
                    if f.text(open) == "[" {
                        open = f.pair(open).unwrap() + 1;
                    }
                    if f.text(open) == "(" {
                        if owner.is_empty() {
                            let first = open + 1 + usize::from(ident(f.text(open + 2)));
                            if names.get(f.text(first)) == Some(&"context")
                                && seq(f, first + 1, &[".", "Context"])
                            {
                                self.context_functions.insert(f.text(name).into());
                            }
                        }
                        if !owner.is_empty() {
                            self.methods.insert((owner.into(), f.text(name).into()));
                        }
                        let mut ret = f.pair(open).unwrap() + 1;
                        if f.text(ret) == "(" {
                            if owner.is_empty() {
                                let result = results(f, ret, pkg, &names);
                                self.results.insert(f.text(name).into(), result);
                            }
                            ret += 1;
                            if ident(f.text(ret))
                                && (ident(f.text(ret + 1)) || matches!(f.text(ret + 1), "*" | "["))
                            {
                                ret += 1;
                            }
                        }
                        self.insert(
                            owner,
                            f.text(name),
                            Member {
                                ty: ty(f, ret, pkg, &names),
                                deprecated: doc(i),
                                embedded: false,
                            },
                        );
                    }
                }
                kind @ ("type" | "var" | "const") => {
                    let grouped = f.text(i + 1) == "(";
                    let specs = if grouped {
                        declarations(f, i + 1)
                    } else {
                        vec![(i + 1, f.tokens.len())]
                    };
                    for (name, _) in specs {
                        let mut pos = name + 1;
                        if kind == "type"
                            && f.text(pos) == "["
                            && f.pair(pos)
                                .is_some_and(|n| n > pos + 1 && f.text(n + 1) == "struct")
                        {
                            pos = f.pair(pos).unwrap() + 1;
                        }
                        pos += usize::from(f.text(pos) == "=");
                        let owner = f.text(name);
                        if kind == "type" && seq(f, pos, &["map", "[", "string", "]"]) {
                            self.string_maps.insert(owner.to_owned());
                        }
                        self.insert(
                            "",
                            owner,
                            Member {
                                ty: ty(f, pos, pkg, &names),
                                deprecated: doc(if grouped { name } else { i }),
                                embedded: false,
                            },
                        );
                        if kind != "type"
                            || !matches!(f.text(pos), "struct" | "interface")
                            || f.text(pos + 1) != "{"
                        {
                            continue;
                        }
                        self.fields(f, pkg, &names, owner, pos + 1, has_old);
                    }
                }
                _ => {}
            }
            i = f.pair(i).unwrap_or(i) + 1;
        }
    }
}

fn results(f: &File<'_>, open: usize, pkg: &str, names: &Names<'_>) -> Vec<Type> {
    let end = f.pair(open).unwrap();
    let mut items = vec![];
    let mut i = open + 1;
    while i < end {
        let named = ident(f.text(i)) && (ident(f.text(i + 1)) || f.text(i + 1) == "*");
        items.push(ty(f, i + usize::from(named), pkg, names));
        while i < end && f.text(i) != "," {
            i = f.pair(i).unwrap_or(i) + 1;
        }
        i += 1;
    }
    items
}

// Package summaries are immutable for one invocation. Never traverse symlinks
// or evaluate dependency code, including build scripts and generated tools.
fn load(dir: &Path, pkg: &str) -> Option<Arc<Index>> {
    static CACHE: LazyLock<Mutex<HashMap<PathBuf, Arc<Index>>>> = LazyLock::new(Default::default);
    let path = crate::modules::package_dir(dir, pkg)?;
    if let Some(it) = CACHE.lock().ok()?.get(&path).cloned() {
        return Some(it);
    }
    let mut index = Index::default();
    for entry in fs::read_dir(&path).ok()?.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".go") || name.ends_with("_test.go") || name.starts_with(['_', '.']) {
            continue;
        }
        if let Ok(text) = fs::read_to_string(entry.path())
            && let Ok(f) = File::parse(&text)
        {
            index.index(&f, pkg);
        }
    }
    let mut cache = CACHE.lock().ok()?;
    Some(cache.entry(path).or_insert_with(|| Arc::new(index)).clone())
}

struct Scope<'a> {
    local: &'a Index,
    packages: &'a HashMap<String, Arc<Index>>,
}

impl Scope<'_> {
    fn analyze(&self, f: &File<'_>, out: &mut Vec<Finding>, go: u32) {
        let names = names(f);
        for (i, _, path) in imports(f) {
            if let Some(message) = standard(path, "", go) {
                out.push(f.finding(i, "SA1019", message));
            } else if path.contains('.')
                && let Some(msg) = self.package(path).and_then(|p| p.deprecated.as_deref())
            {
                out.push(f.finding(i, "SA1019", format!("{path} is deprecated: {msg}")));
            }
        }
        let mut bindings = HashMap::new();
        let mut end_func = 0;
        let mut skip = 0;
        let mut restore = Vec::new();
        let mut nested_until = 0;
        for (i, t) in f.tokens.iter().enumerate() {
            while let Some(&(end, _, _)) = restore.last() {
                if end >= i {
                    break;
                }
                let (_, name, old) = restore.pop().unwrap();
                if let Some(previous) = old {
                    bindings.insert(name, previous);
                } else {
                    bindings.remove(name);
                }
            }
            if t.text == "("
                && f.pair(i).is_some_and(|end| f.text(end + 1) == ".")
                && i > 0
                && ident(f.text(i - 1))
            {
                nested_until = nested_until.max(f.pair(i).unwrap());
            }
            if i > 0 && end_func == i {
                bindings.clear();
            }
            if t.text == "func" {
                let mut pos = i + 1;
                if f.text(pos) == "("
                    && f.pair(pos)
                        .is_some_and(|j| ident(f.text(j + 1)) && f.text(j + 2) == "(")
                {
                    params(f, pos, &names, &mut bindings);
                    pos = f.pair(pos).unwrap() + 1;
                }
                if ident(f.text(pos)) {
                    pos += 1;
                }
                if f.text(pos) == "[" {
                    pos = f.pair(pos).unwrap() + 1;
                }
                if f.text(pos) == "(" {
                    let mut start = f.pair(pos).unwrap() + 1;
                    while start < f.tokens.len()
                        && (ident(f.text(start)) || matches!(f.text(start), "*" | "." | "(" | "["))
                    {
                        start = f.pair(start).unwrap_or(start) + 1;
                    }
                    if f.text(start) == "{" {
                        params(f, pos, &names, &mut bindings);
                        let results = f.pair(pos).unwrap() + 1;
                        if f.text(results) == "(" {
                            params(f, results, &names, &mut bindings);
                        }
                        if i >= end_func {
                            end_func = f.pair(start).unwrap();
                        }
                        if deprecated(f, i).is_some() {
                            skip = f.pair(start).unwrap();
                        }
                    }
                }
            }
            if t.text == "var" {
                let vars = if f.text(i + 1) == "(" {
                    declarations(f, i + 1)
                } else {
                    vec![(i + 1, f.tokens.len())]
                };
                for (n, _) in vars {
                    let k = n + 1;
                    let inferred = if f.text(k) == "=" {
                        self.expression(f, k + 1, &names, &bindings)
                    } else {
                        ty(f, k, "", &names)
                    };
                    bindings.insert(f.text(n), inferred);
                }
            }
            if t.text == "=" && i > 0 && f.text(i + 1) == "&" && ident(f.text(i - 1)) {
                bindings.insert(f.text(i - 1), ty(f, i + 1, "", &names));
            }
            if t.text == ":=" && i > 0 {
                let mut j = i - 1;
                while j >= 2 && f.text(j - 1) == "," {
                    j -= 2;
                }
                let range = f.text(i + 1) == "range";
                let val = self.expression(f, i + 1 + usize::from(range), &names, &bindings);
                if j > 0
                    && f.text(j - 1) == "if"
                    && let Some(block) = (i + 1..end_func).find(|&n| f.text(n) == "{")
                {
                    restore.push((
                        f.pair(block).unwrap(),
                        f.text(j),
                        bindings.get(f.text(j)).cloned(),
                    ));
                }
                if range
                    && f.text(j) != "_"
                    && self
                        .package(&val.pkg)
                        .is_some_and(|idx| idx.string_maps.contains(&val.name))
                    && let Some(block) = crate::gocritic::body(f, i + 2, true)
                {
                    let old = bindings.insert(
                        f.text(j),
                        Type {
                            pkg: "builtin".into(),
                            name: "string".into(),
                            pointer: false,
                        },
                    );
                    restore.push((f.pair(block).unwrap(), f.text(j), old));
                }
                if !range || i - j > 1 {
                    bindings.insert(f.text(if range { i - 1 } else { j }), val);
                }
                if !range
                    && i - j > 1
                    && f.text(i + 2) == "."
                    && f.text(i + 4) == "("
                    && let Some(results) = names
                        .get(f.text(i + 1))
                        .and_then(|p| self.package(p))
                        .and_then(|p| p.results.get(f.text(i + 3)))
                {
                    for (n, result) in (j..i).step_by(2).zip(results) {
                        bindings.insert(f.text(n), result.clone());
                    }
                }
            }
            if i <= skip || !ident(t.text) || (i > 0 && f.text(i - 1) == ".") {
                continue;
            }
            if seq(f, i + 1, &["(", "nil"])
                && matches!(f.text(i + 3), ")" | ",")
                && i > 0
                && f.text(i - 1) != "."
                && !bindings.contains_key(t.text)
                && self.local.context_functions.contains(t.text)
            {
                out.push(super::nil_context(f, i + 2));
            }
            if names.get(t.text) == Some(&"context")
                && !bindings.contains_key(t.text)
                && seq(f, i + 1, &[".", "WithValue", "("])
                && let Some(&(key, end)) = crate::gocritic::arguments(f, i + 3).get(1)
                && key == end
                && bindings
                    .get(f.text(key))
                    .is_some_and(|ty| ty.pkg == "builtin" && ty.name == "string")
            {
                out.push(f.finding(key,"SA1029","should not use built-in type string as key for value; define your own type to avoid collisions"));
            }
            let mut next = i + 1;
            if f.text(next) == "[" {
                next = f.pair(next).unwrap() + 1;
            }
            let assertion = seq(f, next, &[".", "("]);
            if assertion {
                next = f.pair(next + 1).unwrap() + 1;
            }
            if f.text(next) != "." || !ident(f.text(next + 1)) {
                continue;
            }
            let mut j = next + 1;
            let mut object = if assertion {
                ty(f, i + 3, "", &names)
            } else if let Some(v) = bindings.get(t.text) {
                v.clone()
            } else if let Some(&path) = names.get(t.text) {
                let member = f.text(j);
                if let Some(message) = standard(path, member, go) {
                    out.push(f.finding(i, "SA1019", message));
                }
                let Some(index) = self.package(path) else {
                    continue;
                };
                let Some(decl) = index.get("", member) else {
                    continue;
                };
                if path.contains('.')
                    && let Some(msg) = &decl.deprecated
                {
                    out.push(f.finding(
                        i,
                        "SA1019",
                        format!("{path}.{member} is deprecated: {msg}"),
                    ));
                }
                if f.text(j + 1) == "{"
                    && !index.old_fields.is_empty()
                    && let Some(fields) = index.members.get(member)
                {
                    let mut n = j + 2;
                    let end = f.pair(j + 1).unwrap();
                    while n < end {
                        if f.text(n + 1) == ":"
                            && let Some(msg) =
                                fields.get(f.text(n)).and_then(|m| m.deprecated.as_ref())
                        {
                            out.push(f.finding(
                                n,
                                "SA1019",
                                format!("({path}.{member}).{} is deprecated: {msg}", f.text(n)),
                            ));
                        }
                        n = f.pair(n).unwrap_or(n) + 1;
                    }
                }
                if f.text(j + 1) != "." {
                    continue;
                }
                j += 2;
                decl.ty.clone()
            } else if let Some(v) = self.local.get("", t.text) {
                v.ty.clone()
            } else {
                continue;
            };
            while j < f.tokens.len() {
                let field = f.text(j);
                let Some(index) = self.package(&object.pkg) else {
                    break;
                };
                if !matches!(f.text(j + 1), "." | "[") && !index.old_fields.contains(field) {
                    break;
                }
                let Some((decl, mut path)) = self.lookup(&object, field) else {
                    break;
                };
                if let Some(msg) = &decl.deprecated
                    && object.pkg.contains('.')
                {
                    let p = if object.pointer
                        && index
                            .methods
                            .contains(&(object.name.clone(), field.to_owned()))
                    {
                        "*"
                    } else {
                        ""
                    };
                    out.push(f.finding(
                        i,
                        "SA1019",
                        format!(
                            "({p}{}.{}).{field} is deprecated: {msg}",
                            object.pkg, object.name
                        ),
                    ));
                }
                let indexed = f.text(j + 1) == "[";
                if indexed {
                    j = f.pair(j + 1).unwrap();
                }
                if f.text(j + 1) != "." {
                    break;
                }
                let target = f.text(j + 2);
                if f.text(j + 3) == "(" && f.pair(j + 3).is_some_and(|c| f.text(c + 1) == ".") {
                    break;
                }
                if decl.embedded && ident(target) && i > nested_until {
                    // With a single embedded leg and no direct collision,
                    // every valid continuation must resolve through that leg.
                    let sole = path.is_empty()
                        && index.members.get(&object.name).is_some_and(|fields| {
                            !fields.contains_key(target)
                                && fields.values().filter(|m| m.embedded).count() == 1
                        });
                    if sole
                        || (self.lookup(&object, target).is_some_and(|(_, leg)| {
                            path.push(field.into());
                            leg.starts_with(&path)
                        }))
                    {
                        out.push(f.finding(
                            j,
                            "QF1008",
                            format!("could remove embedded field {field:?} from selector"),
                        ));
                    }
                }
                object = decl.ty.clone();
                if indexed
                    && let Some(seq) = self
                        .package(&object.pkg)
                        .and_then(|p| p.get("", &object.name))
                    && ident(&seq.ty.name)
                    && !matches!(seq.ty.name.as_str(), "interface" | "struct")
                {
                    object = seq.ty.clone();
                }
                j += 2;
            }
        }
    }

    fn expression(
        &self,
        f: &File<'_>,
        i: usize,
        names: &Names<'_>,
        bindings: &HashMap<&str, Type>,
    ) -> Type {
        if f.text(i) == "new" && f.text(i + 1) == "(" {
            let mut a = ty(f, i + 2, "", names);
            a.pointer = true;
            return a;
        }
        if matches!(f.text(i), "&" | "*" | "[" | "map")
            || (f.text(i + 1) == "{" && !bindings.contains_key(f.text(i)))
        {
            return ty(f, i, "", names);
        }
        // A type assertion specifies the result even if the receiver is unresolved.
        let mut n = i;
        while f.text(n + 1) == "." && ident(f.text(n + 2)) {
            n += 2;
        }
        if seq(f, n + 1, &[".", "("]) {
            return ty(f, n + 3, "", names);
        }
        n = i;
        let mut base = if let Some(v) = bindings.get(f.text(i)) {
            v.clone()
        } else if let Some(&pkg) = names.get(f.text(i))
            && f.text(i + 1) == "."
        {
            n += 2;
            if f.text(n + 1) == "{" {
                return ty(f, i, "", names);
            }
            self.package(pkg)
                .and_then(|p| p.get("", f.text(n)))
                .map(|m| m.ty.clone())
                .unwrap_or_default()
        } else {
            self.local
                .get("", f.text(i))
                .map(|m| m.ty.clone())
                .unwrap_or_default()
        };
        while f.text(n + 1) == "." {
            let Some((field, _)) = self.lookup(&base, f.text(n + 2)) else {
                break;
            };
            base = field.ty.clone();
            n += 2;
        }
        base
    }
    fn package(&self, path: &str) -> Option<&Index> {
        if path.is_empty() {
            Some(self.local)
        } else {
            self.packages.get(path).map(Arc::as_ref)
        }
    }
    // Breadth-first lookup mirrors promotion depth. Two equally short paths
    // are ambiguous, even when they lead to the same declaration.
    fn lookup(&self, base: &Type, name: &str) -> Option<(&Member, Vec<String>)> {
        let mut pending = vec![(base.clone(), vec![])];
        for _ in 0..6 {
            let mut found = None;
            let mut next = vec![];
            for (owner, path) in pending {
                let Some(index) = self.package(&owner.pkg) else {
                    continue;
                };
                let Some(fields) = index.members.get(&owner.name) else {
                    if let Some(alias) = index.get("", &owner.name)
                        && alias.ty != owner
                        && !alias.ty.pkg.is_empty()
                    {
                        next.push((alias.ty.clone(), path));
                    }
                    continue;
                };
                if let Some(m) = fields.get(name) {
                    if found.is_some() {
                        return None;
                    }
                    found = Some((m, path));
                } else {
                    for (field, m) in fields.iter().filter(|(_, m)| m.embedded) {
                        if path.contains(field) {
                            continue;
                        }
                        let mut legs = path.clone();
                        legs.push(field.clone());
                        next.push((m.ty.clone(), legs));
                        if next.len() > 128 {
                            return None;
                        }
                    }
                }
            }
            if found.is_some() || next.is_empty() {
                return found;
            }
            pending = next;
        }
        None
    }
}

fn params<'a>(f: &File<'a>, open: usize, names: &Names<'_>, bindings: &mut HashMap<&'a str, Type>) {
    let end = f.pair(open).unwrap();
    let mut start = open + 1;
    let mut i = start;
    while i < end {
        if f.text(i) == "," {
            start = i + 1;
        } else if i == start && ident(f.text(i)) && !matches!(f.text(i + 1), ")" | "," | ".") {
            bindings.insert(f.text(i), ty(f, i + 1, "", names));
        }
        i = f.pair(i).unwrap_or(i) + 1;
    }
}

// Go API history, using the deprecation version and alternative version
// maintained in Staticcheck's knowledge.StdlibDeprecations.
fn standard(pkg: &str, member: &str, go: u32) -> Option<String> {
    let (since, alternative, note) = match (pkg, member) {
        ("strings" | "bytes", "Title") => (
            18,
            0,
            "The rule Title uses for word boundaries does not handle Unicode punctuation properly. Use golang.org/x/text/cases instead. ",
        ),
        ("net/http", "CloseNotifier") => (
            11,
            7,
            "the CloseNotifier interface predates Go's context package. New code should use [Request.Context] instead. ",
        ),
        ("go/ast", "Package") => (
            22,
            0,
            "use the type checker [go/types] instead; see [Object]. ",
        ),
        ("go/ast", "Object") => (
            22,
            0,
            "The relationship between Idents and Objects cannot be correctly computed without type information. For example, the expression T{K: 0} may denote a struct, map, slice, or array literal, depending on the type of T. If T is a struct, then K refers to a field of T, whereas for the other types it refers to a value in the environment.",
        ),
        ("go/parser", "ParseDir") => (
            25,
            11,
            "ParseDir does not consider build tags when associating files with packages. For precise information about the relationship between packages and files, use golang.org/x/tools/go/packages, which can also optionally parse and type-check the files too. ",
        ),
        ("math/rand", "Seed") => (
            20,
            0,
            "As of Go 1.20 there is no reason to call Seed with a random value. Programs that call Seed with a known value to get a specific sequence of results should use New(NewSource(seed)) to obtain a local random generator.",
        ),
        ("runtime", "GOROOT") => (
            24,
            24,
            "The root used during the Go build will not be meaningful if the binary is copied to another machine. Use the system path to locate the “go” binary, and use “go env GOROOT” to find its GOROOT. ",
        ),
        ("io/ioutil", "") => (
            19,
            19,
            "As of Go 1.16, the same functionality is now provided by package [io] or package [os], and those implementations should be preferred in new code. See the specific function documentation for details. ",
        ),
        _ => return None,
    };
    if since > go {
        return None;
    }
    let name = if member.is_empty() {
        pkg.into()
    } else {
        format!("{pkg}.{member}")
    };
    let alt = if since == alternative {
        String::new()
    } else {
        format!(" and an alternative has been available since Go 1.{alternative}")
    };
    Some(format!(
        "{name} has been deprecated since Go 1.{since}{alt}: {note}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nil_context_resolves_cross_file_functions() {
        let decl = File::parse(
            "package p\nimport c \"context\"\nfunc work(ctx c.Context) {}\nfunc other(v any) {}",
        )
        .unwrap();
        let calls =
            File::parse("package p\nfunc f() {\n work(nil)\n other(nil)\n x.work(nil)\n}").unwrap();
        let mut out = [vec![], vec![]];
        check(
            &[(Path::new("work.go"), decl), (Path::new("use.go"), calls)],
            &mut out,
        );
        assert_eq!(
            out[1]
                .iter()
                .map(|d| (d.code, d.line, d.column))
                .collect::<Vec<_>>(),
            [("SA1012", 3, 7)]
        );
    }

    #[test]
    fn inferred_string_map_key_does_not_leak_from_range() {
        let f = File::parse(
            r#"package p
import c "context"
type Keys map[string]any
type Name string
type Named map[Name]any
func f(ctx c.Context, t T, k Name, other Named) {
 values, ok := t.Values.(Keys)
 if !ok {return}
 for k,v := range values { _ = c.WithValue(ctx,k,v) }
 _ = c.WithValue(ctx,k,true)
 for k,v := range other { _ = c.WithValue(ctx,k,v) }
}"#,
        )
        .unwrap();
        let mut out = [vec![]];
        check(&[(Path::new("x.go"), f)], &mut out);
        assert_eq!(
            out[0].iter().map(|d| (d.code, d.line)).collect::<Vec<_>>(),
            [("SA1029", 9)]
        );
    }
    #[test]
    fn promoted_members_cannot_be_ambiguous_or_shadowed() {
        let f = File::parse(
            r#"package p
type Inner struct { Name string; Value int }
type Other struct { Value int }
type Outer struct { *Inner; Name string }
type Conflict struct { Inner; Other }
type Named struct { Inner Inner }
func f(x Outer,y Conflict,z Named) {
 _ = x.Inner.Value
 _ = x.Inner.Name
 _ = y.Inner.Value
 _ = z.Inner.Value
}"#,
        )
        .unwrap();
        let mut out = [vec![]];
        check(&[(Path::new("x.go"), f)], &mut out);
        assert_eq!(out[0].len(), 1);
        assert_eq!((out[0][0].line, out[0][0].column), (8, 8));
    }
    #[test]
    fn module_deprecation_follows_import_alias_but_not_shadow() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path();
        fs::write(dir.join("go.mod"), "module example.org/app\ngo 1.23\n").unwrap();
        fs::create_dir(dir.join("old")).unwrap();
        fs::write(
            dir.join("old/lib.go"),
            "package old\n// Deprecated: use New\n// instead.\nfunc Old(){}\n",
        )
        .unwrap();
        let f=File::parse("package p\nimport a \"example.org/app/old\"\nfunc use(){ a.Old() }\nfunc other(a T){ a.Old() }").unwrap();
        let mut out = [vec![]];
        check(&[(&dir.join("x.go"), f)], &mut out);
        assert_eq!(out[0].len(), 1);
        assert_eq!(
            out[0][0].message,
            "example.org/app/old.Old is deprecated: use New instead. "
        );
    }
}
