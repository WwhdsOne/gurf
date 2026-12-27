//! Extra type information used only for enum type sets. Keep type parameter
//! names scoped to a function and preserve the declaration order of terms.
use super::{Lookup, Span, TypePath};
use crate::errcheck::syntax::{Func, Source, ident, spans};
use std::collections::{HashMap, HashSet};

type Parameters = Vec<(String, Vec<String>)>;

#[derive(Default)]
pub(super) struct Types {
    pub(super) bases: HashMap<String, String>,
    constraints: HashMap<String, Vec<String>>,
    templates: HashMap<String, Template>,
}

// For an instantiation we need only the references to type parameters.
// Function bodies and constraint methods don't affect the type set.
#[derive(Clone, Default)]
struct Template {
    params: Parameters,
    key: Option<String>,
    alias: Option<Application>,
}

#[derive(Clone)]
struct Application {
    name: String,
    args: Vec<String>,
    end: usize,
}

pub(super) fn basic(name: &str) -> Option<&str> {
    match name {
        "byte" => Some("uint8"),
        "rune" => Some("int32"),
        "int" | "int8" | "int16" | "int32" | "int64" | "uint" | "uint8" | "uint16" | "uint32"
        | "uint64" | "uintptr" | "string" | "float32" | "float64" | "complex64" | "complex128"
        | "bool" | "any" => Some(name),
        _ => None,
    }
}

fn name(s: &Source<'_>, i: usize) -> Option<(String, usize)> {
    let f = s.f;
    let item = f.text(i);
    if !ident(item) {
        return None;
    }
    if f.text(i + 1) == "." {
        return Some((format!("{}.{}", s.imports.get(item)?, f.text(i + 2)), i + 3));
    }
    let ty = match basic(item) {
        Some(ty) => ty.to_owned(),
        None if matches!(item, "error" | "comparable") => item.into(),
        None => format!("{}.{item}", s.pkg),
    };
    Some((ty, i + 1))
}

fn application(s: &Source<'_>, i: usize) -> Option<Application> {
    let (name_at, mut end) = name(s, i)?;
    let mut args = vec![];
    if s.f.text(end) == "[" {
        for (a, b) in spans(s.f, end, false) {
            args.push(
                name(s, a)
                    .filter(|(_, next)| *next == b)
                    .map(|(n, _)| n)
                    .unwrap_or_default(),
            );
        }
        end = s.f.pair(end)? + 1;
    }
    Some(Application {
        name: name_at,
        args,
        end,
    })
}

// Match exhaustive's walk of embedded interfaces and unions. A basic
// type (including ~int) contributes no enum. An unresolved *named* type
// invalidates the group. Methods are not embedded type elements.
fn terms(s: &Source<'_>, (mut i, end): Span) -> Vec<String> {
    let f = s.f;
    let mut result = Vec::new();
    while i < end {
        if matches!(
            f.text(i),
            "interface" | "{" | "}" | "(" | ")" | "|" | ";" | "~"
        ) {
            i += 1;
            continue;
        }
        if ident(f.text(i))
            && f.text(i + 1) != "("
            && !matches!(f.text(i), "struct" | "map" | "func" | "chan")
            && let Some((item, mut next)) = name(s, i)
        {
            if basic(&item).is_none() {
                result.push(item);
            }
            if f.text(next) == "[" {
                next = f.pair(next).unwrap() + 1;
            }
            i = next;
            continue;
        }
        // Skip method signatures and non-named terms such as []byte.
        let start = i;
        while i < end
            && !matches!(f.text(i), ";" | "|" | "}")
            && (i == start || f.tokens[i].line == f.tokens[i - 1].line)
        {
            i = f.pair(i).filter(|&n| n > i).unwrap_or(i) + 1;
        }
    }
    result
}

fn parameters(s: &Source<'_>, open: usize) -> Parameters {
    let mut out = Vec::new();
    let mut constraint = vec![];
    for (a, b) in spans(s.f, open, false).into_iter().rev() {
        if b > a + 1 {
            constraint = terms(s, (a + 1, b));
        }
        out.push((format!("{}.{}", s.pkg, s.f.text(a)), constraint.clone()));
    }
    out.reverse();
    out
}

impl Types {
    pub(super) fn has_template(&self, id: &str) -> bool {
        self.templates.contains_key(id)
    }
    pub(super) fn declaration(&mut self, s: &Source<'_>, at: usize) {
        let f = s.f;
        let id = f.text(at);
        let mut base = at + 1;
        let mut t = Template::default();
        if f.text(base) == "[" {
            t.params = parameters(s, base);
            base = f.pair(base).unwrap() + 1;
        }
        let alias = f.text(base) == "=";
        base += usize::from(alias);
        match f.text(base) {
            "interface" if f.text(base + 1) == "{" => {
                self.constraints
                    .insert(id.into(), terms(s, (base + 2, f.pair(base + 1).unwrap())));
            }
            "map" if f.text(base + 1) == "[" => t.key = name(s, base + 2).map(|pair| pair.0),
            _ if ident(f.text(base))
                && !matches!(f.text(base), "struct" | "func" | "chan" | "interface") =>
            {
                if let Some(app) = application(s, base) {
                    if !app.args.is_empty() {
                        t.alias = Some(app);
                    } else {
                        self.bases.insert(id.into(), app.name);
                    }
                }
            }
            _ => {}
        }
        if !t.params.is_empty() || t.alias.is_some() {
            self.templates.insert(id.into(), t);
        }
    }
}

impl Lookup<'_> {
    fn underlying(&mut self, local: &str, ty: &str) -> Option<String> {
        let mut ty = ty.to_owned();
        let mut path = TypePath::default();
        while path.visit(&ty, &[]) {
            if let Some(b) = basic(&ty) {
                return Some(b.into());
            }
            let (path, id) = ty.rsplit_once('.')?;
            ty = self.get(local, path, id).generic.bases.get(id)?.clone();
        }
        None
    }

    // A new type based on a constraint interface retains the embedded
    // terms. A new integer type does not inherit the base enum's constants.
    fn interface_terms(&mut self, local: &str, mut name: String) -> Option<Vec<String>> {
        let mut path = TypePath::default();
        while path.visit(&name, &[]) {
            let (path, id) = name.rsplit_once('.')?;
            let data = self.get(local, path, id);
            if let Some(terms) = data.generic.constraints.get(id) {
                return Some(terms.clone());
            }
            name = data
                .generic
                .bases
                .get(id)
                .or_else(|| {
                    data.generic
                        .templates
                        .get(id)?
                        .alias
                        .as_ref()
                        .map(|a| &a.name)
                })?
                .clone();
        }
        None
    }

    pub(super) fn composing(&mut self, local: &str, ty: &str) -> Option<Vec<String>> {
        let ty = ty.split_once('[').map_or(ty, |(name, _)| name);
        let generic = self.params.contains_key(ty);
        let mut pending = if let Some(params) = self.params.get(ty) {
            params.iter().rev().cloned().collect()
        } else {
            vec![ty.into()]
        };
        let mut visited = HashSet::new();
        let mut names = Vec::new();
        while let Some(item) = pending.pop() {
            if !visited.insert(item.clone()) {
                continue;
            }
            let (path, id) = item.rsplit_once('.')?;
            let db = self.get(local, path, id);
            let canonical = db.canonical(id);
            if canonical != id {
                if basic(canonical).is_some() {
                    continue;
                }
                pending.push(if canonical.contains('.') {
                    canonical.into()
                } else {
                    format!("{path}.{canonical}")
                });
            } else if db.order.contains_key(id) {
                names.push(item);
            } else if generic {
                pending.extend(self.interface_terms(local, item)?.into_iter().rev());
            } else {
                return None;
            }
        }
        if names.len() > 1 {
            let kind = self.underlying(local, &names[0])?;
            for other in &names[1..] {
                if self.underlying(local, other)? != kind {
                    return None;
                }
            }
        }
        (!names.is_empty()).then_some(names)
    }

    fn template(&mut self, local: &str, qualified: &str) -> Option<Template> {
        let (path, id) = qualified.rsplit_once('.')?;
        self.get(local, path, id).generic.templates.get(id).cloned()
    }

    fn instantiate(&mut self, local: &str, mut app: Application) -> Option<Template> {
        let mut path = TypePath::default();
        while path.visit(&app.name, &app.args) {
            let mut template = self.template(local, &app.name)?;
            if template.params.len() != app.args.len() {
                return None;
            }
            let resolve = |ty: &mut String| {
                if let Some(i) = template.params.iter().position(|(n, _)| n == ty) {
                    ty.clone_from(&app.args[i]);
                }
            };
            if let Some(mut alias) = template.alias.take() {
                for arg in &mut alias.args {
                    resolve(arg);
                }
                app = alias;
                continue;
            }
            if let Some(key) = &mut template.key {
                resolve(key);
            }
            return Some(template);
        }
        None
    }

    pub(super) fn map_key(&mut self, s: &Source<'_>, at: usize) -> Option<(String, usize)> {
        let app = application(s, at)?;
        if s.f.text(app.end) != "{" {
            return None;
        }
        let end = app.end;
        Some((self.instantiate(s.pkg, app)?.key?, end))
    }

    pub(super) fn enter(&mut self, s: &Source<'_>, fun: &Func) {
        let f = s.f;
        if f.text(fun.name + 1) == "[" {
            self.params = parameters(s, fun.name + 1).into_iter().collect();
            self.param_end = f.pair(fun.body);
        }
        // A method may rename the type parameters of its receiver.
        if let Some(group) = fun.receiver {
            let start = group + 1;
            let start =
                start + usize::from(s.f.text(start + 1) == "*" || ident(s.f.text(start + 1)));
            let start = start + usize::from(s.f.text(start) == "*");
            if let Some(app) = application(s, start)
                && !app.args.is_empty()
                && let Some(t) = self.template(s.pkg, &app.name)
            {
                self.params = app
                    .args
                    .into_iter()
                    .zip(t.params.into_iter().map(|(_, terms)| terms))
                    .collect();
                self.param_end = f.pair(fun.body);
            }
        }
    }
}
