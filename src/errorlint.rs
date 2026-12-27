//! Error wrapping checks using the same package index as errcheck.
use crate::{
    File, Finding,
    errcheck::{
        start_of,
        symbols::{Project, Value as Resolved},
        syntax::{Expr, Scope, Source, Step, end_of, ident, spans, specs},
    },
};
use serde_json::Value;
use std::{collections::HashMap, path::Path};

pub fn warnings(settings: &Value) -> Vec<String> {
    settings
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| !match k.as_str() {
            "errorf" | "errorf-multi" | "asserts" | "comparison" => v.is_boolean(),
            "allowed-errors" | "allowed-errors-wildcard" => v.as_array().is_some_and(|a| {
                a.iter().all(|r| {
                    r["err"].is_string()
                        && r["fun"].is_string()
                        && r.as_object().is_some_and(|obj| obj.len() == 2)
                })
            }),
            _ => false,
        })
        .map(|(k, _)| format!("unsupported linters.settings.errorlint.{k} (ignored)"))
        .collect()
}

pub fn check_package(files: &[(&Path, File<'_>)], out: &mut [Vec<Finding>], settings: &Value) {
    let mut groups = HashMap::<_, Vec<usize>>::new();
    for (n, (path, f)) in files.iter().enumerate() {
        if f.text(0) == "package" && path.extension().is_some_and(|x| x == "go") {
            groups
                .entry((path.parent().unwrap_or(Path::new(".")), f.text(1)))
                .or_default()
                .push(n);
        }
    }
    for ((dir, pkg), ids) in groups {
        let mut project = Project::new(dir, pkg);
        let name = project.name.clone();
        let mut sources = Vec::new();
        for i in ids {
            let mut s = Source::new(&files[i].1, &name);
            project.resolve_imports(&mut s);
            project.local.index(&s);
            sources.push((i, s));
        }
        for (i, s) in sources {
            scan(&s, &mut project, settings, &mut out[i]);
        }
    }
}

fn allowed(err: &str, fun: &str, cfg: &Value) -> bool {
    let (recv, method) = fun.rsplit_once('.').unwrap_or_default();
    let standard = match err {
        "io.EOF" => match recv {
            "io" => matches!(method, "ReadAtLeast" | "ReadFull"),
            "debug/elf" => matches!(method, "Open" | "NewFile"),
            "(*archive/tar.Reader)" => matches!(method, "Read" | "Next"),
            "(*bufio.Reader)" => matches!(
                method,
                "Discard"
                    | "Peek"
                    | "Read"
                    | "ReadByte"
                    | "ReadBytes"
                    | "ReadLine"
                    | "ReadSlice"
                    | "ReadString"
            ),
            "(*bufio.Scanner)" => method == "Scan",
            "(*bytes.Buffer)" => matches!(
                method,
                "Read" | "ReadByte" | "ReadBytes" | "ReadRune" | "ReadString"
            ),
            "(*bytes.Reader)" | "(*strings.Reader)" => {
                matches!(method, "Read" | "ReadAt" | "ReadByte" | "ReadRune")
                    || recv == "(*bytes.Reader)" && method == "ReadString"
            }
            "(io.Reader)"
            | "(io.ReadCloser)"
            | "(*io.LimitedReader)"
            | "(*encoding/csv.Reader)" => method == "Read",
            "(io.ReaderAt)" => method == "ReadAt",
            "(*io.SectionReader)" => matches!(method, "Read" | "ReadAt"),
            "(*os.File)" => matches!(
                method,
                "Read" | "ReadAt" | "ReadDir" | "Readdir" | "Readdirnames"
            ),
            "(*encoding/json.Decoder)" => matches!(method, "Decode" | "Token"),
            "(*mime/multipart.Reader)" => matches!(method, "NextPart" | "NextRawPart"),
            _ => false,
        },
        "io.ErrClosedPipe" => fun == "(*io.PipeWriter).Write",
        "io.ErrUnexpectedEOF" => matches!(fun, "io.ReadAtLeast" | "io.ReadFull"),
        "io.ErrShortBuffer" => fun == "io.ReadAtLeast",
        "mime.ErrInvalidMediaParameter" => fun == "mime.ParseMediaType",
        "mime/multipart.ErrMessageTooLarge" => fun == "(*mime/multipart.Reader).ReadForm",
        "net/http.ErrServerClosed" => {
            matches!(recv, "net/http" | "(*net/http.Server)")
                && matches!(
                    method,
                    "ListenAndServe" | "ListenAndServeTLS" | "Serve" | "ServeTLS"
                )
        }
        "context.Canceled" | "context.DeadlineExceeded" => fun == "(context.Context).Err",
        "database/sql.ErrNoRows" => fun == "(*database/sql.Row).Scan",
        _ => {
            ["syscall", "golang.org/x/sys/unix"].contains(&recv)
                && err.strip_prefix(recv).is_some_and(|s| s.starts_with(".E"))
        }
    };
    standard
        || ["allowed-errors", "allowed-errors-wildcard"]
            .into_iter()
            .any(|key| {
                cfg[key].as_array().is_some_and(|list| {
                    list.iter().any(|item| {
                        let (Some(e), Some(f)) = (item["err"].as_str(), item["fun"].as_str())
                        else {
                            return false;
                        };
                        if key == "allowed-errors" {
                            e == err && f == fun
                        } else {
                            err.starts_with(e) && fun.starts_with(f)
                        }
                    })
                })
            })
}

// The compact standard-library index focuses on return slots. It omits
// sentinel variables and the method sets of concrete standard error types.
fn implements_error(p: &mut Project<'_>, ty: &str) -> bool {
    p.is_error(ty)
        || matches!(
            ty,
            "*os.PathError"
                | "*io/fs.PathError"
                | "*os.SyscallError"
                | "*os.LinkError"
                | "*net.OpError"
                | "*net.DNSError"
                | "net.Error"
                | "*url.Error"
                | "*net/url.Error"
                | "*strconv.NumError"
                | "*encoding/json.SyntaxError"
                | "*encoding/json.UnmarshalTypeError"
                | "*time.ParseError"
                | "syscall.Errno"
                | "runtime.Error"
                | "*exec.ExitError"
                | "*os/exec.ExitError"
        )
}

#[derive(Default)]
struct Operand {
    resolved: Resolved,
    selector: String,
}

fn operand(
    s: &Source<'_>,
    p: &mut Project<'_>,
    scopes: &[Scope],
    mut a: usize,
    mut b: usize,
) -> Operand {
    let f = s.f;
    while b > a && f.text(a) == "(" && f.pair(a) == Some(b - 1) {
        a += 1;
        b -= 1;
    }
    let expr = s.expr(a, b, scopes);
    let mut resolved = p.resolve(&expr);
    let mut selector = String::new();
    if let [Step::Field(name)] = expr.steps.as_slice()
        && let Some(pkg) = expr.base.strip_prefix('@')
    {
        selector = format!("{pkg}.{name}");
        if matches!(
            selector.as_str(),
            "io.EOF"
                | "context.Canceled"
                | "context.DeadlineExceeded"
                | "net/http.ErrServerClosed"
                | "net/http.ErrAbortHandler"
                | "net/http.ErrBodyReadAfterClose"
                | "net/http.ErrHandlerTimeout"
                | "net/http.ErrUseLastResponse"
                | "net/http.ErrNoCookie"
                | "database/sql.ErrNoRows"
                | "io.ErrUnexpectedEOF"
                | "io.ErrClosedPipe"
                | "io.ErrShortBuffer"
                | "os.ErrNotExist"
                | "os.ErrExist"
                | "io/fs.ErrNotExist"
                | "io/fs.ErrExist"
                | "net.ErrClosed"
        ) {
            resolved.ty = "error".into();
        }
    }
    if resolved.ty.is_empty()
        && f.text(b.saturating_sub(1)) == "Err"
        && b >= a + 3
        && f.text(b - 2) == "."
    {
        let recv = p.resolve(&s.expr(a, b - 2, scopes));
        if matches!(
            recv.ty.trim_start_matches('*'),
            "net.OpError"
                | "os.PathError"
                | "os.SyscallError"
                | "io/fs.PathError"
                | "net/url.Error"
                | "strconv.NumError"
                | "os.LinkError"
        ) {
            resolved.ty = "error".into();
        }
    }
    Operand { resolved, selector }
}

fn exempt(a: &Operand, b: &Operand, cfg: &Value) -> bool {
    [(a, b), (b, a)].into_iter().any(|(x, y)| {
        !x.selector.is_empty()
            && y.resolved
                .signature
                .as_ref()
                .is_some_and(|sig| allowed(&x.selector, &sig.full, cfg))
    })
}

fn right(f: &File<'_>, mut i: usize) -> usize {
    if matches!(f.text(i), "*" | "&") {
        i += 1
    }
    i = f.pair(i).filter(|&p| p > i).unwrap_or(i) + 1;
    loop {
        match f.text(i) {
            "." if ident(f.text(i + 1)) => i += 2,
            "(" | "[" => i = f.pair(i).unwrap() + 1,
            _ => return i,
        }
    }
}

fn compare_switch(
    s: &Source<'_>,
    p: &mut Project<'_>,
    scopes: &[Scope],
    open: usize,
    cfg: &Value,
) -> Option<Finding> {
    let f = s.f;
    let start = start_of(f, open - 1);
    if f.text(start) == "switch" || f.text(open - 1) == ";" {
        return None;
    }
    let value = operand(s, p, scopes, start, open);
    if value.resolved.ty != "error" {
        return None;
    }
    let mut i = open + 1;
    while i < f.pair(open)? {
        if f.text(i) == "case" {
            let clause = i;
            loop {
                i += 1;
                let end = right(f, i);
                if f.text(i) != "nil" && !exempt(&value, &operand(s, p, scopes, i, end), cfg) {
                    return Some(f.finding(
                        clause,
                        "ERRORLINT",
                        "switch on an error will fail on wrapped errors. Use errors.Is to check for specific errors",
                    ));
                }
                i = end;
                if f.text(i) != "," {
                    break;
                }
            }
        }
        i = f.pair(i).filter(|&x| x > i).unwrap_or(i) + 1;
    }
    None
}

fn format_call(
    s: &Source<'_>,
    p: &mut Project<'_>,
    scopes: &[Scope],
    open: usize,
    multi: bool,
) -> Option<Finding> {
    let f = s.f;
    let args = spans(f, open, false);
    let &(start, end) = args.first()?;
    let lit = f.text(start);
    if end != start + 1 || !lit.starts_with(['"', '`']) || args.len() < 2 {
        return None;
    }
    let raw = lit.get(1..lit.len().checked_sub(1)?)?;
    let decoded;
    let mut rest = if lit.starts_with('"') && raw.contains('\\') {
        decoded = crate::tags::unescape(raw)?;
        &decoded
    } else {
        raw
    };
    let (mut ordinal, mut index, mut wrapped) = (0, 0usize, false);
    while let Some((_, after)) = rest.split_once('%') {
        rest = after.trim_start_matches(['+', '#']);
        if let Some(tail) = rest.strip_prefix('%') {
            rest = tail;
            continue;
        }
        ordinal += 1;
        index = if let Some(tail) = rest.strip_prefix('[') {
            let (n, tail) = tail.split_once(']')?;
            rest = tail;
            n.parse().ok()?
        } else {
            index.checked_add(1)?
        };
        rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
        let verb = rest.chars().next()?;
        rest = &rest[verb.len_utf8()..];
        if multi && matches!(verb, 'w' | 'T') {
            continue;
        }
        let n = if multi { index } else { ordinal };
        let Some(&(a, b)) = args.get(n) else { continue };
        let arg = operand(s, p, scopes, a, b);
        if n == 0 || !implements_error(p, &arg.resolved.ty) {
            continue;
        }
        if verb == 'w' {
            if wrapped {
                return Some(f.finding(
                    a,
                    "ERRORLINT",
                    "only one %w verb is permitted per format string",
                ));
            }
            wrapped = true;
        } else if !wrapped {
            return Some(f.finding(
                a,
                "ERRORLINT",
                "non-wrapping format verb for fmt.Errorf. Use `%w` to format errors",
            ));
        }
    }
    None
}

fn bind(s: &Source<'_>, scopes: &mut [Scope], i: usize, assign: Option<&mut Project<'_>>) {
    let f = s.f;
    let mut first = i - 1;
    while first >= 2 && f.text(first - 1) == "," && ident(f.text(first - 2)) {
        first -= 2;
    }
    let range = f.text(i + 1) == "range";
    let mut start = i + 1 + usize::from(range);
    let mut end = end_of(f, start);
    if range && end > start && f.text(end - 1) == "}" {
        end = f.pair(end - 1).unwrap();
    }
    let multi = f.text(end) == ",";
    let mut bindings = Scope::new();
    for (slot, n) in (first..i).step_by(2).enumerate() {
        if ident(f.text(n)) && f.text(n) != "_" {
            let mut value = s.expr(start, end, scopes);
            if range && slot == 1 {
                value.steps.push(Step::Index)
            } else if !multi {
                value = value.slot(slot);
            }
            bindings.insert(f.text(n).into(), value);
        }
        if multi && f.text(end) == "," {
            start = end + 1;
            end = end_of(f, start);
        }
    }
    if let Some(p) = assign {
        // A loop may assign to an error declared in an outer scope. Keep
        // the producer so its documented sentinel exceptions still apply.
        for (name, value) in bindings {
            if matches!(value.steps.last(), Some(Step::Call(..)))
                && let Some(old) = scopes.iter_mut().rev().find_map(|s| s.get_mut(&name))
                && old.base == "error"
                && old.steps.is_empty()
                && p.resolve(&value).ty == "error"
            {
                *old = value;
            }
        }
    } else {
        scopes.last_mut().unwrap().extend(bindings);
    }
}

fn scan(s: &Source<'_>, p: &mut Project<'_>, cfg: &Value, out: &mut Vec<Finding>) {
    let f = s.f;
    let comparison = cfg["comparison"] != false;
    let asserts = cfg["asserts"] != false;
    let errorf = cfg["errorf"] != false;
    let mut scopes = vec![Scope::new()];
    let mut ends = vec![f.tokens.len()];
    let mut switches = Vec::new();
    let mut skip = 0;
    let mut i = 2;
    while i < f.tokens.len() {
        while ends.last().is_some_and(|&end| end <= i) {
            ends.pop();
            scopes.pop();
        }
        let op = f.text(i);
        match op {
            "func"
                if let Some(fun) = s.function(i)
                    && f.text(fun.body) == "{" =>
            {
                let mut scope = Scope::new();
                let ret = f.pair(fun.params).unwrap() + 1;
                for group in fun
                    .receiver
                    .into_iter()
                    .chain([fun.params])
                    .chain((f.text(ret) == "(").then_some(ret))
                {
                    for (name, ty) in s.fields(group) {
                        if !name.is_empty() {
                            scope.insert(name.into(), Expr::ty(ty));
                        }
                    }
                }
                let end = f.pair(fun.body).unwrap();
                if fun.receiver.is_some()
                    && f.text(fun.name) == "Is"
                    && fun.results == ["bool"]
                    && s.fields(fun.params)
                        .iter()
                        .map(|x| x.1.as_str())
                        .eq(["error"])
                {
                    skip = end;
                }
                scopes.push(scope);
                ends.push(end);
                i = fun.body;
            }
            "if" | "switch" | "for" if let Some(open) = crate::gocritic::body(f, i + 1, true) => {
                if comparison && op == "switch" && i >= skip {
                    switches.push(open);
                }
                if (i + 1..open).any(|j| f.text(j) == ":=") {
                    let mut end = f.pair(open).unwrap();
                    while f.text(end + 1) == "else" {
                        let Some(next) = crate::gocritic::body(f, end + 2, true) else {
                            break;
                        };
                        end = f.pair(next).unwrap();
                    }
                    scopes.push(Scope::new());
                    ends.push(end);
                }
            }
            "{" => {
                if switches.last() == Some(&i) {
                    switches.pop();
                    if let Some(issue) = compare_switch(s, p, &scopes, i, cfg) {
                        out.push(issue);
                    }
                }
                scopes.push(Scope::new());
                ends.push(f.pair(i).unwrap());
            }
            "var" if scopes.len() > 1 => {
                for at in specs(f, i + 1) {
                    let mut last = at;
                    while f.text(last + 1) == "," {
                        last += 2;
                    }
                    if f.text(last + 1) == "=" {
                        bind(s, &mut scopes, last + 1, None);
                    } else {
                        let ty = s.value_type(last + 1);
                        for n in (at..=last).step_by(2) {
                            scopes
                                .last_mut()
                                .unwrap()
                                .insert(f.text(n).into(), Expr::ty(ty.clone()));
                        }
                    }
                }
            }
            ":=" => bind(s, &mut scopes, i, None),
            "=" if comparison
                && scopes.len() > 1
                && ident(f.text(i - 1))
                && f.text(i - 2) != "." =>
            {
                bind(s, &mut scopes, i, Some(p))
            }
            "Errorf"
                if errorf
                    && f.text(i - 1) == "."
                    && f.text(i + 1) == "("
                    && s.imports.get(f.text(i - 2)) == Some(&"fmt")
                    && !scopes.iter().any(|m| m.contains_key(f.text(i - 2))) =>
            {
                if let Some(issue) = format_call(s, p, &scopes, i + 1, cfg["errorf-multi"] != false)
                {
                    out.push(issue);
                }
            }
            "==" | "!="
                if comparison && i >= skip && f.text(i - 1) != "nil" && f.text(i + 1) != "nil" =>
            {
                let start = start_of(f, i - 1);
                let left = operand(s, p, &scopes, start, i);
                let right = operand(s, p, &scopes, i + 1, right(f, i + 1));
                if (left.resolved.ty == "error" || right.resolved.ty == "error")
                    && !exempt(&left, &right, cfg)
                {
                    out.push(f.finding(
                        start,
                        "ERRORLINT",
                        format!("comparing with {op} will fail on wrapped errors. Use errors.Is to check for a specific error"),
                    ));
                }
            }
            "." if asserts && i >= skip && f.text(i + 1) == "(" => {
                let start = start_of(f, i - 1);
                if operand(s, p, &scopes, start, i).resolved.ty == "error" {
                    let kind = if f.text(i + 2) == "type" {
                        "type switch"
                    } else if implements_error(p, &s.ty(i + 2).0) {
                        "type assertion"
                    } else {
                        i += 1;
                        continue;
                    };
                    out.push(f.finding(
                        start,
                        "ERRORLINT",
                        format!("{kind} on error will fail on wrapped errors. Use errors.As to check for specific errors"),
                    ));
                }
            }
            _ => {}
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn scan(src: &str, settings: Value) -> Vec<Finding> {
        let files = [(Path::new("a.go"), File::parse(src).unwrap())];
        let mut out = [Vec::new()];
        check_package(&files, &mut out, &settings);
        out.into_iter().next().unwrap()
    }
    #[test]
    fn verbs_use_error_types_and_argument_indices() {
        let src = r#"package sample
import f "fmt"
type fault int
func (fault) Error() string {return "fail"}
func wrap(e error, x fault, err string) {
    _=f.Errorf("%[2]v: %w",err,e,x)
    _=f.Errorf("%% %T %v %w",e,err,x)
    _=f.Errorf("%+v %v",x,e)
    _=f.Errorf("%v",e.Error())
    _=f.Errorf("%w %w",x,e)
}"#;
        let rows = scan(src, Value::Null);
        assert_eq!(rows.iter().map(|r| r.line).collect::<Vec<_>>(), [6, 8]);
        assert!(scan(src, json!({"errorf":false})).is_empty());
        assert!(
            scan(src, json!({"errorf-multi":false}))
                .iter()
                .any(|r| r.line == 10 && r.message.starts_with("only one"))
        );
    }
    #[test]
    fn allowed_pairs_are_specific_to_the_producing_call() {
        let src = r#"package sample
import ("io"; "errors"; "os")
func load(r io.Reader, x error) {
    _, e := r.Read(nil)
    if e == io.EOF || x == nil { return }
    switch x { case nil: case io.EOF: }
    if _,ok:=x.(*os.PathError);ok{}
    if _,ok:=x.(interface{Timeout()bool});ok{}
    switch x.(type){case *os.PathError:}
    if errors.New("err") != io.EOF {}
}"#;
        let rows = scan(src, Value::Null);
        assert_eq!(
            rows.iter().map(|r| r.line).collect::<Vec<_>>(),
            [6, 7, 9, 10]
        );
        for key in ["allowed-errors", "allowed-errors-wildcard"] {
            let rows = scan(
                src,
                json!({"asserts":false,key:[{"err":"io.EOF","fun":"errors.New"}]}),
            );
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].line, 6);
        }
    }
    #[test]
    fn nil_and_custom_is_are_exempt() {
        let rows = scan(
            r#"package sample
type fault int
func (e fault) Error() string {return "bad"}
func (e fault) Is(other error) bool { return other == e }
func is(x, y error)bool{ switch x { case nil: return false }; return x == y }"#,
            Value::Null,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].line, 5);
    }

    #[test]
    fn sentinel_from_assignment_in_nested_scope() {
        let rows = scan(
            r#"package sample
import ("io"; "net/http")
func read(r io.Reader, v any){
    var err error
    for err==nil { _,err=r.Read(nil) }
    if err==io.EOF {}
    if v==http.ErrAbortHandler {}
}"#,
            Value::Null,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].line, 7);
    }
}
