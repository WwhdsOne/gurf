//! Evaluate a package's constant declarations after all its files have
//! been indexed. Lookup order must not change the order of diagnostics.
mod numbers;
mod wide;
use super::{Enums, directives, generic, ident};
use crate::File;
use num_bigint::BigInt;
use num_rational::BigRational;
use std::collections::HashMap;

// Charge token traversal, operand lengths, and BigInt arithmetic in
// approximate 64-bit limb operations, separately from cached bytes.
struct Budget(u64);
const STORAGE_LIMIT: usize = 4 * 1024 * 1024;
impl Default for Budget {
    fn default() -> Self {
        Self(8 * 1024 * 1024)
    }
}
impl Budget {
    fn charge(&mut self, cost: u64) -> Option<()> {
        self.0 = self.0.checked_sub(cost)?;
        Some(())
    }
}

#[derive(Clone, Copy)]
struct Definition<'a> {
    file: &'a File<'a>,
    name: &'a str,
    declared: &'a str,
    start: usize,
    end: usize,
    ordinal: usize,
    implicit: bool,
    ignored: bool,
}

#[derive(Default)]
pub(super) struct Declarations<'a> {
    list: Vec<Definition<'a>>,
    by_name: HashMap<&'a str, usize>,
}

// Stop on an implicit semicolon only after a token that can finish a
// declaration. In particular a newline following | or << is not a new spec.
fn spec_end(f: &File<'_>, start: usize, end: usize) -> usize {
    let mut i = start;
    while i < end && f.text(i) != ";" {
        if i > start && f.tokens[i].line > f.tokens[i - 1].line {
            let last = f.text(i - 1);
            if ident(last)
                || matches!(last, ")" | "]" | "}")
                || last.starts_with(['"', '\'', '`'])
                || last.starts_with(|c: char| c.is_ascii_digit())
            {
                break;
            }
        }
        i = f.pair(i).filter(|&n| n > i).unwrap_or(i) + 1;
    }
    i
}

impl<'a> Declarations<'a> {
    pub(super) fn collect(&mut self, f: &'a File<'a>, at: usize, end: usize) {
        let grouped = f.text(at + 1) == "(";
        let end = if grouped {
            f.pair(at + 1).unwrap()
        } else {
            end
        };
        let mut i = at + 1 + usize::from(grouped);
        let mut ordinal = 0;
        let mut previous = None;
        let ignored = directives(f, at).ignore;
        while i < end {
            if f.text(i) == ";" {
                i += 1;
                continue;
            }
            let stop = spec_end(f, i, end);
            let mut last = i;
            while last + 2 < stop && f.text(last + 1) == "," {
                last += 2;
            }
            if last + 1 < stop {
                previous = (last + 1..stop).find(|&p| f.text(p) == "=").map(|eq| {
                    let ty = if eq == last + 2
                        || (f.text(last + 2) == "[" && f.pair(last + 2) == Some(eq - 1))
                    {
                        f.text(last + 1)
                    } else {
                        ""
                    };
                    // An omitted initializer reuses these same token spans.
                    // Split the right-hand side only once, even when a long
                    // expression is repeated by thousands of iota specs.
                    let mut ranges = Vec::new();
                    let mut start = eq + 1;
                    while start < stop {
                        let mut tail = start;
                        while tail < stop && f.text(tail) != "," {
                            tail = f.pair(tail).filter(|&n| n > tail).unwrap_or(tail) + 1;
                        }
                        ranges.push((start, tail));
                        start = tail + 1;
                    }
                    (ty, ranges)
                });
            }
            if let Some((declared, ref ranges)) = previous {
                let ignore_spec = ignored || directives(f, i).ignore;
                for (j, &(start, end)) in (i..=last).step_by(2).zip(ranges) {
                    let name = f.text(j);
                    if name != "_" && ident(name) && !self.by_name.contains_key(name) {
                        self.by_name.insert(name, self.list.len());
                        self.list.push(Definition {
                            file: f,
                            name,
                            declared,
                            start,
                            end,
                            ordinal,
                            implicit: start < j,
                            ignored: ignore_spec,
                        });
                    }
                }
            }
            if !grouped {
                break;
            }
            ordinal += 1;
            i = stop;
        }
    }

    pub(super) fn resolve(self, db: &mut Enums) {
        let mut eval = Evaluator {
            defs: &self,
            db,
            memo: vec![None; self.list.len()],
            bases: HashMap::new(),
            literals: HashMap::new(),
            byte_budget: STORAGE_LIMIT,
            budget: Budget::default(),
        };
        for id in 0..self.list.len() {
            eval.resolve(id);
        }
        let memo = eval.memo;
        for (def, cached) in self.list.iter().zip(memo) {
            let (ty, key) = if let Some(v) = cached.flatten() {
                (
                    v.ty,
                    match v.value {
                        Scalar::Int(n) => n.to_string(),
                        Scalar::Real(n) => n.to_string(),
                        Scalar::Wide(n) => format!("{}p{}", n.coeff, n.shift),
                        Scalar::Text(text) => format!("{text:?}"),
                    },
                )
            } else {
                // Keep a known member, but never merge unresolved values.
                let first = def.file.text(def.start);
                let name = if def.declared.is_empty()
                    && def.file.text(def.start + 1) == "("
                    && db.types.contains(db.canonical(first))
                {
                    first
                } else {
                    def.declared
                };
                (
                    db.canonical(name).to_owned(),
                    format!("?{}.{}", db.package, def.name),
                )
            };
            if def.ignored {
                db.constants.insert(def.name.into(), (ty, key));
            } else {
                db.add(def.name, &ty, key);
            }
        }
    }
}

#[derive(Clone)]
enum Scalar {
    Int(BigInt),
    Real(BigRational),
    Wide(wide::Wide),
    Text(Vec<u8>),
}

#[derive(Clone)]
struct Constant {
    ty: String,
    value: Scalar,
}
impl Constant {
    fn bytes(&self) -> usize {
        self.ty.capacity()
            + match &self.value {
                Scalar::Text(s) => s.capacity(),
                Scalar::Wide(_) => 72,
                Scalar::Int(n) => n.bits().div_ceil(8) as usize,
                Scalar::Real(q) => (q.numer().bits() + q.denom().bits()).div_ceil(8) as usize,
            }
    }

    fn untyped(value: Scalar) -> Self {
        Self {
            ty: String::new(),
            value,
        }
    }
}

// Go string literals can contain bytes that do not form UTF-8. Hexadecimal
// and octal escapes each emit one byte, while Unicode escapes encode a rune.
fn string_bytes(mut body: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(body.len());
    while let Some((plain, escaped)) = body.split_once('\\') {
        bytes.extend_from_slice(plain.as_bytes());
        let n = match escaped.as_bytes().first()? {
            b'x' => {
                bytes.push(u8::from_str_radix(escaped.get(1..3)?, 16).ok()?);
                3
            }
            b'0'..=b'7' => {
                bytes.push(u8::from_str_radix(escaped.get(..3)?, 8).ok()?);
                3
            }
            c => {
                let n = match c {
                    b'u' => 5,
                    b'U' => 9,
                    _ => 1,
                };
                let slash = plain.len();
                bytes.extend_from_slice(
                    crate::tags::unescape(body.get(slash..slash + 1 + n)?)?.as_bytes(),
                );
                n
            }
        };
        body = escaped.get(n..)?;
    }
    bytes.extend_from_slice(body.as_bytes());
    Some(bytes)
}

struct Evaluator<'a, 's> {
    defs: &'s Declarations<'a>,
    db: &'s Enums,
    // None = unseen. Some(None) = visiting or not evaluable.
    memo: Vec<Option<Option<Constant>>>,
    bases: HashMap<&'s str, Option<&'s str>>,
    literals: HashMap<&'a str, Scalar>,
    byte_budget: usize,
    budget: Budget,
}
impl<'a> Evaluator<'a, '_> {
    fn resolve(&mut self, root: usize) {
        if self.memo[root].is_some() {
            return;
        }
        // Resolve the declaration graph iteratively. A back-edge sees the
        // visiting marker instead of recursing into a cyclic initializer.
        let mut pending = vec![(root, self.defs.list[root].start)];
        self.memo[root] = Some(None);
        while let Some((id, next)) = pending.last_mut() {
            let def = self.defs.list[*id];
            if *next < def.end {
                if self.budget.charge(1).is_none() {
                    return;
                }
                let word = def.file.text(*next);
                *next += 1;
                if let Some(&dep) = self.defs.by_name.get(word)
                    && self.memo[dep].is_none()
                {
                    self.memo[dep] = Some(None);
                    pending.push((dep, self.defs.list[dep].start));
                }
            } else {
                let id = *id;
                pending.pop();
                self.memo[id] = Some(self.evaluate(def));
            }
        }
    }

    fn evaluate(&mut self, def: Definition<'a>) -> Option<Constant> {
        let mut value = self.expression(def)?;
        if !def.declared.is_empty() {
            value.ty = self.db.canonical(def.declared).into();
            if let Some(base) = self.base(&value.ty) {
                value.value = value.value.converted(base)?;
            }
        }
        let bytes = value.bytes();
        // Decimal output for a very large integer also costs work when
        // thousands of aliases reuse a single memoized initializer.
        if matches!(value.value, Scalar::Int(_) | Scalar::Real(_)) {
            let limbs = (bytes as u64).div_ceil(8);
            self.budget
                .charge(1 + limbs.checked_mul(limbs)?.div_ceil(64))?;
        }
        self.byte_budget = self.byte_budget.checked_sub(bytes)?;
        Some(value)
    }

    fn base<'b>(&'b mut self, ty: &'b str) -> Option<&'b str> {
        if let Some(base) = generic::basic(ty) {
            return Some(base);
        }
        // A chain of unary operators on one named type needs a single
        // type walk, even when the underlying definition is far away.
        if let Some(base) = self.bases.get(ty) {
            return *base;
        }
        let (key, _) = self.db.generic.bases.get_key_value(ty)?;
        let mut ty = key.as_str();
        let mut path = super::TypePath::default();
        let found = loop {
            if let Some(b) = generic::basic(ty) {
                break Some(b);
            }
            let Some(parent) = self.db.generic.bases.get(ty) else {
                break None;
            };
            if !path.visit(ty, &[]) {
                break None;
            }
            ty = parent
                .rsplit_once('.')
                .map_or(parent.as_str(), |(_, id)| id);
        };
        self.bases.insert(key, found);
        found
    }

    // The operator stack stores suspended left operands. Parentheses stop
    // reduction, so a conversion rounds exactly when its group closes.
    fn expression(&mut self, def: Definition<'a>) -> Option<Constant> {
        enum Frame<'a> {
            Unary(&'a str),
            Group(&'a str),
            Binary(&'a str, u8, Constant),
        }
        let f = def.file;
        let mut i = def.start;
        let mut stack = Vec::new();
        let mut saved = 0usize;
        let mut current = None;
        loop {
            self.budget.charge(1)?;
            // Count both frame storage and the dynamic size of suspended
            // values, e.g. a repeated reference to a large string.
            if stack.len() * size_of::<Frame>() + saved > STORAGE_LIMIT {
                return None;
            }
            let Some(mut value): Option<Constant> = current.take() else {
                if i >= def.end {
                    return None;
                }
                // A conversion's type may itself be parenthesized, e.g.
                // ((Kind))(3). Only peel wrappers followed by an argument.
                let mut head = i;
                let mut end = i + 1;
                if f.text(i) == "(" && f.text(f.pair(i)? + 1) == "(" {
                    end = f.pair(i)? + 1;
                    let mut tail = end;
                    while f.text(head) == "(" && f.pair(head) == Some(tail - 1) {
                        self.budget.charge(1)?;
                        head += 1;
                        tail -= 1;
                    }
                    if head + 1 != tail || !ident(f.text(head)) {
                        return None;
                    }
                }
                let token = f.text(head);
                match token {
                    "+" | "-" | "^" => stack.push(Frame::Unary(token)),
                    "(" => stack.push(Frame::Group("")),
                    _ if ident(token)
                        && (f.text(end) == "("
                            || (f.text(end) == "[" && self.db.aliases.contains_key(token))) =>
                    {
                        i = end;
                        if f.text(i) == "[" {
                            i = f.pair(i)? + 1;
                            if f.text(i) != "(" {
                                return None;
                            }
                        }
                        stack.push(Frame::Group(token));
                    }
                    _ => {
                        current = Some(self.atom(def, &mut i)?);
                        continue;
                    }
                }
                i += 1;
                continue;
            };
            if i > def.end {
                return None;
            }
            if i + 1 < def.end && f.text(i) == "," && f.text(i + 1) == ")" {
                i += 1;
            }
            let op = if i == def.end { "" } else { f.text(i) };
            let precedence = match op {
                "+" | "-" | "|" | "^" => 1,
                "*" | "/" | "%" | "<<" | ">>" | "&" | "&^" => 2,
                ")" | "" => 0,
                _ => return None,
            };
            while let Some(frame) = stack.last() {
                match frame {
                    Frame::Group(_) => break,
                    Frame::Binary(_, p, _) if *p < precedence => break,
                    _ => (),
                }
                match stack.pop()? {
                    Frame::Unary(sign) => {
                        self.budget.charge(1 + value.value.limbs())?;
                        value.value = value.value.unary(
                            sign,
                            self.base(&value.ty),
                            crate::go_build::word_bits(),
                        )?;
                    }
                    Frame::Binary(operator, _, left) => {
                        saved -= left.bytes();
                        value = self.binary(left, operator, value)?;
                    }
                    Frame::Group(_) => unreachable!(),
                }
            }
            match op {
                "" => return stack.is_empty().then_some(value),
                ")" => {
                    let Frame::Group(name) = stack.pop()? else {
                        return None;
                    };
                    current = Some(self.group(name, value)?);
                }
                _ => {
                    saved += value.bytes();
                    stack.push(Frame::Binary(op, precedence, value));
                }
            }
            i += 1;
        }
    }

    // Reuse only the literal, never the entire expression: each implicit
    // declaration evaluates iota with its own ordinal. Count cache storage
    // alongside memoized declarations and charge work for hashing/copying.
    fn repeated_number(&mut self, raw: &'a str) -> Option<Scalar> {
        self.budget.charge(1 + (raw.len() as u64).div_ceil(8))?;
        if let Some(n) = self.literals.get(raw) {
            self.budget.charge(1 + n.limbs())?;
            return Some(n.clone());
        }
        let n = Scalar::number(raw, &mut self.budget)?;
        let cost = size_of::<(&str, Scalar)>() + n.limbs() as usize * 8;
        if let Some(left) = self.byte_budget.checked_sub(cost) {
            self.byte_budget = left;
            self.literals.insert(raw, n.clone());
        }
        Some(n)
    }

    fn atom(&mut self, def: Definition<'a>, i: &mut usize) -> Option<Constant> {
        let f = def.file;
        let at = *i;
        let token = f.text(at);
        *i += 1;
        Some(match token {
            "iota" => Constant::untyped(Scalar::Int(def.ordinal.into())),
            _ if token.starts_with(|c: char| c.is_ascii_digit()) || token == "." => {
                let (raw, last) = crate::goconst::number(f, at);
                *i = last + 1;
                Constant::untyped(if def.implicit {
                    self.repeated_number(raw)?
                } else {
                    Scalar::number(raw, &mut self.budget)?
                })
            }
            _ if token.starts_with(['"', '`', '\'']) => {
                let body = token.get(1..token.len().checked_sub(1)?)?;
                self.budget.charge(1 + (body.len() as u64).div_ceil(8))?;
                if body.len() > STORAGE_LIMIT {
                    return None;
                }
                if token.starts_with('\'') {
                    let text = if body == "\\'" {
                        "'".into()
                    } else {
                        crate::tags::unescape(body)?
                    };
                    let mut chars = text.chars();
                    let c = chars.next()?;
                    if chars.next().is_some() {
                        return None;
                    }
                    Constant::untyped(Scalar::Int(BigInt::from(c as u32)))
                } else if token.starts_with('`') {
                    Constant::untyped(Scalar::Text(body.replace('\r', "").into_bytes()))
                } else {
                    Constant::untyped(Scalar::Text(string_bytes(body)?))
                }
            }
            _ => {
                let value = self.memo[*self.defs.by_name.get(token)?]
                    .as_ref()?
                    .as_ref()?;
                self.budget.charge(1 + (value.bytes() as u64).div_ceil(8))?;
                value.clone()
            }
        })
    }

    fn group(&mut self, name: &str, mut arg: Constant) -> Option<Constant> {
        if name.is_empty() {
            return Some(arg);
        }
        if name == "len" {
            let Scalar::Text(s) = arg.value else {
                return None;
            };
            return Some(Constant::untyped(Scalar::Int(s.len().into())));
        }
        let ty = self.db.canonical(name);
        if !self.db.types.contains(ty) && generic::basic(ty).is_none() {
            return None;
        }
        if let Some(base) = self.base(ty) {
            arg.value = arg.value.converted(base)?;
        }
        arg.ty = ty.into();
        Some(arg)
    }

    fn binary(&mut self, mut value: Constant, op: &str, mut rhs: Constant) -> Option<Constant> {
        // Untyped operands take the other operand's type, except for
        // shifts. A typed floating result rounds at every operation.
        if !matches!(op, "<<" | ">>") {
            if value.ty.is_empty() && !rhs.ty.is_empty() {
                if let Some(base) = self.base(&rhs.ty) {
                    value.value = value.value.converted(base)?;
                }
                value.ty = rhs.ty;
            } else if rhs.ty.is_empty()
                && let Some(base) = self.base(&value.ty)
            {
                rhs.value = rhs.value.converted(base)?;
            }
        }
        value.value = value.value.binary(op, rhs.value, &mut self.budget)?;
        if let Some(base @ ("float32" | "float64")) = self.base(&value.ty) {
            value.value = value.value.converted(base)?;
        }
        Some(value)
    }
}
