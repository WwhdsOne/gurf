//! Recognise conversions separately from calls. Expressions that have no
//! proven type (including untyped constants) cannot trigger a finding.
use crate::{
    File, Finding,
    errcheck::{
        symbols::Project,
        syntax::{Expr, Scope, Source, Step, default_literal, end_of, ident, specs},
    },
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

pub fn warnings(settings: &Value) -> Vec<String> {
    settings
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .filter(|k| !matches!(k.as_str(), "safe" | "fast-math"))
        .map(|k| format!("unconvert: unsupported setting {k}"))
        .collect()
}

pub fn check_package(
    files: &[(&Path, File<'_>)],
    out: &mut [Vec<Finding>],
    settings: Option<&Value>,
    gosec: Option<&Value>,
) {
    let mut groups = HashMap::<_, Vec<usize>>::new();
    for (n, (path, f)) in files.iter().enumerate() {
        if path.extension().is_some_and(|e| e == "go") && f.text(0) == "package" {
            groups
                .entry((path.parent().unwrap_or(Path::new(".")), f.text(1)))
                .or_default()
                .push(n);
        }
    }
    for ((dir, name), ids) in groups {
        let mut project = Project::new(dir, name);
        let pkg = project.name.clone();
        let mut types = Types::default();
        let mut sources = Vec::new();
        for n in ids {
            let mut s = Source::new(&files[n].1, &pkg);
            project.resolve_imports(&mut s);
            project.local.index(&s);
            types.index(&s);
            sources.push((n, s));
        }
        for (n, s) in sources {
            let mut a = Analyzer {
                s: &s,
                project: &mut project,
                types: &types,
                scopes: vec![types.values.clone()],
            };
            a.scan(&mut out[n], settings, gosec);
        }
    }
}

fn builtin(name: &str) -> bool {
    matches!(
        name,
        "bool"
            | "string"
            | "error"
            | "any"
            | "byte"
            | "rune"
            | "int"
            | "uint"
            | "uintptr"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "float32"
            | "float64"
            | "complex64"
            | "complex128"
    )
}

#[derive(Default)]
struct Types {
    definitions: HashMap<String, String>,
    aliases: HashSet<String>,
    values: Scope,
    params: HashMap<String, Vec<String>>,
}
impl Types {
    fn index(&mut self, s: &Source<'_>) {
        let f = s.f;
        let mut i = 2;
        while i < f.tokens.len() {
            match f.text(i) {
                "type" => {
                    for j in specs(f, i + 1) {
                        let name = format!("{}.{}", s.pkg, f.text(j));
                        let alias = f.text(j + 1) == "=";
                        if alias {
                            self.aliases.insert(name.clone());
                        }
                        self.definitions
                            .insert(name, s.ty(j + 1 + usize::from(alias)).0);
                    }
                }
                "const" | "var" => {
                    for j in specs(f, i + 1) {
                        if ident(f.text(j + 1)) && f.tokens[j + 1].line == f.tokens[j].line {
                            self.values
                                .insert(f.text(j).into(), Expr::ty(s.ty(j + 1).0));
                        }
                    }
                }
                "func" => {
                    if let Some(sig) = s.function(i)
                        && sig.receiver.is_none()
                        && ident(f.text(sig.name))
                    {
                        self.params.insert(
                            f.text(sig.name).into(),
                            s.fields(sig.params).into_iter().map(|(_, ty)| ty).collect(),
                        );
                    }
                }
                _ => {}
            }
            i = f.pair(i).filter(|&j| j > i).unwrap_or(i) + 1;
        }
    }
    // Named types remain distinct. Only aliases are interchangeable.
    fn normalize(&self, mut name: String, underlying: bool) -> String {
        let mut seen = HashSet::new();
        let mut offset = 0;
        loop {
            let base = name[offset..].trim_start_matches(['*', '[', ']']);
            if base.is_empty() {
                return String::new();
            }
            if let Some((key, next)) = self.definitions.get_key_value(base)
                && (underlying || self.aliases.contains(base))
            {
                // Only scan a pointer/slice prefix once, even across many aliases.
                offset = name.len() - base.len();
                if next.is_empty()
                    || !seen.insert(key)
                    || offset + next.len() > crate::errcheck::syntax::MAX_TYPE_BYTES
                {
                    return String::new();
                }
                name.replace_range(offset.., next);
                continue;
            }
            let leaf = base.rsplit('.').next().unwrap();
            if builtin(leaf) && !self.definitions.contains_key(base) {
                let normalized = match leaf {
                    "byte" => "uint8",
                    "rune" => "int32",
                    _ => leaf,
                };
                if normalized != base {
                    let begin = name.len() - base.len();
                    let normalized = normalized.to_owned();
                    name.replace_range(begin.., &normalized);
                }
            }
            return name;
        }
    }
}

struct Analyzer<'a, 'b, 'p> {
    s: &'a Source<'a>,
    project: &'b mut Project<'p>,
    types: &'a Types,
    scopes: Vec<Scope>,
}

impl Analyzer<'_, '_, '_> {
    fn lookup(&self, name: &str) -> Option<&Expr> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    // A function-local type has a distinct identity even if its name
    // shadows a package type. Compare anonymous structs only when the
    // declarations (including field tags) have identical token sequences.
    fn local_type(&self, start: usize) -> Option<(String, usize)> {
        let f = self.s.f;
        let mut i = start;
        while f.text(i) == "*" {
            i += 1;
        }
        let mut ty = "*".repeat(i - start);
        if f.text(i) == "struct" && f.text(i + 1) == "{" {
            let stop = f.pair(i + 1)? + 1;
            for t in &f.tokens[i..stop] {
                ty.push_str(t.text);
                ty.push(' ');
            }
            Some((ty, stop))
        } else {
            ty.push_str(self.lookup(f.text(i))?.base.strip_prefix("type:")?);
            Some((ty, i + 1))
        }
    }

    // Return the start of the callee and its type. A selector can be a
    // method, so only consider known types reached through an import.
    fn target(&self, open: usize) -> Option<(usize, String)> {
        let s = self.s;
        let f = s.f;
        let mut i = open.checked_sub(1)?;
        let mut stop = open;
        if f.text(i) == ")" {
            let paren = f.pair(i)?;
            // In a signature, (T) (T, error) is not a conversion.
            if paren > 0
                && (ident(f.text(paren - 1)) && f.text(paren - 1) != "return"
                    || f.text(paren - 1) == "]")
            {
                return None;
            }
            i = paren + 1;
            stop = open - 1;
        } else {
            if !ident(f.text(i)) {
                return None;
            }
            if i >= 2 && f.text(i - 1) == "." {
                i -= 2;
            }
            while i >= 2 && f.text(i - 1) == "]" && f.text(i - 2) == "[" {
                i -= 2;
            }
            if i > 0 && matches!(f.text(i - 1), "." | "func") {
                return None;
            }
        }
        let mut base = i;
        while base < stop && matches!(f.text(base), "*" | "[" | "]") {
            base += 1;
        }
        let name = f.text(base);
        if let Some((ty, end)) = self.local_type(i) {
            return (end == stop).then(|| (i, self.types.normalize(ty, false)));
        }
        if !ident(name) || self.lookup(name).is_some() {
            return None;
        }
        if f.text(base + 1) == "." {
            if !s.imports.contains_key(name) {
                return None;
            }
        } else if !builtin(name)
            && !self
                .types
                .definitions
                .contains_key(&format!("{}.{}", s.pkg, name))
        {
            return None;
        }
        let (ty, end) = s.ty(i);
        if end != stop || ty.is_empty() {
            return None;
        }
        if f.text(base + 1) == "."
            && !matches!(
                ty.trim_start_matches(['*', '[', ']']),
                "time.Duration"
                    | "time.Time"
                    | "time.Month"
                    | "time.Weekday"
                    | "io.Reader"
                    | "io.Writer"
                    | "os.FileMode"
                    | "io/fs.FileMode"
                    | "net.IP"
                    | "encoding/json.RawMessage"
            )
        {
            return None;
        }
        Some((i, self.types.normalize(ty, false)))
    }

    // Keep field and method chains lazy so that the shared project index
    // consults imported declarations only when needed for a conversion.
    fn expr(&self, mut i: usize, mut end: usize, default_literals: bool) -> Expr {
        let s = self.s;
        let f = s.f;
        while i < end && f.text(i) == "(" && f.pair(i) == Some(end - 1) {
            i += 1;
            end -= 1;
        }
        if i >= end {
            return Expr::default();
        }
        let head = f.text(i);
        if f.text(end - 1) == ")"
            && let Some(open) = f.pair(end - 1)
            && open > i
        {
            if let Some((start, ty)) = self.target(open)
                && start == i
            {
                return Expr::ty(ty);
            }
            if open == i + 1
                && self.lookup(head).is_none()
                && matches!(head, "len" | "cap" | "copy")
            {
                return Expr::ty("int".into());
            }
        }
        if end == i + 3
            && f.text(i + 1) == "."
            && s.imports.get(head) == Some(&"time")
            && self.lookup(head).is_none()
            && matches!(
                f.text(i + 2),
                "Nanosecond" | "Microsecond" | "Millisecond" | "Second" | "Minute" | "Hour"
            )
        {
            return Expr::ty("time.Duration".into());
        }
        if default_literals && let Some(ty) = default_literal(f, i, end) {
            return Expr::ty(ty.into());
        }
        s.expr(i, end, &self.scopes)
    }

    fn infer(&mut self, mut i: usize, mut end: usize, depth: usize) -> String {
        let f = self.s.f;
        if depth > 24 {
            return String::new();
        }
        while i < end && f.text(i) == "(" && f.pair(i) == Some(end - 1) {
            i += 1;
            end -= 1;
        }
        if i >= end {
            return String::new();
        }
        // The two typed operands of an arithmetic Go expression have the
        // same type. A shift gets its type from the left operand only.
        let mut split = None;
        let mut j = i;
        while j < end {
            let op = f.text(j);
            if j > i {
                let priority = match op {
                    "," | "..." | "==" | "!=" | "<" | ">" | "<=" | ">=" => return String::new(),
                    "||" | "&&" | "+" | "-" | "|" | "^" => 1,
                    "*" | "/" | "%" | "&" | "&^" | "<<" | ">>" => 2,
                    _ => 3,
                };
                if priority < 3 && split.is_none_or(|(p, _)| p >= priority) {
                    split = Some((priority, j));
                }
            }
            j = f.pair(j).filter(|&k| k > j).unwrap_or(j) + 1;
        }
        if let Some((_, op)) = split {
            if !matches!(f.text(op), "<<" | ">>") {
                let rhs = self.infer(op + 1, end, depth + 1);
                if !rhs.is_empty() {
                    return rhs;
                }
            }
            return self.infer(i, op, depth + 1);
        }
        match f.text(i) {
            "+" | "-" | "^" | "!" => return self.infer(i + 1, end, depth + 1),
            "*" => {
                return self
                    .infer(i + 1, end, depth + 1)
                    .strip_prefix('*')
                    .unwrap_or_default()
                    .to_owned();
            }
            "&" => return format!("*{}", self.infer(i + 1, end, depth + 1)),
            _ => {}
        }
        let expr = self.expr(i, end, false);
        let ty = self.project.resolve(&expr).ty;
        self.types.normalize(ty, false)
    }

    fn bind(
        &self,
        start: usize,
        last: usize,
        rhs: usize,
        default_literals: bool,
    ) -> (usize, Scope) {
        let f = self.s.f;
        let range = f.text(rhs) == "range";
        let mut i = rhs + usize::from(range);
        let mut end = end_of(f, i);
        if range {
            end = crate::ineffassign::control_body(f, i, end).unwrap_or(end);
        }
        let multi = !range && f.text(end) == ",";
        let mut bindings = Scope::new();
        for (slot, p) in (start..=last).step_by(2).enumerate() {
            if slot > 0 && multi {
                i = end + 1;
                end = end_of(f, i);
            }
            let mut e = self.expr(i, end, default_literals);
            if range {
                if slot == 1 {
                    e.steps.push(Step::Index);
                } else {
                    e = Expr::default();
                }
            } else if !multi {
                e = e.slot(slot);
            }
            if f.text(p) != "_" {
                bindings.insert(f.text(p).to_owned(), e);
            }
        }
        (end, bindings)
    }

    fn safe(&mut self, start: usize, close: usize, target: &str, returns: &[String]) -> bool {
        let f = self.s.f;
        if start == 0 {
            return false;
        }
        if matches!(
            f.text(close + 1),
            "+" | "-"
                | "*"
                | "/"
                | "%"
                | "&"
                | "|"
                | "^"
                | "<<"
                | ">>"
                | "&^"
                | "=="
                | "!="
                | "<"
                | ">"
                | "<="
                | ">="
                | "&&"
                | "||"
        ) {
            return true;
        }
        let mut pos = 0;
        let mut prev = start - 1;
        while f.text(prev) == "," && prev >= 2 {
            pos += 1;
            prev -= 1;
            prev = f
                .pair(prev)
                .filter(|&k| k < prev)
                .unwrap_or(prev)
                .saturating_sub(1);
        }
        match f.text(prev) {
            "return" => returns
                .get(pos)
                .is_some_and(|r| self.types.normalize(r.clone(), false) == target),
            "=" | "+=" | "-=" | "*=" | "/=" if prev > 0 => {
                let mut lhs = prev - 1;
                while lhs >= 2 && f.text(lhs - 1) == "," {
                    lhs -= 2;
                }
                lhs += pos * 2;
                lhs < prev && self.infer(lhs, lhs + 1, 0) == target
            }
            "(" if prev > 0 && ident(f.text(prev - 1)) => {
                if self.target(prev).is_some() {
                    return true;
                }
                self.types
                    .params
                    .get(f.text(prev - 1))
                    .and_then(|p| p.get(pos))
                    .is_some_and(|t| self.types.normalize(t.clone(), false) == target)
            }
            _ => true,
        }
    }

    fn scan(&mut self, out: &mut Vec<Finding>, settings: Option<&Value>, gosec: Option<&Value>) {
        let f = self.s.f;
        let mut bodies = HashMap::new();
        let mut returns = Vec::new();
        let mut controls = Vec::new();
        let mut pending = HashMap::new();
        for (i, t) in f.tokens.iter().enumerate() {
            // New variables enter scope after the entire RHS, so x := T(x)
            // inside a nested block still sees the outer x.
            if let Some(bindings) = pending.remove(&i) {
                self.scopes.last_mut().unwrap().extend(bindings);
            }
            match t.text {
                "func" => {
                    let Some(sig) = self.s.function(i) else {
                        continue;
                    };
                    if f.text(sig.body) != "{" {
                        continue;
                    }
                    let results = f.pair(sig.params).unwrap() + 1;
                    let mut names = Scope::new();
                    for open in sig
                        .receiver
                        .into_iter()
                        .chain([sig.params])
                        .chain((f.text(results) == "(").then_some(results))
                    {
                        for (name, ty) in self.s.fields(open) {
                            if !name.is_empty() {
                                names.insert(name.into(), Expr::ty(ty));
                            }
                        }
                    }
                    bodies.insert(sig.body, (names, sig.results));
                }
                "{" => {
                    if let Some((scope, results)) = bodies.remove(&i) {
                        returns.push((f.pair(i).unwrap(), results));
                        self.scopes.push(scope);
                    } else {
                        self.scopes.push(Scope::new());
                    }
                }
                "}" => {
                    if returns.last().is_some_and(|&(end, _)| end == i) {
                        returns.pop();
                    }
                    self.scopes.pop();
                    if controls.last() == Some(&self.scopes.len()) && f.text(i + 1) != "else" {
                        controls.pop();
                        self.scopes.pop();
                    }
                }
                "for" | "if" | "switch" if i > 0 && f.text(i - 1) != "else" => {
                    self.scopes.push(Scope::new());
                    controls.push(self.scopes.len());
                }
                "type" if self.scopes.len() > 1 && f.text(i + 1) != ")" => {
                    for j in specs(f, i + 1) {
                        let alias = f.text(j + 1) == "=";
                        let underlying = self.s.ty(j + 1 + usize::from(alias)).0;
                        let identity = if alias {
                            underlying
                        } else if !settings.is_some_and(|s| s["fast-math"] == true)
                            && floating(&self.types.normalize(underlying, true))
                        {
                            String::new()
                        } else {
                            format!("#{j}")
                        };
                        self.scopes
                            .last_mut()
                            .unwrap()
                            .insert(f.text(j).into(), Expr::ty(format!("type:{identity}")));
                    }
                }
                "var" | "const" => {
                    for start in specs(f, i + 1) {
                        let mut last = start;
                        while f.text(last + 1) == "," {
                            last += 2;
                        }
                        if f.text(last + 1) == "=" {
                            let (end, bindings) = self.bind(start, last, last + 2, t.text == "var");
                            pending.insert(end, bindings);
                        } else {
                            let ty = self
                                .local_type(last + 1)
                                .map_or_else(|| self.s.value_type(last + 1), |(ty, _)| ty);
                            for p in (start..=last).step_by(2) {
                                self.scopes
                                    .last_mut()
                                    .unwrap()
                                    .insert(f.text(p).into(), Expr::ty(ty.clone()));
                            }
                        }
                    }
                }
                ":=" if i >= 1 => {
                    let mut start = i - 1;
                    while start >= 2 && f.text(start - 1) == "," && ident(f.text(start - 2)) {
                        start -= 2;
                    }
                    let (end, bindings) = self.bind(start, i - 1, i + 1, true);
                    pending.insert(end, bindings);
                }
                "(" => {
                    let Some((start, target)) = self.target(i) else {
                        continue;
                    };
                    if target.is_empty() {
                        continue;
                    }
                    let close = f.pair(i).unwrap();
                    let underlying = self.types.normalize(target.clone(), true);
                    if floating(&underlying) && !settings.is_some_and(|s| s["fast-math"] == true) {
                        continue;
                    }
                    let end = close - usize::from(f.text(close - 1) == ",");
                    let source = self.infer(i + 1, end, 0);
                    if source != target {
                        if let Some(opts) = gosec
                            && let Some(issue) = crate::gosec::conversion(
                                f,
                                i,
                                &self.types.normalize(source, true),
                                &underlying,
                                opts,
                            )
                        {
                            out.push(issue);
                        }
                        continue;
                    }
                    let Some(settings) = settings else { continue };
                    if settings["safe"] == true
                        && !self.safe(
                            start,
                            close,
                            &target,
                            returns.last().map_or(&[], |(_, r)| r.as_slice()),
                        )
                    {
                        continue;
                    }
                    out.push(f.finding(i, "UNCONVERT", "unnecessary conversion"));
                }
                _ => {}
            }
        }
    }
}

fn floating(ty: &str) -> bool {
    matches!(ty, "float32" | "float64" | "complex64" | "complex128")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scan(src: &str, settings: Value) -> Vec<Finding> {
        let files = [(Path::new("demo.go"), File::parse(src).unwrap())];
        let mut out = [vec![]];
        check_package(&files, &mut out, Some(&settings), None);
        out.into_iter().next().unwrap()
    }
    fn lines(src: &str, settings: Value) -> Vec<usize> {
        scan(src, settings).into_iter().map(|d| d.line).collect()
    }

    #[test]
    fn alias_expansion_stops_at_the_definition_or_a_cycle() {
        let mut types = Types::default();
        let mut alias = |key: String, target: String| {
            types.aliases.insert(key.clone());
            types.definitions.insert(key, target);
        };
        alias("C0".into(), "byte".into());
        for i in 1..=1024 {
            alias(format!("C{i}"), format!("C{}", i - 1));
        }
        alias("A".into(), "*B".into());
        alias("B".into(), "[]A".into());
        alias("Rows".into(), "[]C1024".into());
        assert_eq!(types.normalize("*Rows".into(), false), "*[]uint8");
        assert!(types.normalize("A".into(), false).is_empty());
    }

    #[test]
    fn numeric_literals_use_their_full_spelling_and_default_only_in_bindings() {
        let src = r#"package p
func id[T any](v T) T { return v }
func f() {
 a, b := 0xFe, 0b1010
 var c = -0o10
 f, g, h := 1e3, .25, 0x1.fp+4
 z := 4i
 _ = int(a)
 _ = int(b)
 _ = int(c)
 _ = int(id(0xFE))
 _ = int(0x2a)
 _ = int(f)
 _ = float64(f)
 _ = float64(g)
 _ = float64(h)
 _ = complex128(z)
}"#;
        assert_eq!(lines(src, Value::Null), [8, 9, 10, 11]);
        assert_eq!(
            lines(src, json!({"fast-math":true})),
            [8, 9, 10, 11, 14, 15, 16, 17]
        );
    }

    #[test]
    fn bounded_initializer_uses_matching_rhs_and_preserves_tuple_calls() {
        let src = r#"package p
import "strconv"
func f(input int64, s string) {
 a,b := int64(1),input
 c,d := input,int64(2)
 var e,f int64 = 3,input
 parsed,_ := strconv.ParseInt(s,10,8)
 _ = int8(a)
 _ = int8(b)
 _ = int8(c)
 _ = int8(d)
 _ = int8(e)
 _ = int8(f)
 _ = int8(parsed)
}"#;
        let files = [(Path::new("values.go"), File::parse(src).unwrap())];
        let mut out = [vec![]];
        check_package(&files, &mut out, None, Some(&Value::Null));
        assert_eq!(
            out[0].iter().map(|d| d.line).collect::<Vec<_>>(),
            [9, 10, 13]
        );
    }

    #[test]
    fn reports_only_identical_typed_operands_at_open_paren() {
        let src = r#"package p
type ID int
type Alias = int
func f(i int, n ID, v byte) {
 _ = int(i)
 _ = int(n)
 _ = ID(n)
 _ = Alias(i)
 _ = uint8(v)
 _ = int(3)
 _ = int(1 << i)
 _ = bool(i == 0)
 _ = int(len("abc"))
 _ = int(int(5))
 _ = int(i + 1)
}"#;
        let got = scan(src, Value::Null);
        assert_eq!(
            got.iter().map(|d| d.line).collect::<Vec<_>>(),
            [5, 7, 8, 9, 13, 14, 15]
        );
        assert_eq!(
            (got[0].column, got[0].code, got[0].message.as_str()),
            (9, "UNCONVERT", "unnecessary conversion")
        );
    }

    #[test]
    fn float_rounding_and_interface_contexts_respect_settings() {
        let src = r#"package p
type Rate float64
func f(r Rate) Rate {return Rate(r)}
func g(x float32) float32 {return float32(x*x)}
func h(x complex64) complex64 {return complex64(x)}
func wrap(x int) any {return int(x)}
func typed(x int) int {return int(x)}
func assign(x int, dst any) any {
 dst = int(x)
 return dst
}"#;
        assert_eq!(lines(src, Value::Null), [6, 7, 9]);
        assert_eq!(lines(src, json!({"fast-math":true})), [3, 4, 5, 6, 7, 9]);
        assert_eq!(lines(src, json!({"safe":true})), [7]);
        assert_eq!(
            lines(src, json!({"safe":true,"fast-math":true})),
            [3, 4, 5, 7]
        );
    }

    #[test]
    fn builtins_can_be_shadowed_and_untyped_constants_stay_untyped() {
        let src = r#"package p
func f(v int, bytes []byte) {
 const n = 1
 const limit int = 8
 _ = int(n)
 _ = int(limit)
 _ = []byte(bytes)
 _ = (*int)(&v)
 _ = int(*(&v))
 { int := func(i int) int { return i }; _ = int(v) }
 _ = int(v)
}"#;
        assert_eq!(lines(src, Value::Null), [6, 7, 8, 9, 11]);
    }

    #[test]
    fn local_and_struct_types_have_distinct_identities() {
        let src = r#"package p
type Value int
func f(v Value) {
 type Value int
 var local Value
 _=Value(local)
 _=Value(v)
 var plain struct{ Number int }
 _=(struct{ Number int })(plain)
 _=(*struct{ Number int })(&plain)
 type Factory func(Factory) int
 var makeIt Factory
 _=Factory(Factory(nil))
 _=makeIt(Factory(nil))
}"#;
        assert_eq!(lines(src, Value::Null), [6, 9, 10, 13]);
    }

    #[test]
    fn distinguishes_function_signatures_and_shadowing_initializers() {
        let src = r#"package p
type Callback func([]byte) ([]byte, error)
type Runner interface { Run([]byte) ([]byte) }
func f(x int64, callback func([]byte) ([]byte,error)) {
 { x:=int(x); _=int(x) }
 _=int(x)
}"#;
        assert_eq!(lines(src, Value::Null), [5]);
        assert_eq!(scan(src, Value::Null)[0].column, 20);
    }

    #[test]
    fn fields_and_ranges_resolve_across_package_files() {
        let files = [
            (
                "a.go",
                "package p;type Row struct{Amount uint};func Rows() []Row {return nil}",
            ),
            (
                "b.go",
                "package p;func f(){for _, value:=range Rows(){v:=value.Amount;_=uint(v)}}",
            ),
            ("c.go", "package p_test;func f(){_=uint(v)}"),
        ]
        .map(|(name, src)| (Path::new(name), File::parse(src).unwrap()));
        let mut out = files.each_ref().map(|_| vec![]);
        check_package(&files, &mut out, Some(&Value::Null), None);
        assert_eq!(out.each_ref().map(Vec::len), [0, 1, 0]);
    }
}
