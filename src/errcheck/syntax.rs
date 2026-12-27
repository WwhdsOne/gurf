//! Token-level type and selector parsing. Unknown expressions have no inferred type.
use super::{File, HashMap};
use std::sync::Arc;
mod signatures;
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
    Arguments(Arc<Operands>),
    Index,
    Address,
    Dereference,
}

// A single call can pass the same binding to several type parameters. Keep
// one stable node per binding while preserving every argument position.
// A call with no duplicates doesn't need an indirection table.
#[derive(Default)]
pub(crate) struct Operands {
    nodes: Vec<Expr>,
    order: Vec<usize>,
}

impl Operands {
    pub(super) fn len(&self) -> usize {
        self.order.len().max(self.nodes.len())
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Expr> {
        (0..self.len()).map(|i| &self.nodes[self.order.get(i).copied().unwrap_or(i)])
    }
}

// Releasing the last binding can also release a long chain of operands.
// Drain uniquely owned descendants iteratively, leaving shared nodes alone.
impl Drop for Operands {
    fn drop(&mut self) {
        let mut work = std::mem::take(&mut self.nodes);
        while let Some(expr) = work.pop() {
            for step in expr.steps {
                if let Step::Arguments(args) = step
                    && let Some(mut children) = Arc::into_inner(args)
                {
                    work.append(&mut children.nodes);
                }
            }
        }
    }
}

impl Expr {
    pub(super) fn storage(&self) -> usize {
        self.base.len()
            + std::mem::size_of_val(self.steps.as_slice())
            + self
                .steps
                .iter()
                .map(|step| match step {
                    Step::Field(s) | Step::Call(s, _) => s.len(),
                    _ => 0,
                })
                .sum::<usize>()
    }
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
    limited_spans(f, open, fields, usize::MAX).unwrap_or_default()
}

fn limited_spans(
    f: &File<'_>,
    open: usize,
    fields: bool,
    limit: usize,
) -> Option<Vec<(usize, usize)>> {
    let end = f.pair(open).unwrap_or(open);
    let mut out = Vec::new();
    let mut start = open + 1;
    let mut i = start;
    let sep = if fields { ";" } else { "," };
    while i < end {
        if out.len() >= limit {
            return None;
        }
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
    Some(out)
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
pub(super) const MAX_OPERANDS: usize = 2048;
pub(super) const MAX_OPERAND_BYTES: usize = 256 * 1024;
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

    fn type_args(&self, open: usize) -> String {
        let mut args = String::from("[");
        for (n, (a, b)) in spans(self.f, open, false).into_iter().enumerate() {
            let (ty, end) = self.ty(a);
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

    fn type_atom(&self, mut i: usize) -> (String, usize) {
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
                "<-" if f.text(i + 1) == "chan" => {
                    ty.push_str("<-chan:");
                    i += 2;
                }
                "chan" => {
                    let send = f.text(i + 1) == "<-";
                    ty.push_str(if send { "chan<-:" } else { "chan:" });
                    i += 1 + usize::from(send);
                }
                "struct" | "interface" if f.text(i + 1) == "{" => {
                    // Consume the entire anonymous type, including any method
                    // signatures. Distinct nonempty shapes are not interchangeable.
                    let close = f.pair(i + 1).unwrap();
                    if close != i + 2 {
                        return (String::new(), close + 1);
                    }
                    ty.push_str(f.text(i));
                    ty.push_str("{}");
                    return (ty, close + 1);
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
            ty.push_str("fn:[in[");
            return (ty, i + 1);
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

    pub fn value_type(&self, i: usize) -> String {
        self.ty(i).0
    }

    pub fn results(&self, i: usize) -> (Vec<String>, usize) {
        let f = self.f;
        if f.text(i) == "(" {
            let types = self.fields(i).into_iter().map(|(_, ty)| ty).collect();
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
        let mut pending = vec![(&mut root, open)];
        let mut left = MAX_OPERANDS;
        let mut bytes = MAX_OPERAND_BYTES;
        while let Some((parent, open)) = pending.pop() {
            if left == 0 || parent.steps.is_empty() {
                continue;
            }
            let Some(fields) = limited_spans(self.f, open, false, left) else {
                continue;
            };
            left -= fields.len();
            let width = fields.len();
            let mut identifiers = HashMap::new();
            let mut nested = Vec::with_capacity(width);
            let mut args = Operands {
                nodes: Vec::with_capacity(width),
                order: Vec::new(),
            };
            for (a, b) in fields {
                // All names in this argument list resolve in the same scope.
                // Never merge selectors, distinct result slots or nested calls.
                let index = args.nodes.len();
                if width > 1 && b == a + 1 && ident(self.f.text(a)) {
                    let first = *identifiers.entry(self.f.text(a)).or_insert(index);
                    if first != index {
                        if args.order.is_empty() {
                            args.order.reserve_exact(width);
                            args.order.extend(0..index);
                        }
                        args.order.push(first);
                        continue;
                    }
                }
                if !args.order.is_empty() {
                    args.order.push(index);
                }
                let mut child = None;
                let expr = self.operand(a, b, scopes, &mut child);
                let Some(left) = bytes.checked_sub(expr.storage()) else {
                    return Expr::default();
                };
                bytes = left;
                nested.push(child);
                args.nodes.push(expr);
            }
            parent.steps.insert(0, Step::Arguments(Arc::new(args)));
            if let Step::Arguments(args) = &mut parent.steps[0]
                && let Some(items) = Arc::get_mut(args)
            {
                for (item, open) in items.nodes.iter_mut().zip(nested) {
                    if let Some(open) = open {
                        pending.push((item, open));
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
        let mut unary;
        loop {
            let start = i;
            while i < end && matches!(f.text(i), "&" | "*") {
                i += 1;
            }
            unary = start..i;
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
            groups.push((end, unary));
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
        let mut remaining = MAX_EXPR_BYTES.saturating_sub(expr.storage());
        loop {
            expr = self.suffix(expr, i, end, args, &mut remaining);
            // Selectors and calls bind before unary operators. Apply each
            // group's prefixes inside out, so *&v and &*v keep their order.
            for op in unary.rev() {
                if remaining < std::mem::size_of::<Step>() {
                    return Expr::default();
                }
                remaining -= std::mem::size_of::<Step>();
                expr.steps.push(if f.text(op) == "&" {
                    Step::Address
                } else {
                    Step::Dereference
                });
            }
            let Some((outer, prefix)) = groups.pop() else {
                return expr;
            };
            i = end + 1;
            end = outer;
            unary = prefix;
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
                    let args = self.type_args(i);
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
