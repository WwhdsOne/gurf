//! Sparse memory versions for local, single-target pointers. The pointer
//! binding, its pointee and each selected field have independent SSA IDs.
//! Copies inherit a location in O(1); no recursive points-to walks are needed.
use super::{
    Analyzer, Flow, HashMap, HashSet, Ssa, ident,
    ssa::{Op, Trace},
    unparen,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) root: usize,
    cell: usize,
}

impl Place {
    fn local(id: usize) -> Self {
        Self { root: id, cell: id }
    }
}

#[derive(Default)]
pub(super) struct Aliases<'a> {
    pointers: HashMap<usize, Place>,
    bindings: HashMap<usize, (usize, Place)>,
    changed: HashSet<usize>,
    objects: HashSet<usize>,
    fields: HashMap<(usize, &'a str), usize>,
    whole: HashSet<usize>,
    receivers: HashSet<usize>,
}

impl<'a> Aliases<'a> {
    fn field(&mut self, root: usize, name: &'a str, token: usize) -> Place {
        let cell = *self.fields.entry((root, name)).or_insert(token);
        Place { root, cell }
    }

    pub fn assign(
        &mut self,
        id: usize,
        at: usize,
        address: Option<Place>,
        escaped: &mut HashSet<usize>,
        indirect: bool,
    ) {
        if let Some(place) = address {
            self.pointers.insert(id, place);
            self.bindings.insert(at, (id, place));
            if id != at || indirect {
                self.changed.insert(id);
            }
        } else if self.pointers.contains_key(&id) {
            // Unknown reassignment invalidates all versions, including copies.
            escaped.insert(id);
        }
        if id != at && self.objects.contains(&id) {
            self.whole.insert(id);
        }
    }

    // Memory operands were lowered using the last syntactic binding. Before
    // publishing them, prove that every reaching version agrees. This extra
    // pass is only needed for rebinding, including stores through **aliases.
    fn validate(&self, trace: &Trace, flow: &Flow, escaped: &mut HashSet<usize>) -> HashSet<usize> {
        let mut storage = HashSet::new();
        if self.changed.is_empty() {
            return storage;
        }
        let mut preview = Ssa::default();
        preview.extend(trace, flow, escaped, HashSet::new());
        let mut current = HashMap::new();
        let mut budget = 131072usize;
        for (_, var, op) in &trace.0 {
            if !self.changed.contains(var) || escaped.contains(var) {
                continue;
            }
            match *op {
                Op::Write(at) => {
                    if let Some(&(_, place)) = self.bindings.get(&at) {
                        current.insert(*var, place);
                    } else {
                        current.remove(var);
                    }
                }
                Op::Read(at) => {
                    let incoming = at.and_then(|i| preview.definitions(i));
                    if let (Some(target), Some(defs)) = (current.get(var), incoming)
                        && let Some(left) = budget.checked_sub(defs.len())
                    {
                        budget = left;
                        if defs
                            .iter()
                            .all(|d| self.bindings.get(d).is_some_and(|(_, p)| p == target))
                        {
                            if defs.len() > 1 {
                                // Equal pointees, distinct addresses merged by
                                // a phi. Keep load origins, but the addressable
                                // storage cannot prove an unused SSA value.
                                storage.insert(target.cell);
                            }
                            continue;
                        }
                    }
                    escaped.insert(*var);
                }
            }
        }
        storage
    }

    pub fn finish(
        self,
        trace: &Trace,
        flow: &Flow,
        escaped: &mut HashSet<usize>,
    ) -> HashSet<usize> {
        let mut storage = self.validate(trace, flow, escaped);
        let mut edges = HashMap::<usize, Vec<usize>>::new();
        let field_ids: HashSet<_> = self.fields.values().copied().collect();
        for (pointer, place) in self.bindings.into_values() {
            if field_ids.contains(&pointer) {
                // An address kept in a struct remains in memory even when
                // the field's contents can be resolved at a particular use.
                storage.insert(place.cell);
            }
            if self.receivers.contains(&place.root) {
                escaped.insert(place.root);
            }
            edges.entry(pointer).or_default().push(place.root);
        }
        for ((root, _), field) in self.fields {
            if self.whole.contains(&root) {
                escaped.insert(root);
            }
            edges.entry(root).or_default().push(field);
        }
        // Address chains can be cyclic. Visit each escaped cell once.
        let mut queue: Vec<_> = escaped.iter().copied().collect();
        while let Some(id) = queue.pop() {
            if let Some(next) = edges.get(&id) {
                queue.extend(next.iter().copied().filter(|to| escaped.insert(*to)));
            }
        }
        storage
    }
}

impl<'a> Analyzer<'a> {
    // Evaluate the address before writing the LHS. Taking &x does not
    // consume x, while copying *owner reads both owner and the pointer.
    pub(super) fn address_rhs(
        &mut self,
        lhs: usize,
        op: usize,
        end: usize,
        var: bool,
    ) -> Option<Place> {
        let f = self.f;
        if var && op == end && op == lhs + 2 && ident(f.text(lhs + 1)) {
            self.aliases.objects.insert(lhs);
        }
        if op >= end || f.text(lhs) == "_" {
            return None;
        }
        let mut name = lhs;
        while name < op && f.text(name) == "*" {
            name += 1;
        }
        let field = name + 3 == op && f.text(name + 1) == ".";
        if !ident(f.text(name)) || (name + 1 != op && !field && !(var && f.text(name + 1) == "*")) {
            return None;
        }
        let (r, end) = unparen(f, op + 1, end);
        let mut source = r;
        while source < end && f.text(source) == "*" {
            source += 1;
        }
        if r + 3 == end
            && f.text(r + 1) == "."
            && let Some(id) = self.lookup(f.text(r))
        {
            let root = self.aliases.pointers.get(&id).map_or(id, |p| p.root);
            let cell = *self.aliases.fields.get(&(root, f.text(r + 2)))?;
            let target = *self.aliases.pointers.get(&cell)?;
            self.read(id, r);
            self.read(cell, r + 2);
            return Some(target);
        }
        if source + 1 == end
            && let Some(id) = self.lookup(f.text(source))
        {
            let mut place = *self.aliases.pointers.get(&id)?;
            for _ in r..source {
                place = *self.aliases.pointers.get(&place.cell)?;
            }
            self.read(id, source);
            self.follow(id, r, source);
            return Some(place);
        }
        if f.text(r) == "&" {
            let (i, stop) = unparen(f, r + 1, end);
            if i + 2 < stop
                && ident(f.text(i))
                && f.text(i + 1) == "{"
                && f.pair(i + 1) == Some(stop - 1)
            {
                self.expr(i + 2, stop - 1);
                return Some(self.allocation(r));
            }
            let id = self.lookup(f.text(i))?;
            if i + 1 == stop {
                self.aliases.objects.insert(id);
                return Some(Place::local(id));
            }
            if i + 3 == stop
                && f.text(i + 1) == "."
                && (self.aliases.objects.contains(&id) || self.aliases.pointers.contains_key(&id))
            {
                let root = self
                    .aliases
                    .pointers
                    .get(&id)
                    .copied()
                    .unwrap_or(Place::local(id));
                if root.root != root.cell {
                    return None;
                }
                self.read(id, i);
                if root.root != id {
                    self.trace
                        .as_mut()
                        .unwrap()
                        .read(self.flow.current, root.root, None);
                }
                self.aliases.objects.insert(root.root);
                return Some(self.aliases.field(root.root, f.text(i + 2), i + 2));
            }
        } else if f.text(r) == "new"
            && self.lookup("new").is_none()
            && r + 4 <= end
            && f.text(r + 1) == "("
            && (r + 2..end - 2).all(|i| f.text(i) == "*")
            && ident(f.text(end - 2))
            && self.lookup(f.text(end - 2)).is_none()
            && f.text(end - 1) == ")"
        {
            return Some(self.allocation(r));
        } else if ident(f.text(r)) && f.text(r + 1) == "{" && f.pair(r + 1) == Some(end - 1) {
            self.aliases.objects.insert(lhs);
        }
        None
    }

    // Every hop consumes one star token, including cycles such as a
    // recursive named pointer. No recursion or unbounded graph chasing.
    fn follow(&mut self, id: usize, start: usize, end: usize) -> Option<Place> {
        let mut place = *self.aliases.pointers.get(&id)?;
        for star in (start..end).rev() {
            let next = *self.aliases.pointers.get(&place.cell)?;
            self.read(place.cell, star);
            place = next;
        }
        Some(place)
    }

    fn allocation(&mut self, at: usize) -> Place {
        self.trace
            .as_mut()
            .unwrap()
            .write(self.flow.current, at, at);
        Place::local(at)
    }

    // Use the star token for a dereference and the selector name for a
    // field. The identifier token is reserved for the pointer's own SSA use.
    fn access(&mut self, id: usize, i: usize) -> Option<(usize, usize)> {
        let f = self.f;
        let pointer = self.aliases.pointers.get(&id).copied();
        if pointer.is_none() && !self.aliases.objects.contains(&id) {
            return None;
        }
        let mut place = pointer.unwrap_or(Place::local(id));
        let star = f.text(i - 1) == "*";
        let mut first = i;
        if star {
            while first > 0 && f.text(first - 1) == "*" {
                first -= 1;
            }
            let mut start = first;
            while start > 1 && f.text(start - 1) == "(" {
                start -= 1;
            }
            if start != 0 && f.text(start - 1) == "&" {
                self.escaped.insert(place.root);
                return None;
            }
            if first + 1 < i && f.text(i + 1) != "." {
                let Some(target) = self.follow(id, first + 1, i) else {
                    self.escaped.insert(place.root);
                    return None;
                };
                place = target;
            }
        }
        let next = if star
            && i >= 2
            && f.text(i - 2) == "("
            && f.text(i + 1) == ")"
            && f.text(i + 2) == "."
        {
            i + 2
        } else {
            i + 1
        };
        if f.text(next) == "."
            && ident(f.text(next + 1))
            && !matches!(f.text(next + 2), "(" | "." | "[")
            && place.cell == place.root
        {
            if pointer.is_some() {
                self.trace
                    .as_mut()
                    .unwrap()
                    .read(self.flow.current, place.root, None);
            }
            let field = self.aliases.field(place.root, f.text(next + 1), next + 1);
            if star && next == i + 1 {
                self.read(field.cell, next + 1);
                let target = self.follow(field.cell, first + 1, i)?;
                self.aliases.whole.insert(target.root);
                return Some((target.cell, first));
            }
            return Some((field.cell, next + 1));
        }
        if star && pointer.is_some() && f.text(next) != "." {
            if place.cell == place.root {
                self.aliases.whole.insert(place.root);
            }
            return Some((place.cell, first));
        }
        // Unknown calls, returns and other unclassified uses of a pointer
        // can mutate the object. Whole-object accesses also invalidate the
        // independent field model, even if no field was referenced yet.
        if pointer.is_some() {
            self.escaped.insert(place.root);
        } else {
            self.aliases.whole.insert(id);
        }
        None
    }

    pub(super) fn read_memory(&mut self, id: usize, i: usize) {
        // Go implicitly takes an address for a pointer receiver. Even a call
        // preceding p := &x may have replaced x's value before a later *p.
        if self.f.text(i + 1) == "." && self.f.text(i + 3) == "(" {
            self.aliases.receivers.insert(id);
        }
        if let Some((cell, at)) = self.access(id, i) {
            if self.aliases.pointers.contains_key(&cell) {
                // Pointer reads outside a recognized local copy may escape.
                self.escaped.insert(cell);
            }
            self.read(cell, at);
        }
    }

    pub(super) fn memory_lhs(&mut self, start: usize, end: usize) -> Option<(usize, usize)> {
        let f = self.f;
        let i = match end - start {
            n if n >= 2 && (start..end - 1).all(|i| f.text(i) == "*") => end - 1,
            3 if f.text(start + 1) == "." => start,
            n if n >= 4 && f.text(end - 2) == "." && (start..end - 3).all(|i| f.text(i) == "*") => {
                end - 3
            }
            6 if f.text(start) == "(" && f.text(start + 1) == "*" && f.text(start + 4) == "." => {
                start + 2
            }
            _ => return None,
        };
        let id = self.lookup(f.text(i))?;
        let access = self.access(id, i)?;
        self.read(id, i);
        Some(access)
    }
}

#[cfg(test)]
mod tests {
    use crate::{File, ineffassign::ssa};

    fn tokens(f: &File<'_>, text: &str) -> Vec<usize> {
        (0..f.tokens.len()).filter(|&i| f.text(i) == text).collect()
    }

    #[test]
    fn address_does_not_read_and_copies_share_the_cell() {
        let f = File::parse(
            "package p\nfunc f(x int) int { a := &x; b := a; *b = get(); return *a + x }",
        )
        .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        let a = tokens(&f, "a");
        let stars = tokens(&f, "*");
        assert_eq!(s.used(x[0]), Some(false));
        assert_eq!(s.definitions(x[1]), None);
        assert_eq!(s.definitions(stars[1]), Some(&stars[..1]));
        assert_eq!(s.definitions(x[2]), Some(&stars[..1]));
        assert_eq!(s.definitions(a[2]), Some(&a[..1]));
        assert_eq!(s.used(stars[0]), Some(true));
    }

    #[test]
    fn pointer_stores_join_with_direct_writes_and_loop_backedges() {
        let f = File::parse(
            r#"package sample
func total(x int, more bool) int {
    p := &x
    if more { q := p; *q = next() } else { x = next() }
    for more { *p += step() }
    return x
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        let stars = tokens(&f, "*");
        let writes = [stars[0], x[2], stars[1]];
        assert_eq!(s.used(x[0]), Some(false));
        assert_eq!(s.definitions(stars[1]), Some(&writes[..]));
        assert_eq!(s.definitions(x[3]), Some(&writes[..]));
    }

    #[test]
    fn fresh_objects_and_fields_have_disjoint_versions() {
        let f = File::parse(
            r#"package sample
type Row struct{ Base, Tax int }
func value(ok bool) int {
    left := new(Row)
    right := &Row{}
    q := left
    left.Base = 10
    q.Tax = 5
    right.Base = 20
    if ok { (*q).Base = 30 }
    return q.Base + left.Tax + right.Base
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let b = tokens(&f, "Base");
        let t = tokens(&f, "Tax");
        assert_eq!(s.definitions(b[4]), Some(&[b[1], b[3]][..]));
        assert_eq!(s.definitions(t[2]), Some(&t[1..2]));
        assert_eq!(s.definitions(b[5]), Some(&b[2..3]));
    }

    #[test]
    fn field_addresses_and_parallel_stores_observe_rhs_versions() {
        let f = File::parse(
            r#"package sample
type Row struct{ A, B int }
func value() int {
    var r Row
    r.A = 1
    r.B = 2
    p := &r.A
    *p, r.B = r.B, *p
    return r.A + r.B
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let a = tokens(&f, "A");
        let b = tokens(&f, "B");
        let stars = tokens(&f, "*");
        assert_eq!(s.definitions(stars[1]), Some(&a[1..2]));
        assert_eq!(s.definitions(b[3]), Some(&b[1..2]));
        assert_eq!(s.definitions(a[3]), Some(&stars[..1]));
        assert_eq!(s.definitions(b[4]), Some(&b[2..3]));
    }

    #[test]
    fn whole_struct_access_and_shadowing_do_not_preserve_stale_fields() {
        let f = File::parse(
            r#"package sample
type Row struct{ Price int }
func read() Row {
    p := new(Row)
    p.Price = 3
    { p := new(Row); p.Price = 7; use(p.Price) }
    return *p
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let price = tokens(&f, "Price");
        assert_eq!(s.used(price[1]), None);
        assert_eq!(s.definitions(price[3]), Some(&price[2..3]));
        assert_eq!(s.definitions(tokens(&f, "*")[0]), None);
    }

    #[test]
    fn escapes_and_ambiguous_aliases_never_publish_partial_versions() {
        for escape in [
            "pass(q)",
            "pass(&(*q))",
            "defer pass(p)",
            "go func(){use(q)}()",
            "if ok { q = &y }; use(*q)",
            "if ok { p = other() }",
            "slot.Value = q",
            "pass(&p)",
            "q.Mutate()",
            "x.Mutate()",
        ] {
            let src = format!(
                "package sample\nfunc f(x,y int, ok bool) int {{ p := &x; q := p; *q=1; {escape}; return *p + x }}"
            );
            let f = File::parse(&src).unwrap();
            let s = ssa(&f);
            let x = tokens(&f, "x");
            let stars = tokens(&f, "*");
            assert_eq!(s.used(x[0]), None, "{escape}");
            assert_eq!(s.used(stars[0]), None, "{escape}");
            assert_eq!(s.definitions(*stars.last().unwrap()), None, "{escape}");
            assert_eq!(s.definitions(*x.last().unwrap()), None, "{escape}");
        }
    }

    #[test]
    fn pointer_to_pointer_redirects_only_future_loads() {
        let f = File::parse(
            r#"package sample
func value(x, y int) int {
    p := &x
    owner := &p
    saved := *owner
    *owner = &y
    **owner = next()
    return *saved + *p + y
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        let y = tokens(&f, "y");
        let p = tokens(&f, "p");
        let star = tokens(&f, "*");
        assert_eq!(s.definitions(star[0]), Some(&p[..1]));
        assert_eq!(s.definitions(star[3]), Some(&star[1..2]));
        assert_eq!(s.definitions(star[4]), Some(&x[..1]));
        assert_eq!(s.definitions(star[5]), Some(&star[2..3]));
        assert_eq!(s.definitions(y[2]), Some(&star[2..3]));
        assert_eq!(s.used(y[0]), Some(false));
    }

    #[test]
    fn phi_agreement_preserves_loads_but_disagreement_and_loop_carries_are_unknown() {
        for (other, expected) in [("x", true), ("y", false)] {
            let src = format!(
                "package sample\nfunc f(x,y int,b bool) int {{ var p *int; if b {{ p=&x }} else {{ p=&{other} }}; *p=2; return *p }}"
            );
            let f = File::parse(&src).unwrap();
            let s = ssa(&f);
            let stars = tokens(&f, "*");
            assert_eq!(s.definitions(stars[2]), expected.then_some(&stars[1..2]));
            assert_eq!(s.used(tokens(&f, "x")[0]), None);
        }
        let f = File::parse(
            "package sample\nfunc f(x,y int) int { p:=&x; for again() { *p=1; p=&y }; return x+y }",
        )
        .unwrap();
        let s = ssa(&f);
        assert_eq!(s.used(tokens(&f, "*")[0]), None);
    }

    #[test]
    fn unused_redirect_does_not_change_the_saved_pointee() {
        let f = File::parse("package sample\nfunc f(x,y int) int { p:=&x; q:=p; *q=1; if ok() { q=&y }; return *p }").unwrap();
        let s = ssa(&f);
        let stars = tokens(&f, "*");
        assert_eq!(s.definitions(stars[1]), Some(&stars[..1]));
    }

    #[test]
    fn pointer_fields_and_reallocation_preserve_saved_addresses() {
        let f = File::parse(
            r#"package sample
type Row struct { Active *int; Count int }
func value(x,y int) int {
    r := new(Row)
    r.Active = &x
    saved := r.Active
    r.Active = &y
    *r.Active = 10
    r.Count = 1
    before := &r.Count
    r = new(Row)
    r.Count = 2
    return *saved + y + *before + r.Count
}"#,
        )
        .unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        let y = tokens(&f, "y");
        let counts = tokens(&f, "Count");
        let stars = tokens(&f, "*");
        assert_eq!(s.definitions(stars[2]), Some(&x[..1]));
        assert_eq!(s.definitions(y[2]), Some(&stars[1..2]));
        assert_eq!(s.definitions(stars[3]), Some(&counts[1..2]));
        assert_eq!(s.definitions(counts[4]), Some(&counts[3..4]));
    }

    #[test]
    fn allocation_indirection_and_escape_chains() {
        for handoff in ["", "pass(p);"] {
            let src = format!(
                "package sample\nfunc f(x int) int {{ p:=new(*int); *p=&x; **p=4; {handoff} return x }}"
            );
            let f = File::parse(&src).unwrap();
            let s = ssa(&f);
            let x = tokens(&f, "x");
            let stars = tokens(&f, "*");
            assert_eq!(
                s.definitions(x[2]),
                handoff.is_empty().then_some(&stars[2..3])
            );
        }
    }

    #[test]
    fn nested_addresses_and_escape_cycles_use_iterative_walks() {
        let mut src = String::from("package sample\nfunc f(x int) int { p0:=&x;");
        for i in 1..=2000 {
            src.push_str(&format!("p{i}:=&p{};", i - 1));
        }
        src.push_str(&"*".repeat(2001));
        src.push_str("p2000 = 3; return x }");
        let f = File::parse(&src).unwrap();
        let s = ssa(&f);
        let x = tokens(&f, "x");
        assert_eq!(s.definitions(x[2]), Some(&tokens(&f, "*")[..1]));
        let f = File::parse("package sample\ntype Loop *Loop\nfunc f(){var p Loop; p=&p; pass(p)}")
            .unwrap();
        let s = ssa(&f);
        assert_eq!(s.used(tokens(&f, "p")[1]), None);
    }

    #[test]
    fn long_alias_chains_are_flat_and_allocation_sites_are_distinct() {
        let mut src =
            String::from("package sample\nfunc f() int { p0 := new(int); a := new(int); ");
        for i in 1..=4000 {
            src.push_str(&format!("p{i} := p{}; ", i - 1));
        }
        src.push_str("*p4000 = 3; return *p0 + *a }");
        let f = File::parse(&src).unwrap();
        let s = ssa(&f);
        let alloc = tokens(&f, "new");
        let stars = tokens(&f, "*");
        assert_eq!(s.definitions(stars[1]), Some(&stars[..1]));
        assert_eq!(s.definitions(stars[2]), Some(&alloc[1..2]));
        assert_eq!(s.used(alloc[0]), Some(false));
    }
}
