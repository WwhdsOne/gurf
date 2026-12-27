//! Evaluate a package's constant declarations after all its files have
//! been indexed. Lookup order must not change the order of diagnostics.
use super::{Enums, directives, generic, ident};
use crate::File;
use std::collections::HashMap;

#[derive(Clone, Copy)]
struct Definition<'a> {
    file: &'a File<'a>,
    name: &'a str,
    declared: &'a str,
    start: usize,
    end: usize,
    ordinal: usize,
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
                    (ty, eq + 1, stop)
                });
            }
            if let Some((declared, mut start, limit)) = previous {
                let ignore_spec = ignored || directives(f, i).ignore;
                for j in (i..=last).step_by(2) {
                    if start >= limit {
                        break;
                    }
                    let mut tail = start;
                    while tail < limit && f.text(tail) != "," {
                        tail = f.pair(tail).filter(|&n| n > tail).unwrap_or(tail) + 1;
                    }
                    let name = f.text(j);
                    if name != "_" && ident(name) && !self.by_name.contains_key(name) {
                        self.by_name.insert(name, self.list.len());
                        self.list.push(Definition {
                            file: f,
                            name,
                            declared,
                            start,
                            end: tail,
                            ordinal,
                            ignored: ignore_spec,
                        });
                    }
                    start = tail + 1;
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
            text_budget: 4 * 1024 * 1024,
        };
        for id in 0..self.list.len() {
            eval.resolve(id, 0);
        }
        let memo = eval.memo;
        for (def, cached) in self.list.iter().zip(memo) {
            let (ty, key) = if let Some(v) = cached.flatten() {
                (
                    v.ty,
                    match v.value {
                        Scalar::Int(n) => n.to_string(),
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
    Int(i128),
    Text(Vec<u8>),
}

#[derive(Clone)]
struct Constant {
    ty: String,
    value: Scalar,
}
impl Constant {
    fn untyped(value: Scalar) -> Self {
        Self {
            ty: String::new(),
            value,
        }
    }
    fn binary(mut self, op: &str, rhs: Self) -> Option<Self> {
        if self.ty.is_empty() && !matches!(op, "<<" | ">>") {
            self.ty = rhs.ty;
        }
        self.value = match (self.value, rhs.value) {
            (Scalar::Int(x), Scalar::Int(y)) => Scalar::Int(match op {
                "+" => x.checked_add(y)?,
                "-" => x.checked_sub(y)?,
                "*" => x.checked_mul(y)?,
                "/" => x.checked_div(y)?,
                "%" => x.checked_rem(y)?,
                "<<" => {
                    let n = y.try_into().ok()?;
                    x.checked_shl(n).filter(|v| (*v >> n) == x)?
                }
                ">>" => x.checked_shr(y.try_into().ok()?)?,
                "|" => x | y,
                "&" => x & y,
                "^" => x ^ y,
                "&^" => x & !y,
                _ => return None,
            }),
            (Scalar::Text(mut x), Scalar::Text(y)) if op == "+" && x.len() + y.len() <= 65536 => {
                x.extend(y);
                Scalar::Text(x)
            }
            _ => return None,
        };
        Some(self)
    }
}

fn integer(raw: &str) -> Option<i128> {
    let (base, digits) = match raw.as_bytes() {
        [b'0', b'x' | b'X', ..] => (16, &raw[2..]),
        [b'0', b'o' | b'O', ..] => (8, &raw[2..]),
        [b'0', b'b' | b'B', ..] => (2, &raw[2..]),
        [b'0', ..] => (8, raw),
        _ => (10, raw),
    };
    i128::from_str_radix(&digits.replace('_', ""), base).ok()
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
    text_budget: usize,
}
impl Evaluator<'_, '_> {
    fn resolve(&mut self, id: usize, depth: usize) -> Option<Constant> {
        if let Some(cached) = &self.memo[id] {
            return cached.clone();
        }
        if depth > 48 {
            return None;
        }
        self.memo[id] = Some(None);
        let def = self.defs.list[id];
        let mut i = def.start;
        let mut value = self.expression(def, &mut i, 0, depth + 1)?;
        if i != def.end {
            return None;
        }
        if !def.declared.is_empty() {
            value.ty = self.db.canonical(def.declared).into();
        }
        if let Scalar::Text(s) = &value.value {
            self.text_budget = self.text_budget.checked_sub(s.len())?;
        }
        self.memo[id] = Some(Some(value.clone()));
        Some(value)
    }

    fn base<'b>(&'b self, mut ty: &'b str) -> Option<&'b str> {
        for _ in 0..32 {
            if let Some(b) = generic::basic(ty) {
                return Some(b);
            }
            let parent = self.db.generic.bases.get(ty)?;
            ty = parent
                .rsplit_once('.')
                .map_or(parent.as_str(), |(_, id)| id);
        }
        None
    }

    fn expression(
        &mut self,
        def: Definition<'_>,
        i: &mut usize,
        min: u8,
        depth: usize,
    ) -> Option<Constant> {
        if depth > 64 || *i >= def.end {
            return None;
        }
        let f = def.file;
        let at = *i;
        let token = f.text(at);
        *i += 1;
        let mut value = match token {
            "+" | "-" | "^" => {
                let mut inner = self.expression(def, i, 3, depth + 1)?;
                let Scalar::Int(n) = inner.value else {
                    return None;
                };
                inner.value = Scalar::Int(match token {
                    "+" => n,
                    "-" => n.checked_neg()?,
                    _ => {
                        let width = match self.base(&inner.ty) {
                            Some("uint8") => 8,
                            Some("uint16") => 16,
                            Some("uint32") => 32,
                            Some("uint64" | "uint" | "uintptr") => 64,
                            _ => 0,
                        };
                        if width == 0 {
                            !n
                        } else {
                            (!n) & ((1i128 << width) - 1)
                        }
                    }
                });
                inner
            }
            "iota" => Constant::untyped(Scalar::Int(def.ordinal as i128)),
            "(" => self.group(def, i, depth)?,
            _ if token.starts_with(|c: char| c.is_ascii_digit()) => {
                let (raw, last) = crate::goconst::number(f, at);
                *i = last + 1;
                Constant::untyped(Scalar::Int(integer(raw)?))
            }
            _ if token.starts_with(['"', '`', '\'']) => {
                let body = token.get(1..token.len().checked_sub(1)?)?;
                if body.len() > 65536 {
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
                    Constant::untyped(Scalar::Int(i128::from(c as u32)))
                } else if token.starts_with('`') {
                    Constant::untyped(Scalar::Text(body.replace('\r', "").into_bytes()))
                } else {
                    Constant::untyped(Scalar::Text(string_bytes(body)?))
                }
            }
            _ if ident(token)
                && (f.text(*i) == "("
                    || (f.text(*i) == "[" && self.db.aliases.contains_key(token))) =>
            {
                if f.text(*i) == "[" {
                    *i = f.pair(*i)? + 1;
                    if f.text(*i) != "(" {
                        return None;
                    }
                }
                *i += 1;
                let mut arg = self.group(def, i, depth)?;
                if token == "len" {
                    let Scalar::Text(s) = arg.value else {
                        return None;
                    };
                    Constant::untyped(Scalar::Int(s.len() as i128))
                } else {
                    let ty = self.db.canonical(token);
                    if !self.db.types.contains(ty) && generic::basic(ty).is_none() {
                        return None;
                    }
                    if self.base(ty) == Some("string")
                        && let Scalar::Int(n) = arg.value
                    {
                        let ch = u32::try_from(n)
                            .ok()
                            .and_then(char::from_u32)
                            .unwrap_or(char::REPLACEMENT_CHARACTER);
                        arg.value = Scalar::Text(ch.to_string().into_bytes());
                    }
                    arg.ty = ty.into();
                    arg
                }
            }
            _ => self.resolve(*self.defs.by_name.get(token)?, depth + 1)?,
        };
        while *i < def.end {
            let op = f.text(*i);
            let precedence = match op {
                "+" | "-" | "|" | "^" => 1,
                "*" | "/" | "%" | "<<" | ">>" | "&" | "&^" => 2,
                _ => break,
            };
            if precedence < min {
                break;
            }
            *i += 1;
            let rhs = self.expression(def, i, precedence + 1, depth + 1)?;
            value = value.binary(op, rhs)?;
        }
        Some(value)
    }

    fn group(&mut self, def: Definition<'_>, i: &mut usize, depth: usize) -> Option<Constant> {
        let value = self.expression(def, i, 0, depth + 1)?;
        if *i < def.end && def.file.text(*i) == "," {
            *i += 1;
        }
        if *i >= def.end || def.file.text(*i) != ")" {
            return None;
        }
        *i += 1;
        Some(value)
    }
}
