//! Qualified type names are shared by the linters. Split only at the
//! current bracket depth, so Pair[K, Cell[V]] keeps its two arguments.
use super::super::syntax::MAX_TYPE_BYTES;
use super::{HashMap, Source, spans};

pub(super) fn parts(name: &str) -> (&str, &str) {
    if let Some((base, rest)) = name.split_once('[')
        && let Some(args) = rest.strip_suffix(']')
    {
        (base, args)
    } else {
        (name, "")
    }
}

pub(super) fn list(args: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    args.split(move |ch| {
        match ch {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return true,
            _ => (),
        }
        false
    })
}

#[derive(Clone, Default)]
pub(super) struct Parameters {
    pub names: Vec<String>,
}

impl Parameters {
    pub fn declared(s: &Source<'_>, open: usize) -> Self {
        let names = spans(s.f, open, false)
            .into_iter()
            .map(|(i, _)| format!("{}.{}", s.pkg, s.f.text(i)))
            .collect();
        Self { names }
    }
    pub fn bind(&self, arguments: &str) -> Bindings {
        let values = list(arguments)
            .chain(std::iter::repeat(""))
            .map(str::to_owned);
        Bindings(self.names.iter().cloned().zip(values).collect())
    }
}

#[derive(Default)]
pub(super) struct Bindings(HashMap<String, String>);

impl Bindings {
    pub fn needs(&self, pattern: &str) -> bool {
        self.0
            .iter()
            .any(|(var, actual)| actual.is_empty() && pattern.contains(var))
    }
    // Each operand can contain aliases at arbitrary positions. Preserve the
    // actual spelling when binding T directly, expand only mismatched shapes.
    pub fn infer(
        &mut self,
        pattern: &str,
        actual: String,
        mut expand: impl FnMut(String) -> String,
    ) {
        let mut work = vec![(pattern.to_owned(), actual)];
        let mut budget = 256 * 1024;
        while let Some((formal, value)) = work.pop() {
            let cost = formal.len() + value.len() + 1;
            if cost > budget {
                return;
            }
            budget -= cost;
            let (mut p, mut a) = (formal.as_str(), value.as_str());
            // A chain of one-argument constructors has no sibling spans.
            // Peel its matching layers in-place rather than copying and
            // charging the entire suffix at every layer.
            let single = !p.contains(',') && !a.contains(',');
            loop {
                if let Some(prefix) = ["[]", "*"]
                    .into_iter()
                    .find(|s| p.starts_with(s) && a.starts_with(s))
                {
                    p = &p[prefix.len()..];
                    a = &a[prefix.len()..];
                    continue;
                }
                if !single {
                    break;
                }
                let (left, inner) = parts(p);
                let (right, actual) = parts(a);
                if left != right || inner.is_empty() || actual.is_empty() {
                    break;
                }
                p = inner;
                a = actual;
            }
            if a.is_empty() || p.is_empty() {
                continue;
            }
            if let Some(slot) = self.0.get_mut(p) {
                if slot.is_empty() {
                    *slot = a.to_owned();
                }
                continue;
            }
            let (base, args) = parts(p);
            let (other, values) = parts(a);
            if base == other && !args.is_empty() && !values.is_empty() {
                for (arg, value) in list(args).zip(list(values)) {
                    if self.needs(arg) {
                        work.push((arg.to_owned(), value.to_owned()));
                    }
                }
            } else if p != a {
                let (left, right) = (expand(p.to_owned()), expand(a.to_owned()));
                if left != p || right != a {
                    work.push((left, right));
                }
            }
        }
    }

    // Replace entire type atoms, never substrings of other qualified names.
    pub fn apply(&self, ty: &str) -> String {
        if self.0.is_empty() || ty.is_empty() {
            return ty.to_owned();
        }
        let delimiters = ['[', ']', ',', '*', ':'];
        let mut out = String::new();
        for part in ty.split_inclusive(delimiters) {
            let atom = part.trim_end_matches(delimiters);
            let replacement = self
                .0
                .get(atom)
                .filter(|s| !s.is_empty())
                .map_or(atom, String::as_str);
            // Bound expansion in malformed recursive aliases.
            if out.len() + replacement.len() + part.len() - atom.len() > MAX_TYPE_BYTES {
                return String::new();
            }
            out.push_str(replacement);
            out.push_str(&part[atom.len()..]);
        }
        out
    }
}
