//! Token-level type and selector parsing. Unknown expressions have no inferred type.
use super::{File, HashMap};
use std::{borrow::Cow, sync::Arc};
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

// Go's default type applies to an untyped literal in a variable binding
// or during inference, but not to a literal in a conversion expression.
pub(crate) fn default_literal(f: &File<'_>, mut start: usize, end: usize) -> Option<&'static str> {
    if start + 1 == end {
        match f.text(start) {
            "true" | "false" => return Some("bool"),
            s if s.starts_with(['"', '`']) => return Some("string"),
            s if s.starts_with('\'') => return Some("rune"),
            _ => {}
        }
    }
    start += usize::from(matches!(f.text(start), "+" | "-"));
    if start >= end
        || !f
            .text(start)
            .starts_with(|c: char| c.is_ascii_digit() || c == '.')
    {
        return None;
    }
    let (raw, last) = crate::goconst::number(f, start);
    if last + 2 == end
        && f.text(last + 1) == "i"
        && f.tokens[last + 1].start == f.tokens[start].start + raw.len()
    {
        return Some("complex128");
    }
    if last + 1 != end || raw == "." {
        return None;
    }
    let hex = raw.starts_with("0x") || raw.starts_with("0X");
    Some(
        if raw.contains(['.', 'p', 'P']) || (!hex && raw.contains(['e', 'E'])) {
            "float64"
        } else {
            "int"
        },
    )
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

pub(crate) const MAX_TYPE_BYTES: usize = 16_384;
pub(super) const MAX_OPERAND_DEPTH: usize = 20;
pub(super) const MAX_OPERANDS: usize = 2048;
const MAX_EXPR_BYTES: usize = 64 * 1024;

// Keep both lists bracketed so a callback returning a tuple occupies one
// type argument, even inside a slice, a map or a higher-order callback.
pub(super) fn callback(inputs: &[String], results: &[String]) -> String {
    let mut size = "fn:[in[],out[]]".len();
    for ty in inputs.iter().chain(results) {
        size += ty.len() + 1;
        if size > MAX_TYPE_BYTES {
            return String::new();
        }
    }
    format!("fn:[in[{}],out[{}]]", inputs.join(","), results.join(","))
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
        let mut args = String::from("[");
        for (n, (a, b)) in spans(self.f, open, false).into_iter().enumerate() {
            let (ty, end) = self.type_at(a, depth + 1);
            if args.len() + ty.len() + 2 > MAX_TYPE_BYTES {
                return String::new();
            }
            if n != 0 {
                args.push(',');
            }
            if end == b {
                args.push_str(&ty);
            }
        }
        args.push(']');
        args
    }

    fn type_at(&self, mut i: usize, depth: usize) -> (String, usize) {
        if depth >= 16 {
            return (String::new(), i);
        }
        // Generic arguments and map elements are linear token sequences.
        // Only callbacks recurse into declarations with grouped parameters.
        enum Frame {
            Arguments(usize),
            MapKey(usize),
            MapValue,
        }
        let mut pending = Vec::new();
        let mut ty = String::new();
        loop {
            let (atom, next) = self.type_atom(i, depth);
            if atom.is_empty() || ty.len() + atom.len() + pending.len() > MAX_TYPE_BYTES {
                return (String::new(), next);
            }
            ty.push_str(&atom);
            i = next;
            if self.f.text(i) == "[" {
                let close = self.f.pair(i).unwrap();
                let map = atom.trim_start_matches(['*', '[', ']']) == "map";
                pending.push(if map {
                    Frame::MapKey(close)
                } else {
                    Frame::Arguments(close)
                });
                ty.push('[');
                i += 1;
                continue;
            }
            loop {
                match pending.pop() {
                    None => return (ty, i),
                    Some(Frame::MapValue) => ty.push(']'),
                    Some(Frame::MapKey(close)) if i == close => {
                        ty.push(',');
                        pending.push(Frame::MapValue);
                        i += 1;
                        break;
                    }
                    Some(Frame::Arguments(close))
                        if i == close || i + 1 == close && self.f.text(i) == "," =>
                    {
                        ty.push(']');
                        i = close + 1;
                    }
                    Some(Frame::Arguments(close)) if i < close && self.f.text(i) == "," => {
                        ty.push(',');
                        pending.push(Frame::Arguments(close));
                        i += 1;
                        break;
                    }
                    _ => return (String::new(), i),
                }
            }
        }
    }

    fn type_atom(&self, mut i: usize, depth: usize) -> (String, usize) {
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
                "map" if f.text(i + 1) == "[" => {
                    ty.push_str("map");
                    return (ty, i + 1);
                }
                "[" => {
                    ty.push_str("[]");
                    i = f.pair(i).unwrap() + 1;
                }
                _ => break,
            }
        }
        let head = f.text(i);
        if head == "func" && f.text(i + 1) == "(" {
            // A returned function continues the same type. Append the input
            // lists once and close all outputs after reading the leaf result.
            let mut pending = 0;
            loop {
                let inputs = self.fields_at(i + 1, depth + 1);
                ty.push_str("fn:[in[");
                for (n, (_, input)) in inputs.into_iter().enumerate() {
                    if n > 0 {
                        ty.push(',');
                    }
                    ty.push_str(&input);
                }
                ty.push_str("],out[");
                pending += 1;
                i = f.pair(i + 1).unwrap() + 1;
                if ty.len() + 2 * pending > MAX_TYPE_BYTES {
                    return (String::new(), i);
                }
                if f.text(i) != "func" || f.text(i + 1) != "(" || newline(f, i) {
                    break;
                }
            }
            let (results, end) = self.results_at(i, depth + 1);
            ty.push_str(&results.join(","));
            for _ in 0..pending {
                ty.push_str("]]");
            }
            return (ty, end);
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
        (ty, i + 1)
    }

    // A single identifier is an unnamed parameter unless it belongs to a
    // grouped declaration like "a, b *T".
    pub fn fields(&self, open: usize) -> Vec<(&'a str, String)> {
        self.fields_at(open, 0)
    }

    fn fields_at(&self, open: usize, depth: usize) -> Vec<(&'a str, String)> {
        let f = self.f;
        let mut result = Vec::new();
        let mut shared = String::new();
        let mut expanded = 0;
        for (i, end) in spans(f, open, false).into_iter().rev() {
            let named = ident(f.text(i))
                && i + 1 < end
                && !matches!(f.text(i), "func" | "map" | "chan" | "interface" | "struct")
                && f.text(i + 1) != "."
                && !(f.text(i + 1) == "[" && f.pair(i + 1) == Some(end - 1));
            let (name, ty) = if named {
                shared = self.type_at(i + 1, depth).0;
                (f.text(i), Cow::Borrowed(shared.as_str()))
            } else if i + 1 == end && !shared.is_empty() {
                (f.text(i), Cow::Borrowed(shared.as_str()))
            } else {
                shared.clear();
                ("", Cow::Owned(self.type_at(i, depth).0))
            };
            // Nested groups such as func(a,b,c func(x,y,z ...)) multiply
            // when written out. Preserve nonempty arity but stop expanding.
            expanded += ty.len() + 1;
            if expanded > MAX_TYPE_BYTES {
                return vec![("", String::new())];
            }
            result.push((name, ty.into_owned()));
        }
        result.reverse();
        result
    }

    pub fn value_type(&self, i: usize) -> String {
        self.ty(i).0
    }

    pub fn results(&self, i: usize) -> (Vec<String>, usize) {
        self.results_at(i, 0)
    }

    fn results_at(&self, i: usize, depth: usize) -> (Vec<String>, usize) {
        let f = self.f;
        if f.text(i) == "(" {
            let types = self
                .fields_at(i, depth)
                .into_iter()
                .map(|(_, ty)| ty)
                .collect();
            (types, f.pair(i).unwrap() + 1)
        } else if matches!(f.text(i), "" | "{" | ";" | "}") || newline(f, i) {
            (Vec::new(), i)
        } else {
            let (ty, end) = self.type_at(i, depth);
            (vec![ty], end)
        }
    }

    pub fn function(&self, i: usize) -> Option<Func> {
        let f = self.f;
        let mut open = i + 1;
        let mut receiver = None;
        if f.text(open) == "(" {
            let end = f.pair(open)?;
            if ident(f.text(end + 1))
                && f.text(end + 1) != "func"
                && f.text(end + 2) == "("
                && !newline(f, end + 1)
            {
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
        let mut args = None;
        let mut root = self.expression(i, end, scopes, &mut args);
        let Some(open) = args else { return root };
        // Parse operand lists iteratively. No recursive descent through
        // nested calls, and no extra work beyond the evaluator's budget.
        let mut pending = vec![(&mut root, open, 0)];
        let mut left = MAX_OPERANDS;
        while let Some((parent, open, depth)) = pending.pop() {
            if depth >= MAX_OPERAND_DEPTH || left == 0 || parent.steps.is_empty() {
                continue;
            }
            let fields = spans(self.f, open, false);
            if fields.len() > left {
                continue;
            }
            left -= fields.len();
            let mut nested = Vec::new();
            let args = fields
                .into_iter()
                .map(|(a, b)| {
                    let mut child = None;
                    let expr = self.operand(a, b, scopes, &mut child);
                    nested.push(child);
                    expr
                })
                .collect();
            parent.steps.insert(0, Step::Arguments(args));
            if let Step::Arguments(args) = &mut parent.steps[0]
                && let Some(items) = Arc::get_mut(args)
            {
                for (item, open) in items.iter_mut().zip(nested) {
                    if let Some(open) = open {
                        pending.push((item, open, depth + 1));
                    }
                }
            }
        }
        root
    }

    fn operand(&self, i: usize, end: usize, scopes: &[Scope], args: &mut Option<usize>) -> Expr {
        let f = self.f;
        if let Some(ty) = default_literal(f, i, end) {
            return Expr::ty(ty.to_owned());
        }
        if f.text(i + 1) == "("
            && f.pair(i + 1) == Some(end - 1)
            && !scopes.iter().any(|s| s.contains_key(f.text(i)))
            && self.ty(i).0 == f.text(i)
        {
            return Expr::ty(f.text(i).to_owned());
        }
        self.expression(i, end, scopes, args)
    }

    fn expression(
        &self,
        mut i: usize,
        mut end: usize,
        scopes: &[Scope],
        args: &mut Option<usize>,
    ) -> Expr {
        let f = self.f;
        let mut groups = vec![];
        let mut address;
        loop {
            address = f.text(i) == "&";
            while i < end && matches!(f.text(i), "&" | "*") {
                i += 1;
            }
            if i >= end {
                return Expr::default();
            }
            if f.text(i) != "(" {
                break;
            }
            let close = f.pair(i).unwrap();
            if close >= end {
                return Expr::default();
            }
            groups.push((end, address));
            i += 1;
            end = close;
        }
        let first = f.text(i);
        let (ty, next) = self.ty(i);
        let mut expr = if matches!(first, "new" | "make")
            && f.text(i + 1) == "("
            && f.pair(i + 1) == Some(end - 1)
        {
            let mut ty = self.ty(i + 2).0;
            if first == "new" {
                ty.insert(0, '*');
            }
            i = end;
            Expr::ty(ty)
        } else if f.text(next) == "{" && next < end {
            i = f.pair(next).unwrap() + 1;
            Expr::ty(ty)
        } else if matches!(first, "[" | "map" | "func") {
            i = end;
            Expr::ty(ty)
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
        // Charge existing variable chains and every group to the same
        // expression budget. Shared operand arrays are charged separately.
        let mut remaining = MAX_EXPR_BYTES
            .saturating_sub(std::mem::size_of_val(expr.steps.as_slice()))
            .saturating_sub(expr.base.len());
        for step in &expr.steps {
            if let Step::Field(name) | Step::Call(name, _) = step {
                remaining = remaining.saturating_sub(name.len());
            }
        }
        loop {
            expr = self.suffix(expr, i, end, args, &mut remaining);
            if address {
                if remaining < std::mem::size_of::<Step>() {
                    return Expr::default();
                }
                remaining -= std::mem::size_of::<Step>();
                expr.steps.push(Step::Address);
            }
            let Some((outer, addr)) = groups.pop() else {
                return expr;
            };
            i = end + 1;
            end = outer;
            address = addr;
        }
    }

    pub(crate) fn continuation(&self, ty: String, start: usize, end: usize) -> Expr {
        let mut remaining = MAX_EXPR_BYTES.saturating_sub(ty.len());
        self.suffix(Expr::ty(ty), start, end, &mut None, &mut remaining)
    }

    fn suffix(
        &self,
        mut expr: Expr,
        mut i: usize,
        end: usize,
        arguments: &mut Option<usize>,
        remaining: &mut usize,
    ) -> Expr {
        let f = self.f;
        while i < end {
            if *remaining < std::mem::size_of::<Step>() {
                return Expr::default();
            }
            *remaining -= std::mem::size_of::<Step>();
            if f.text(i) == "[" {
                expr.steps.push(Step::Index);
                i = f.pair(i).unwrap() + 1;
                continue;
            }
            if f.text(i) == "." {
                i += 1;
                if f.text(i) == "(" {
                    *arguments = None;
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
            if name.len() > *remaining {
                return Expr::default();
            }
            let mut call = name.to_owned();
            if f.text(i) == "[" && expr.steps.is_empty() && expr.base.starts_with('@') {
                let next = f.pair(i).unwrap() + 1;
                // F[T] may be passed as a value. A package variable a[i]
                // has the same spelling, so defer that decision to lookup.
                if next == end || f.text(next) == "(" {
                    let args = self.type_args(i, 0);
                    if args != "[]" && !args.is_empty() {
                        call.push_str(&args);
                        i = next;
                    }
                }
            }
            let Some(left) = remaining.checked_sub(call.len()) else {
                return Expr::default();
            };
            *remaining = left;
            if i < end && f.text(i) == "(" {
                if expr.steps.is_empty() && expr.base.starts_with('@') && f.text(i + 1) != ")" {
                    *arguments = Some(i);
                }
                expr.steps.push(Step::Call(call, 0));
                i = f.pair(i).unwrap() + 1;
            } else if !name.is_empty() {
                expr.steps.push(Step::Field(call));
            } else {
                return Expr::default();
            }
        }
        expr
    }
}
