//! Local value-use checks. Track writes and reads within a function. Where
//! an address escapes or a closure observes a value, skip unused-value advice.
use super::{ident, seq};
use crate::{File, Finding};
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

pub(super) fn check(f: &File<'_>, out: &mut Vec<Finding>) {
    let fmt = f.import("fmt", "fmt");
    for (i, t) in f.tokens.iter().enumerate() {
        if t.text == "func"
            && !f.text(i + 1).starts_with("Example")
            && let Some((args, result, open)) = function(f, i)
        {
            analyze(f, args, result, open, out);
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
    block: usize,
    depth: usize,
}

fn analyze(f: &File<'_>, args: usize, result: usize, open: usize, out: &mut Vec<Finding>) {
    let end = f.pair(open).unwrap();
    let mut locals = HashSet::new();
    let mut escaped = HashSet::new();
    let mut uses: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut writes = vec![];
    let mut blocks = vec![open];
    let mut loops = vec![];
    let results: HashSet<_> = (result..open).map(|j| f.text(j)).collect();
    let mut i = open + 1;
    let mut declarations = HashSet::new();
    while i < end {
        let t = f.text(i);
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
        if t == "{" {
            blocks.push(i);
        }
        if t == "}" && blocks.len() > 1 {
            blocks.pop();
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
                escaped.insert(t);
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
                    block: *blocks.last().unwrap(),
                    depth: blocks.len(),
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
            if !results.contains(name)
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
        if !multi
            && !(rhs..w.end).any(|j| f.text(j) == "(")
            && !(rhs + 1 == w.end && ident(f.text(rhs)))
        {
            continue;
        }
        if multi && !(rhs..w.end).any(|j| matches!(f.text(j), "(" | "[")) {
            continue;
        }
        let later = &reads[reads.partition_point(|&j| j < w.end)..];
        let mut dead = false;
        if let Some(&next) = later.first() {
            if let Some(other) = sites.get(&next) {
                let overwritten = (other.op + 1..other.end).all(|j| f.text(j) != name);
                let unconditional =
                    other.block == w.block || other.depth < w.depth && other.block < w.block;
                let branch_only = other.depth > w.depth
                    && f.text(other.op) == "="
                    && later.iter().all(|&j| {
                        j < f.pair(other.block).unwrap()
                            || j >= f.pair(w.block).unwrap() && f.text(w.op) == ":="
                    });
                let cases = (w.end..other.at)
                    .any(|n| matches!(f.text(n), "case" | "default" | "break" | "continue"));
                let new_scope = other.op == other.at + 1 && f.text(other.op) == ":="
                    || matches!(f.text(other.at - 1), "if" | "for" | "switch");
                dead = overwritten && !cases && !new_scope && (unconditional || branch_only);
                if !dead
                    && !cases
                    && f.text(w.op) == "="
                    && other.block != w.block
                    && other.depth <= w.depth
                {
                    // A later unconditional assignment outside both branches kills the value.
                    dead = later.iter().map_while(|n| sites.get(n)).any(|n| {
                        n.depth < w.depth
                            && n.block < w.block
                            && !(w.end..n.at)
                                .any(|k| matches!(f.text(k), "case" | "default" | "break"))
                            && (n.op + 1..n.end).all(|k| f.text(k) != name)
                    });
                }
                if !dead
                    && f.text(w.op) == "="
                    && other.block != w.block
                    && !cases
                    && w.depth > other.depth
                    && let Some(&third) = later.get(1).and_then(|n| sites.get(n))
                    && seq(f, third.block.saturating_sub(2), &["}", "else", "{"])
                    && f.pair(other.block) == third.block.checked_sub(2)
                    && later
                        .iter()
                        .skip(2)
                        .all(|&j| j > f.pair(third.block).unwrap())
                {
                    dead = true;
                }
            } else if let Some(&(_, block, close)) = loops.iter().find(|&&(start, block, _)| {
                w.end == start
                    && next < block
                    && (start..next).filter(|&j| f.text(j) == ";").count() == 2
            }) && let Some(&following) = later.iter().find(|&&j| j > block)
            {
                // A for-post expression runs after the first execution of the body.
                dead = following < close
                    && later.iter().filter(|&&j| j > block && j < close).any(|n| {
                        sites.get(n).is_some_and(|next| {
                            next.block == block
                                && f.text(next.op) == "="
                                && (next.op + 1..next.end).all(|k| f.text(k) != name)
                        })
                    })
                    && !(block..following).any(|j| f.text(j) == "continue");
            }
        } else if f.text(w.op) == "="
            && reads.len() > 1
            && !results.contains(name)
            && !reads.iter().any(|&j| f.text(j + 1) == ".")
            && (rhs..w.end).any(|j| f.text(j) == "(")
        {
            dead = !loops.iter().any(|&(start, _, close)| {
                start < w.at
                    && w.at < close
                    && reads
                        .iter()
                        .any(|&j| j >= start && j < w.end && !sites.contains_key(&j))
            });
        }
        if loops.iter().any(|&(start, block, close)| {
            block < w.at
                && w.at < close
                && reads
                    .iter()
                    .any(|&j| j > start && j < block && !sites.contains_key(&j))
        }) {
            dead = false;
        }
        if dead {
            if rhs + 1 == w.end && ident(f.text(rhs)) {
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
        if w.op > w.at + 1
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
    let mut param = args + 1;
    while param < result - 1 {
        let n = param;
        while param < result - 1 && f.text(param) != "," {
            param = f.pair(param).unwrap_or(param) + 1;
        }
        param += 1;
        let param = n;
        let name = f.text(param);
        if !ident(name)
            || !matches!(f.text(param - 1), "(" | ",")
            || !ident(f.text(param + 1))
            || escaped.contains(name)
        {
            continue;
        }
        if let Some(w) = uses
            .get(name)
            .and_then(|u| u.first())
            .and_then(|j| sites.get(j))
            && w.block == open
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
