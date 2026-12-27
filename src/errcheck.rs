//! Native errcheck. Resolve only calls whose return values are discarded.
pub(crate) mod symbols;
pub(crate) mod syntax;

use crate::{File, Finding};
use serde_json::Value;
use std::{collections::HashMap, path::Path};
use symbols::{Project, Signature};
use syntax::{Expr, Scope, Source, Step, end_of, ident, specs};

pub fn check_package(
    files: &[(&Path, File<'_>)],
    out: &mut [Vec<Finding>],
    errcheck: Option<&Value>,
    gosec: Option<&Value>,
) {
    let mut groups = HashMap::<_, [Vec<usize>; 2]>::new();
    for (i, (path, f)) in files.iter().enumerate() {
        if !path.extension().is_some_and(|x| x == "go") || f.text(0) != "package" {
            continue;
        }
        let test = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().ends_with("_test.go"));
        groups
            .entry((path.parent().unwrap_or(Path::new(".")), f.text(1)))
            .or_default()[usize::from(test)]
        .push(i);
    }
    for ((dir, pkg), batches) in groups {
        let mut project = Project::new(dir, pkg);
        let name = project.name.clone();
        for batch in batches {
            let mut sources: Vec<_> = batch
                .iter()
                .map(|&i| Source::new(&files[i].1, &name))
                .collect();
            for s in &mut sources {
                project.resolve_imports(s);
                project.local.index(s);
            }
            for (i, s) in batch.into_iter().zip(sources) {
                scan(&s, &mut project, &mut out[i], errcheck, gosec);
            }
        }
    }
}

#[cfg(test)]
fn configured(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let mut project = Project::new(Path::new(""), f.text(1));
    let name = project.name.clone();
    let source = Source::new(f, &name);
    project.local.index(&source);
    scan(&source, &mut project, out, Some(settings), None);
}

#[cfg(test)]
fn check(f: &File<'_>, out: &mut Vec<Finding>) {
    configured(f, out, &Value::Null);
}

pub(crate) fn start_of(f: &File<'_>, i: usize) -> usize {
    callee_head(f, i, None)
}

// Prefixes already visited in token order need not be walked a second time.
fn callee_head(f: &File<'_>, mut i: usize, known: Option<&HashMap<usize, usize>>) -> usize {
    loop {
        if matches!(f.text(i), ")" | "]") {
            if let Some(&start) = known.and_then(|heads| heads.get(&i)) {
                return start;
            }
            let open = f.pair(i).unwrap();
            i = if open > 0
                && f.tokens[open - 1].line == f.tokens[open].line
                && !matches!(
                    f.text(open - 1),
                    "go" | "defer" | "return" | "if" | "switch" | "for" | "case"
                )
                && (ident(f.text(open - 1)) || matches!(f.text(open - 1), "]" | ")"))
            {
                open - 1
            } else {
                open
            };
        } else if i >= 2 && f.text(i - 1) == "." {
            i -= 2;
        } else {
            return i;
        }
    }
}

fn callable(f: &File<'_>, start: usize, open: usize) -> bool {
    if start >= open {
        return false;
    }
    match f.text(start) {
        "func" => open > start + 1 && f.text(start + 1) == "(",
        "(" => true,
        "if" | "for" | "switch" | "return" | "case" | "var" | "go" | "defer" | "select"
        | "range" | "const" | "type" => false,
        name => ident(name),
    }
}

// A statement may call the result of another call or a function literal.
// Only join adjacent tokens across lines when Go would not insert a semicolon.
pub(crate) fn call_start(
    f: &File<'_>,
    open: usize,
    heads: &mut HashMap<usize, usize>,
) -> Option<usize> {
    let prev = open.checked_sub(1)?;
    if f.tokens[prev].line != f.tokens[open].line {
        return None;
    }
    if !ident(f.text(prev)) && !matches!(f.text(prev), ")" | "]" | "}") {
        return None;
    }
    let start = if f.text(prev) == "}" {
        *heads.get(&prev)?
    } else {
        callee_head(f, prev, Some(heads))
    };
    if !callable(f, start, open) {
        return None;
    }
    let close = f.pair(open)?;
    if matches!(f.text(close + 1), "(" | "." | "[") {
        heads.insert(close, start);
    }
    Some(start)
}

pub(crate) fn bind_var(s: &Source<'_>, scopes: &mut [Scope], start: usize) {
    let f = s.f;
    let mut last = start;
    while f.text(last + 1) == "," {
        last += 2;
    }
    let inferred = f.text(last + 1) == "=";
    let mut rhs = last + 2;
    let mut end = if inferred { end_of(f, rhs) } else { rhs };
    let mut value = if inferred {
        s.expr(rhs, end, scopes)
    } else {
        Expr::ty(s.value_type(last + 1))
    };
    let multiple = inferred && f.text(end) == ",";
    let mut bindings = Scope::new();
    for (slot, i) in (start..=last).step_by(2).enumerate() {
        if multiple && slot > 0 {
            rhs = end + 1;
            end = end_of(f, rhs);
            value = s.expr(rhs, end, scopes);
        }
        if f.text(i) != "_" {
            let result = if inferred && !multiple { slot } else { 0 };
            bindings.insert(f.text(i).to_owned(), value.clone().slot(result));
        }
    }
    scopes.last_mut().unwrap().extend(bindings);
}

fn statement(f: &File<'_>, start: usize, end: usize) -> bool {
    if start == 0
        || !matches!(f.text(end + 1), "" | ";" | "}")
            && f.tokens[end + 1].line == f.tokens[end].line
    {
        return false;
    }
    let prev = f.tokens[start - 1];
    matches!(prev.text, "{" | ";" | ":" | "defer" | "go")
        || (prev.line < f.tokens[start].line
            && (matches!(prev.text, "++" | "--")
                || prev
                    .text
                    .ends_with(|c: char| c.is_alphanumeric() || "_)]}\"`".contains(c))))
}

fn literal(f: &File<'_>, open: usize, nested: bool) -> bool {
    if open < 2 {
        return false;
    }
    let prev = f.text(open - 1);
    if nested && matches!(prev, "{" | "," | ":") {
        return true;
    }
    if prev == "}"
        && f.pair(open - 1)
            .is_some_and(|i| i > 0 && f.text(i - 1) == "struct")
    {
        return true;
    }
    if !ident(prev) || matches!(prev, "for" | "else" | "switch" | "select") {
        return false;
    }
    let i = if open >= 4 && f.text(open - 2) == "." {
        open - 4
    } else {
        open - 2
    };
    matches!(
        f.text(i),
        "=" | ":=" | "&" | "]" | "return" | "(" | "," | ":" | "{"
    )
}

// github.com/kisielk/errcheck v1.20.0, DefaultExcludedSymbols.
fn excluded(full: &str, arg: &str) -> bool {
    if matches!(full, "fmt.Fprint" | "fmt.Fprintf" | "fmt.Fprintln") {
        return matches!(arg, "*bytes.Buffer" | "*strings.Builder" | "os.Stderr");
    }
    match full.rsplit_once('.') {
        Some((
            "(*bytes.Buffer)" | "(*strings.Builder)",
            "Write" | "WriteRune" | "WriteString" | "WriteByte",
        ))
        | Some(("(*hash/maphash.Hash)", "Write" | "WriteString" | "WriteByte")) => true,
        _ => matches!(
            full,
            "fmt.Print"
                | "fmt.Printf"
                | "fmt.Println"
                | "crypto/rand.Read"
                | "math/rand.Read"
                | "(*math/rand.Rand).Read"
                | "(*io.PipeReader).CloseWithError"
                | "(*io.PipeWriter).CloseWithError"
                | "(hash.Hash).Write"
                | "(*crypto/sha3.SHA3).Write"
                | "(*crypto/sha3.SHAKE).Read"
                | "(*crypto/sha3.SHAKE).Write"
        ),
    }
}

struct Analyzer<'a, 'b, 'c> {
    s: &'a Source<'a>,
    scopes: Vec<Scope>,
    project: &'b mut Project<'c>,
    settings: &'a Value,
    errcheck: bool,
    gosec: Option<&'a Value>,
    audit: bool,
    out: &'b mut Vec<Finding>,
}

impl Analyzer<'_, '_, '_> {
    fn report(&mut self, start: usize, open: usize, slot: Option<(usize, usize)>) {
        let f = self.s.f;
        if !callable(f, start, open) {
            return;
        }
        let signature = if f.text(start) == "recover"
            && open == start + 1
            && !self.scopes.iter().any(|s| s.contains_key("recover"))
        {
            Signature {
                full: String::new(),
                results: vec!["error".into()],
            }
        } else {
            let expr = self.s.expr(start, f.pair(open).unwrap() + 1, &self.scopes);
            let Some(sig) = self.project.resolve(&expr).signature else {
                return;
            };
            sig
        };
        if let Some(config) = self.gosec
            && !matches!(f.text(start.saturating_sub(1)), "go" | "defer")
            && (slot.is_none() || self.audit)
            && let Some(idx) = signature.results.iter().position(|ty| ty == "error")
            && slot.is_none_or(|(n, _)| n == idx)
            && f.text(start) != "recover"
        {
            let at = slot.map_or(start, |(n, pos)| pos.saturating_sub(n * 2));
            crate::gosec::unchecked(f, self.out, config, at, start, open, &signature.full);
        }
        if !self.errcheck || (slot.is_some() && self.settings["check-blank"] != true) {
            return;
        }
        let Some(pos) = signature.results.iter().enumerate().find_map(|(n, ty)| {
            if slot.is_none_or(|(idx, _)| idx == n) && self.project.is_error(ty) {
                Some(slot.map_or(open, |(_, pos)| pos))
            } else {
                None
            }
        }) else {
            return;
        };
        let full = &signature.full;
        let end = if f.text(open - 1) == "]" {
            f.pair(open - 1).unwrap()
        } else {
            open
        };
        let selector = end >= start + 3 && f.text(end - 2) == ".";
        let excludes = self.settings["exclude-functions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut arg = String::new();
        if !excludes.is_empty()
            || matches!(full.as_str(), "fmt.Fprint" | "fmt.Fprintf" | "fmt.Fprintln")
        {
            let i = open + 1;
            let end = end_of(f, i);
            if end == i + 3
                && self.s.imports.get(f.text(i)) == Some(&"os")
                && matches!(f.text(i + 2), "Stderr" | "Stdout")
            {
                arg = format!("os.{}", f.text(i + 2));
            } else {
                arg = self.project.resolve(&self.s.expr(i, end, &self.scopes)).ty;
            }
        }
        if (self.settings["disable-default-exclusions"] != true && excluded(full, &arg))
            || (selector
                && excludes
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|s| s == full || (!arg.is_empty() && s == format!("{full}({arg})"))))
        {
            return;
        }
        let text = if !selector || full.is_empty() {
            "Error return value is not checked".to_string()
        } else {
            let simple = (start..end).all(|i| {
                if (i - start).is_multiple_of(2) {
                    ident(f.text(i))
                } else {
                    f.text(i) == "."
                }
            });
            let name = if simple && self.settings["verbose"] != true {
                (start..end).map(|i| f.text(i)).collect::<String>()
            } else {
                full.clone()
            };
            format!("Error return value of `{name}` is not checked")
        };
        self.out.push(f.finding(pos, "ERRCHECK", text));
    }

    fn assignment(&mut self, eq: usize) {
        let f = self.s.f;
        let mut first = eq - 1;
        while first >= 2 && f.text(first - 1) == "," && ident(f.text(first - 2)) {
            first -= 2;
        }
        let range = f.text(eq + 1) == "range";
        let mut begin = eq + 1 + usize::from(range);
        let mut end = end_of(f, begin);
        if range && end > begin && f.text(end - 1) == "}" {
            end = f.pair(end - 1).unwrap();
        }
        let multi = f.text(end) == ",";
        let mut bindings = Scope::new();
        for (n, i) in (first..eq).step_by(2).enumerate() {
            let slot = if multi { 0 } else { n };
            if f.text(i) == "_"
                && (self.audit || self.settings["check-blank"] == true)
                && end > begin
                && f.text(end - 1) == ")"
            {
                self.report(begin, f.pair(end - 1).unwrap(), Some((slot, i)));
            }
            if f.text(eq) == ":=" && f.text(i) != "_" {
                let mut value = self.s.expr(begin, end, &self.scopes).slot(slot);
                if range && n == 1 {
                    value = self.s.expr(begin, end, &self.scopes);
                    value.steps.push(Step::Index);
                }
                bindings.insert(f.text(i).to_owned(), value);
            }
            if multi && f.text(end) == "," {
                begin = end + 1;
                end = end_of(f, begin);
            }
        }
        self.scopes.last_mut().unwrap().extend(bindings);
    }
}

fn scan<'a>(
    s: &'a Source<'a>,
    project: &mut Project<'_>,
    out: &mut Vec<Finding>,
    errcheck: Option<&'a Value>,
    gosec: Option<&'a Value>,
) {
    let settings = errcheck.unwrap_or(&Value::Null);
    let audit = gosec.is_some_and(crate::gosec::audit);
    let f = s.f;
    let mut a = Analyzer {
        s,
        project,
        scopes: vec![Scope::new()],
        out,
        settings,
        errcheck: errcheck.is_some(),
        gosec,
        audit,
    };
    let mut bodies = HashMap::new();
    let mut closures = HashMap::new();
    let mut controls = Vec::new();
    let mut literals = vec![false];
    for (i, t) in f.tokens.iter().enumerate() {
        match t.text {
            "func" => {
                let Some(func) = s.function(i) else { continue };
                if f.text(func.body) != "{" {
                    continue;
                }
                if func.name == func.params {
                    closures.entry(f.pair(func.body).unwrap()).or_insert(i);
                }
                let mut scope = Scope::new();
                let results = f.pair(func.params).unwrap() + 1;
                for open in func
                    .receiver
                    .into_iter()
                    .chain([func.params])
                    .chain((f.text(results) == "(").then_some(results))
                {
                    for (name, ty) in s.fields(open) {
                        if !name.is_empty() {
                            scope.insert(name.to_owned(), Expr::ty(ty));
                        }
                    }
                }
                bodies.entry(func.body).or_insert(scope);
            }
            "if" | "switch" | "for" if i > 0 && f.text(i - 1) != "else" => {
                a.scopes.push(Scope::new());
                controls.push(a.scopes.len());
            }
            "{" => {
                literals.push(!bodies.contains_key(&i) && literal(f, i, *literals.last().unwrap()));
                a.scopes.push(bodies.remove(&i).unwrap_or_default());
            }
            "}" => {
                literals.pop();
                a.scopes.pop();
                if controls.last() == Some(&a.scopes.len())
                    && !matches!(f.text(i + 1), "else" | "{" | ")" | "," | "." | "]")
                {
                    controls.pop();
                    a.scopes.pop();
                }
            }
            "var" | "const" if a.scopes.len() > 1 => {
                for start in specs(f, i + 1) {
                    bind_var(s, &mut a.scopes, start);
                }
            }
            ":=" | "=" if i > 0 && (t.text == ":=" || audit || settings["check-blank"] == true) => {
                a.assignment(i)
            }
            "(" if let Some(start) = call_start(f, i, &mut closures) => {
                if !literals.last().copied().unwrap_or_default()
                    && statement(f, start, f.pair(i).unwrap())
                {
                    a.report(start, i, None);
                }
            }
            "." if settings["check-type-assertions"] == true
                && i > 0
                && f.text(i + 1) == "("
                && f.text(i + 2) != "type" =>
            {
                let start = start_of(f, i - 1);
                let pos = if start >= 3
                    && matches!(f.text(start - 1), "=" | ":=")
                    && f.text(start - 3) == ","
                {
                    (settings["check-blank"] == true && f.text(start - 2) == "_")
                        .then_some(start - 2)
                } else {
                    Some(start)
                };
                if let Some(pos) = pos {
                    a.out
                        .push(f.finding(pos, "ERRCHECK", "Error return value is not checked"));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn indirect_statements_respect_grouping_return_slots_and_go_semicolons() {
        let src = r#"package p
func delayed() func() error { return nil }
func F(f func() error, ok func() bool) {
    delayed()()
    ok()
    (f)()
    (ok)()
    defer (delayed())()
    go func() error { return nil }()
    (func() bool { return false })()
    var skip, work = ok, (f)
    skip()
    work()
    if err := delayed()(); err != nil { return }
    _ = f()
}"#;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        assert_eq!(
            out.iter().map(|item| item.line).collect::<Vec<_>>(),
            [4, 6, 8, 9, 13]
        );
    }

    #[test]
    fn grouped_calls_are_distinct_from_grouped_callbacks() {
        let src = r#"package p
func F(cb func() error) {
    _ = (cb())
    _ = (cb)()
    func() func() error { return cb }()()
    if err := (cb)(); err != nil { return }
}"#;
        let mut out = vec![];
        configured(
            &File::parse(src).unwrap(),
            &mut out,
            &json!({"check-blank":true}),
        );
        assert_eq!(out.iter().map(|item| item.line).collect::<Vec<_>>(), [4, 5]);
    }

    #[test]
    fn long_callback_chains_reuse_prior_call_heads() {
        let src = format!(
            "package p; type Chain func() Chain; func F(next Chain) {{ next{} }}",
            "()".repeat(256)
        );
        let f = File::parse(&src).unwrap();
        let last = f.tokens.len() - 3;
        assert_eq!(f.text(last), "(");
        let mut heads = HashMap::new();
        let first = last - 2 * 255 - 1;
        for i in (first + 1..=last).step_by(2) {
            assert_eq!(call_start(&f, i, &mut heads), Some(first));
        }
        assert_eq!(heads.len(), 255);
        let mut out = vec![];
        check(&f, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn deep_chains_grouped_selectors_and_callbacks_keep_the_leaf_type() {
        let src = format!(
            r#"package p
type R struct{{}}
func (r R) Next() R {{ return r }}
func (R) Stop() error {{ return nil }}
func (R) Done() bool {{ return true }}
func Keep[T any](v T) T {{ return v }}
func F(r R, cb {callbacks}error, other {callbacks}bool, e error) {{
    r{chain}.Stop()
    r{chain}.Done()
    {groups}r{suffix}.Stop()
    cb{calls}
    other{calls}
    {keep}e{close}
}}"#,
            callbacks = "func(uint) ".repeat(72),
            chain = ".Next()".repeat(256),
            groups = "(".repeat(120),
            suffix = ".Next())".repeat(120),
            calls = "(1)".repeat(72),
            keep = "Keep(".repeat(15),
            close = ")".repeat(15)
        );
        let mut out = vec![];
        check(&File::parse(&src).unwrap(), &mut out);
        assert_eq!(
            out.iter().map(|item| item.line).collect::<Vec<_>>(),
            [8, 10, 11, 13]
        );
    }

    #[test]
    fn large_grouping_depth_does_not_recurse_on_the_native_stack() {
        let src = format!(
            "package p; func F(cb func()error){{{}cb{}()}}",
            "(".repeat(3000),
            ")".repeat(3000)
        );
        let mut out = vec![];
        check(&File::parse(&src).unwrap(), &mut out);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn package_methods_chains_and_embedded_interfaces() {
        let files = [
            (
                "x.go",
                r#"package p
type Sink interface { Push([]byte) error }
type Wrap struct { Sink }
type Failure struct{}
func (*Failure) Error() string {return ""}
func (*Wrap) Child() *Wrap {return nil}
func (*Wrap) Try() *Failure {return nil}
func Open() (*Wrap,error) {return nil,nil}
func Save() error {return nil}
"#,
            ),
            (
                "main.go",
                r#"package p
func f() {
    w,err:=Open()
    if err!=nil{return}
    w.Push(nil)
    w.Child().Try()
    defer Save()
    if err := w.Push(nil); err!=nil{return}
    _=w.Try()
}"#,
            ),
            ("only_test.go", "package p; func Other() error {return nil}"),
        ]
        .map(|(name, src)| (std::path::Path::new(name), File::parse(src).unwrap()));
        let mut out = files.each_ref().map(|_| vec![]);
        check_package(&files, &mut out, Some(&Value::Null), None);
        assert_eq!(
            out[1]
                .iter()
                .map(|f| (f.line, f.column, f.message.as_str()))
                .collect::<Vec<_>>(),
            [
                (5, 11, "Error return value of `w.Push` is not checked"),
                (
                    6,
                    18,
                    "Error return value of `(*p.Wrap).Try` is not checked"
                ),
                (7, 15, "Error return value is not checked"),
            ]
        );
    }

    #[test]
    fn library_constructors_and_deferred_chains() {
        let src = r#"package p
import ("net/http";"bufio";"os"; "encoding/json";"io")
func f(client *http.Client,r io.Reader) {
    res,err:=client.Get("x")
    if err!=nil{return}
    defer res.Body.Close()
    bufio.NewReader(r).ReadBytes('a')
    json.NewEncoder(os.Stdout).Encode(1)
    _=json.NewEncoder(os.Stderr).Encode(1)
}"#;
        assert_eq!(calls(src), [(6, 25), (7, 33), (8, 38)]);
    }

    #[test]
    fn keeps_calls_inside_literals_and_reports_chains_after_increment() {
        let src = r#"package p
import "errors"
type Wrap struct { Err error }
type T struct{}
func New() *T {return nil}
func (*T) Save() error {return nil}
func f(){
    _ = Wrap{Err:errors.New("one")}
    _ = []error{errors.New("two")}
    _ = []Wrap{{Err:errors.New("three")}}
    n:=0
    n++
    New().Save()
}"#;
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(
            (out[0].line, out[0].message.as_str()),
            (13, "Error return value of `(*p.T).Save` is not checked")
        );
    }

    #[test]
    fn infers_range_element_from_promoted_fields() {
        let src = r#"package p
import "archive/zip"
func f(r *zip.ReadCloser){
    for _, x:= range r.File {
        v, err:=x.Open()
        if err!=nil {continue}
        v.Close()
    }
}"#;
        assert_eq!(lines(src, Value::Null), [7]);
    }

    #[test]
    fn custom_errors_require_the_error_method_signature() {
        let src = r#"package p
type Label struct{}
func (Label) Error(prefix string) string {return prefix}
func Make() Label {return Label{}}
func f(){Make()}"#;
        assert!(calls(src).is_empty());
    }

    #[test]
    fn imported_signature_uses_the_declared_package_and_skips_tests() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("go.mod"), "module example.org/app\n").unwrap();
        let child = root.join("go-storage");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(
            child.join("item.go"),
            r#"package store
type Entry struct{ *Entry }
func (*Entry) Close() error {return nil}
func New()*Entry{return &Entry{}}"#,
        )
        .unwrap();
        std::fs::write(
            child.join("mock_test.go"),
            "package store; func (*Entry) OnlyTest() error{return nil}",
        )
        .unwrap();
        let file = File::parse(
            r#"package main
import "example.org/app/go-storage"
func f(){
    store.New().Close()
    store.New().OnlyTest()
}"#,
        )
        .unwrap();
        let mut out = [vec![]];
        check_package(
            &[(&root.join("main.go"), file)],
            &mut out,
            Some(&Value::Null),
            None,
        );
        assert_eq!(out[0].len(), 1);
        assert_eq!(
            out[0][0].message,
            "Error return value of `(*example.org/app/go-storage.Entry).Close` is not checked"
        );
    }

    #[test]
    fn blank_positions_use_the_actual_result_slot() {
        let src = r#"package p
func pair() (error,int){return nil,0}
func f() {
    _,n:=pair()
    err,_:=pair()
    _,_ = pair()
    _,_=one(),one()
    _=err; _=n
}
func one()error{return nil}"#;
        assert_eq!(lines(src, json!({"check-blank":true})), [4, 6, 7, 7]);
    }

    #[test]
    fn range_over_callbacks_retains_return_types() {
        let src = r#"package demo
type Store struct{}
func (s *Store) Flush() error {return nil}
func Run(){
    operations := map[string]func() (int,*Store,error){}
    for _, op := range operations {
        _, store, _ := op()
        store.Flush()
    }
}"#;
        assert_eq!(lines(src, serde_json::Value::Null), [8]);
    }

    fn lines(src: &str, settings: Value) -> Vec<usize> {
        let mut out = vec![];
        configured(&File::parse(src).unwrap(), &mut out, &settings);
        out.iter().map(|d| d.line).collect()
    }

    #[test]
    fn blank_and_assertion_options_are_independent() {
        let src = r#"package p
import ("os"; "strconv")
func demo(v any) {
    _ = os.Remove("x")
    n, _ := strconv.Atoi("42")
    _, err := strconv.Atoi("42")
    a := v.(string)
    b, _ := v.(bool)
    c, ok := v.(int)
    switch v.(type) { case bool: }
    _ = os.Remove("x") == nil
    _, ok = get().(bool)
    f, _ := os.Open("x")
}"#;
        assert!(calls(src).is_empty());
        assert_eq!(lines(src, json!({"check-blank":true})), [4, 5, 13]);
        assert_eq!(lines(src, json!({"check-type-assertions":true})), [7]);
        assert_eq!(
            lines(
                src,
                json!({"check-blank":true,"check-type-assertions":true})
            ),
            [4, 5, 7, 8, 13]
        );
        assert_eq!(
            lines(
                "package p; func f(a any){ x := a.(T) }",
                json!({"check-type-assertions":true})
            ),
            [1]
        );
    }

    #[test]
    fn exclusions_use_import_paths_and_writer_types() {
        let src = r#"package p
import (fs "os"; "fmt"; "bytes"; "strings"; "io")
func demo(f *fs.File, w io.Writer, r io.Reader) {
    var b bytes.Buffer
    var s strings.Builder
    fs.Remove("x")
    f.Close()
    fmt.Println(1)
    fmt.Fprintln(fs.Stderr, 1)
    fmt.Fprint(&b, 2)
    s.WriteString("hello")
    fmt.Fprintf(w, "ok")
    io.Copy(&b, r)
}"#;
        assert_eq!(lines(src, Value::Null), [6, 7, 12, 13]);
        assert_eq!(
            lines(src, json!({"disable-default-exclusions":true})),
            [6, 7, 8, 9, 10, 11, 12, 13]
        );
        assert_eq!(
            lines(
                src,
                json!({"disable-default-exclusions":true, "exclude-functions":[
            "os.Remove","(*os.File).Close","fmt.Fprintln(os.Stderr)","fmt.Fprint(*bytes.Buffer)",
            "(*strings.Builder).WriteString","io.Copy(*bytes.Buffer)","fmt.Fprintf"]})
            ),
            [8]
        );
        assert_eq!(
            lines(
                src,
                json!({"exclude-functions": [0,null,{}], "check-blank":"invalid"})
            ),
            [6, 7, 12, 13]
        );
    }

    fn calls(src: &str) -> Vec<(usize, usize)> {
        let mut out = vec![];
        check(&File::parse(src).unwrap(), &mut out);
        out.into_iter().map(|d| (d.line, d.column)).collect()
    }

    #[test]
    fn ignored_calls_include_defer_and_typed_writers() {
        let src = r#"package p
import ( fs "os"; "fmt"; h "net/http" )
func run(w h.ResponseWriter) {
fs.Remove("x")
defer fs.RemoveAll("y")
fs.WriteFile("out", nil, 0600)
f, err := fs.Create("x")
defer f.Close()
fmt.Fprintf(w, "%d", 1)
w.Write(nil)
save()
}
func save() (int, error) { return 1, nil }"#;
        assert_eq!(
            calls(src),
            [
                (4, 10),
                (5, 19),
                (6, 13),
                (8, 14),
                (9, 12),
                (10, 8),
                (11, 5)
            ]
        );
    }

    #[test]
    fn no_guessing_unknown_receivers_or_consumed_results() {
        let src = r#"package p
import ("fmt"; "bytes"; "strings"; "os"; "io")
func save() error { return nil }
func batch() (int, []error) { return 0, nil }
func stream() (c chan error) { return nil }
func run(w io.Writer, f other.File) error {
    batch()
    stream()
    var b bytes.Buffer
    var s strings.Builder
    fmt.Fprint(&b,"ok")
    fmt.Fprintf(&s,"ok")
    fmt.Fprintln(os.Stderr,"ok")
    f.Close()
    s.WriteString("ok")
    _ = os.Remove("x")
    _, err := fmt.Fprintln(w, "ok")
    if err := save(); err != nil { return err }
    check(
        os.Remove("x"),
    )
    { os := mock(); os.Remove("x") }
    { save := func() {}; save() }
    return save()
}"#;
        assert!(calls(src).is_empty());
    }
}
