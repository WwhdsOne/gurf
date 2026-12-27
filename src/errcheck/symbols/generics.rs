//! Qualified type names are shared by the linters. Split only at the
//! current bracket depth, so Pair[K, Cell[V]] keeps its two arguments.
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
    pub inputs: Vec<String>,
}

impl Parameters {
    pub fn declared(s: &Source<'_>, open: usize) -> Self {
        let names = spans(s.f, open, false)
            .into_iter()
            .map(|(i, _)| format!("{}.{}", s.pkg, s.f.text(i)))
            .collect();
        Self {
            names,
            inputs: Vec::new(),
        }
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
    pub fn infer(&mut self, mut pattern: &str, mut actual: &str, depth: usize) {
        if depth >= 16 || actual.is_empty() {
            return;
        }
        for _ in 0..16 {
            if let Some(slot) = self.0.get_mut(pattern) {
                if slot.is_empty() {
                    *slot = actual.to_owned();
                }
                return;
            }
            let prefix = if pattern.starts_with("[]") {
                "[]"
            } else if pattern.starts_with('*') {
                "*"
            } else {
                break;
            };
            let Some(inner) = actual.strip_prefix(prefix) else {
                return;
            };
            pattern = &pattern[prefix.len()..];
            actual = inner;
        }
        let (base, args) = parts(pattern);
        let (other, values) = parts(actual);
        if base == other && !args.is_empty() && !values.is_empty() {
            for (arg, value) in list(args).zip(list(values)) {
                self.infer(arg, value, depth + 1);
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
            out.push_str(
                self.0
                    .get(atom)
                    .filter(|s| !s.is_empty())
                    .map_or(atom, String::as_str),
            );
            out.push_str(&part[atom.len()..]);
            // Bound expansion in malformed recursive aliases.
            if out.len() > 16384 {
                return String::new();
            }
        }
        out
    }
}
