//! Same-module summaries of direct Go calls, consumed by SA4017.
//! Only scalar parameters, local SSA writes and statically resolved calls
//! participate. A missing summary never establishes absence of side effects.
use super::{
    Ssa, ssa,
    syntax::{ident, signature},
};
use crate::{File, Finding, errcheck::syntax::spans, gocritic::binding};
use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    path::Path,
    rc::Rc,
};

mod imports;
mod summary;
#[cfg(test)]
mod tests;
use imports::Resolver;
use summary::Summary;
type Qualified = HashMap<usize, Rc<Summary>>;

type Files<'a, 's> = &'a [(&'a Path, File<'s>)];
type Index<'s> = HashMap<&'s str, Option<usize>>;

struct Function {
    file: usize,
    params: usize,
    body: usize,
    end: usize,
}

fn declarations<'s>(files: Files<'_, 's>, indexes: &[usize]) -> (Index<'s>, Vec<Function>) {
    let mut names = Index::new();
    let mut functions = Vec::new();
    for &file in indexes {
        let f = &files[file].1;
        let mut i = 0;
        while i < f.tokens.len() {
            if f.text(i) == "func"
                && ident(f.text(i + 1))
                && f.text(i + 2) == "("
                && let Some(sig) = signature(f, i)
                && sig.body > f.pair(sig.params).unwrap() + 1
            {
                names
                    .entry(f.text(i + 1))
                    .and_modify(|id| *id = None)
                    .or_insert(Some(functions.len()));
                functions.push(Function {
                    file,
                    params: sig.params,
                    body: sig.body,
                    end: f.pair(sig.body).unwrap(),
                });
            }
            i = f.pair(i).filter(|&end| end > i).unwrap_or(i) + 1;
        }
    }
    (names, functions)
}

fn qualified(f: &File<'_>, i: usize) -> bool {
    f.text(i + 1) == "."
        && f.text(i + 3) == "("
        && f.text(i + 2).starts_with(char::is_uppercase)
        && ident(f.text(i))
        && f.text(i - 1) != "."
}

pub(crate) fn check(files: Files<'_, '_>, out: &mut [Vec<Finding>]) {
    let mut packages = HashMap::<_, Vec<usize>>::new();
    for (file, (path, f)) in files.iter().enumerate() {
        if path.extension().is_some_and(|e| e == "go") && f.text(0) == "package" {
            packages
                .entry((path.parent(), f.text(1)))
                .or_default()
                .push(file);
        }
    }
    let graphs: Vec<_> = (0..files.len()).map(|_| OnceCell::new()).collect();
    for indexes in packages.values() {
        let (names, functions) = declarations(files, indexes);
        let imports = Resolver::new(files[indexes[0]].0.parent());
        let aliases: Vec<_> = (0..files.len())
            .map(|_| imports::Aliases::default())
            .collect();
        let mut sites = Vec::new();
        for &file in indexes {
            let (path, f) = &files[file];
            let testing = path
                .to_string_lossy()
                .ends_with("_test.go")
                .then(|| f.import("testing", "testing"))
                .flatten();
            let mut i = 1;
            let mut bodies = Vec::new();
            // Bound backwards lexical lookups in generated, very long functions.
            let mut budget = f.tokens.len().saturating_mul(64).max(4096);
            while i < f.tokens.len() {
                while bodies.last().is_some_and(|&(_, close)| i >= close) {
                    bodies.pop();
                }
                if f.text(i) == "func"
                    && let Some(sig) = signature(f, i)
                {
                    let close = f.pair(sig.body).unwrap();
                    if testing.is_some_and(|pkg| {
                        (sig.params + 1..sig.body).any(|p| {
                            f.text(p - 1) == "*"
                                && f.text(p) == pkg
                                && f.text(p + 1) == "."
                                && f.text(p + 2) == "B"
                        })
                    }) {
                        i = close + 1;
                        continue;
                    }
                    bodies.push((sig.body, close));
                    i = sig.body + 1;
                    continue;
                }
                let local = (f.text(i + 1) == "(" && f.text(i - 1) != ".")
                    .then(|| names.get(f.text(i)).copied().flatten())
                    .flatten();
                let external = qualified(f, i);
                if (local.is_some() || external)
                    && let Some(&(open, _)) = bodies.last()
                    && discarded(f, open, i, if external { i + 3 } else { i + 1 })
                    && (!external
                        || aliases[file]
                            .lookup(&imports, f, i)
                            .is_some_and(|s| s.reportable()))
                {
                    let Some(left) = budget.checked_sub(i - open) else {
                        break;
                    };
                    budget = left;
                    if binding(f, f.text(i), i).is_none()
                        && graphs[file].get_or_init(|| ssa(f)).definitions(i).is_none()
                    {
                        if let Some(id) = local {
                            sites.push((file, i, id));
                        } else {
                            out[file].push(finding(f, i, i + 2));
                        }
                    }
                }
                i += 1;
            }
        }
        if sites.is_empty() {
            continue;
        }
        let summaries = solve(
            files,
            &functions,
            &names,
            &graphs,
            sites.iter().map(|s| s.2),
            &imports,
            &aliases,
        );
        for (file, at, id) in sites {
            if summaries[id].as_ref().is_some_and(Summary::reportable) {
                let f = &files[file].1;
                out[file].push(finding(f, at, at));
            }
        }
    }
}

fn finding(f: &File<'_>, at: usize, name: usize) -> Finding {
    f.finding(
        at,
        "SA4017",
        format!(
            "{} doesn't have side effects and its return value is ignored",
            f.text(name)
        ),
    )
}

fn discarded(f: &File<'_>, open: usize, i: usize, args: usize) -> bool {
    let prev = f.text(i - 1);
    let close = f.pair(args).unwrap();
    // A singleton composite literal, e.g. []int{f(n)}, also has braces
    // around a call. Require a statement boundary for ambiguous inner blocks.
    if (prev == "{" && i - 1 != open && f.text(close + 1) == "}")
        || matches!(
            prev,
            "go" | "defer" | "return" | "if" | "for" | "switch" | "range" | "case"
        )
    {
        return false;
    }
    (matches!(prev, "{" | ";")
        || f.tokens[i - 1].line < f.tokens[i].line
            && (ident(prev)
                || matches!(prev, ")" | "]" | "}" | "++" | "--")
                || prev.ends_with(['\'', '"', '`'])
                || prev.starts_with(|c: char| c.is_ascii_digit())))
        && (matches!(f.text(close + 1), ";" | "}" | "")
            || f.tokens[close + 1].line > f.tokens[close].line)
}

// Only expand callees reachable from discarded calls. Each body is evaluated
// once, after all callees. Unresolved cycles never enter the ready queue.
fn solve<'s>(
    files: Files<'_, 's>,
    functions: &[Function],
    names: &Index<'s>,
    graphs: &[OnceCell<Ssa>],
    roots: impl Iterator<Item = usize>,
    imports: &Resolver,
    aliases: &[imports::Aliases<'s>],
) -> Vec<Option<Summary>> {
    let mut callers = vec![Vec::new(); functions.len()];
    let mut remaining = vec![None; functions.len()];
    let mut ready = Vec::new();
    let mut pending: Vec<_> = roots.collect();
    let mut external = vec![Qualified::new(); files.len()];
    while let Some(id) = pending.pop() {
        if remaining[id].is_some() {
            continue;
        }
        let fun = &functions[id];
        let f = &files[fun.file].1;
        let mut deps = HashSet::new();
        for i in fun.body + 1..fun.end {
            if qualified(f, i)
                && let Some(summary) = aliases[fun.file].lookup(imports, f, i)
            {
                external[fun.file].insert(i, summary);
            }
            if f.text(i + 1) == "("
                && f.text(i - 1) != "."
                && let Some(&Some(to)) = names.get(f.text(i))
                && deps.insert(to)
            {
                pending.push(to);
                callers[to].push(id);
            }
        }
        remaining[id] = Some(deps.len());
        if deps.is_empty() {
            ready.push(id);
        }
    }
    let mut summaries: Vec<_> = (0..functions.len()).map(|_| None).collect();
    while let Some(id) = ready.pop() {
        let fun = &functions[id];
        let f = &files[fun.file].1;
        summaries[id] = summary::infer(f, fun, names, &summaries, &external[fun.file], || {
            graphs[fun.file].get_or_init(|| ssa(f))
        });
        for &parent in &callers[id] {
            let left = remaining[parent].as_mut().unwrap();
            *left -= 1;
            if *left == 0 {
                ready.push(parent);
            }
        }
    }
    summaries
}
