//! Local value-use checks. Track writes and reads within a function. Where
//! an address escapes or a closure observes a value, skip unused-value advice.
use super::{ident, seq};
use crate::errcheck::syntax::{default_literal, specs};
use crate::ineffassign::{Ssa, parameters, ssa};
use crate::{File, Finding};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

fn redundant_type(f: &File<'_>, position: usize) -> Finding {
    let kind = f.text(position);
    f.finding(
        position,
        "QF1011",
        format!(
            "could omit type {kind} from declaration; it will be inferred from the right-hand side"
        ),
    )
}

pub(super) fn check_package(files: &[(&std::path::Path, File<'_>)], out: &mut [Vec<Finding>]) {
    let mut results = HashMap::new();
    for (_, f) in files {
        for (i, t) in f.tokens.iter().enumerate() {
            if t.text == "func" && ident(f.text(i + 1)) && f.text(i + 2) == "(" {
                let ret = f.pair(i + 2).unwrap() + 1;
                if ident(f.text(ret)) && f.text(ret + 1) == "{" {
                    results.insert((f.text(1), f.text(i + 1)), f.text(ret));
                }
            }
        }
    }
    for ((path, f), out) in files.iter().zip(out) {
        if !path.extension().is_some_and(|s| s == "go") {
            continue;
        }
        let mut depth = 0usize;
        for (i, t) in f.tokens.iter().enumerate() {
            match t.text {
                "{" => depth += 1,
                "}" => depth -= 1,
                "var"
                    if depth > 0
                        && f.text(i + 3) == "="
                        && f.text(i + 5) == "("
                        && results.get(&(f.text(1), f.text(i + 4))) == Some(&f.text(i + 2))
                        && !super::shadowed(f, i + 4) =>
                {
                    out.push(redundant_type(f, i + 2));
                }
                _ => {}
            }
        }
    }
}

fn body(f: &File<'_>, mut i: usize) -> Option<usize> {
    while i < f.tokens.len() {
        match f.text(i) {
            "{" => return Some(i),
            "(" | "[" => i = f.pair(i)?,
            "}" | ")" | "]" | ";" | "=" | ":=" | "return" => return None,
            "interface" | "struct" if f.text(i + 1) == "{" => i = f.pair(i + 1)?,
            _ => {}
        }
        i += 1;
    }
    None
}

fn function(f: &File<'_>, i: usize) -> Option<(usize, usize, usize)> {
    let mut args = i + 1;
    if f.text(args) == "(" {
        let next = f.pair(args)? + 1;
        if ident(f.text(next)) && f.text(next + 1) == "(" {
            args = next;
        }
    }
    if ident(f.text(args)) {
        args += 1;
    }
    if f.text(args) == "[" {
        args = f.pair(args)? + 1;
    }
    if f.text(args) != "(" {
        return None;
    }
    let result = f.pair(args)? + 1;
    let mut p = result;
    if f.text(p) == "map" {
        p += 1;
    }
    if f.text(p) == "(" {
        p = f.pair(p)? + 1;
    } else {
        if f.text(p) == "*" {
            p += 1;
        }
        while f.text(p) == "[" {
            p = f.pair(p)? + 1;
        }
        if ident(f.text(p)) && !matches!(f.text(p), "interface" | "struct" | "func") {
            p += 1;
            if f.text(p) == "." {
                p += 2;
            }
            if f.text(p) == "[" {
                p = f.pair(p)? + 1;
            }
        } else if matches!(f.text(p), "interface" | "struct") && f.text(p + 1) == "{" {
            p = f.pair(p + 1)? + 1;
        }
    }
    (f.text(p) == "{").then_some((args, result, p))
}

// A const spec may inherit its initializer (notably in an iota block).
// Package constants are visible throughout the file, local ones only in
// the remainder of their block. A tracked local definition takes priority.
fn constants<'a>(f: &File<'a>) -> HashMap<&'a str, Vec<std::ops::Range<usize>>> {
    let mut names = HashMap::<_, Vec<_>>::new();
    let mut blocks = Vec::new();
    for (i, token) in f.tokens.iter().enumerate() {
        match token.text {
            "{" => blocks.push(f.pair(i).unwrap()),
            "}" => {
                blocks.pop();
            }
            "const" => {
                for mut at in specs(f, i + 1) {
                    while ident(f.text(at)) {
                        let scope = blocks.last().map_or(0..f.tokens.len(), |&end| at..end);
                        names.entry(f.text(at)).or_default().push(scope);
                        if f.text(at + 1) != "," {
                            break;
                        }
                        at += 2;
                    }
                }
            }
            _ => {}
        }
    }
    names
}

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>) {
    let graph = OnceCell::new();
    let values = || graph.get_or_init(|| ssa(f));
    let names = OnceCell::new();
    let constant = |at| {
        names
            .get_or_init(|| constants(f))
            .get(f.text(at))
            .is_some_and(|scopes| scopes.iter().any(|scope| scope.contains(&at)))
    };
    let fmt = f.import("fmt", "fmt");
    for (i, t) in f.tokens.iter().enumerate() {
        if t.text == "func"
            && !f.text(i + 1).starts_with("Example")
            && let Some((args, result, open)) = function(f, i)
        {
            analyze(f, args, result, open, &values, &constant, out);
        }
        if Some(t.text) == fmt
            && f.text(i + 1) == "."
            && matches!(
                f.text(i + 2),
                "Fprint" | "Fprintln" | "Print" | "Println" | "Sprint" | "Sprintln"
            )
            && f.text(i + 3) == "("
        {
            let end = f.pair(i + 3).unwrap();
            let mut n = i + 4;
            let mut writer = f.text(i + 2).starts_with('F');
            while n < end {
                if !writer
                    && ident(f.text(n))
                    && matches!(f.text(n + 1), "," | ")")
                    && (0..i)
                        .rev()
                        .take_while(|&k| f.text(k) != "func")
                        .any(|k| seq(f, k, &[f.text(n), "[", "]", "byte"]))
                {
                    out.push(f.finding(n, "QF1010", "could convert argument to string"));
                }
                writer = false;
                while n < end && f.text(n) != "," {
                    n = f.pair(n).unwrap_or(n) + 1;
                }
                n += 1;
            }
        }
    }
}

fn statement_end(f: &File<'_>, mut i: usize, limit: usize) -> usize {
    while i < limit && !matches!(f.text(i), ";" | "}" | "{") {
        i = f.pair(i).filter(|end| *end > i).unwrap_or(i) + 1;
        if i < limit
            && f.tokens[i - 1].line < f.tokens[i].line
            && !matches!(f.text(i - 1), "," | "." | "+" | "-" | "=" | ":=")
        {
            break;
        }
    }
    i
}

struct Write {
    at: usize,
    var: usize,
    op: usize,
    end: usize,
    nested: bool,
}

// The memory version of **p is attached to the outermost star.
fn copied_binding(f: &File<'_>, start: usize, end: usize) -> bool {
    start < end && ident(f.text(end - 1)) && (start..end - 1).all(|i| f.text(i) == "*")
}

// A field selection keeps the containing struct in memory in Staticcheck's IR.
// The pointer itself can still have independent SSA versions.
fn selects_field(f: &File<'_>, reads: &[usize]) -> bool {
    reads
        .iter()
        .any(|&at| f.text(at + 1) == "." && ident(f.text(at + 2)) && f.text(at + 3) != "(")
}

fn pointer_result(f: &File<'_>, w: &Write) -> bool {
    let rhs = w.op + 1;
    if f.text(rhs) == "&" || f.text(rhs) == "new" {
        return true;
    }
    if !ident(f.text(rhs)) || f.text(rhs + 1) != "(" {
        return false;
    }
    let slot = (w.at..w.var).filter(|&i| f.text(i) == ",").count();
    let Some(i) =
        (0..f.tokens.len()).find(|&i| f.text(i) == "func" && f.text(i + 1) == f.text(rhs))
    else {
        return false;
    };
    crate::errcheck::syntax::Source::new(f, f.text(1))
        .function(i)
        .and_then(|sig| sig.results.get(slot).map(|ty| ty.starts_with('*')))
        .unwrap_or(false)
}

fn analyze<'a>(
    f: &File<'_>,
    args: usize,
    result: usize,
    open: usize,
    values: &impl Fn() -> &'a Ssa,
    constant: &impl Fn(usize) -> bool,
    out: &mut Vec<Finding>,
) {
    let end = f.pair(open).unwrap();
    let params = parameters(f, args);
    let mut locals: HashSet<_> = params.iter().map(|&p| f.text(p)).collect();
    let mut escaped = HashSet::new();
    let mut addressed = HashSet::new();
    let mut uses: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut writes = vec![];
    let mut loops = vec![];
    let results: HashSet<_> = (result..open).map(|j| f.text(j)).collect();
    let mut i = open + 1;
    let mut declarations = HashSet::new();
    let mut depth = 0usize;
    while i < end {
        let t = f.text(i);
        match t {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            _ => {}
        }
        if t == "defer" {
            escaped.extend(results.iter().copied());
        }
        if t == "func"
            && let Some((_, _, body)) = function(f, i)
        {
            let close = f.pair(body).unwrap();
            for n in body + 1..close {
                if ident(f.text(n)) {
                    escaped.insert(f.text(n));
                }
            }
            i = close + 1;
            continue;
        }
        if t == "for"
            && let Some(block) = body(f, i + 1).or_else(|| {
                (i + 1..end)
                    .take_while(|&n| !matches!(f.text(n), "}"))
                    .find(|&n| f.text(n) == "{")
            })
        {
            loops.push((i, block, f.pair(block).unwrap()));
        }
        if t == "var" {
            if ident(f.text(i + 1)) && ident(f.text(i + 2)) && f.text(i + 3) == "=" {
                let kind = f.text(i + 2);
                let value = i + 4;
                let stop = statement_end(f, value, end);
                let num = value + usize::from(matches!(f.text(value), "-" | "+"));
                let inferred = match kind {
                    "int" => {
                        stop == num + 1 && f.text(num).starts_with(|c: char| c.is_ascii_digit())
                    }
                    "string" => stop == value + 1 && f.text(value).starts_with(['"', '`']),
                    "bool" => {
                        matches!(f.text(value), "true" | "false")
                            || (value..stop).any(|n| {
                                matches!(
                                    f.text(n),
                                    "==" | "!=" | "<=" | ">=" | "<" | ">" | "&&" | "||"
                                )
                            })
                    }
                    _ => seq(f, value, &[kind, "{"]),
                };
                if inferred {
                    out.push(redundant_type(f, i + 2));
                }
            }
            let mut n = i + 1;
            while ident(f.text(n)) {
                locals.insert(f.text(n));
                declarations.insert(n);
                if f.text(n + 1) != "," {
                    break;
                }
                n += 2;
            }
        }
        if ident(t) && f.text(i - 1) != "." {
            uses.entry(t).or_default().push(i);
            if f.text(i - 1) == "&" {
                addressed.insert(t);
            }
        }
        if matches!(t, ":=" | "=") && ident(f.text(i - 1)) {
            let mut at = i - 1;
            let mut vars = vec![];
            loop {
                let var = at;
                while at >= 2 && f.text(at - 1) == "." {
                    at -= 2;
                }
                if at == var
                    && f.text(var) != "_"
                    && (at == 0 || !matches!(f.text(at - 1), "*" | "var" | "const"))
                {
                    if t == ":=" {
                        locals.insert(f.text(var));
                    }
                    if locals.contains(f.text(var)) {
                        vars.push(var);
                    }
                }
                if at < 2 || f.text(at - 1) != "," || !ident(f.text(at - 2)) {
                    break;
                }
                at -= 2;
            }
            let stop = statement_end(f, i + 1, end);
            for var in vars {
                writes.push(Write {
                    at,
                    var,
                    op: i,
                    end: stop,
                    nested: depth != 0,
                });
            }
        }
        i += 1;
    }
    let sites: HashMap<_, _> = writes.iter().map(|w| (w.var, w)).collect();
    let mut discarded = HashSet::new();
    for &(start, block, close) in &loops {
        let mut j = block + 1;
        let mut branch = false;
        let mut exit = None;
        while j < close {
            match f.text(j) {
                "switch" | "select" => {
                    branch = true;
                    if let Some(s) = body(f, j + 1) {
                        let mut k = s + 1;
                        while k < f.pair(s).unwrap() {
                            if f.text(k) == "break"
                                && matches!(f.text(k + 1), "case" | "default" | "}")
                            {
                                out.push(f.finding(k,"SA4011","ineffective break statement. Did you mean to break out of the outer loop?"));
                            }
                            k = f.pair(k).unwrap_or(k) + 1;
                        }
                    }
                }
                "if" | "for" => branch = true,
                "return" | "break" if branch => exit = Some(j),
                _ => {}
            }
            j = f.pair(j).unwrap_or(j) + 1;
        }
        if let Some(n) = exit
            && !(start..close).any(|k| matches!(f.text(k), "continue" | "goto" | "range"))
        {
            out.push(f.finding(
                n,
                "SA4004",
                "the surrounding loop is unconditionally terminated",
            ));
        }
        if seq(f, start + 2, &[","]) && seq(f, start + 4, &[":=", "range"])
            || seq(f, start + 2, &[":=", "range"])
        {
            let name = f.text(start + 1);
            if let Some(n) = uses
                .get(name)
                .and_then(|v| v.iter().rev().find(|&&n| block < n && n < close))
                && matches!(f.text(n + 1), "++" | "--")
                && !(block..close).any(|k| seq(f, k, &["&", name]) || f.text(k) == "func")
            {
                out.push(f.finding(*n, "SA4006", format!("this value of {name} is never used")));
            }
        }
    }
    // Assigning one local to another doesn't create a new IR value. When
    // testing a dead copy, count other consumers of the same SSA definition,
    // not reads of an earlier (or later) value that shares its spelling.
    let consumed = OnceCell::new();
    let mut discarded_loads = HashSet::new();
    for w in &writes {
        let name = f.text(w.var);
        let rhs = w.op + 1;
        if escaped.contains(name)
            || matches!(f.text(rhs), "range" | "nil" | "true" | "false" | "func")
            || rhs >= w.end
        {
            continue;
        }
        let reads = &uses[name];
        if f.text(rhs) == "append" && f.text(rhs + 2) == name {
            if !addressed.contains(name)
                && !results.contains(name)
                && reads.iter().all(|&j| {
                    sites.contains_key(&j)
                        || j >= 4 && seq(f, j - 4, &[name, "=", "append", "("])
                        || declarations.contains(&j)
                })
                && reads.iter().all(|&j| j <= w.var || !sites.contains_key(&j))
            {
                out.push(f.finding(
                    rhs,
                    "SA4010",
                    "this result of append is never used, except maybe in other appends",
                ));
            }
            continue;
        }
        let multi = w.op > w.at + 1;
        let copy = copied_binding(f, rhs, w.end);
        let load = copy && f.text(rhs) == "*";
        if !multi && !copy && !(rhs..w.end).any(|j| f.text(j) == "(") {
            continue;
        }
        if multi && !(rhs..w.end).any(|j| matches!(f.text(j), "(" | "[")) {
            continue;
        }
        if values().used(w.var) == Some(false) {
            if selects_field(f, reads)
                && !reads
                    .iter()
                    .any(|at| declarations.contains(at) && f.text(at + 1) == "*")
                && !pointer_result(f, w)
            {
                continue;
            }
            if !multi
                && matches!(f.text(rhs), "[" | "map" | "chan")
                && w.end >= rhs + 4
                && seq(f, w.end - 3, &["(", "nil", ")"])
                && !(rhs..w.end - 3).any(|j| f.text(j) == "(")
            {
                // A typed nil such as []byte(nil) is an IR constant.
                continue;
            }
            if copy {
                let defs = values().definitions(rhs);
                if defs.is_none() && !load && constant(rhs) {
                    continue;
                }
                if let Some([def]) = defs {
                    // A resolved load of a literal is a constant in Staticcheck's IR.
                    if load
                        && let Some(origin) = sites.get(def)
                        && (default_literal(f, origin.op + 1, origin.end).is_some()
                            || origin.op + 2 == origin.end && constant(origin.op + 1))
                    {
                        continue;
                    }
                    let live = consumed.get_or_init(|| {
                        let mut live = HashSet::new();
                        for read in open + 1..end {
                            let Some(origins) = values().definitions(read) else {
                                continue;
                            };
                            if read >= 2
                                && let Some(copy) = sites.get(&(read - 2))
                                && copy.at == copy.var
                                && copied_binding(f, read, copy.end)
                                && values().used(copy.var) == Some(false)
                            {
                                continue;
                            }
                            live.extend(origins.iter().copied());
                        }
                        live
                    });
                    if live.contains(def) {
                        continue;
                    }
                    if load {
                        discarded_loads.insert(*def);
                    }
                }
                discarded.insert(rhs);
            }
            out.push(f.finding(
                w.at,
                "SA4006",
                format!("this value of {name} is never used"),
            ));
        }
    }
    for w in &writes {
        let name = f.text(w.var);
        if discarded_loads.contains(&w.var)
            || w.op > w.at + 1
                && f.text(w.op) == ":="
                && uses[name].len() == 2
                && discarded.contains(&uses[name][1])
        {
            out.push(f.finding(
                w.at,
                "SA4006",
                format!("this value of {name} is never used"),
            ));
        }
    }
    for param in params {
        let name = f.text(param);
        if !escaped.contains(name)
            && let Some(w) = uses
                .get(name)
                .and_then(|u| u.first())
                .and_then(|j| sites.get(j))
            && values().used(param) == Some(false)
            && (f.text(param+1) == "*" || !selects_field(f, &uses[name]))
            // A short declaration may reuse a parameter only in the
            // function body's own block, never in an inner block.
            && (f.text(w.op) != ":=" || !w.nested && w.op != w.at + 1)
            && (w.op + 1..w.end).all(|j| f.text(j) != name)
            && !matches!(f.text(w.at - 1), "if" | "for" | "switch")
        {
            out.push(f.finding(
                param,
                "SA4009",
                format!("argument {name} is overwritten before first use"),
            ));
            out.push(f.finding(
                w.at,
                "SA4009(related information)",
                format!("assignment to {name}"),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_and_copies_of_observed_values_are_not_dead_instructions() {
        let f = File::parse(
            r#"package p
const (
    waiting = iota
    complete
)
func f() {
    data := []byte(nil)
    data = read()
    use(data)
    state := waiting
    use(state)
    state = complete
    now := clock()
    use(now)
    state = now
    now = clock()
    state = now
    data = (load)(nil)
}"#,
        )
        .unwrap();
        let mut out = vec![];
        check(&f, &mut out);
        assert_eq!(
            out.iter().map(|d| (d.line, d.code)).collect::<Vec<_>>(),
            [(17, "SA4006"), (18, "SA4006")]
        );
    }

    #[test]
    fn short_declarations_in_nested_blocks_shadow_parameters() {
        let src = r#"package p
func visit(err error, ok bool) {
    if ok {
        item, err := read()
        use(item, err)
    }
}
func update(err error, ok bool) {
    if ok {
        err = save()
        use(err)
    }
}"#;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        assert_eq!(
            out.iter().map(|d| (d.line, d.code)).collect::<Vec<_>>(),
            [(8, "SA4009"), (10, "SA4009(related information)")]
        );
    }
    #[test]
    fn type_omission_follows_package_declarations() {
        use std::path::Path;
        let f = File::parse("package p\nfunc Make() T { return T{} }").unwrap();
        let use_it=File::parse("package p\nvar Global T = Make()\nfunc run(){ var _ T = Make(); var _ Other = Make() }").unwrap();
        let mut out = [vec![], vec![]];
        check_package(
            &[(Path::new("make.go"), f), (Path::new("use.go"), use_it)],
            &mut out,
        );
        assert_eq!(out[1].len(), 1);
        assert_eq!((out[1][0].code, out[1][0].line), ("QF1011", 3));
    }
    #[test]
    fn a_join_consumes_only_reachable_values() {
        let f = File::parse(
            r#"package p
func both(b bool) int {
 x := read()
 if b { x = read() } else { x = read() }
 return x
}
func one(b bool) int {
 x := read()
 if b { x = read() }
 return x
}
func loop(n int) int {
 x := read()
 for i:=0; i<n; i++ {x=read()}
 return x
}"#,
        )
        .unwrap();
        let mut out = vec![];
        check(&f, &mut out);
        assert_eq!(
            out.iter().map(|d| (d.line, d.code)).collect::<Vec<_>>(),
            [(3, "SA4006")]
        );
    }

    #[test]
    fn branch_assignments_and_consumed_appends_are_live() {
        let src = r#"package p
func collect(flag int) []string {
 var s string
 switch flag {
 case 0: s = first()
 case 1: s = second()
 default: s = third()
 }
 var out []string
 out = append(out, s)
 return append(out, "end")
}"#;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn report_the_overwritten_parameter_and_assignment_separately() {
        let src = "package p\nfunc work(err error) {\n item, err := read()\n use(item, err)\n}";
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        assert_eq!(
            out.iter().map(|d| (d.line, d.code)).collect::<Vec<_>>(),
            [(2, "SA4009"), (3, "SA4009(related information)")]
        );
    }
    #[test]
    fn dead_results_after_calls_branches_and_loop_posts() {
        let src = r#"package p
func work() {
 x, err := read()
 y, err := next(x)
 if err != nil { return }
 n := count()
 for ok := true; ok; ok = n > 1 { n = count() }
 if y != 0 { x, err = read() }
 use(x)
 err = save(y)
}"#;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        let mut lines = out
            .iter()
            .filter(|d| d.code == "SA4006")
            .map(|d| d.line)
            .collect::<Vec<_>>();
        lines.sort();
        assert_eq!(lines, [3, 6, 8, 10]);
    }

    #[test]
    fn a_local_copy_of_an_escaped_value_can_still_be_overwritten() {
        let src = r#"package p
func f(use func(*int)) int {
 x := amount()
 p := &x
 a := *p
 a = amount()
 use(p)
 b := *p
 b = amount()
 return a + b
}"#;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        assert_eq!(out.iter().map(|d| d.line).collect::<Vec<_>>(), [5, 8]);
    }

    #[test]
    fn loading_a_known_constant_or_an_already_consumed_value_is_not_a_dead_store() {
        for (init, use_value) in [("4", ""), ("amount()", "println(x)")] {
            let src = format!(
                "package p\nfunc f() int {{x:={init};p:=&x;a:=*p;a=amount();{use_value};return a}}"
            );
            let mut out = vec![];
            check(&File::parse(&src).unwrap(), &mut out);
            assert!(out.is_empty(), "{out:?}");
        }
    }

    #[test]
    fn skip_branch_reads_implicit_returns_and_escaped_locals() {
        let src = r#"package p
func work(ok bool) (err error) {
 x, err := read()
 if ok { x = next() }
 use(x)
 y := count()
 defer func(){ use(y) }()
 y = count()
 err = save()
 return
}"#;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        assert!(out.is_empty(), "{out:?}");
    }
}
