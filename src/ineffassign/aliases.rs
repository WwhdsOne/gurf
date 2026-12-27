//! Sparse memory versions for local, single-target pointers. The pointer
//! binding, its pointee and each selected field have independent SSA IDs.
//! Copies inherit a location in O(1); no recursive points-to walks are needed.
use super::{Analyzer, HashMap, HashSet, ident, unparen};

#[derive(Clone, Copy)]
struct Place {
    root: usize,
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

    pub fn reassigned(&mut self, id: usize, escaped: &mut HashSet<usize>) {
        if let Some(place) = self.pointers.get(&id) {
            // The binding may now denote several objects, even if a later
            // statement syntactically follows only one branch.
            escaped.insert(place.root);
        }
        if self.objects.contains(&id) {
            self.whole.insert(id);
        }
    }

    pub fn finish(self, escaped: &mut HashSet<usize>) {
        for (pointer, place) in self.pointers {
            if escaped.contains(&pointer) || self.receivers.contains(&place.root) {
                escaped.insert(place.root);
            }
        }
        for ((root, _), field) in self.fields {
            // A whole-struct load can observe writes to any field. Without
            // aggregate reconstruction neither view is authoritative.
            if self.whole.contains(&root) {
                escaped.insert(root);
            }
            if escaped.contains(&root) {
                escaped.insert(field);
            }
        }
    }
}

impl<'a> Analyzer<'a> {
    // Handle exact single-name declarations before evaluating the RHS:
    // taking &x does not read x, but copying p does read the pointer.
    pub(super) fn bind_address(&mut self, lhs: usize, op: usize, end: usize, var: bool) -> bool {
        let f = self.f;
        let name = f.text(lhs);
        if !ident(name)
            || name == "_"
            || f.text(lhs + 1) == ","
            || self.scopes.last().unwrap().contains_key(name)
        {
            return false;
        }
        if var && op == end && op == lhs + 2 && ident(f.text(lhs + 1)) {
            self.aliases.objects.insert(lhs);
            return false;
        }
        if op >= end || (op != lhs + 1 && (!var || f.text(lhs + 1) != "*")) {
            return false;
        }
        let (r, end) = unparen(f, op + 1, end);
        let place = if r + 1 == end
            && let Some(id) = self.lookup(f.text(r))
            && let Some(&place) = self.aliases.pointers.get(&id)
        {
            self.read(id, r);
            place
        } else if f.text(r) == "&" {
            let (i, stop) = unparen(f, r + 1, end);
            if i + 2 < stop
                && ident(f.text(i))
                && f.text(i + 1) == "{"
                && f.pair(i + 1) == Some(stop - 1)
            {
                // References stored inside the literal may still escape.
                self.expr(i + 2, stop - 1);
                self.allocation(r)
            } else if let Some(id) = self.lookup(f.text(i)) {
                if i + 1 == stop && !self.aliases.pointers.contains_key(&id) {
                    self.aliases.objects.insert(id);
                    Place::local(id)
                } else if i + 3 == stop
                    && f.text(i + 1) == "."
                    && (self.aliases.objects.contains(&id)
                        || self.aliases.pointers.contains_key(&id))
                {
                    let root = self
                        .aliases
                        .pointers
                        .get(&id)
                        .copied()
                        .unwrap_or(Place::local(id));
                    if root.root != root.cell {
                        return false;
                    }
                    self.read(id, i);
                    if root.root != id {
                        self.trace
                            .as_mut()
                            .unwrap()
                            .read(self.flow.current, root.root, None);
                    }
                    self.aliases.objects.insert(root.root);
                    self.aliases.field(root.root, f.text(i + 2), i + 2)
                } else {
                    return false;
                }
            } else {
                return false;
            }
        } else if f.text(r) == "new"
            && self.lookup("new").is_none()
            && r + 4 == end
            && f.text(r + 1) == "("
            && ident(f.text(r + 2))
            && self.lookup(f.text(r + 2)).is_none()
            && f.text(r + 3) == ")"
        {
            self.allocation(r)
        } else {
            if ident(f.text(r)) && f.text(r + 1) == "{" && f.pair(r + 1) == Some(end - 1) {
                self.aliases.objects.insert(lhs);
            }
            return false;
        };
        self.aliases.pointers.insert(lhs, place);
        true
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
        let place = pointer.unwrap_or(Place::local(id));
        let star = f.text(i - 1) == "*";
        if star {
            let mut start = i - 1;
            while start > 1 && f.text(start - 1) == "(" {
                start -= 1;
            }
            if start != 0 && f.text(start - 1) == "&" {
                self.escaped.insert(place.root);
                return None;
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
            return Some((field.cell, next + 1));
        }
        if star && pointer.is_some() && f.text(next) != "." {
            if place.cell == place.root {
                self.aliases.whole.insert(place.root);
            }
            return Some((place.cell, i - 1));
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
            self.read(cell, at);
        }
    }

    pub(super) fn memory_lhs(&mut self, start: usize, end: usize) -> Option<(usize, usize)> {
        let f = self.f;
        let i = match end - start {
            2 if f.text(start) == "*" => start + 1,
            3 if f.text(start + 1) == "." => start,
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
            "if ok { q = &y }",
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
