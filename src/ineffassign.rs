use crate::{File, Finding};
use std::collections::{HashMap, HashSet};

mod aliases;
mod flow;
pub(crate) mod interproc;
mod ssa;
mod syntax;
use flow::Flow;
pub(crate) use ssa::Ssa;
use syntax::{Signature, find, ident, signature, statement_end};
pub(crate) use syntax::{control_body, parameters};

#[cfg(test)]
pub fn check(file: &File<'_>, out: &mut Vec<Finding>) {
    configured(file, out, &serde_json::Value::Null);
}

pub fn configured(file: &File<'_>, out: &mut Vec<Finding>, settings: &serde_json::Value) {
    if file.is_generated() {
        return;
    }
    let check_errors = settings["check-escaping-errors"] == true;
    let mut dead = vec![];
    analyze(file, check_errors, false, |a| {
        dead.extend(a.flow.dead(&a.escaped));
    });
    dead.sort_unstable();
    for i in dead {
        out.push(file.finding(
            i,
            "INEFFASSIGN",
            format!("ineffectual assignment to {}", file.text(i)),
        ));
    }
}

/// Function-local binding versions, indexed by the file's token positions.
/// Includes proven local storage locations. Escapes remain unknown.
pub(crate) fn ssa(file: &File<'_>) -> Ssa {
    let mut result = Ssa::default();
    analyze(file, false, true, |mut a| {
        if let Some(trace) = a.trace {
            let storage = a.aliases.finish(&trace, &a.flow, &mut a.escaped);
            result.extend(&trace, &a.flow, &a.escaped, storage);
        }
    });
    result
}

fn analyze(file: &File<'_>, check_errors: bool, track: bool, mut visit: impl FnMut(Analyzer<'_>)) {
    let mut i = 0;
    let mut enclosing = Vec::new();
    while i < file.tokens.len() {
        if file.text(i) == "func"
            && let Some(sig) = signature(file, i)
        {
            i = sig.body;
            let end = file.pair(i).unwrap();
            // Checking captures scans nested literals as part of each parent.
            // Bound those rescans without starving later top-level functions.
            if track {
                while enclosing.last().is_some_and(|&close| close < i) {
                    enclosing.pop();
                }
                if enclosing.len() >= 32 {
                    i = end + 1;
                    continue;
                }
                enclosing.push(end);
            }
            // Function literals get their own analysis, even inside expressions.
            let mut analyzer = Analyzer::new(file, sig, check_errors);
            if track {
                analyzer.trace = Some(ssa::Trace::new(analyzer.scopes[0].values().copied()));
            }
            if analyzer.statements(i + 1, end).is_some() {
                visit(analyzer);
            }
        }
        i += 1;
    }
}

struct Target<'a> {
    label: &'a str,
    exit: usize,
    next: Option<usize>,
}

struct Analyzer<'a> {
    f: &'a File<'a>,
    scopes: Vec<HashMap<&'a str, usize>>,
    results: Vec<usize>,
    deferred: bool,
    check_errors: bool,
    errors: HashSet<usize>,
    escaped: HashSet<usize>,
    flow: Flow,
    trace: Option<ssa::Trace>,
    aliases: aliases::Aliases<'a>,
    targets: Vec<Target<'a>>,
    labels: HashMap<&'a str, usize>,
}

impl<'a> Analyzer<'a> {
    fn new(f: &'a File<'a>, sig: Signature, check_errors: bool) -> Self {
        let results = sig.results.map(|p| parameters(f, p)).unwrap_or_default();
        let scope = sig
            .receiver
            .into_iter()
            .chain([sig.params])
            .flat_map(|p| parameters(f, p))
            .chain(results.iter().copied())
            .filter(|&p| f.text(p) != "_")
            .map(|p| (f.text(p), p))
            .collect();
        Self {
            f,
            scopes: vec![scope],
            results,
            deferred: false,
            check_errors,
            errors: HashSet::new(),
            escaped: HashSet::new(),
            flow: Flow::new(),
            trace: None,
            aliases: aliases::Aliases::default(),
            targets: vec![],
            labels: HashMap::new(),
        }
    }
    fn lookup(&self, name: &str) -> Option<usize> {
        self.scopes.iter().rev().find_map(|s| s.get(name).copied())
    }
    fn read_results(&mut self) {
        for &id in &self.results {
            if let Some(trace) = &mut self.trace {
                trace.read(self.flow.current, id, None);
            } else {
                self.flow.read(id);
            }
        }
    }
    fn read(&mut self, id: usize, at: usize) {
        if let Some(trace) = &mut self.trace {
            trace.read(self.flow.current, id, Some(at));
        } else {
            self.flow.read(id);
        }
    }
    fn expr(&mut self, start: usize, end: usize) {
        let f = self.f;
        let mut captured_until = 0;
        let mut recovery = self.deferred && !self.results.is_empty();
        for i in start..end {
            let s = f.text(i);
            if recovery
                && i >= captured_until
                && matches!(
                    s,
                    "(" | "[" | "." | "/" | "%" | "*" | "==" | "<-" | "/=" | "%="
                )
            {
                self.read_results();
                recovery = false;
            }
            if s == "func"
                && i >= captured_until
                && let Some(sig) = signature(f, i)
            {
                captured_until = f.pair(sig.body).unwrap();
            }
            if !ident(s) || f.text(i - 1) == "." {
                continue;
            }
            let Some(id) = self.lookup(s) else {
                continue;
            };
            if self.escaped.contains(&id) {
                continue;
            }
            // SSA versions describe the local binding, not the contents of
            // its backing store. A selector or slice consumes that version.
            // Keep ineffassign's broader escape heuristic for its own pass.
            let aliases = if self.trace.is_some() {
                let mut start = i;
                while start > 1 && f.text(start - 1) == "(" {
                    start -= 1;
                }
                f.text(start - 1) == "&"
            } else {
                let slice = f.text(i + 1) == "["
                    && f.pair(i + 1).is_some_and(|j| find(f, i + 2, j, &[":"]) < j);
                !self.errors.contains(&id)
                    && (f.text(i - 1) == "&" || f.text(i + 1) == "." || slice)
            };
            if i < captured_until || aliases {
                self.escaped.insert(id);
            } else {
                self.read(id, i);
                if self.trace.is_some() {
                    self.read_memory(id, i);
                }
            }
        }
    }
    // Evaluate all right-hand sides against the old scope before declaring
    // any new variables. A short declaration can also reassign an existing one.
    fn simple(&mut self, start: usize, end: usize, var: bool) {
        if start >= end {
            return;
        }
        let f = self.f;
        const OPS: &[&str] = &[
            "=", ":=", "+=", "-=", "*=", "/=", "%=", "|=", "&=", "^=", "<<=", ">>=", "&^=", "++",
            "--",
        ];
        let op = find(f, start, end, OPS);
        if op == end && !var {
            self.expr(start, end);
            return;
        }
        let short = f.text(op) == ":=";
        let compound = op < end && !short && f.text(op) != "=";
        if self.deferred && matches!(f.text(op), "/=" | "%=") {
            self.read_results();
        }
        let mut address = if self.trace.is_some() && !compound {
            self.address_rhs(start, op, end, var)
        } else {
            None
        };
        if address.is_none() {
            self.expr(op + 1, end);
        }
        // Go evaluates all index and pointer operands before committing any
        // assignment, e.g. i, xs[i] = next, v uses the old i for the index.
        let mut stores = Vec::new();
        if self.trace.is_some() && !var && !short {
            let mut i = start;
            while i < op {
                let next = find(f, i, op, &[","]);
                let (lhs, until) = unparen(f, i, next);
                if lhs + 1 != until {
                    if let Some((cell, at)) = self.memory_lhs(lhs, until) {
                        if compound {
                            self.read(cell, at);
                        }
                        stores.push((lhs, cell, at));
                    } else {
                        self.expr(i, next);
                    }
                }
                i = next + 1;
            }
        }
        let mut stop = op;
        if var {
            stop = start + 1;
            while stop < op && f.text(stop) == "," {
                stop += 2;
            }
        }
        let mut i = start;
        let mut rhs = op + 1;
        let mut stores = stores.into_iter().peekable();
        while i < stop {
            let next = find(f, i, stop, &[","]);
            let arg_end = find(f, rhs, end, &[","]);
            let (lhs, until) = unparen(f, i, next);
            let name = f.text(lhs);
            if lhs + 1 != until || !ident(name) {
                if self.trace.is_none() {
                    self.expr(i, next);
                } else if let Some((_, cell, at)) = stores.next_if(|&(token, _, _)| token == lhs)
                    && let Some(trace) = &mut self.trace
                {
                    self.aliases
                        .assign(cell, at, address.take(), &mut self.escaped, true);
                    trace.write(self.flow.current, cell, at);
                }
            } else if name != "_" {
                let id = if short || var {
                    Some(*self.scopes.last_mut().unwrap().entry(name).or_insert(lhs))
                } else {
                    self.lookup(name)
                };
                if let Some(id) = id
                    && !self.escaped.contains(&id)
                {
                    if var && self.check_errors && f.text(stop) == "error" && stop + 1 == op {
                        self.errors.insert(id);
                    }
                    if compound {
                        self.read(id, lhs);
                    }
                    if let Some(trace) = &mut self.trace {
                        self.aliases
                            .assign(id, lhs, address.take(), &mut self.escaped, false);
                        trace.write(self.flow.current, id, lhs);
                    } else if op == end || (short && zero_initializer(f, rhs, arg_end)) {
                        self.flow.read(id);
                    } else {
                        self.flow.write(id, lhs);
                    }
                }
            }
            i = next + 1;
            rhs = arg_end + 1;
        }
        if let Some(address) = address {
            // The destination couldn't be resolved to a local binding.
            self.escaped.insert(address.root);
        }
    }

    fn label(&mut self, name: &'a str) -> usize {
        *self.labels.entry(name).or_insert_with(|| self.flow.fresh())
    }
    fn scoped(&mut self, open: usize) -> Option<usize> {
        let close = self.f.pair(open)?;
        self.scopes.push(HashMap::new());
        self.statements(open + 1, close)?;
        self.scopes.pop();
        Some(close + 1)
    }
    fn statements(&mut self, mut i: usize, end: usize) -> Option<()> {
        if self.scopes.len() > 128 {
            return None;
        }
        let f = self.f;
        while i < end {
            let mut label = "";
            while i + 1 < end && ident(f.text(i)) && f.text(i + 1) == ":" && f.text(i) != "default"
            {
                label = f.text(i);
                let node = self.label(label);
                self.flow.then(node);
                i += 2;
            }
            if i >= end {
                break;
            }
            match f.text(i) {
                ";" => {
                    i += 1;
                    continue;
                }
                "{" => {
                    i = self.scoped(i)?;
                    continue;
                }
                "if" | "switch" | "select" | "for" => {
                    i = self.control(i, end, label)?;
                    continue;
                }
                _ => {}
            }
            let stop = statement_end(f, i, end);
            match f.text(i) {
                "return" => {
                    self.expr(i + 1, stop);
                    if i + 1 == stop {
                        self.read_results();
                    }
                    self.flow.current = self.flow.fresh();
                }
                "defer" => {
                    self.expr(i + 1, stop);
                    self.deferred = true;
                }
                "break" | "continue" | "goto" => {
                    let name = if i + 1 < stop { f.text(i + 1) } else { "" };
                    let dest = if f.text(i) == "goto" {
                        self.label(name)
                    } else {
                        self.targets
                            .iter()
                            .rev()
                            .filter(|t| name.is_empty() || t.label == name)
                            .find_map(|t| {
                                if f.text(i) == "break" {
                                    Some(t.exit)
                                } else {
                                    t.next
                                }
                            })?
                    };
                    self.flow.edge(self.flow.current, dest);
                    self.flow.current = self.flow.fresh();
                }
                "var" if f.text(i + 1) == "(" => {
                    let close = f.pair(i + 1)?;
                    let mut j = i + 2;
                    while j < close {
                        let next = statement_end(f, j, close);
                        self.simple(j, next, true);
                        j = next + usize::from(f.text(next) == ";");
                    }
                }
                "var" => self.simple(i + 1, stop, true),
                _ => self.simple(i, stop, false),
            }
            i = stop;
        }
        Some(())
    }

    fn control(&mut self, i: usize, end: usize, label: &'a str) -> Option<usize> {
        if self.scopes.len() > 128 {
            return None;
        }
        let f = self.f;
        let open = control_body(f, i + 1, end)?;
        let close = f.pair(open)?;
        let mut next = close + 1;
        self.scopes.push(HashMap::new());
        let semi = find(f, i + 1, open, &[";"]);
        let mut cond = i + 1;
        if semi < open {
            self.simple(cond, semi, false);
            cond = semi + 1;
        }
        match f.text(i) {
            "if" => {
                self.expr(cond, open);
                let branch = self.flow.current;
                let yes = self.flow.fresh();
                let join = self.flow.fresh();
                self.flow.then(yes);
                self.scoped(open)?;
                self.flow.then(join);
                if f.text(next) == "else" {
                    self.flow.current = branch;
                    let no = self.flow.fresh();
                    self.flow.then(no);
                    next = match f.text(next + 1) {
                        "if" => self.control(next + 1, end, "")?,
                        "{" => self.scoped(next + 1)?,
                        _ => return None,
                    };
                    self.flow.then(join);
                } else {
                    self.flow.edge(branch, join);
                }
            }
            "for" => {
                let post = find(f, cond, open, &[";"]);
                let range = find(f, cond, post, &["range"]);
                if range < post {
                    self.expr(range + 1, post);
                }
                let head = self.flow.fresh();
                let body = self.flow.fresh();
                let step = self.flow.fresh();
                let exit = self.flow.fresh();
                self.flow.then(head);
                if range == post {
                    self.expr(cond, post);
                }
                if self.trace.is_none() || cond != post {
                    self.flow.edge(head, exit);
                }
                self.flow.then(body);
                if range < post {
                    self.simple(cond, range, false);
                }
                self.targets.push(Target {
                    label,
                    exit,
                    next: Some(step),
                });
                self.scoped(open)?;
                self.targets.pop();
                self.flow.then(step);
                self.simple(post + 1, open, false);
                self.flow.edge(step, head);
                self.flow.current = exit;
            }
            _ => {
                self.simple(cond, open, false);
                let branch = self.flow.current;
                let exit = self.flow.fresh();
                self.targets.push(Target {
                    label,
                    exit,
                    next: None,
                });
                let mut j = open + 1;
                let mut default = false;
                let mut fall = None;
                while j < close {
                    default |= f.text(j) == "default";
                    let colon = find(f, j + 1, close, &[":"]);
                    let stop = find(f, colon + 1, close, &["case", "default"]);
                    let arm = self.flow.fresh();
                    self.flow.edge(branch, arm);
                    if let Some(from) = fall.take() {
                        self.flow.edge(from, arm);
                    }
                    self.flow.current = arm;
                    self.scopes.push(HashMap::new());
                    self.simple(j + 1, colon, false);
                    self.statements(colon + 1, stop)?;
                    self.scopes.pop();
                    if f.text(stop - 1) == "fallthrough"
                        || (f.text(stop - 1) == ";" && f.text(stop - 2) == "fallthrough")
                    {
                        fall = Some(self.flow.current);
                    } else {
                        self.flow.then(exit);
                    }
                    j = stop;
                }
                self.targets.pop();
                if !default && (self.trace.is_none() || f.text(i) != "select") {
                    self.flow.edge(branch, exit);
                }
                self.flow.current = exit;
            }
        }
        self.scopes.pop();
        Some(next)
    }
}

fn unparen(f: &File<'_>, mut lhs: usize, mut until: usize) -> (usize, usize) {
    while lhs + 1 < until && f.text(lhs) == "(" && f.pair(lhs) == Some(until - 1) {
        lhs += 1;
        until -= 1;
    }
    (lhs, until)
}

// A zero initializer with := is commonly used as a bare declaration.
fn zero_initializer(file: &File<'_>, mut begin: usize, mut end: usize) -> bool {
    if end > begin + 2 && file.text(end - 1) == ")" {
        begin = file.pair(end - 1).unwrap() + 1;
        end -= 1;
    }
    if begin >= end {
        return false;
    }
    let last = file.tokens[end - 1];
    matches!(
        &file.src[file.tokens[begin].start..last.start + last.text.len()],
        "0" | "0.0" | "0." | ".0" | "false" | "nil" | "\"\""
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(body: &str) -> Vec<usize> {
        let src = format!("package p\nfunc f() {{\n{body}\n}}");
        let file = File::parse(&src).unwrap();
        let mut out = Vec::new();
        check(&file, &mut out);
        out.into_iter().map(|d| d.line).collect()
    }

    #[test]
    fn reports_the_overwritten_write() {
        assert_eq!(lines("x := 1; x = 2; use(x)"), [3]);
        assert_eq!(lines("var x int\nx = f()\nx = g()\nuse(x)"), [4]);
        assert_eq!(
            lines("a, err := get()\nuse(a)\nb, err := get()\nuse(b, err)"),
            [3]
        );
    }

    #[test]
    fn joins_require_a_read_on_only_one_path() {
        assert_eq!(lines("x := 8\nif ok { x = 3 } else { x = 1 }\nuse(x)"), [3]);
        assert_eq!(lines("x := 8\nif ok { x = 3; return }\nuse(x)"), [4]);
        assert!(lines("x := 8\nif ok { return x }\nx = next(); use(x)").is_empty());
        assert_eq!(
            lines("var x = false\nswitch i {case 1: x = true; default: x = false}\nuse(x)"),
            [3]
        );
        assert!(lines("x := true\nswitch i {case 1: x = false}\nuse(x)").is_empty());
    }

    #[test]
    fn range_and_post_follow_execution_order() {
        assert_eq!(lines("for i := range items {\n if ok { i-- }\n}"), [4]);
        assert_eq!(
            lines("p := read()\nfor ok := true; ok; ok = p > 0 { p = read() }"),
            [3]
        );
        assert!(lines("p := read()\nfor p > 0 { p = read() }").is_empty());
        assert!(
            lines(
                "p := read()\nfor ok := true; ok; ok = p > 0 { if stop { continue }; p = read() }"
            )
            .is_empty()
        );
    }

    #[test]
    fn range_expressions_end_before_the_loop_body() {
        for expr in [
            "[]byte(text)",
            "[...]int{1,2}",
            "[3]int{1,2}",
            "[][2]int{{1,2}}",
            "map[string]func() int{\"foo\":func() int{return 5}}",
            "[]struct { value int }{{2}}",
        ] {
            let body = format!("for _, item := range {expr} {{ use(item) }}");
            assert!(lines(&body).is_empty(), "{body}");
        }
    }

    #[test]
    fn jumps_preserve_only_reachable_reads() {
        assert_eq!(lines("x := 3; goto reset; use(x); reset: x=4; use(x)"), [3]);
        assert!(
            lines("x := 3; outer: for ok { if stop { break outer }; x = 4 }; use(x)").is_empty()
        );
        assert!(lines("x := 3; select {case x = <-c: use(x); default: use(x)}").is_empty());
        assert_eq!(
            lines("x := 3; switch { case a: x=4;fallthrough;default: x=5 }; use(x)"),
            [3, 3]
        );
        assert!(lines("x := 3; { x := 1; use(x) }; use(x)").is_empty());
    }

    #[test]
    fn generated_headers_do_not_exempt_other_comments() {
        let mut out = vec![];
        for header in [
            "// Code generated by tool. DO NOT EDIT.",
            "// Rebuild if needed.",
        ] {
            let src = format!("{header}\npackage p\nfunc f(x int){{ x++ }}");
            check(&File::parse(&src).unwrap(), &mut out);
        }
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn named_results_parameters_and_deferred_recovery() {
        let src = r#"package p
func balance(x int) int {
 old := x
 x = 0
 return old
}
func plain() (err error) {
 _, err = read()
 _, err = read()
 return
}
func cleanup() (err error) {
 defer closeIt()
 _, err = read()
 _, err = read()
 return
}"#;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        assert_eq!(
            out.iter().map(|d| (d.line, d.column)).collect::<Vec<_>>(),
            [(4, 2), (8, 5)]
        );
    }

    #[test]
    fn optional_escape_check_applies_only_to_explicit_error_declarations() {
        let f=File::parse("package p\nfunc f(){\nvar err error; use(&err)\nerr=first();err=second();use(err)\nvar n int;use(&n); n=1;n=2;use(n)\n}").unwrap();
        let mut out = vec![];
        check(&f, &mut out);
        assert!(out.is_empty());
        configured(
            &f,
            &mut out,
            &serde_json::json!({"check-escaping-errors":true}),
        );
        assert_eq!(out.len(), 1);
        assert_eq!(
            (
                out[0].line,
                out[0].column,
                out[0].code,
                out[0].message.as_str()
            ),
            (4, 1, "INEFFASSIGN", "ineffectual assignment to err")
        );
    }

    #[test]
    fn skips_reads_escapes_and_conditional_writes() {
        for body in [
            "x := 1; x = x + 1; use(x)",
            "x, y := 1, 2; x, y = y, x; use(x, y)",
            "x := 1; if ok { x = 2 }; use(x)",
            "x := 1; for ok { x = 2 }; use(x)",
            "x := 1; { x := 2; use(x) }; use(x)",
            "x := 1; p := &x; x = 2; use(p)",
            "x := 1; keep(&x); x = 2; x = 3; use(x)",
            "var (x = 1); var (y = 2); use(x, y)",
            "x := 1; defer func() { use(x) }(); x = 2",
            "x := 0; x = 2; use(x)",
            "x, y := 1, uint(0); y = 2; use(x, y)",
            "global = 1; global = 2",
        ] {
            assert!(lines(body).is_empty(), "{body}");
        }
    }
}
