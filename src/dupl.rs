//! Structural clone detection compatible with golangci/dupl c99c5cf5c202.
//! Flatten Go syntax in the upstream traversal order, then enumerate maximal
//! repeats through suffix-array LCP intervals instead of a pointer-heavy tree.
use crate::{File, Finding};
use gosyn::ast::{self, Expression as E, Statement as S};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

pub fn warnings(settings: &Value) -> Vec<String> {
    settings
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| k.as_str() != "threshold" || !v.is_i64())
        .map(|(k, _)| format!("unsupported linters.settings.dupl.{k} (ignored)"))
        .collect()
}

// The order also determines which left context is the representative of
// a repeat. Identifiers, literal values and operator spellings are omitted.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
    File = 1,
    Array,
    Assign,
    Basic,
    Binary,
    Block,
    Branch,
    Call,
    Case,
    Chan,
    Comm,
    Composite,
    Decl,
    Defer,
    Ellipsis,
    Empty,
    Expr,
    Field,
    Fields,
    For,
    FuncDecl,
    FuncLit,
    FuncType,
    GenDecl,
    Go,
    Ident,
    If,
    IncDec,
    Index,
    IndexList,
    Interface,
    KeyValue,
    Label,
    Map,
    Paren,
    Range,
    Return,
    Select,
    Selector,
    Send,
    Slice,
    Star,
    Struct,
    Switch,
    TypeAssert,
    TypeSpec,
    TypeSwitch,
    Unary,
    ValueSpec,
}
use Kind as K;

#[derive(Clone, Copy)]
struct Node {
    kind: Kind,
    file: usize,
    start: usize,
    end: usize,
    size: usize,
}

struct Stream<'a> {
    nodes: &'a mut Vec<Node>,
    file: usize,
    parent: Option<usize>,
}

impl Stream<'_> {
    // Child extents expand the parent. In particular assignments visit the
    // right side first, but the diagnostic still begins at the left side.
    fn node(&mut self, kind: Kind, start: usize, end: usize, children: impl FnOnce(&mut Self)) {
        let at = self.nodes.len();
        self.nodes.push(Node {
            kind,
            file: self.file,
            start,
            end,
            size: 1,
        });
        let parent = self.parent.replace(at);
        children(self);
        self.nodes[at].size = self.nodes.len() - at;
        self.parent = parent;
        if let Some(i) = parent {
            let n = self.nodes[at];
            self.nodes[i].start = self.nodes[i].start.min(n.start);
            self.nodes[i].end = self.nodes[i].end.max(n.end);
        }
    }
    fn ident(&mut self, id: &ast::Ident) {
        self.node(K::Ident, id.pos, id.pos, |_| {});
    }
    fn names(&mut self, names: &[ast::Ident]) {
        for id in names {
            self.ident(id);
        }
    }
    fn expressions(&mut self, list: &[E]) {
        for e in list.iter().take(10_001) {
            self.expr(e);
        }
    }
    fn optional(&mut self, e: Option<&E>) {
        if let Some(x) = e {
            self.expr(x)
        }
    }
    fn expr(&mut self, e: &E) {
        let p = e.pos();
        match e {
            E::Ident(id) => self.ident(id),
            E::BasicLit(x) => self.node(
                K::Basic,
                p,
                p + x.value.chars().count().saturating_sub(1),
                |_| {},
            ),
            E::Call(x) => self.call(x),
            E::FuncLit(x) => self.node(K::FuncLit, p, x.body.pos.1, |s| {
                s.func_type(&x.typ);
                s.block(&x.body);
            }),
            E::Ellipsis(x) => self.node(K::Ellipsis, p, p, |s| s.optional(x.elt.as_deref())),
            E::Selector(x) => self.node(K::Selector, p, x.sel.pos, |s| {
                s.expr(&x.x);
                s.ident(&x.sel);
            }),
            E::Index(x) => self.node(K::Index, p, x.pos.1, |s| {
                s.expr(&x.left);
                s.expr(&x.index);
            }),
            E::IndexList(x) => self.node(K::IndexList, p, x.pos.1, |s| {
                s.expr(&x.left);
                s.expressions(&x.indices);
            }),
            E::Slice(x) => self.node(K::Slice, p, x.pos.1, |s| {
                s.expr(&x.left);
                for value in x.index.iter().flatten() {
                    s.expr(value);
                }
            }),
            E::Paren(x) => self.node(K::Paren, p, x.pos.1, |s| s.expr(&x.expr)),
            E::TypeAssert(x) => self.node(K::TypeAssert, p, x.pos.1, |s| {
                s.expr(&x.left);
                s.optional(x.right.as_deref());
            }),
            E::Operation(x) => self.node(
                if x.y.is_some() { K::Binary } else { K::Unary },
                p,
                p,
                |s| {
                    s.expr(&x.x);
                    s.optional(x.y.as_deref());
                },
            ),
            E::CompositeLit(x) => self.literal(Some(&x.typ), &x.val),
            E::TypeArray(x) => self.node(K::Array, p, p, |s| {
                s.expr(&x.len);
                s.expr(&x.typ);
            }),
            E::TypeSlice(x) => self.node(K::Array, p, p, |s| s.expr(&x.typ)),
            E::TypeMap(x) => self.node(K::Map, p, p, |s| {
                s.expr(&x.key);
                s.expr(&x.val);
            }),
            E::TypeFunction(x) => self.func_type(x),
            E::TypeStruct(x) => {
                self.node(K::Struct, p, x.pos.1, |s| s.fields(&x.fields, Some(x.pos)))
            }
            E::TypeInterface(x) => self.node(K::Interface, p, p, |s| s.field_list(&x.methods)),
            E::TypeChannel(x) => self.node(K::Chan, p, p, |s| s.expr(&x.typ)),
            E::TypePointer(x) => self.node(K::Star, p, p, |s| s.expr(&x.typ)),
            E::Star(x) => self.node(K::Star, p, p, |s| s.expr(&x.right)),
            E::List(items) => self.expressions(items),
            E::Range(x) => self.expr(&x.right),
        }
    }
    fn call(&mut self, x: &ast::Call) {
        self.node(K::Call, x.pos.0, x.pos.1, |s| {
            s.expr(&x.func);
            s.expressions(&x.args);
        });
    }
    fn element(&mut self, x: &ast::Element) {
        match x {
            ast::Element::Expr(e) => self.expr(e),
            ast::Element::LitValue(l) => self.literal(None, l),
        }
    }
    fn literal(&mut self, ty: Option<&E>, x: &ast::LiteralValue) {
        self.node(K::Composite, x.pos.0, x.pos.1, |s| {
            s.optional(ty);
            let limit = 10_001 - usize::from(ty.is_some());
            for elem in x.values.iter().take(limit) {
                if let Some(key) = &elem.key {
                    s.node(K::KeyValue, usize::MAX, 0, |s| {
                        s.element(key);
                        s.element(&elem.val);
                    });
                } else {
                    s.element(&elem.val);
                }
            }
        });
    }
    fn fields(&mut self, fields: &[ast::Field], pos: Option<(usize, usize)>) {
        let (from, to) = pos.unwrap_or((usize::MAX, 0));
        self.node(K::Fields, from, to, |s| {
            for f in fields.iter().take(10_001) {
                let tag = f
                    .tag
                    .as_ref()
                    .map_or(0, |t| t.pos + t.value.chars().count().saturating_sub(1));
                s.node(K::Field, usize::MAX, tag, |s| {
                    s.names(&f.name);
                    s.expr(&f.typ);
                });
            }
        });
    }
    fn field_list(&mut self, x: &ast::FieldList) {
        if x.pos.is_some() || !x.list.is_empty() {
            self.fields(&x.list, x.pos);
        }
    }
    fn func_type(&mut self, t: &ast::FuncType) {
        self.node(K::FuncType, t.pos, t.pos, |s| {
            s.field_list(&t.typ_params);
            s.field_list(&t.params);
            s.field_list(&t.result);
        });
    }
    fn stmts(&mut self, list: &[S]) {
        for stmt in crate::funlen::actual_stmts(list).take(10_001) {
            self.stmt(stmt);
        }
    }
    fn block(&mut self, b: &ast::BlockStmt) {
        self.node(K::Block, b.pos.0, b.pos.1, |s| s.stmts(&b.list));
    }
    fn cases(&mut self, b: &ast::CaseBlock) {
        self.node(K::Block, b.pos.0, b.pos.1, |s| {
            for c in &b.body {
                s.node(K::Case, c.pos.0, c.pos.1, |s| {
                    s.expressions(&c.list);
                    s.stmts(&c.body);
                });
            }
        });
    }
    fn opt_stmt(&mut self, x: Option<&S>) {
        if let Some(stmt) = x {
            self.stmt(stmt)
        }
    }
    fn stmt(&mut self, x: &S) {
        match x {
            S::Go(t) => self.node(K::Go, t.pos, t.pos, |s| s.call(&t.call)),
            S::Defer(t) => self.node(K::Defer, t.pos, t.pos, |s| s.call(&t.call)),
            S::Return(t) => self.node(K::Return, t.pos, t.pos, |s| s.expressions(&t.ret)),
            S::If(t) => self.node(K::If, t.pos, t.pos, |s| {
                s.opt_stmt(t.init.as_deref());
                s.expr(&t.cond);
                s.block(&t.body);
                s.opt_stmt(t.else_.as_deref());
            }),
            S::For(t) => self.node(K::For, t.pos, t.pos, |s| {
                s.opt_stmt(t.init.as_deref());
                if let Some(S::Expr(c)) = t.cond.as_deref() {
                    s.expr(&c.expr);
                }
                s.opt_stmt(t.post.as_deref());
                s.block(&t.body);
            }),
            S::Range(t) => self.node(K::Range, t.pos.0, t.pos.1, |s| {
                s.optional(t.key.as_ref());
                s.optional(t.value.as_ref());
                s.expr(&t.expr);
                s.block(&t.body);
            }),
            S::Block(b) => self.block(b),
            S::Expr(t) => self.node(K::Expr, t.expr.pos(), 0, |s| s.expr(&t.expr)),
            S::Send(t) => self.node(K::Send, t.pos, t.pos, |s| {
                s.expr(&t.chan);
                s.expr(&t.value);
            }),
            S::Empty(t) => self.node(K::Empty, t.pos, t.pos, |_| {}),
            S::Label(t) => self.node(K::Label, t.name.pos, t.pos, |s| {
                s.ident(&t.name);
                s.stmt(&t.stmt);
            }),
            S::IncDec(t) => self.node(K::IncDec, t.pos, t.pos, |s| s.expr(&t.expr)),
            S::Branch(t) => self.node(K::Branch, t.pos, t.pos, |s| {
                if let Some(id) = &t.ident {
                    s.ident(id);
                }
            }),
            S::Assign(t) => self.node(K::Assign, t.pos, t.pos, |s| {
                s.expressions(&t.right);
                s.expressions(&t.left);
            }),
            S::Switch(t) => self.node(K::Switch, t.pos, t.pos, |s| {
                s.opt_stmt(t.init.as_deref());
                s.optional(t.tag.as_ref());
                s.cases(&t.block);
            }),
            S::TypeSwitch(t) => self.node(K::TypeSwitch, t.pos, t.pos, |s| {
                s.opt_stmt(t.init.as_deref());
                s.opt_stmt(t.tag.as_deref());
                s.cases(&t.block);
            }),
            S::Select(t) => self.node(K::Select, t.pos, t.pos, |s| {
                s.node(K::Block, t.body.pos.0, t.body.pos.1, |s| {
                    for c in &t.body.body {
                        s.node(K::Comm, c.pos.0, c.pos.1, |s| {
                            s.opt_stmt(c.comm.as_deref());
                            s.stmts(&c.body);
                        });
                    }
                });
            }),
            S::Declaration(t) => self.node(K::Decl, usize::MAX, 0, |s| match t {
                ast::DeclStmt::Type(d) => s.specs(d),
                ast::DeclStmt::Const(d) => s.specs(d),
                ast::DeclStmt::Variable(d) => s.specs(d),
            }),
        }
    }
    fn specs<T: Spec>(&mut self, d: &ast::Decl<T>) {
        self.node(K::GenDecl, d.pos0, d.pos1.map_or(d.pos0, |p| p.1), |s| {
            for x in &d.specs {
                x.emit(s);
            }
        });
    }
    fn file(&mut self, ast: &ast::File) {
        self.node(K::File, 0, 0, |s| {
            for d in ast.decl.iter().take(10_001) {
                match d {
                    ast::Declaration::Type(x) => s.specs(x),
                    ast::Declaration::Const(x) => s.specs(x),
                    ast::Declaration::Variable(x) => s.specs(x),
                    ast::Declaration::Function(x) => {
                        s.node(K::FuncDecl, x.typ.pos, x.name.pos, |s| {
                            if let Some(recv) = &x.recv {
                                s.field_list(recv);
                            }
                            s.ident(&x.name);
                            s.func_type(&x.typ);
                            if let Some(b) = &x.body {
                                s.block(b);
                            }
                        })
                    }
                }
            }
        });
    }
}

trait Spec {
    fn emit(&self, s: &mut Stream<'_>);
}
impl Spec for ast::TypeSpec {
    fn emit(&self, s: &mut Stream<'_>) {
        s.node(K::TypeSpec, self.name.pos, self.name.pos, |s| {
            s.ident(&self.name);
            s.field_list(&self.params);
            s.expr(&self.typ);
        });
    }
}
macro_rules! value_spec {
    ($ty:ty) => {
        impl Spec for $ty {
            fn emit(&self, s: &mut Stream<'_>) {
                s.node(K::ValueSpec, usize::MAX, 0, |s| {
                    s.names(&self.name);
                    s.optional(self.typ.as_ref());
                    s.expressions(&self.values);
                });
            }
        }
    };
}
value_spec!(ast::VarSpec);
value_spec!(ast::ConstSpec);

// Sort cyclic shifts of the kind stream plus a unique terminal. Each round
// doubles the compared prefix using a stable counting sort of integer ranks.
fn suffixes(nodes: &[Node]) -> (Vec<usize>, Vec<usize>) {
    let n = nodes.len() + 1;
    let mut sa: Vec<_> = (0..n).collect();
    let mut rank: Vec<usize> = nodes.iter().map(|x| x.kind as usize).chain([0]).collect();
    sa.sort_unstable_by_key(|&i| rank[i]);
    let mut bins = vec![0; n.max(K::ValueSpec as usize + 1)];
    let mut next = vec![0; n];
    let mut stride = 1;
    while stride < n {
        bins.fill(0);
        for &r in &rank {
            bins[r] += 1;
        }
        let mut offset = 0;
        for count in &mut bins {
            let len = *count;
            *count = offset;
            offset += len;
        }
        for &i in &sa {
            let j = if i >= stride {
                i - stride
            } else {
                n + i - stride
            };
            next[bins[rank[j]]] = j;
            bins[rank[j]] += 1;
        }
        std::mem::swap(&mut next, &mut sa);
        let mut group = 0;
        next[sa[0]] = 0;
        for pair in sa.windows(2) {
            let (x, y) = (pair[0], pair[1]);
            if rank[x] != rank[y] || rank[(x + stride) % n] != rank[(y + stride) % n] {
                group += 1;
            }
            next[y] = group;
        }
        std::mem::swap(&mut rank, &mut next);
        if group + 1 == n {
            break;
        }
        stride *= 2;
    }
    // Kasai's linear-time longest common prefixes.
    let mut lcp = vec![0; n + 1];
    let mut len = 0;
    for i in 0..n - 1 {
        let pos = rank[i];
        let j = sa[pos - 1];
        while i + len < n - 1 && j + len < n - 1 && nodes[i + len].kind == nodes[j + len].kind {
            len += 1;
        }
        lcp[pos] = len;
        len = len.saturating_sub(1);
    }
    (sa, lcp)
}

fn units(seq: &[Node], min: usize) -> Vec<usize> {
    let mut result = Vec::new();
    let mut split = false;
    let mut i = 0;
    while i < seq.len() {
        let size = seq[i].size;
        if size > seq.len() - i {
            i += 1;
            split = true;
            continue;
        }
        if size < min {
            split = true;
        } else {
            if split {
                result.clear();
                split = false;
            }
            result.push(i);
        }
        i += size;
    }
    result
}

fn cyclic(seq: &[Node], units: &[usize]) -> bool {
    let n = units.len();
    if n < 2 {
        return false;
    }
    // Ignore runs of an identical sequence of syntax units.
    (1..=n / 2)
        .filter(|&step| n.is_multiple_of(step))
        .any(|step| {
            (0..units[n / 2]).all(|k| {
                let a = seq[units[0] + k];
                (step..n).step_by(step).all(|i| {
                    seq.get(units[i] + k)
                        .map_or(k >= units[step], |b| a.kind == b.kind && a.size == b.size)
                })
            })
        })
}

type Groups = BTreeMap<Vec<u8>, BTreeMap<(usize, usize), usize>>;

// Carry the first occurrence and preferred left context up the LCP stack.
// This preserves the original suffix tree's insertion order without visiting
// every leaf again for each repeat. Ties go to the oldest child branch.
#[derive(Clone, Copy)]
struct Context {
    first: usize,
    representative: usize,
    branch: usize,
    left: u8,
    diverse: bool,
}
impl Context {
    fn leaf(pos: usize, left: u8) -> Self {
        Self {
            first: pos,
            representative: pos,
            branch: pos,
            left,
            diverse: false,
        }
    }

    fn merge(mut self, child: Self) -> Self {
        self.diverse |= child.diverse || self.left != child.left;
        if (child.left, child.first) < (self.left, self.branch) {
            self.left = child.left;
            self.representative = child.representative;
            self.branch = child.first;
        }
        self.first = self.first.min(child.first);
        self
    }
}

fn capture(
    nodes: &[Node],
    occurrences: &[usize],
    start: usize,
    len: usize,
    min: usize,
    groups: &mut Groups,
) {
    let seq = &nodes[start..start + len];
    let mut idx = units(seq, min);
    if let Some(&last) = idx.last()
        && occurrences
            .iter()
            .any(|&p| nodes[p + last].size != seq[last].size)
    {
        idx.pop();
    }
    let (Some(&head), Some(&tail)) = (idx.first(), idx.last()) else {
        return;
    };
    if idx.iter().any(|&p| seq[p].file != seq[head].file) || cyclic(seq, &idx) {
        return;
    }
    // Upstream hashes [first, last + descendants), excluding the final
    // node. The original byte sequence works as a collision-free key.
    let key = seq[head..tail + seq[tail].size - 1]
        .iter()
        .map(|n| n.kind as u8)
        .collect();
    let group = groups.entry(key).or_default();
    for &p in occurrences {
        let (a, b) = (nodes[p + head], nodes[p + tail]);
        if a.file == b.file && a.start <= b.end {
            group.entry((a.file, a.start)).or_insert(b.end);
        }
    }
}

fn groups(nodes: &[Node], threshold: usize) -> Groups {
    let mut groups = Groups::new();
    if nodes.iter().filter(|n| n.size >= threshold).take(2).count() < 2 {
        return groups;
    }
    let (sa, lcp) = suffixes(nodes);
    // Skip repeated runs that have no complete subtree large enough to
    // qualify. Generated lookup tables often contain thousands of these.
    let mut next_large = vec![nodes.len(); nodes.len() + 1];
    for i in (0..nodes.len()).rev() {
        next_large[i] = if nodes[i].size >= threshold {
            i
        } else {
            next_large[i + 1]
        };
    }
    let mut stack = Vec::<(usize, usize, Context)>::new();
    for (end, &len) in lcp.iter().enumerate().skip(1) {
        let mut start = end - 1;
        let pos = sa[start];
        let left = if pos == 0 {
            0
        } else {
            nodes[pos - 1].kind as u8
        };
        let mut current = Context::leaf(pos, left);
        while let Some(&(begin, height, ctx)) = stack.last() {
            if height <= len {
                break;
            }
            stack.pop();
            current = ctx.merge(current);
            let p = current.representative;
            if current.diverse && next_large[p] < p + height {
                capture(nodes, &sa[begin..end], p, height, threshold, &mut groups);
            }
            current.branch = current.first;
            start = begin;
        }
        if len >= threshold {
            if let Some((_, height, ctx)) = stack.last_mut()
                && *height == len
            {
                *ctx = ctx.merge(current);
            } else {
                stack.push((start, len, current));
            }
        }
    }
    groups
}

pub fn check_package(
    files: &[(&Path, File<'_>)],
    out: &mut [Vec<Finding>],
    settings: &Value,
    asts: &[Option<ast::File>],
) {
    let min = settings["threshold"].as_i64().unwrap_or(150).max(1) as usize;
    let mut packages = HashMap::<_, Vec<usize>>::new();
    for (i, (path, f)) in files.iter().enumerate() {
        if path.extension().is_some_and(|v| v == "go") && asts.get(i).is_some_and(Option::is_some) {
            packages
                .entry((path.parent(), f.text(1)))
                .or_default()
                .push(i);
        }
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut lines = HashMap::new();
    for mut indices in packages.into_values() {
        let mut nodes = Vec::new();
        indices.sort_by_key(|&i| {
            let path = files[i].0;
            (path.to_string_lossy().ends_with("_test.go"), path)
        });
        for file in indices {
            if let Some(ast) = &asts[file] {
                Stream {
                    nodes: &mut nodes,
                    file,
                    parent: None,
                }
                .file(ast);
            }
        }
        for group in groups(&nodes, min).into_values().filter(|g| g.len() > 1) {
            let mut hits = Vec::new();
            for ((file, from), to) in group {
                let (path, f) = &files[file];
                let breaks = lines.entry(file).or_insert_with(|| {
                    f.src
                        .chars()
                        .enumerate()
                        .filter_map(|(i, c)| (c == '\n').then_some(i))
                        .collect::<Vec<_>>()
                });
                let line = |pos| breaks.partition_point(|&p| p <= pos) + 1;
                let path = path.strip_prefix(&cwd).unwrap_or(path);
                let path = path.strip_prefix(".").unwrap_or(path);
                hits.push((path, line(from), line(to), file));
            }
            hits.sort_by_key(|&(p, l, _, _)| (p, l));
            for (idx, &(_, start, end, file)) in hits.iter().enumerate() {
                let (target, a, b, _) = hits[(idx + 1) % hits.len()];
                let loc = target.display();
                let message = format!("{start}-{end} lines are duplicate of \x60{loc}:{a}-{b}\x60");
                out[file].push(Finding {
                    line: start,
                    column: 0,
                    code: "DUPL",
                    message,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn findings(a: &str, b: &str, threshold: usize) -> [Vec<Finding>; 2] {
        let files = [
            (Path::new("a.go"), File::parse(a).unwrap()),
            (Path::new("b.go"), File::parse(b).unwrap()),
        ];
        let asts = [
            Some(gosyn::parse_source(a).unwrap()),
            Some(gosyn::parse_source(b).unwrap()),
        ];
        let mut out = [vec![], vec![]];
        check_package(&files, &mut out, &json!({"threshold":threshold}), &asts);
        out
    }

    #[test]
    fn compares_structure_not_names_or_values() {
        let a = "package x\nfunc A(x int) int {\nif x>2 {return x}\nreturn 0\n}\nfunc Extra() {}";
        let b = "package x\nfunc B(y int) int {\nif y<100 {return y}\nreturn 4\n}";
        let out = findings(a, b, 15);
        assert_eq!(out[0][0].column, 0);
        assert_eq!(out[0][0].message, "2-5 lines are duplicate of `b.go:2-5`");
        assert_eq!(out[1][0].message, "2-5 lines are duplicate of `a.go:2-5`");
        assert!(findings(a, b, 100).iter().all(Vec::is_empty));
        assert!(
            findings(a, &b.replace("package x", "package x_test"), 15)
                .iter()
                .all(Vec::is_empty)
        );
    }

    #[test]
    fn context_ties_follow_the_oldest_branch() {
        // Suffixes 7 and 12 share a longer prefix. Branch 7 was introduced
        // before 9, so the preferred suffix there wins even though 12 > 9.
        let mut branch = Context::leaf(12, 1).merge(Context::leaf(7, 2));
        branch.branch = branch.first;
        let group = branch.merge(Context::leaf(9, 1));
        assert_eq!(group.representative, 12);
        assert!(group.diverse);
    }

    #[test]
    fn skips_short_sibling_statements_and_imports() {
        let src = "package x\nimport \"fmt\"\nfunc F() { fmt.Println(1); fmt.Println(2); fmt.Println(3); fmt.Println(4) }";
        assert!(findings(src, "package x", 10).iter().all(Vec::is_empty));
    }
}
