use super::{Flow, HashMap, HashSet};

/// A local version is either a single defining token or a flattened phi.
/// Only reads that reach a block entry can require a phi.
#[derive(Clone, Copy)]
enum Value {
    Definition(usize),
    Phi(usize),
}

#[derive(Default)]
pub(crate) struct Ssa {
    reads: HashMap<usize, Value>,
    phis: Vec<Box<[usize]>>,
    used: HashMap<usize, bool>,
}

pub(super) enum Op {
    Read(Option<usize>), // None for implicit consumption by a bare return
    Write(usize),
}

#[derive(Default)]
pub(super) struct Trace(pub(super) Vec<(usize, usize, Op)>);

impl Trace {
    pub fn new(parameters: impl Iterator<Item = usize>) -> Self {
        Self(parameters.map(|id| (0, id, Op::Write(id))).collect())
    }
    pub fn read(&mut self, block: usize, var: usize, at: Option<usize>) {
        self.0.push((block, var, Op::Read(at)));
    }
    pub fn write(&mut self, block: usize, var: usize, at: usize) {
        self.0.push((block, var, Op::Write(at)));
    }
}

impl Ssa {
    /// Definitions reaching a read, sorted by source token. For a compound
    /// assignment this is the value before the write. A pure LHS has no read.
    /// Query the star in `*p` or field name in `p.F` for memory versions;
    /// the identifier `p` itself still refers to the pointer binding.
    pub(crate) fn definitions(&self, use_token: usize) -> Option<&[usize]> {
        Some(match self.reads.get(&use_token)? {
            Value::Definition(at) => std::slice::from_ref(at),
            Value::Phi(id) => &self.phis[*id],
        })
    }

    /// None for untracked, unreachable, escaping or unresolved definitions.
    pub(crate) fn used(&self, lhs: usize) -> Option<bool> {
        self.used.get(&lhs).copied()
    }

    pub(super) fn extend(
        &mut self,
        trace: &Trace,
        flow: &Flow,
        escaped: &HashSet<usize>,
        mut unknown: HashSet<usize>,
    ) {
        let (reachable, incoming) = flow.incoming();
        let mut last = HashMap::new();
        let mut entries = Vec::new();
        // A read before the first write in its block needs the *final* writes
        // of predecessor blocks, including those not yet visited in a loop.
        for &(block, var, ref op) in &trace.0 {
            if !reachable[block] || escaped.contains(&var) {
                continue;
            }
            match *op {
                Op::Write(at) => {
                    last.insert((block, var), at);
                    self.used.insert(at, false);
                }
                Op::Read(at) => {
                    if let Some(&lhs) = last.get(&(block, var)) {
                        self.used.insert(lhs, true);
                        if let Some(at) = at {
                            self.reads.insert(at, Value::Definition(lhs));
                        }
                    } else {
                        entries.push((block, var, at));
                    }
                }
            }
        }
        let mut solver = Solver {
            marked: vec![0; incoming.len()],
            budget: ((trace.0.len() + incoming.len()) * 64).clamp(8192, 1_000_000),
            incoming,
            last,
            cache: HashMap::new(),
        };
        for (block, var, at) in entries {
            let Some(value) = solver.resolve(block, var, self) else {
                unknown.insert(var);
                continue;
            };
            if let Some(at) = at {
                self.reads.insert(at, value);
            }
        }
        // Never infer a dead store just because one of its reads was too
        // expensive to resolve or lacked a known definition along a path.
        if !unknown.is_empty() {
            for (_, var, op) in &trace.0 {
                if let Op::Write(lhs) = op
                    && unknown.contains(var)
                    && self.used.get(lhs) == Some(&false)
                {
                    self.used.remove(lhs);
                }
            }
        }
    }
}

struct Solver {
    incoming: Vec<Vec<usize>>,
    last: HashMap<(usize, usize), usize>,
    cache: HashMap<(usize, usize), Option<Value>>,
    marked: Vec<usize>,
    budget: usize,
}

impl Solver {
    fn resolve(&mut self, block: usize, var: usize, ssa: &mut Ssa) -> Option<Value> {
        if let Some(&value) = self.cache.get(&(block, var)) {
            return value;
        }
        let result = self.inputs(block, var, &ssa.phis).map(|defs| {
            for &lhs in &defs {
                ssa.used.insert(lhs, true);
            }
            if defs.len() == 1 {
                Value::Definition(defs[0])
            } else {
                ssa.phis.push(defs.into_boxed_slice());
                Value::Phi(ssa.phis.len() - 1)
            }
        });
        self.cache.insert((block, var), result);
        result
    }

    // Entry(b, v) = phi(LastWrite(p, v) or Entry(p, v) for p in pred(b)).
    // Walking this equation backwards finds the least fixed point, even for
    // cycles without a write. Cache completed roots only, never a partial phi.
    fn inputs(&mut self, block: usize, var: usize, phis: &[Box<[usize]>]) -> Option<Vec<usize>> {
        let epoch = self.cache.len() + 1;
        let mut stack = vec![block];
        let mut defs = HashSet::new();
        while let Some(b) = stack.pop() {
            if std::mem::replace(&mut self.marked[b], epoch) == epoch {
                continue;
            }
            if self.incoming[b].is_empty() {
                return None;
            }
            self.budget = self.budget.checked_sub(self.incoming[b].len())?;
            for &pred in &self.incoming[b] {
                if let Some(&lhs) = self.last.get(&(pred, var)) {
                    defs.insert(lhs);
                } else if let Some(&cached) = self.cache.get(&(pred, var)) {
                    match cached? {
                        Value::Definition(lhs) => {
                            defs.insert(lhs);
                        }
                        Value::Phi(i) => {
                            self.budget = self.budget.checked_sub(phis[i].len())?;
                            defs.extend(phis[i].iter().copied());
                        }
                    }
                } else {
                    stack.push(pred);
                }
                if defs.len() > 1024 {
                    return None;
                }
            }
        }
        let mut defs: Vec<_> = defs.into_iter().collect();
        defs.sort_unstable();
        (!defs.is_empty()).then_some(defs)
    }
}

#[cfg(test)]
mod tests {
    use crate::{File, ineffassign::ssa};

    fn tokens(f: &File<'_>, name: &str) -> Vec<usize> {
        (0..f.tokens.len()).filter(|&i| f.text(i) == name).collect()
    }

    #[test]
    fn only_reachable_writes_at_a_join_consume_their_versions() {
        let f = File::parse(
            r#"package p
func pick(x int, a, b bool) int {
    if a { x = 1 } else if b { x = 2; return 0 } else { x = 3 }
    if b { x = 4 }
    return x
    x = 5
    return x
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        assert_eq!(s.definitions(x[5]), Some(&[x[1], x[3], x[4]][..]));
        for (i, value) in [false, true, false, true, true].into_iter().enumerate() {
            assert_eq!(s.used(x[i]), Some(value));
        }
        assert_eq!(s.used(x[6]), None);
        assert_eq!(s.definitions(x[7]), None);
        assert_eq!(s.definitions(x[1]), None);
        assert_eq!(s.used(x[5]), None);
    }

    #[test]
    fn range_bindings_and_inner_declarations_shadow_after_the_rhs() {
        let f = File::parse(
            r#"package p
func sum(x int, xs []int) int {
    if x := x + 1; x > 0 { use(x) }
    for _, x := range xs { use(x) }
    return x
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        for (read, write) in [(2, 0), (3, 1), (4, 1), (6, 5), (7, 0)] {
            assert_eq!(s.definitions(x[read]), Some(&[x[write]][..]));
        }
    }

    #[test]
    fn parallel_assignments_evaluate_operands_before_committing() {
        let f = File::parse(
            r#"package p
func swap(xs []int) int {
    x, y := 0, 1
    x, y = y, x
    x, xs[x] = y, x
    x, z := x, x
    return x + y + z
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        for (read, write) in [(2, 0), (4, 1), (5, 1), (7, 3), (8, 3), (9, 6)] {
            assert_eq!(s.definitions(x[read]), Some(&[x[write]][..]));
        }
    }

    #[test]
    fn loop_carries_including_continue_post_and_self_use() {
        let f = File::parse(
            r#"package p
func iterate(x int) int {
    for i := 0; i < x; i++ {
        if skip() { continue }
        x += i
    }
    return x
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        let i = tokens(&f, "i");
        for read in [1, 2, 3] {
            assert_eq!(s.definitions(x[read]), Some(&[x[0], x[2]][..]));
            assert_eq!(s.definitions(i[read]), Some(&[i[0], i[2]][..]));
        }
        assert_eq!(s.used(x[2]), Some(true));
    }

    #[test]
    fn jumps_switch_fallthrough_and_blocking_select() {
        let f = File::parse(
            r#"package p
func run(x int, ch chan int) int {
    for { x = 1; if more() { break }; x = 2 }
    switch x { case 1: x = 3; fallthrough; default: use(x) }
    select { case x = <-ch: use(x) }
    label: if more() { x++; goto label }
    return x
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        assert_eq!(s.definitions(x[3]), Some(&[x[1]][..]));
        assert_eq!(s.definitions(x[5]), Some(&[x[1], x[4]][..]));
        assert_eq!(s.used(x[2]), Some(false));
        assert_eq!(s.definitions(x[7]), Some(&[x[6]][..]));
        assert_eq!(s.definitions(x[9]), Some(&[x[6], x[8]][..]));
    }

    #[test]
    fn selectors_consume_the_current_binding_without_hiding_earlier_dead_writes() {
        let f = File::parse(
            r#"package test
func load(ok bool) {
    var err error
    var i int
    if ok { i, err = pair() }
    n, err := pair()
    if err != nil { use(err.Error()) }
    use(i, n)
    var p *Node
    for again() { p = next() }
    if ok { p = first() } else { p = last() }
    p.Children = append(p.Children, nil)
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let err = tokens(&f, "err");
        assert_eq!(s.used(err[1]), Some(false));
        assert_eq!(s.definitions(err[4]), Some(&[err[2]][..]));
        let p = tokens(&f, "p");
        assert_eq!(s.used(p[1]), Some(false));
        assert_eq!(s.definitions(p[4]), Some(&[p[2], p[3]][..]));
    }

    #[test]
    fn implicit_result_reads_and_untracked_aliases() {
        let f = File::parse(
            r#"package p
func result(ok bool) (x int) { if ok { x = 1 }; return }
func other(y int) { use(&y); use(y) }
func parenthesized(w int) { use(&((w))); use(w) }
func captured(z int) { go func(){ use(z) }(); use(z) }
func local() { var n int; use(n) }
"#,
        )
        .unwrap();
        let s = ssa(&f);
        for at in tokens(&f, "x") {
            assert_eq!(s.used(at), Some(true));
        }
        for name in ["y", "z", "w"] {
            for at in tokens(&f, name) {
                assert_eq!(s.used(at), None);
                assert_eq!(s.definitions(at), None);
            }
        }
        let n = tokens(&f, "n");
        assert_eq!(s.definitions(n[1]), Some(&[n[0]][..]));
    }

    #[test]
    fn repeat_reads_borrow_one_phi_in_the_same_block() {
        let f = File::parse("package p\nfunc f(x int) int { if ok() { x = 2 }; return x + x }")
            .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        let first = s.definitions(x[2]).unwrap();
        assert_eq!(first, [x[0], x[1]]);
        assert!(std::ptr::eq(first, s.definitions(x[3]).unwrap()));
    }

    #[test]
    fn thousands_of_diamonds_share_one_reaching_definition() {
        let src = format!(
            "package p\nfunc f(x int) int {{ {} return x }}",
            "if ok() {} else {}; ".repeat(4000)
        );
        let f = File::parse(&src).unwrap();
        let x = tokens(&f, "x");
        let s = ssa(&f);
        assert_eq!(s.definitions(x[1]), Some(&[x[0]][..]));
    }

    #[test]
    fn deep_closures_skip_only_the_overflowing_subtree() {
        let src = format!(
            "package p\nfunc f() {{ {} x := 1; use(x) {} }}\nfunc g(y int) {{use(y)}}",
            "_ = func() { ".repeat(1000),
            " }".repeat(1000)
        );
        let f = File::parse(&src).unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        let y = tokens(&f, "y");
        assert_eq!(s.used(x[0]), None);
        assert_eq!(s.definitions(x[1]), None);
        assert_eq!(s.definitions(y[1]), Some(&[y[0]][..]));
    }

    #[test]
    fn oversized_phi_returns_unknown_instead_of_a_partial_answer() {
        let src = format!(
            "package p\nfunc f(x int) int {{ {} return x }}",
            "if ok() { x = next() }; ".repeat(1500)
        );
        let f = File::parse(&src).unwrap();
        let x = tokens(&f, "x");
        let s = ssa(&f);
        assert_eq!(s.definitions(*x.last().unwrap()), None);
        assert_eq!(s.used(x[0]), None);
        assert_eq!(s.used(x[1500]), None);
    }
}
