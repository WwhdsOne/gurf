use crate::{File, Finding};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

fn next(f: &File<'_>, i: usize) -> usize {
    f.pair(i).filter(|&close| close > i).unwrap_or(i) + 1
}

// Walk only direct children of a file, var group, or function body.
// Separators within a paired expression are not statement boundaries.
fn statements(f: &File<'_>, mut at: usize, end: usize, mut visit: impl FnMut(usize, usize)) {
    let mut i = at;
    while i < end {
        let j = next(f, i);
        let explicit = f.text(i) == ";";
        let last = f.text(j - 1);
        let newline = j < end
            && f.tokens[j].line > f.tokens[j - 1].line
            && (matches!(last, ")" | "]" | "}" | "++" | "--")
                || last.starts_with(|c: char| {
                    c.is_alphanumeric() || matches!(c, '_' | '"' | '\'' | '`')
                }));
        if j == end || explicit || newline {
            let limit = j - usize::from(explicit);
            // A semicolon may separate an initializer, condition and post.
            if j == end
                || !matches!(f.text(at), "for" | "if" | "switch")
                || (at < limit && f.text(limit - 1) == "}")
            {
                if at < limit {
                    visit(at, limit);
                }
                at = j;
            }
        }
        i = j;
    }
}

pub fn dogsled(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let max = settings["max-blank-identifiers"].as_i64().unwrap_or(2);
    statements(f, 0, f.tokens.len(), |start, end| {
        if f.text(start) != "func" {
            return;
        }
        let Some(h) = header(f, start) else {
            return;
        };
        if h.body >= end || f.text(h.body) != "{" {
            return;
        }
        // The upstream check visits only AssignStmt nodes directly in
        // FuncDecl.Body.List, excluding var specs, control flow and closures.
        statements(f, h.body + 1, f.pair(h.body).unwrap(), |at, stop| {
            if matches!(
                f.text(at),
                "var" | "const" | "if" | "switch" | "for" | "type"
            ) || f.text(at + 1) == ":"
            {
                return;
            }
            let mut i = at;
            let mut blanks = 0;
            while i < stop {
                if matches!(
                    f.text(i),
                    "=" | ":="
                        | "+="
                        | "-="
                        | "*="
                        | "/="
                        | "%="
                        | "&="
                        | "|="
                        | "^="
                        | "<<="
                        | ">>="
                        | "&^="
                ) {
                    if blanks > max {
                        out.push(f.finding(
                            at,
                            "DOGSLED",
                            format!("declaration has {blanks} blank identifiers"),
                        ));
                    }
                    break;
                }
                if f.text(i) == "_"
                    && (i == at || f.text(i - 1) == ",")
                    && matches!(f.text(i + 1), "," | "=" | ":=")
                {
                    blanks += 1;
                }
                i = next(f, i);
            }
        });
    });
}

// Both linters include nested function literals in the enclosing score.
// Only cyclop adds a path for a switch/select default.
fn score(f: &File<'_>, start: usize, end: usize, count_default: bool) -> usize {
    1 + f.tokens[start..end]
        .iter()
        .filter(|t| {
            matches!(t.text, "if" | "for" | "case" | "&&" | "||")
                || (count_default && t.text == "default")
        })
        .count()
}

fn ignore_cyclo(f: &File<'_>, at: usize) -> bool {
    let start = at
        .checked_sub(1)
        .map_or(0, |i| f.tokens[i].start + f.text(i).len());
    let gap = &f.src[start..f.tokens[at].start];
    // A trailing line comment on the previous declaration isn't a doc comment.
    let Some((_, gap)) = gap.split_once('\n') else {
        return false;
    };
    let Some((before, _)) = gap.rsplit_once('\n') else {
        return false;
    };
    before
        .split('\n')
        .rev()
        .take_while(|line| line.trim_start().starts_with("//"))
        .any(|s| {
            s.trim_start()
                .strip_prefix("//gocyclo:")
                .is_some_and(|d| d.trim() == "ignore")
        })
}

pub(crate) fn method_name(f: &File<'_>, at: usize, name: &str) -> String {
    if f.text(at + 1) != "(" {
        return name.to_owned();
    }
    let mut i = at + 2;
    if ident(f.text(i)) && (ident(f.text(i + 1)) || f.text(i + 1) == "*") {
        i += 1;
    }
    let ptr = f.text(i) == "*";
    let t = f.text(i + usize::from(ptr));
    let receiver = if ident(t) { t } else { "BADRECV" };
    format!("({}{receiver}).{name}", if ptr { "*" } else { "" })
}

pub fn gocyclo(f: &File<'_>, out: &mut Vec<Finding>, settings: &Value) {
    let min = settings["min-complexity"].as_i64().unwrap_or(30);
    let mut report = |i: usize, end: usize, name: &str, declared: bool| {
        let n = score(f, i, end, false);
        if n as i64 > min {
            let name = if declared {
                method_name(f, i, name)
            } else {
                name.to_owned()
            };
            out.push(f.finding(
                i,
                "GOCYCLO",
                format!("cyclomatic complexity {n} of func `{name}` is high (> {min})"),
            ));
        }
    };
    statements(f, 0, f.tokens.len(), |at, stop| {
        if !matches!(f.text(at), "func" | "var") || ignore_cyclo(f, at) {
            return;
        }
        if f.text(at) == "func" {
            if let Some(h) = header(f, at)
                && let Some(name) = h.name
            {
                report(at, stop, name, true);
            }
            return;
        }
        // gocyclo names every direct function literal in a package ValueSpec
        // after its first variable. Calls and their arguments do not qualify.
        let mut spec = |start: usize, end: usize| {
            let mut i = start;
            let mut value = false;
            while i < end {
                if value
                    && f.text(i) == "func"
                    && matches!(f.text(i - 1), "=" | ",")
                    && let Some(h) = header(f, i)
                    && h.body < end
                    && f.text(h.body) == "{"
                {
                    let after = next(f, h.body);
                    if after == end || f.text(after) == "," {
                        report(i, after, f.text(start), false);
                    }
                }
                value |= f.text(i) == "=";
                i = next(f, i);
            }
        };
        if f.text(at + 1) == "(" {
            statements(f, at + 2, f.pair(at + 1).unwrap(), spec);
        } else {
            spec(at + 1, stop);
        }
    });
}

#[derive(Default)]
struct Totals {
    sum: usize,
    count: usize,
    last: usize,
}

fn test_file(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().ends_with("_test.go"))
}

pub fn check_package(
    files: &[(&Path, File<'_>)],
    out: &mut [Vec<Finding>],
    cyclop: Option<&Value>,
    nakedret: Option<&Value>,
) {
    let max = cyclop.map(|c| {
        c["max-complexity"]
            .as_i64()
            .filter(|&n| n != 0)
            .unwrap_or(10)
    });
    let average = cyclop
        .and_then(|c| c["package-average"].as_f64())
        .unwrap_or_default();
    let lines = nakedret.map(|c| c["max-func-lines"].as_u64().unwrap_or(30));
    if max.is_none() && lines.is_none() {
        return;
    }
    let mut packages = HashMap::<_, Totals>::new();
    for (i, (path, f)) in files.iter().enumerate() {
        if path.extension().is_none_or(|ext| ext != "go") || f.text(0) != "package" {
            continue;
        }
        let total = packages
            .entry((path.parent(), f.text(1)))
            .or_insert_with(|| Totals {
                last: i,
                ..Totals::default()
            });
        // The upstream analyzer anchors a package-wide finding to the last
        // package clause. Same-package tests follow production files.
        let last = files[total.last].0;
        if (test_file(path), *path) > (test_file(last), last) {
            total.last = i;
        }
        analyze(f, &mut out[i], max, lines, total);
    }
    if average <= 0.0 {
        return;
    }
    for ((_, name), total) in packages {
        if total.count == 0 {
            continue;
        }
        let actual = total.sum as f64 / total.count as f64;
        if actual > average {
            let i = total.last;
            let message = format!(
                "the average complexity for the package {name} is {actual:.6}, max is {average:.6}"
            );
            out[i].push(files[i].1.finding(0, "CYCLOP", message));
        }
    }
}

fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_alphabetic())
        && !matches!(s, "func" | "map" | "chan" | "interface" | "struct")
}

pub(crate) struct Header<'a> {
    pub(crate) name: Option<&'a str>,
    named: bool,
    pub(crate) body: usize,
}

// Skip a single result type, including a function returning another function.
// A brace belonging to an anonymous struct/interface isn't the function body.
fn result_end(f: &File<'_>, mut i: usize) -> Option<usize> {
    loop {
        match f.text(i) {
            "*" | "chan" | "<-" | "map" => i += 1,
            "[" => i = f.pair(i)? + 1,
            "func" if f.text(i + 1) == "(" => i = f.pair(i + 1)? + 1,
            "struct" | "interface" if f.text(i + 1) == "{" => return Some(f.pair(i + 1)? + 1),
            "(" => return Some(f.pair(i)? + 1),
            name if ident(name) => {
                i += 1;
                if f.text(i) == "." {
                    i += 2;
                }
                if f.text(i) == "[" {
                    i = f.pair(i)? + 1;
                }
                return Some(i);
            }
            _ => return Some(i),
        }
    }
}

pub(crate) fn header<'a>(f: &File<'a>, at: usize) -> Option<Header<'a>> {
    let mut i = at + 1;
    if f.text(i) == "(" {
        let end = f.pair(i)?;
        if ident(f.text(end + 1))
            && f.text(end + 2) == "("
            && f.tokens[end + 1].line == f.tokens[end].line
        {
            i = end + 1;
        }
    }
    let name = ident(f.text(i)).then(|| f.text(i));
    i += usize::from(name.is_some());
    if f.text(i) == "[" {
        i = f.pair(i)? + 1;
    }
    if f.text(i) != "(" {
        return None;
    }
    let results = f.pair(i)? + 1;
    // Go result lists are either entirely named or entirely unnamed.
    // Skip grouped names such as (min, max int).
    let mut first = results + 1;
    while f.text(first + 1) == "," && ident(f.text(first + 2)) {
        first += 2;
    }
    let named = f.text(results) == "("
        && ident(f.text(first))
        && !matches!(f.text(first + 1), ")" | "." | "," | ";");
    Some(Header {
        name,
        named,
        body: result_end(f, results)?,
    })
}

struct Frame {
    label: String,
    end: usize,
    length: usize,
    report: bool,
}

fn analyze(
    f: &File<'_>,
    out: &mut Vec<Finding>,
    max: Option<i64>,
    lines: Option<u64>,
    total: &mut Totals,
) {
    let mut stack = Vec::<Frame>::new();
    let mut i = 0;
    while i < f.tokens.len() {
        if stack.last().is_some_and(|frame| frame.end == i) {
            stack.pop();
        }
        if f.text(i) == "func"
            && let Some(h) = header(f, i)
        {
            let end = (f.text(h.body) == "{").then(|| f.pair(h.body).unwrap());
            if let (Some(limit), Some(name)) = (max, h.name) {
                // cyclop v1.2.3 includes nested function literal branches in
                // their declaring function. A range loop counts once.
                let complexity = score(f, i, end.unwrap_or(i), true);
                total.count += 1;
                total.sum += complexity;
                if complexity as i64 > limit {
                    let message = format!(
                        "calculated cyclomatic complexity for function {name} is {complexity}, max is {limit}"
                    );
                    out.push(f.finding(i, "CYCLOP", message));
                }
            }
            if let Some(close) = end {
                let Some(limit) = lines else {
                    i = close + 1;
                    continue;
                };
                let start = f.tokens[i].line;
                let length = (f.tokens[close].line - start).max(1);
                let label = h
                    .name
                    .map_or_else(|| format!("<func():{start}>"), str::to_owned);
                stack.push(Frame {
                    label,
                    end: close,
                    length,
                    report: h.named && length as u64 > limit,
                });
                i = h.body + 1;
                continue;
            }
        }
        if f.text(i) == "return"
            && let Some(frame) = stack.last()
            && frame.report
            && (matches!(f.text(i + 1), ";" | "}") || f.tokens[i + 1].line > f.tokens[i].line)
        {
            let name = stack
                .iter()
                .map(|s| s.label.as_str())
                .collect::<Vec<_>>()
                .join(".");
            out.push(f.finding(
                i,
                "NAKEDRET",
                format!(
                    "naked return in func `{name}` with {} lines of code",
                    frame.length
                ),
            ));
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scan(src: &str, cyclop: Option<&Value>, nakedret: Option<&Value>) -> Vec<Finding> {
        let files = [(Path::new("a.go"), File::parse(src).unwrap())];
        let mut out = [vec![]];
        check_package(&files, &mut out, cyclop, nakedret);
        let [issues] = out;
        issues
    }

    #[test]
    fn dogsled_only_counts_direct_assignment_identifiers() {
        let src = r#"package p
func Read() {
  a, _, _, _ := split()
  a[0], _, _, a[1] = split()
  var _, _, _, b = split()
  if b { _, _, _, _ = split() }
  func() { _, _, _, _ = split() }()
  _, _, x, y := split()
  _, _ = x, y
}"#;
        let f = File::parse(src).unwrap();
        let mut out = vec![];
        dogsled(&f, &mut out, &Value::Null);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0],
            f.finding(7, "DOGSLED", "declaration has 3 blank identifiers")
        );
        out.clear();
        dogsled(&f, &mut out, &json!({"max-blank-identifiers":1}));
        assert_eq!(
            out.iter().map(|d| (d.line, d.column)).collect::<Vec<_>>(),
            [(3, 3), (4, 3), (8, 3), (9, 3)]
        );
    }

    #[test]
    fn dogsled_zero_limit_and_statement_boundaries() {
        let src = r#"package p
func f() {
  _, x := call(); _ = x
  for _, v := range xs { _ = v }
  if _, ok := get(); ok {}
  x,
    _ = call()
  x = 1
}"#;
        let mut out = vec![];
        dogsled(
            &File::parse(src).unwrap(),
            &mut out,
            &json!({"max-blank-identifiers":0}),
        );
        assert_eq!(out.iter().map(|d| d.line).collect::<Vec<_>>(), [3, 3, 6]);
    }

    #[test]
    fn gocyclo_skips_default_but_counts_nested_decisions_and_receivers() {
        let src = r#"package p
func (s *S[T,U]) Get(jobs chan bool){
    fn:=func() {if <-jobs && (true||false) {return}}
    for range jobs { fn() }
    switch v.(type) {case bool, int: fn();default: fn()}
    select {case <-jobs: fn();default: fn()}
}
func (S) Value() {if true {}}
//gocyclo:ignore
func Ignore() { if v && w {} }
"#;
        let mut out = vec![];
        gocyclo(
            &File::parse(src).unwrap(),
            &mut out,
            &json!({"min-complexity":1}),
        );
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0].message,
            "cyclomatic complexity 7 of func `(*S).Get` is high (> 1)"
        );
        assert_eq!(
            out[1].message,
            "cyclomatic complexity 2 of func `(S).Value` is high (> 1)"
        );
    }

    #[test]
    fn gocyclo_default_limit_is_strictly_over_thirty() {
        for n in [29, 30] {
            let src = format!("package p; func F(){{ {} }}", "if ok {};".repeat(n));
            let mut out = vec![];
            gocyclo(&File::parse(&src).unwrap(), &mut out, &Value::Null);
            assert_eq!(out.len(), usize::from(n == 30));
        }
    }

    #[test]
    fn gocyclo_ignore_must_belong_to_the_declaration() {
        let src = r#"package p
func A(){} //gocyclo:ignore
func B(){}
//gocyclo:ignore

func C(){}
//gocyclo: ignore
// D documents the next declaration.
func D(){}
"#;
        let mut out = vec![];
        gocyclo(
            &File::parse(src).unwrap(),
            &mut out,
            &json!({"min-complexity":0}),
        );
        assert_eq!(out.iter().map(|d| d.line).collect::<Vec<_>>(), [2, 3, 6]);
    }

    #[test]
    fn gocyclo_reports_direct_package_literals_only() {
        let src = r#"package p
var (
 A, B = func(){if x {}}, func(){for {}}
 C = wrap(func(){if y {}})
 D = func() int { if ok {return 2};return 1 }()
)
var E = func(){var local=func(){if z {}}; local()}
//gocyclo: ignore
var F = func() {}

func Plain(){}
"#;
        let mut out = vec![];
        gocyclo(
            &File::parse(src).unwrap(),
            &mut out,
            &json!({"min-complexity":0}),
        );
        assert_eq!(
            out.iter().map(|d| (d.line, d.column)).collect::<Vec<_>>(),
            [(3, 9), (3, 26), (7, 9), (11, 1)]
        );
        assert!(out[1].message.contains("`A`"));
    }

    #[test]
    fn counts_default_clauses_and_closure_branches_in_the_declaration() {
        let src = r#"package p
type Task struct{}
func (Task) Run(v any,jobs chan bool){
    fn:=func() {if <-jobs && (true||false) {return}}
    for range jobs { fn() }
    switch v.(type) {case bool, int: fn();default: fn()}
    select {case <-jobs: fn();default: fn()}
    for {break}
}"#;
        assert!(scan(src, Some(&Value::Null), None).is_empty());
        let issues = scan(src, Some(&json!({"max-complexity":9})), None);
        assert_eq!((issues[0].line, issues[0].column), (3, 1));
        assert_eq!(
            issues[0].message,
            "calculated cyclomatic complexity for function Run is 10, max is 9"
        );
        let more = src.replace("for {break}", "for {if true {break}}");
        for config in [Value::Null, json!({"max-complexity":0})] {
            assert_eq!(
                scan(&more, Some(&config), None)[0].message,
                "calculated cyclomatic complexity for function Run is 11, max is 10"
            );
        }
    }

    #[test]
    fn package_average_tracks_files_and_separates_external_tests() {
        let files = [
            ("a.go", "package p; func A[T any](v T) { if true {} }"),
            ("b.go", "package p; func B(){}"),
            ("c_test.go", "package p; func C(){for {if true {break}}}"),
            ("d_test.go", "package p_test; func D(){}"),
            ("x.api", "package p; func X(){if true {}}"),
        ]
        .map(|(p, s)| (Path::new(p), File::parse(s).unwrap()));
        let mut out = files.each_ref().map(|_| vec![]);
        check_package(
            &files,
            &mut out,
            Some(&json!({"package-average":2.0})),
            None,
        );
        assert!(out.iter().all(Vec::is_empty));
        check_package(
            &files,
            &mut out,
            Some(&json!({"package-average":1.5})),
            None,
        );
        assert_eq!(out.each_ref().map(Vec::len), [0, 0, 1, 0, 0]);
        assert_eq!(
            out[2][0].message,
            "the average complexity for the package p is 2.000000, max is 1.500000"
        );
    }

    #[test]
    fn named_results_have_separate_closure_and_outer_lengths() {
        let src = r#"package p
func Read(f func() bool) (n, m int) {
    fn := func() (done bool) {
        if f() {
            return
        }
        return false
    }
    if fn(){return 1, 2}
    defer func(){ return }()
    return
}"#;
        assert!(scan(src, None, Some(&Value::Null)).is_empty());
        let got = scan(src, None, Some(&json!({"max-func-lines":4})));
        assert_eq!(got.len(), 2);
        assert_eq!(
            got[0].message,
            "naked return in func `Read.<func():3>` with 5 lines of code"
        );
        assert_eq!(
            got[1].message,
            "naked return in func `Read` with 10 lines of code"
        );
        assert_eq!(scan(src, None, Some(&json!({"max-func-lines":5}))).len(), 1);
    }

    #[test]
    fn returned_function_types_and_literal_labels_are_distinct() {
        let src = r#"package p
var factory = func() func() (n int) {
    if true {
        return func() (n int) { return }
    }
    return nil
}"#;
        let got = scan(
            src,
            Some(&json!({"max-complexity":1})),
            Some(&json!({"max-func-lines":0})),
        );
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].message,
            "naked return in func `<func():2>.<func():4>` with 1 lines of code"
        );
    }

    #[test]
    fn zero_length_limit_and_default_thirty_line_boundary() {
        let src = "package p; func F() (v int){return}";
        let got = scan(src, None, Some(&json!({"max-func-lines":0})));
        assert_eq!(
            got[0].message,
            "naked return in func `F` with 1 lines of code"
        );
        for len in [30, 31] {
            let long = src.replace("{return", &format!("{{{}return", "\n".repeat(len)));
            assert_eq!(
                scan(&long, None, Some(&Value::Null)).len(),
                usize::from(len > 30)
            );
        }
        assert!(scan(src, None, None).is_empty());
    }
}
