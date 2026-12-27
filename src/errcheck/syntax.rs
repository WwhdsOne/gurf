//! Token-level type and selector parsing. Unknown expressions have no inferred type.
use super::{File, HashMap};
use std::sync::Arc;
pub(crate) type Scope = HashMap<String, Expr>;

#[derive(Default, Clone)]
pub(crate) struct Expr {
    pub base: String,
    pub steps: Vec<Step>,
}

#[derive(Clone)]
pub(crate) enum Step {
    Field(String),
    Call(String, usize),
    // Only package functions can infer their own type parameters. Keep
    // candidate operands lazy and share them when a binding is copied.
    Arguments(Arc<[Expr]>),
    Index,
    Address,
}

impl Expr {
    pub fn ty(ty: String) -> Self {
        Self {
            base: ty,
            steps: vec![],
        }
    }
    pub fn slot(mut self, slot: usize) -> Self {
        if slot != 0 {
            if let Some(Step::Call(_, n)) = self.steps.last_mut() {
                *n = slot;
            } else {
                return Self::default();
            }
        }
        self
    }
}

pub(crate) fn ident(name: &str) -> bool {
    name.starts_with(|c: char| c.is_alphabetic() || c == '_')
}

// Split complete argument lists or Go declarations without walking subexpressions.
pub(crate) fn spans(f: &File<'_>, open: usize, fields: bool) -> Vec<(usize, usize)> {
    let end = f.pair(open).unwrap_or(open);
    let mut out = Vec::new();
    let mut start = open + 1;
    let mut i = start;
    let sep = if fields { ";" } else { "," };
    while i < end {
        if f.text(i) == sep {
            if i > start {
                out.push((start, i));
            }
            start = i + 1;
        }
        i = f.pair(i).unwrap_or(i) + 1;
        if fields && i < end && i > start && newline(f, i) {
            out.push((start, i));
            start = i;
        }
    }
    if end > start {
        out.push((start, end));
    }
    out
}

fn newline(f: &File<'_>, i: usize) -> bool {
    i > 0
        && i < f.tokens.len()
        && f.tokens[i].line > f.tokens[i - 1].line
        && !matches!(
            f.text(i - 1),
            "," | "."
                | "*"
                | "&"
                | "map"
                | "struct"
                | "interface"
                | "func"
                | "chan"
                | "="
                | ":="
                | "("
                | "["
        )
}

pub(crate) fn end_of(f: &File<'_>, start: usize) -> usize {
    let mut i = start;
    while !matches!(f.text(i), "" | ";" | "}" | ")" | "]" | "," | "=")
        && (i == start || !newline(f, i))
    {
        i = f.pair(i).unwrap_or(i) + 1;
    }
    i
}

pub(crate) fn specs(f: &File<'_>, i: usize) -> Vec<usize> {
    if f.text(i) == "(" {
        spans(f, i, true).into_iter().map(|s| s.0).collect()
    } else {
        vec![i]
    }
}

pub(crate) struct Source<'a> {
    pub f: &'a File<'a>,
    pub pkg: &'a str,
    pub imports: HashMap<String, &'a str>,
}

pub(crate) struct Func {
    pub params: usize,
    pub receiver: Option<usize>,
    pub name: usize,
    pub body: usize,
    pub results: Vec<String>,
}

impl<'a> Source<'a> {
    pub fn new(f: &'a File<'a>, pkg: &'a str) -> Self {
        let mut imports = HashMap::new();
        let mut i = 2;
        while matches!(f.text(i), "import" | ";") {
            if f.text(i) == ";" {
                i += 1;
                continue;
            }
            for mut j in specs(f, i + 1) {
                let alias = if f.text(j).starts_with(['"', '`']) {
                    None
                } else {
                    j += 1;
                    Some(f.text(j - 1))
                };
                let path = f.text(j).trim_matches(['"', '`']);
                let mut parts = path.rsplit('/');
                let mut base = parts.next().unwrap();
                if base
                    .strip_prefix('v')
                    .is_some_and(|n| n.parse::<u32>().is_ok())
                {
                    base = parts.next().unwrap_or(base);
                }
                let key = alias.unwrap_or_else(|| base.split('.').next().unwrap());
                if !matches!(key, "_" | ".") {
                    imports.insert(key.to_owned(), path);
                }
            }
            i = if f.text(i + 1) == "(" {
                f.pair(i + 1).unwrap() + 1
            } else {
                i + 2 + usize::from(!f.text(i + 1).starts_with(['"', '`']))
            };
        }
        Self { f, pkg, imports }
    }

    pub fn ty(&self, i: usize) -> (String, usize) {
        self.type_at(i, 0)
    }

    fn type_args(&self, open: usize, depth: usize) -> String {
        if depth >= 16 {
            return String::new();
        }
        let args: Vec<_> = spans(self.f, open, false)
            .into_iter()
            .map(|(a, b)| {
                let (ty, end) = self.type_at(a, depth + 1);
                if end == b { ty } else { String::new() }
            })
            .collect();
        format!("[{}]", args.join(","))
    }

    fn type_at(&self, mut i: usize, depth: usize) -> (String, usize) {
        let f = self.f;
        let mut ty = String::new();
        loop {
            match f.text(i) {
                "*" => {
                    ty.push('*');
                    i += 1;
                }
                "..." => {
                    ty.push_str("[]");
                    i += 1;
                }
                "map" if f.text(i + 1) == "[" => i += 1,
                "[" => {
                    ty.push_str("[]");
                    i = f.pair(i).unwrap() + 1;
                }
                _ => break,
            }
        }
        let head = f.text(i);
        if head == "func" {
            return (ty, i);
        }
        if !ident(head)
            || matches!(
                head,
                "struct" | "interface" | "chan" | "func" | "range" | "return"
            )
        {
            return (String::new(), i);
        }
        let prefix = if f.text(i + 1) == "." {
            i += 2;
            let Some(&path) = self.imports.get(head) else {
                return (String::new(), i + 1);
            };
            path
        } else if matches!(
            head,
            "error"
                | "string"
                | "int"
                | "uint"
                | "bool"
                | "byte"
                | "any"
                | "rune"
                | "int64"
                | "uint64"
                | "float64"
                | "float32"
                | "int32"
                | "uint32"
                | "uint8"
                | "uint16"
                | "int8"
                | "int16"
                | "uintptr"
                | "complex64"
                | "complex128"
        ) {
            ""
        } else {
            self.pkg
        };
        if !prefix.is_empty() {
            ty.push_str(prefix);
            ty.push('.');
        }
        ty.push_str(f.text(i));
        i += 1;
        if f.text(i) == "[" {
            ty.push_str(&self.type_args(i, depth));
            i = f.pair(i).unwrap() + 1;
        }
        (ty, i)
    }

    // A single identifier is an unnamed parameter unless it belongs to a
    // grouped declaration like "a, b *T".
    pub fn fields(&self, open: usize) -> Vec<(&'a str, String)> {
        let f = self.f;
        let mut result = Vec::new();
        let mut shared = String::new();
        for (i, end) in spans(f, open, false).into_iter().rev() {
            let named = ident(f.text(i))
                && i + 1 < end
                && !matches!(f.text(i), "func" | "map" | "chan" | "interface" | "struct")
                && f.text(i + 1) != "."
                && !(f.text(i + 1) == "[" && f.pair(i + 1) == Some(end - 1));
            if named {
                shared = self.value_type(i + 1);
                result.push((f.text(i), shared.clone()));
            } else if i + 1 == end && !shared.is_empty() {
                result.push((f.text(i), shared.clone()));
            } else {
                shared.clear();
                result.push(("", self.ty(i).0));
            }
        }
        result.reverse();
        result
    }

    pub fn value_type(&self, i: usize) -> String {
        let (ty, next) = self.ty(i);
        if self.f.text(next) == "func" && self.f.text(next + 1) == "(" {
            let (results, _) = self.results(self.f.pair(next + 1).unwrap() + 1);
            return format!("{ty}fn:{}", results.join(","));
        }
        ty
    }

    pub fn results(&self, i: usize) -> (Vec<String>, usize) {
        let f = self.f;
        if f.text(i) == "(" {
            // Result tuples can themselves contain func types. Parse their
            // names and ordinary types only, without recursing into callbacks.
            let mut types = Vec::new();
            let mut shared = String::new();
            for (j, end) in spans(f, i, false).into_iter().rev() {
                if j + 1 < end {
                    let named = ident(f.text(j))
                        && !matches!(f.text(j), "chan" | "func" | "map" | "interface" | "struct")
                        && f.text(j + 1) != "."
                        && !(f.text(j + 1) == "[" && f.pair(j + 1) == Some(end - 1));
                    shared = if named {
                        self.ty(j + 1).0
                    } else {
                        String::new()
                    };
                    types.push(if named { shared.clone() } else { self.ty(j).0 });
                } else {
                    types.push(if shared.is_empty() {
                        self.ty(j).0
                    } else {
                        shared.clone()
                    });
                }
            }
            types.reverse();
            (types, f.pair(i).unwrap() + 1)
        } else if matches!(f.text(i), "" | "{" | ";" | "}") || newline(f, i) {
            (Vec::new(), i)
        } else {
            let (ty, end) = self.ty(i);
            (vec![ty], end)
        }
    }

    pub fn function(&self, i: usize) -> Option<Func> {
        let f = self.f;
        let mut open = i + 1;
        let mut receiver = None;
        if f.text(open) == "(" {
            let end = f.pair(open)?;
            if ident(f.text(end + 1)) && f.text(end + 2) == "(" && !newline(f, end + 1) {
                receiver = Some(open);
                open = end + 1;
            }
        }
        let name = open;
        if ident(f.text(open)) {
            open += 1;
        }
        if f.text(open) == "[" {
            open = f.pair(open)? + 1;
        }
        if f.text(open) != "(" {
            return None;
        }
        let (results, body) = self.results(f.pair(open)? + 1);
        Some(Func {
            params: open,
            receiver,
            name,
            body,
            results,
        })
    }

    pub fn expr(&self, i: usize, end: usize, scopes: &[Scope]) -> Expr {
        self.expression(i, end, scopes, 0)
    }

    fn operand(&self, i: usize, end: usize, scopes: &[Scope], depth: usize) -> Expr {
        let f = self.f;
        if i + 1 == end {
            let ty = match f.text(i) {
                "true" | "false" => "bool",
                s if s.starts_with(['"', '`']) => "string",
                s if s.starts_with('\'') => "rune",
                s if s.starts_with(|c: char| c.is_ascii_digit()) => {
                    if s.ends_with('i') {
                        "complex128"
                    } else if s.contains(['.', 'p', 'P'])
                        || (!s.starts_with("0x") && !s.starts_with("0X") && s.contains(['e', 'E']))
                    {
                        "float64"
                    } else {
                        "int"
                    }
                }
                _ => "",
            };
            if !ty.is_empty() {
                return Expr::ty(ty.to_owned());
            }
        } else if f.text(i + 1) == "("
            && f.pair(i + 1) == Some(end - 1)
            && !scopes.iter().any(|s| s.contains_key(f.text(i)))
            && self.ty(i).0 == f.text(i)
        {
            return Expr::ty(f.text(i).to_owned());
        }
        self.expression(i, end, scopes, depth)
    }

    fn expression(&self, mut i: usize, end: usize, scopes: &[Scope], depth: usize) -> Expr {
        let f = self.f;
        let address = f.text(i) == "&";
        while i < end && matches!(f.text(i), "&" | "*") {
            i += 1;
        }
        if i >= end {
            return Expr::default();
        }
        let first = f.text(i);
        if first == "func" {
            return Expr::ty(self.value_type(i));
        }
        if matches!(first, "new" | "make") && f.text(i + 1) == "(" && f.pair(i + 1) == Some(end - 1)
        {
            let mut ty = self.ty(i + 2).0;
            if first == "new" {
                ty.insert(0, '*');
            }
            return Expr::ty(ty);
        }
        let (ty, next) = self.ty(i);
        let mut expr = if f.text(next) == "{" && next < end {
            i = f.pair(next).unwrap() + 1;
            Expr::ty(ty)
        } else if first == "[" || first == "map" {
            return Expr::ty(self.value_type(i));
        } else if let Some(e) = scopes.iter().rev().find_map(|s| s.get(first)) {
            i += 1;
            e.clone()
        } else if let Some(pkg) = self.imports.get(first) {
            i += 1;
            Expr::ty(format!("@{pkg}"))
        } else if ident(first) {
            Expr::ty(format!("@{}", self.pkg))
        } else {
            return Expr::default();
        };
        while i < end {
            if expr.steps.len() >= 40 {
                return Expr::default();
            }
            if f.text(i) == "[" {
                expr.steps.push(Step::Index);
                i = f.pair(i).unwrap() + 1;
                continue;
            }
            if f.text(i) == "." {
                i += 1;
                if f.text(i) == "(" {
                    expr = Expr::ty(self.ty(i + 1).0);
                    i = f.pair(i).unwrap() + 1;
                    continue;
                }
            }
            let name = if ident(f.text(i)) {
                i += 1;
                f.text(i - 1)
            } else {
                ""
            };
            let mut call = name.to_owned();
            if f.text(i) == "[" && f.text(f.pair(i).unwrap() + 1) == "(" {
                call.push_str(&self.type_args(i, 0));
                i = f.pair(i).unwrap() + 1;
            }
            if i < end && f.text(i) == "(" {
                if depth < 6
                    && expr.steps.is_empty()
                    && expr.base.starts_with('@')
                    && f.text(i + 1) != ")"
                {
                    let arguments = spans(f, i, false)
                        .into_iter()
                        .map(|(a, b)| self.operand(a, b, scopes, depth + 1))
                        .collect();
                    expr.steps.push(Step::Arguments(arguments));
                }
                expr.steps.push(Step::Call(call, 0));
                i = f.pair(i).unwrap() + 1;
            } else if !name.is_empty() {
                expr.steps.push(Step::Field(name.into()));
            } else {
                return Expr::default();
            }
        }
        if address {
            expr.steps.push(Step::Address);
        }
        expr
    }
}
