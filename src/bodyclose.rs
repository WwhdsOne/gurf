//! Track HTTP response bodies using the shared call and package signature index.
use crate::{
    File, Finding,
    errcheck::{
        bind_var, call_start,
        symbols::Project,
        syntax::{Expr, Scope, Source, Step, end_of, ident, specs},
    },
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const RESPONSE: &str = "*net/http.Response";

pub fn warnings(settings: &Value) -> Vec<String> {
    settings
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| k.as_str() != "check-consumption" || !v.is_boolean())
        .map(|(k, _)| format!("unsupported linters.settings.bodyclose.{k} (ignored)"))
        .collect()
}

#[derive(Default)]
struct Helpers<'s> {
    handled: HashSet<&'s str>,
    closes: HashSet<&'s str>,
    indirect: HashMap<&'s str, String>,
}

// The upstream check also sees responses nested in the string form of a
// channel or a returned callback. Keep these wrappers for subsequent calls.
fn response_type(s: &Source<'_>, mut i: usize) -> Option<String> {
    let f = s.f;
    let mut ty = String::new();
    loop {
        match f.text(i) {
            "func" if f.text(i + 1) == "(" => {
                ty.push_str("fn:");
                i = f.pair(i + 1)? + 1;
            }
            "map" if f.text(i + 1) == "[" => i += 1,
            "[" => {
                ty.push_str("[]");
                i = f.pair(i)? + 1;
            }
            "<-" => i += 1,
            "chan" => {
                ty.push_str("chan:");
                i += 1;
            }
            "*" if !ty.is_empty() && s.ty(i).0 == RESPONSE => {
                ty.push_str(RESPONSE);
                return Some(ty);
            }
            _ => return None,
        }
    }
}

pub fn check_package(files: &[(&Path, File<'_>)], out: &mut [Vec<Finding>], settings: &Value) {
    let mut packages = HashMap::<_, Vec<usize>>::new();
    for (i, (path, f)) in files.iter().enumerate() {
        if path.extension().is_some_and(|x| x == "go") && f.text(0) == "package" {
            packages
                .entry((path.parent().unwrap_or(Path::new(".")), f.text(1)))
                .or_default()
                .push(i);
        }
    }
    for ((dir, pkg), indices) in packages {
        if !indices
            .iter()
            .any(|&i| files[i].1.import("net/http", "http").is_some())
        {
            continue;
        }
        let mut project = Project::new(dir, pkg);
        let package = project.name.clone();
        let mut helpers = Helpers::default();
        let mut sources = Vec::new();
        for i in indices {
            let f = &files[i].1;
            let mut s = Source::new(f, &package);
            project.resolve_imports(&mut s);
            project.local.index(&s);
            let mut j = 2;
            while j < f.tokens.len() {
                if f.text(j) == "func"
                    && let Some(h) = crate::complexity::header(f, j)
                    && let Some(name) = h.name
                    && f.text(h.body) == "{"
                {
                    if let Some(fun) = s.function(j)
                        && let Some(ty) = response_type(&s, f.pair(fun.params).unwrap() + 1)
                    {
                        helpers.indirect.insert(name, ty);
                    }
                    let before = &f.src[..f.tokens[j].start];
                    if before
                        .lines()
                        .rev()
                        .take_while(|l| l.trim_start().starts_with("//"))
                        .any(|l| {
                            l.trim_start()
                                .strip_prefix("//")
                                .is_some_and(|t| t.trim() == "bodyclose:handled")
                        })
                    {
                        helpers.handled.insert(name);
                    }
                    let end = f.pair(h.body).unwrap();
                    if (h.body + 1..end).any(|k| {
                        f.text(k) == "Close" && f.text(k - 1) == "." && f.text(k + 1) == "("
                    }) {
                        helpers.closes.insert(name);
                    }
                    j = end;
                }
                j = f.pair(j).filter(|&p| p > j).unwrap_or(j) + 1;
            }
            sources.push((i, s));
        }
        for (i, s) in sources {
            scan(
                &s,
                &mut project,
                &helpers,
                settings["check-consumption"] == true,
                &mut out[i],
            );
        }
    }
}

fn scan(
    s: &Source<'_>,
    project: &mut Project<'_>,
    helpers: &Helpers<'_>,
    consume: bool,
    out: &mut Vec<Finding>,
) {
    let f = s.f;
    let mut scopes = vec![Scope::new()];
    let mut ends = vec![f.tokens.len()];
    let mut funcs = Vec::<(usize, bool)>::new();
    let mut closures = HashMap::new();
    let mut prefixes = HashMap::new();
    let mut i = 2;
    while i < f.tokens.len() {
        while funcs.last().is_some_and(|&(end, _)| i >= end) {
            funcs.pop();
        }
        match f.text(i) {
            "func" => {
                // In map[K]func() *http.Response{...}, the brace opens the
                // map literal, not a function returning a response.
                if f.text(i - 1) != "]"
                    && let Some(h) = crate::complexity::header(f, i)
                    && f.text(h.body) == "{"
                    && let Some(fun) = s.function(i)
                {
                    let mut scope = Scope::new();
                    let ret = f.pair(fun.params).unwrap() + 1;
                    for params in fun
                        .receiver
                        .into_iter()
                        .chain([fun.params])
                        .chain((f.text(ret) == "(").then_some(ret))
                    {
                        for (name, ty) in s.fields(params) {
                            if !name.is_empty() {
                                scope.insert(name.into(), Expr::ty(ty));
                            }
                        }
                    }
                    let end = f.pair(h.body).unwrap();
                    if fun.name == fun.params {
                        closures.insert(end, i);
                    }
                    funcs.push((end, fun.results.iter().any(|t| t == RESPONSE)));
                    scopes.push(scope);
                    ends.push(end);
                    i = h.body;
                }
            }
            "{" => {
                scopes.push(Scope::new());
                ends.push(f.pair(i).unwrap());
            }
            "}" if scopes.len() > 1 => {
                scopes.pop();
                ends.pop();
            }
            "var" if scopes.len() > 1 => {
                for at in specs(f, i + 1) {
                    bind_var(s, &mut scopes, at);
                }
            }
            ":=" => {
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
                let mut entries = Scope::new();
                for (slot, at) in (first..i).step_by(2).enumerate() {
                    if f.text(at) != "_" {
                        let mut value = response_type(s, start)
                            .or_else(|| {
                                (f.text(start + 1) == "(")
                                    .then(|| helpers.indirect.get(f.text(start)).cloned())
                                    .flatten()
                            })
                            .map(Expr::ty)
                            .unwrap_or_else(|| s.expr(start, end, &scopes));
                        if range && slot == 1 {
                            value.steps.push(Step::Index);
                        } else if !multi {
                            value = value.slot(slot);
                        }
                        entries.insert(f.text(at).to_owned(), value);
                    }
                    if multi && f.text(end) == "," {
                        start = end + 1;
                        end = end_of(f, start);
                    }
                }
                scopes.last_mut().unwrap().extend(entries);
            }
            "(" if funcs.last().is_some_and(|&(_, skip)| !skip)
                && let Some(start) = call_start(f, i, &mut closures)
                && (start == 0 || !matches!(f.text(start - 1), "func" | "defer" | "go")) =>
            {
                let close = f.pair(i).unwrap();
                // Every call may produce a response. Continue from the last
                // result instead of re-evaluating every earlier selector.
                let expr = match prefixes.remove(&start) {
                    Some((next, ty)) => s.continuation(ty, next, close + 1),
                    None => s.expr(start, close + 1, &scopes),
                };
                let value = project.resolve(&expr);
                if f.text(close + 1) == "(" || f.text(close + 1) == "." && f.text(close + 3) == "("
                {
                    prefixes.insert(start, (close + 1, value.ty));
                }
                if let Some(sig) = value.signature
                    && let Some(slot) = sig.results.iter().position(|ty| {
                        ty.contains(RESPONSE) && !ty.contains("ResponseController")
                            || start == i - 1 && helpers.indirect.contains_key(f.text(start))
                            || ty.rsplit_once('.').is_some_and(|(_, n)| {
                                n.len() == 1 && n.starts_with(char::is_uppercase)
                            }) && crate::errcheck::syntax::spans(f, i, false).iter().any(
                                |&(a, b)| {
                                    project.resolve(&s.expr(a, b, &scopes)).ty
                                        == "chan:*net/http.Response"
                                },
                            )
                    })
                    && !(sig.full == "(*net/http/httptest.ResponseRecorder).Result"
                        && start >= 1
                        && matches!(f.text(start - 1), ":=" | "=" | "(" | "," | "return"))
                    && !(sig.full.starts_with(s.pkg) && helpers.handled.contains(f.text(i - 1)))
                {
                    let name = binding(f, start, slot);
                    let limit = if start > 0 && f.text(start - 1) == "=" {
                        funcs.last().unwrap().0
                    } else {
                        *ends.last().unwrap()
                    };
                    if !handled(s, helpers, name, close + 1, limit, consume) {
                        let message = if consume {
                            "response body must be closed and consumed"
                        } else {
                            "response body must be closed"
                        };
                        out.push(f.finding(i, "BODYCLOSE", message));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
}

fn binding<'s>(f: &File<'s>, start: usize, slot: usize) -> &'s str {
    if start < 2 || !matches!(f.text(start - 1), "=" | ":=") {
        return "";
    }
    let mut first = start - 2;
    while first >= 2 && f.text(first - 1) == "," && ident(f.text(first - 2)) {
        first -= 2;
    }
    if first + slot * 2 < start - 1 {
        f.text(first + slot * 2)
    } else {
        ""
    }
}

fn consumption(s: &Source<'_>, open: usize) -> bool {
    let f = s.f;
    if open < 3 || f.text(open - 2) != "." {
        return false;
    }
    matches!(
        (s.imports.get(f.text(open - 3)).copied(), f.text(open - 1)),
        (Some("io"), "Copy" | "ReadAll")
            | (Some("io/ioutil"), "ReadAll")
            | (Some("encoding/json"), "NewDecoder")
            | (Some("bufio"), "NewReader" | "NewScanner")
    )
}

fn handled(
    s: &Source<'_>,
    helpers: &Helpers<'_>,
    name: &str,
    start: usize,
    end: usize,
    consume: bool,
) -> bool {
    let f = s.f;
    if name.is_empty() || name == "_" {
        return false;
    }
    let mut responses = vec![name];
    let mut bodies = Vec::new();
    let mut closed = false;
    let mut consumed = !consume;
    let mut i = start;
    let mut calls = Vec::new();
    while i < end {
        let token = f.text(i);
        if token == "(" {
            calls.push(i);
        }
        if token == ")" {
            calls.pop();
        }
        if token == "{" && f.pair(i).is_some_and(|e| e < end) {
            let last = f.pair(i).unwrap();
            if (i + 1..last).any(|j| {
                f.text(j) == name
                    && (f.text(j + 1) == ":=" || (f.text(j + 1) == "," && f.text(j + 3) == ":="))
            }) {
                i = last + 1;
                continue;
            }
        }
        let response = responses.contains(&token);
        let body = bodies.contains(&token);
        if !response && !body {
            i += 1;
            continue;
        }
        let mut lhs = i + 1;
        while f.text(lhs) == "," && ident(f.text(lhs + 1)) {
            lhs += 2;
        }
        if matches!(f.text(lhs), "=" | ":=") && token == name {
            break;
        }
        let field = response && f.text(i + 1) == "." && f.text(i + 2) == "Body";
        let after = if field { i + 3 } else { i + 1 };
        if let Some(&open) = calls.last()
            && open > 0
        {
            if helpers.closes.contains(f.text(open - 1)) && (response || body || field) {
                return true;
            }
            if (field || body) && consumption(s, open) {
                consumed = true;
            }
        }
        if field || body {
            if f.text(after) == "." && f.text(after + 1) == "Close" && f.text(after + 2) == "(" {
                closed = true;
            }
            if f.text(i - 1) == "return" {
                closed = true;
            }
        }
        if i >= 2
            && matches!(f.text(i - 1), ":=" | "=")
            && ident(f.text(i - 2))
            && f.text(i - 2) != "_"
            && !matches!(f.text(after), "." | "(" | "[")
        {
            if field || body {
                bodies.push(f.text(i - 2));
            } else {
                responses.push(f.text(i - 2));
            }
        }
        if closed && consumed {
            return true;
        }
        i = after;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lines(src: &str, consume: bool) -> Vec<usize> {
        let files = [(Path::new("example.go"), File::parse(src).unwrap())];
        let mut out = [vec![]];
        check_package(&files, &mut out, &json!({"check-consumption":consume}));
        out[0].iter().map(|d| d.line).collect()
    }

    #[test]
    fn closures_aliases_consumption_and_forwarding() {
        let src = r#"package p
import (h "net/http"; "io")
func Forward(url string) (*h.Response,error) { return h.Get(url) }
func F(client *h.Client, req *h.Request) {
    first, _ := h.Get("a")
    defer first.Body.Close()
    second, _ := client.Do(req)
    io.ReadAll(second.Body)
    third, _ := Forward("b")
    stream := third.Body
    defer stream.Close()
    io.Copy(io.Discard, stream)
    _, _ = h.DefaultClient.Do(req)
}"#;
        assert_eq!(lines(src, false), [7, 13]);
        assert_eq!(lines(src, true), [5, 7, 13]);
    }

    #[test]
    fn ignores_unrelated_clients_recorders_and_handled_directives() {
        let src = r#"package p
import ("net/http"; "net/http/httptest")
type Other struct{}
func (Other) Get(s string) int { return 0 }
//bodyclose:handled
func Checked(url string) (*http.Response,error) {return http.Get(url)}
func F(o Other) {
    Checked("x")
    o.Get("x")
    w := httptest.NewRecorder()
    _ = w.Result()
    http.Get("x")
}"#;
        assert_eq!(lines(src, false), [12]);
    }

    #[test]
    fn parenthesized_and_chained_response_callbacks() {
        let src = r#"package p
import "net/http"
func Later() func() *http.Response { return nil }
func F(get func() *http.Response) {
    a := (get)()
    a.Body.Close()
    b := (get)()
    println(b.StatusCode)
    c := Later()()
    println(c.StatusCode)
}"#;
        assert_eq!(lines(src, false), [7, 9, 9]);
    }

    #[test]
    fn long_method_chains_keep_the_final_response_binding() {
        let src = format!(
            r#"package p
import "net/http"
type Client struct{{}}
func (c Client) Next() Client {{return c}}
func (Client) Get() *http.Response {{return nil}}
func F(c Client) {{
    a := c{chain}.Get()
    a.Body.Close()
    b := c{chain}.Get()
    println(b.StatusCode)
}}"#,
            chain = ".Next()".repeat(192)
        );
        assert_eq!(lines(&src, false), [9]);
    }

    #[test]
    fn nested_callback_results_and_closing_after_retry() {
        let src = r#"package p
import "net/http"
func Later() func() *http.Response {return nil}
func F(client *http.Client) {
    get := Later()
    println(get().StatusCode)
    var r *http.Response
    var err error
    for { r,err=client.Get("url"); if err==nil {break} }
    r.Body.Close()
}"#;
        assert_eq!(lines(src, false), [5, 6]);
    }

    #[test]
    fn response_reassignment_and_nested_scope() {
        let src = r#"package p
import "net/http"
func F() {
    r, _ := http.Get("a")
    println(r.StatusCode)
    if true { r, _ := http.Get("b"); r.Body.Close() }
    r, _ = http.Get("c")
    r.Body.Close()
}"#;
        assert_eq!(lines(src, false), [4]);
    }
}
