//! Package-level reachability for the unused linter. Calls, function values and
//! recursive references are edges, not roots. A method belongs to its receiver
//! type; a dead type's fields are quiet even if its methods are reported.
use crate::{File, Finding};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

mod locals;

#[cfg(test)]
fn check(files: &[(&Path, File<'_>)]) -> Vec<(usize, Finding)> {
    check_with_settings(files, &Value::Null)
}

pub fn check_with_settings(files: &[(&Path, File<'_>)], settings: &Value) -> Vec<(usize, Finding)> {
    let options = Options {
        generated: settings["generated-is-used"] != false,
        field_writes: settings["field-writes-are-uses"] != false,
        post_reads: settings["post-statements-are-reads"] == true,
        exported_fields: settings["exported-fields-are-used"] != false,
    };
    let mut packages = HashMap::<_, Graph>::new();
    for (index, (path, file)) in files.iter().enumerate() {
        if path.extension().is_some_and(|ext| ext == "go") && file.text(0) == "package" {
            packages
                .entry(file.text(1))
                .or_default()
                .collect(file, index, &options);
        }
    }
    let mut findings = Vec::new();
    let mut functions = HashSet::new();
    for graph in packages.into_values() {
        graph.report(files, &options, &mut findings, &mut functions);
    }
    locals::check(files, settings, &mut findings, &functions);
    findings.sort_by_key(|(index, f)| (*index, f.line, f.column));
    findings
}

struct Options {
    generated: bool,
    field_writes: bool,
    post_reads: bool,
    exported_fields: bool,
}

#[derive(Clone, Copy, Default)]
struct Object<'s> {
    file: usize,
    at: usize,
    end: usize,
    name: &'s str,
    kind: &'static str,
    owner: &'s str,
    receiver: &'s str,
    pointer: bool,
    root: bool,
}

#[derive(Default)]
struct Graph<'s> {
    objects: Vec<Object<'s>>,
    names: HashMap<&'s str, usize>,
    members: HashMap<&'s str, Vec<usize>>,
    fields: HashMap<&'s str, Vec<usize>>,
    interface_methods: HashSet<&'s str>,
    // Names mentioned in package values, type definitions or signatures.
    // Those types can flow between functions without a local type reference.
    shared_types: HashSet<&'s str>,
    // Edges that don't arise from a token reference (constant groups,
    // exported methods and fields of a reachable type).
    edges: Vec<Vec<usize>>,
}

fn exported(s: &str) -> bool {
    s.starts_with(char::is_uppercase)
}

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_alphabetic())
}

#[derive(Default)]
struct Brace<'s> {
    end: usize,
    owner: &'s str,
    key: Option<usize>,
    element: Option<usize>,
}

// Recover the start of a literal type such as map[string][]*Pair[int].
// Elided literals inherit one level of their container's type at a time.
fn literal_start(f: &File<'_>, open: usize, parent: Option<&Brace<'_>>) -> Option<usize> {
    let mut i = open.checked_sub(1)?;
    match f.text(i) {
        ":" => return parent?.element,
        "{" | "," => return parent?.key.or(parent?.element),
        "]" => i = f.pair(i)?.checked_sub(1)?,
        _ => {}
    }
    if !ident(f.text(i)) {
        return None;
    }
    if i >= 2 && f.text(i - 1) == "." {
        i -= 2;
    }
    while i > 0 {
        match f.text(i - 1) {
            "*" => i -= 1,
            "]" => {
                i = f.pair(i - 1)?;
                if i > 0 && f.text(i - 1) == "map" {
                    i -= 1;
                }
            }
            _ => break,
        }
    }
    Some(i)
}

impl<'s> Brace<'s> {
    fn new(f: &File<'s>, open: usize, body: Option<usize>, parent: Option<&Self>) -> Self {
        let mut brace = Self {
            end: f.pair(open).unwrap(),
            ..Self::default()
        };
        // The body of a function returning T isn't a literal of T.
        if Some(open) != body
            && let Some(mut i) = literal_start(f, open, parent)
        {
            if f.text(i) == "*" {
                i += 1;
            }
            if f.text(i) == "map" && f.text(i + 1) == "[" {
                brace.key = Some(i + 2);
                i += 1;
            }
            if f.text(i) == "[" {
                brace.element = f.pair(i).map(|end| end + 1);
            } else if f.text(i + 1) != "." {
                brace.owner = f.text(i);
            }
        }
        brace
    }
}

// Find one specification or declaration, accounting for automatic semicolons.
// Skipping nested delimiters keeps multiline bodies and literals intact.
fn end_of(f: &File<'_>, mut i: usize, limit: usize) -> usize {
    while i < limit {
        if f.text(i) == ";" {
            break;
        }
        if matches!(f.text(i), "(" | "[" | "{") {
            i = f.pair(i).unwrap();
        }
        let t = f.tokens[i];
        i += 1;
        if i < limit
            && f.tokens[i].line > t.line
            && (ident(t.text)
                || matches!(t.text, ")" | "]" | "}" | "++" | "--")
                || t.text.starts_with(['"', '\'', '`'])
                || t.text.starts_with(|c: char| c.is_ascii_digit()))
        {
            break;
        }
    }
    i
}

fn specs(f: &File<'_>, mut a: usize, end: usize) -> impl Iterator<Item = (usize, usize)> {
    std::iter::from_fn(move || {
        while a < end && f.text(a) == ";" {
            a += 1;
        }
        if a >= end {
            return None;
        }
        let start = a;
        a = end_of(f, a, end);
        Some((start, a))
    })
}

fn last_name(f: &File<'_>, mut a: usize, end: usize) -> usize {
    while a + 2 < end && f.text(a + 1) == "," && ident(f.text(a + 2)) {
        a += 2;
    }
    a
}

fn has_directive(file: &File<'_>, i: usize) -> bool {
    file.src[..file.tokens[i].start]
        .rsplit('\n')
        .skip(1)
        .map(str::trim)
        .take_while(|line| line.starts_with("//"))
        .any(|line| {
            line.starts_with("//go:")
                || line.starts_with("//export ")
                || line.starts_with("//lint:ignore U1000 ")
        })
}

impl<'s> Graph<'s> {
    fn add(&mut self, o: Object<'s>) -> usize {
        let id = self.objects.len();
        if o.owner.is_empty() {
            if o.name != "_" {
                self.names.insert(o.name, id);
            }
        } else {
            self.members.entry(o.name).or_default().push(id);
            if o.kind == "field" {
                self.fields.entry(o.owner).or_default().push(id);
            }
        }
        self.objects.push(o);
        self.edges.push(Vec::new());
        id
    }

    fn collect(&mut self, f: &File<'s>, file: usize, options: &Options) {
        let generated = options.generated && f.is_generated();
        for (i, end) in specs(f, 2, f.tokens.len()) {
            let kind = match f.text(i) {
                "func" => "func",
                "type" => "type",
                "var" => "var",
                "const" => "const",
                _ => continue,
            };
            let root = generated || has_directive(f, i);
            if kind != "type" {
                let stop = if kind == "func" && f.text(end - 1) == "}" {
                    f.pair(end - 1).unwrap_or(end)
                } else {
                    end
                };
                self.shared_types.extend(
                    f.tokens[i..stop]
                        .iter()
                        .map(|t| t.text)
                        .filter(|s| ident(s)),
                );
            }
            let base = Object {
                file,
                kind,
                end,
                root,
                ..Object::default()
            };
            if kind == "func" {
                let mut o = base;
                let mut at = i + 1;
                if f.text(at) == "(" {
                    let close = f.pair(at).unwrap();
                    let mut ty = at + 1;
                    if ident(f.text(ty)) && (ident(f.text(ty + 1)) || f.text(ty + 1) == "*") {
                        o.receiver = f.text(ty);
                        ty += 1;
                    }
                    o.pointer = f.text(ty) == "*";
                    o.owner = f.text(ty + usize::from(o.pointer));
                    at = close + 1;
                }
                if !ident(f.text(at)) || at + 1 >= end {
                    continue;
                }
                o.at = at;
                o.name = f.text(at);
                o.root |= o.name == "_"
                    || f.text(end - 1) != "}"
                    || (o.owner.is_empty()
                        && (exported(o.name)
                            || o.name == "init"
                            || (o.name == "main" && f.text(1) == "main")));
                self.add(o);
                continue;
            }
            let grouped = f.text(i + 1) == "(";
            let start = i + 1 + usize::from(grouped);
            let limit = if grouped { f.pair(i + 1).unwrap() } else { end };
            let mut previous = None;
            let mut last_line = 0;
            for (a, b) in specs(f, start, limit) {
                if !ident(f.text(a)) {
                    continue;
                }
                if f.tokens[a].line != last_line + 1 {
                    previous = None;
                }
                let last_token = f.tokens[b - 1];
                last_line = last_token.line + last_token.text.matches('\n').count();
                let last = if kind == "type" {
                    a
                } else {
                    last_name(f, a, b)
                };
                for at in (a..=last).step_by(2) {
                    let name = f.text(at);
                    let o = Object {
                        at,
                        end: b,
                        name,
                        root: root || exported(name) || name == "_",
                        ..base
                    };
                    let id = self.add(o);
                    if kind == "type" {
                        self.shared_types.extend(
                            f.tokens[a + 1..b]
                                .iter()
                                .map(|t| t.text)
                                .filter(|s| ident(s)),
                        );
                        self.type_members(f, id, generated, options);
                    } else if kind == "const" && name != "_" {
                        if let Some(prev) = previous {
                            self.edges[id].push(prev);
                            self.edges[prev].push(id);
                        }
                        previous = Some(id);
                    }
                }
            }
        }
    }

    fn type_members(&mut self, f: &File<'s>, id: usize, generated: bool, options: &Options) {
        let o = self.objects[id];
        let mut ty = o.at + 1;
        if f.text(ty) == "[" {
            ty = f.pair(ty).unwrap() + 1;
        }
        if !matches!(f.text(ty), "struct" | "interface") || f.text(ty + 1) != "{" {
            return;
        }
        let is_interface = f.text(ty) == "interface";
        if !is_interface {
            self.objects[id].end = ty;
        }
        let mut host_layout = false;
        for (a, b) in specs(f, ty + 2, f.pair(ty + 1).unwrap()) {
            if is_interface {
                if f.text(a + 1) == "(" {
                    self.interface_methods.insert(f.text(a));
                }
                continue;
            }
            let last = last_name(f, a, b);
            let field_type = last + 1;
            // Embedded fields expose their type's fields and method set.
            if !ident(f.text(a))
                || field_type == b
                || f.text(field_type) == "."
                || f.text(field_type).starts_with(['`', '"'])
                || (f.text(field_type) == "[" && f.pair(field_type) == Some(b - 1))
            {
                let t = a + usize::from(f.text(a) == "*");
                // A pointer to the enclosing type cannot promote additional
                // fields or methods: they already belong to the outer type.
                // On one line, unused coalesces the field with the same-named type.
                let recursive = f.text(t) == o.name
                    && f.text(a) == "*"
                    && f.tokens[t].line != f.tokens[o.at].line;
                if (!options.exported_fields || recursive)
                    && !exported(f.text(t))
                    && f.text(t + 1) != "."
                {
                    self.add(Object {
                        at: t,
                        kind: "field",
                        owner: o.name,
                        name: f.text(t),
                        end: b,
                        root: generated,
                        ..o
                    });
                } else {
                    // The concrete type may be declared later.
                    self.objects[id].end = o.end;
                }
                continue;
            }
            host_layout |=
                f.text(field_type) == "structs" && f.text(field_type + 2) == "HostLayout";
            for at in (a..=last).step_by(2) {
                let name = f.text(at);
                let field = self.add(Object {
                    at,
                    kind: "field",
                    owner: o.name,
                    name,
                    end: b,
                    root: generated,
                    ..o
                });
                if exported(name)
                    || name == "_"
                    || matches!(f.text(field_type), "noCopy" | "NoCopy")
                {
                    self.edges[id].push(field);
                }
            }
        }
        if host_layout && let Some(fields) = self.fields.get(o.name) {
            self.edges[id].extend(fields);
        }
    }

    fn report(
        mut self,
        files: &[(&Path, File<'s>)],
        options: &Options,
        out: &mut Vec<(usize, Finding)>,
        functions: &mut HashSet<(usize, usize)>,
    ) {
        let mut pending = Vec::new();
        for (id, o) in self.objects.iter().enumerate() {
            if o.root {
                pending.push(id);
            }
            if !o.owner.is_empty()
                && let Some(&owner) = self.names.get(o.owner)
            {
                self.edges[id].push(owner);
                if o.kind == "func" && (exported(o.name) || self.interface_methods.contains(o.name))
                {
                    self.edges[owner].push(id);
                }
            }
        }
        let mut reached = vec![false; self.objects.len()];
        while let Some(id) = pending.pop() {
            if std::mem::replace(&mut reached[id], true) {
                continue;
            }
            pending.extend(&self.edges[id]);
            let o = self.objects[id];
            if o.kind == "func" {
                functions.insert((o.file, o.at));
            }
            let (path, f) = &files[o.file];
            let test = path
                .file_name()
                .is_some_and(|s| s.to_string_lossy().ends_with("_test.go"));
            self.references(f, o, test, options, &mut pending);
        }
        for (id, o) in self.objects.iter().enumerate() {
            if reached[id] {
                continue;
            }
            if !o.owner.is_empty() {
                let Some(&owner) = self.names.get(o.owner) else {
                    continue;
                };
                if o.kind == "field" && !reached[owner] {
                    continue;
                }
            }
            let f = &files[o.file].1;
            let name = if o.kind != "func" || o.owner.is_empty() {
                o.name.to_owned()
            } else {
                let mut receiver = o.owner.to_owned();
                if o.at >= 2
                    && f.text(o.at - 2) == "]"
                    && let Some(open) = f.pair(o.at - 2)
                {
                    let args = crate::gocritic::arguments(f, open)
                        .into_iter()
                        .map(|(a, _)| f.text(a))
                        .collect::<Vec<_>>();
                    receiver.push_str(&format!("[{}]", args.join(", ")));
                }
                if o.pointer {
                    format!("(*{receiver}).{}", o.name)
                } else {
                    format!("{receiver}.{}", o.name)
                }
            };
            out.push((
                o.file,
                f.finding(o.at, "UNUSED", format!("{} {name} is unused", o.kind)),
            ));
        }
    }

    fn references(
        &self,
        f: &File<'s>,
        o: Object<'s>,
        test: bool,
        options: &Options,
        pending: &mut Vec<usize>,
    ) {
        let mut braces = Vec::new();
        let mut shadowed = Vec::new();
        let mut local_names = None;
        let body = if o.kind == "func" && f.text(o.end - 1) == "}" {
            f.pair(o.end - 1)
        } else {
            None
        };
        for i in o.at + 1..o.end {
            let name = f.text(i);
            if name == "{" {
                let brace = Brace::new(f, i, body, braces.last());
                if options.field_writes
                    && f.text(i + 1) != "}"
                    && f.text(i + 2) != ":"
                    && let Some(fields) = self.fields.get(brace.owner)
                {
                    pending.extend(fields);
                }
                braces.push(brace);
                continue;
            }
            if name == "}" {
                braces.pop();
                continue;
            }
            if !ident(name) {
                continue;
            }
            let selector = f.text(i - 1) == ".";
            let next = f.text(i + 1);
            let post = matches!(next, "++" | "--") && !options.post_reads;
            let write = matches!(
                next,
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "&^="
            ) || post;
            let field_key = next == ":"
                && matches!(f.text(i - 1), "{" | ",")
                && braces
                    .last()
                    .is_some_and(|brace| self.fields.contains_key(brace.owner));
            if !selector
                && !field_key
                && let Some(&id) = self.names.get(name)
            {
                let target = self.objects[id];
                if !target.root
                    && let Some(open) = body
                {
                    if i < open {
                        let args = if f.text(o.at + 1) == "[" {
                            f.pair(o.at + 1).unwrap() + 1
                        } else {
                            o.at + 1
                        };
                        if f.text(args) == "("
                            && i < f.pair(args).unwrap()
                            && crate::revive::parameter_names(f, args).any(|n| n == i)
                        {
                            shadowed.push((id, open, o.end));
                            continue;
                        }
                    } else if let Some(brace) = braces.last() {
                        let end = brace.end;
                        // A short declaration starts shadowing *after* evaluating
                        // the initializer. "x := x" reads the package-level x.
                        let last = last_name(f, i, end);
                        if f.text(i - 1) == "var"
                            || (f.text(last + 1) == ":="
                                && !matches!(f.text(i - 1), "for" | "if" | "switch" | ","))
                        {
                            shadowed.push((id, end_of(f, i, end), end));
                            continue;
                        }
                        if name == o.receiver
                            || shadowed
                                .iter()
                                .any(|&(n, start, end)| n == id && start <= i && i < end)
                        {
                            continue;
                        }
                    }
                }
                if target.kind != "var" || !write || test {
                    pending.push(id);
                }
            }
            if !selector && (next != ":" || braces.last().is_some_and(|b| b.element.is_some())) {
                continue;
            }
            let Some(matches) = self.members.get(name) else {
                continue;
            };
            // Qualify receiver references and keyed struct literals. A selector
            // on an unknown value may refer to a promoted method or field.
            let owner = if selector {
                if i >= 2
                    && !o.receiver.is_empty()
                    && f.text(i - 2) == o.receiver
                    && (i < 3 || f.text(i - 3) != ".")
                {
                    o.owner
                } else {
                    ""
                }
            } else {
                braces.last().map_or("", |brace| brace.owner)
            };
            let qualified =
                !owner.is_empty() && matches.iter().any(|&id| self.objects[id].owner == owner);
            for &id in matches {
                let member = self.objects[id];
                if qualified && member.owner != owner {
                    continue;
                }
                if member.kind == "field" {
                    if !options.field_writes && (write || !selector) {
                        continue;
                    }
                    // Without a package-level reference, a receiver of this
                    // type must originate in this declaration. An unrelated
                    // selector or anonymous literal cannot keep its field live.
                    if !qualified
                        && !exported(member.name)
                        && !self.shared_types.contains(member.owner)
                        && !local_names
                            .get_or_insert_with(|| {
                                f.tokens[o.at..o.end]
                                    .iter()
                                    .map(|t| t.text)
                                    .filter(|s| ident(s))
                                    .collect::<HashSet<_>>()
                            })
                            .contains(member.owner)
                    {
                        continue;
                    }
                } else if !selector {
                    continue;
                }
                pending.push(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(a: &str, b: &str) -> Vec<String> {
        let files = [
            (Path::new("a.go"), File::parse(a).unwrap()),
            (Path::new("b.go"), File::parse(b).unwrap()),
        ];
        check(&files).into_iter().map(|(_, f)| f.message).collect()
    }

    #[test]
    fn respects_packages_and_ignores_self_recursion() {
        let decls = "package p\nfunc live() {}\nfunc recur[T any]() { recur[T]() }";
        assert_eq!(
            names(decls, "package p\nvar Callback = live"),
            ["func recur is unused"]
        );
        assert_eq!(
            names(
                decls,
                "package p_test\nfunc live() {}\nfunc Test() { live() }"
            ),
            ["func live is unused", "func recur is unused"]
        );
    }

    #[test]
    fn dead_chains_and_recursive_cycles_are_not_roots() {
        let a = "package p\nconst k = 1\nvar limit = k\nfunc old(){ f(limit) }";
        let b = "package p\nfunc f(x int){ g(x) }\nfunc g(x int){ f(x) }";
        assert_eq!(
            names(a, b),
            [
                "const k is unused",
                "var limit is unused",
                "func old is unused",
                "func f is unused",
                "func g is unused"
            ]
        );
        assert!(names(a, &format!("{b}\nfunc init() {{ old() }}")).is_empty());
    }

    #[test]
    fn receivers_and_fields_are_not_shared_by_name() {
        let a = "package p\ntype A struct{ x,y int }\ntype B struct{ x int }\nfunc (a *A) load() int {return a.x}\nfunc (b *B) load() int {return b.x}";
        let b = "package p\nfunc (a *A) Export() int { return a.load() }";
        assert_eq!(
            names(a, b),
            [
                "field y is unused",
                "field x is unused",
                "func (*B).load is unused"
            ]
        );
    }

    #[test]
    fn unused_receivers_do_not_keep_methods_or_constants_alive() {
        let a =
            "package p\nconst (\n _ = iota\n first\n second\n)\ntype hidden struct { private int }";
        let b = "package p\nfunc (v hidden) Export() int { return first + v.private }";
        assert_eq!(
            names(a, b),
            [
                "const first is unused",
                "const second is unused",
                "type hidden is unused",
                "func hidden.Export is unused"
            ]
        );
        assert!(names(a, &format!("{b}\nvar Exposed hidden")).is_empty());
    }

    #[test]
    fn recognizes_interfaces_keyed_and_positional_literals() {
        let a = "package p\ntype Marker interface{ mark() }\ntype A struct{ a,b int }\nfunc (A) mark() {}";
        assert!(names(a, "package p\nvar X = A{1,2}").is_empty());
        assert_eq!(names(a, "package p\nvar X = A{a:1}"), ["field b is unused"]);
    }

    #[test]
    fn independent_structs_do_not_share_field_uses() {
        let a = r#"package p
type record struct { label string; hidden bool }
func Inspect() { use(record{}) }
func use(any) {}
"#;
        let b = r#"package p
type point struct { label string; hidden bool }
func Show(v point){println(v.label,v.hidden)}
func Other(){
 cases:=[]struct{label string}{{label:"demo"}}
 for _,test:=range cases{println(test.label)}
}"#;
        assert_eq!(
            names(a, b),
            ["field label is unused", "field hidden is unused"]
        );
        assert!(
            names(
                &format!("{a}\nfunc Read(){{v:=record{{}};println(v.label,v.hidden)}}"),
                b
            )
            .is_empty()
        );
    }

    #[test]
    fn a_self_embedding_does_not_promote_its_own_fields() {
        let a = "package p\ntype node struct{\n *node\n Text string\n}\nfunc Use(){_=node{}}";
        assert_eq!(names(a, "package p"), ["field node is unused"]);
        assert!(names(a, "package p; func Read(v node)*node{return v.node}").is_empty());
        assert!(names(a, "package p; var Seed=node{node:nil}").is_empty());
        assert!(
            names(
                "package p; type node struct{*node; Text string}",
                "package p;var Root node"
            )
            .is_empty()
        );
    }

    #[test]
    fn fields_returned_through_other_declarations_remain_live() {
        let a = "package p; type point struct { x int }; func makePoint()point{return point{}}";
        assert!(names(a, "package p; func Read()int{return makePoint().x}").is_empty());
        let b = "package p;type holder struct{point};func Read(v holder)int{return v.x}";
        assert!(names("package p;type point struct{x int}", b).is_empty());
    }

    #[test]
    fn instantiated_types_own_their_literal_fields() {
        let a = "package p\ntype Pair[T any] struct{ left,right T }\ntype Other struct{ left int }";
        assert_eq!(
            names(a, "package p\nvar P = Pair[int]{1, 2}"),
            ["field left is unused"]
        );
        assert_eq!(
            names(a, "package p\nvar P = Pair[int]{left: 1}"),
            ["field right is unused", "field left is unused"]
        );
    }

    #[test]
    fn elided_literals_take_their_type_from_the_enclosing_container() {
        let a = "package p\ntype Meta struct{ age int }";
        for b in [
            "var Table = map[string]Meta{\"a\": {42}}",
            "var Table = map[Meta]bool{{42}: true}",
            "var Table = map[string][]*Meta{\"a\": {{42}}}",
        ] {
            assert!(names(a, &format!("package p\n{b}")).is_empty(), "{b}");
        }
        let a = "package p\ntype Pair[T any] struct{ left,right T }";
        assert_eq!(
            names(a, "package p\nvar P = []Pair[int]{{left: 1}}"),
            ["field right is unused"]
        );
        assert_eq!(
            names(a, "package p\nvar P = []Pair[int]{{}}"),
            ["field left is unused", "field right is unused"]
        );
    }

    #[test]
    fn settings_change_write_and_generated_roots() {
        let files = [(Path::new("p.go"), File::parse("package p\ntype A struct { x int }\nvar counter int\nfunc F(v A) {v.x=1; counter++}").unwrap()),
             (Path::new("gen.go"),File::parse("// Code generated by generator. DO NOT EDIT.\npackage p\nfunc generated(){}").unwrap())];
        assert_eq!(check(&files)[0].1.message, "var counter is unused");
        let cfg = serde_json::json!({"generated-is-used":false,"post-statements-are-reads":true,"field-writes-are-uses":false});
        let found = check_with_settings(&files, &cfg);
        assert_eq!(
            found
                .iter()
                .map(|(_, f)| f.message.as_str())
                .collect::<Vec<_>>(),
            ["field x is unused", "func generated is unused"]
        );
    }

    #[test]
    fn local_names_do_not_make_package_declarations_live() {
        let a = "package p\nvar label string\nfunc build(){}\nvar size int\nvar reset string";
        let b = "package p\nfunc Public(label string){println(label); build:=1;println(build);size+=1}\nfunc Other(){ reset:=reset; println(reset) }";
        assert_eq!(
            names(a, b),
            [
                "var label is unused",
                "func build is unused",
                "var size is unused"
            ]
        );
    }

    #[test]
    fn a_short_declaration_cannot_hide_a_keyed_field() {
        let src = "package p\ntype A struct{ item int }\ntype item struct{}\nfunc New() A { item:=1; return A{item:item} }";
        assert_eq!(names(src, "package p"), ["type item is unused"]);
    }

    #[test]
    fn a_map_key_is_a_read_even_when_it_names_a_field_elsewhere() {
        let src = "package p\nconst key = \"k\"\ntype Record struct{ key int }\nvar Dict = map[string]int{key:1}";
        assert_eq!(names(src, "package p"), ["field key is unused"]);
    }

    #[test]
    fn generic_receivers_keep_type_parameters_in_diagnostics() {
        let src = "package p\ntype Pair[A,B any] struct{}\nfunc (*Pair[T,U]) reset(){}";
        assert_eq!(
            names(src, "package p"),
            ["func (*Pair[T, U]).reset is unused"]
        );
    }

    #[test]
    fn multiline_constant_groups_end_at_the_last_line() {
        let src = "package p\nconst (\n Known=`first\nsecond`\n spare=1\n\n dead=2\n)";
        assert_eq!(names(src, "package p"), ["const dead is unused"]);
    }

    #[test]
    fn return_type_is_not_an_unkeyed_literal() {
        let src = "package p\ntype T struct{ kept, dead int }\nfunc Make()*T { return &T{kept:1} }";
        assert_eq!(names(src, "package p"), ["field dead is unused"]);
    }

    #[test]
    fn skips_entry_points_methods_directives_and_foreign_bodies() {
        let src = "package main\nfunc main() {}\nfunc init() {}\nfunc (v T) hidden() {}\n//go:linkname bridge other.fn\nfunc bridge() {}\nfunc native()\nfunc Public() {}";
        assert!(
            names(
                src,
                "// Code generated by tool. DO NOT EDIT.\npackage main\nfunc gen() {}"
            )
            .is_empty()
        );
    }

    #[test]
    fn only_top_level_simple_types_and_constants() {
        let src = "package p\ntype hidden interface {}\nconst limit = 9\nfunc F() { const local = 3; use(local) }";
        assert_eq!(
            names(src, "package p"),
            ["type hidden is unused", "const limit is unused"]
        );
    }
}
