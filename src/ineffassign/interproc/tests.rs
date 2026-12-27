use super::*;

fn module() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("go.mod"),
        "module example.org/local\n\ngo 1.23\n",
    )
    .unwrap();
    dir
}

fn source(root: &Path, path: &str, src: &str) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, src).unwrap();
}

#[test]
fn local_imports_respect_package_names_alias_scopes_and_effects() {
    let dir = module();
    let root = dir.path();
    source(
        root,
        "helpers-v2/a.go",
        r#"package data
func split(x int)(int,int){return x,x+1}
var total int
func Bump(x int)int {total=x;return x+1}"#,
    );
    source(
        root,
        "helpers-v2/b.go",
        "package data;func Pair(x int)(int,int){return split(x)}",
    );
    source(
        root,
        "helpers-v2/shadow_test.go",
        "package data;func Pair(x int)(int,int){panic(0)}",
    );
    source(
        root,
        "helpers-v2/excluded.go",
        "//go:build ignore\n\npackage other",
    );
    source(
        root,
        "adapter/reorder.go",
        r#"package adapter
import "example.org/local/helpers-v2"
func Pair(x int)(int,int) {a,b:=data.Pair(x);return b,a}
func Changed(x int)int {return data.Bump(x)}"#,
    );
    let client = root.join("client.go");
    let client = client.to_str().unwrap();
    let src = r#"package main
import h "example.org/local/adapter"
func pair(n int)(int,int) {return h.Pair(n)}
func run(n int){
    h.Pair(n)
    pair(n)
    h.Changed(n)
    _, _ = h.Pair(n)
}
func shadow(h struct{Pair func(int)}){h.Pair(1)}"#;
    let mut issues = diagnostics(&[(client, src)]);
    issues.sort_unstable();
    assert_eq!(issues, [(0, 5, "Pair".into()), (0, 6, "pair".into())]);
}

#[test]
fn import_cycles_unavailable_packages_and_nested_modules_stay_unknown() {
    let dir = module();
    let root = dir.path();
    for (a, b) in [("a", "b"), ("b", "a")] {
        source(
            root,
            &format!("{a}/f.go"),
            &format!(
                "package {a};import x \"example.org/local/{b}\";func Step(n int)int{{return x.Step(n)}}"
            ),
        );
    }
    source(root, "nested/go.mod", "module example.org/local/nested\n");
    source(
        root,
        "nested/f.go",
        "package nested;func Step(x int)int{return x+1}",
    );
    let client = root.join("main.go");
    let src = r#"package p
import (
 a "example.org/local/a"
 b "example.org/local/missing"
 c "example.org/local/nested"
 d "example.org/local/../nested"
)
func run(){a.Step(0);b.Step(1);c.Step(2);d.Step(3)}"#;
    assert!(diagnostics(&[(client.to_str().unwrap(), src)]).is_empty());
}

fn diagnostics(sources: &[(&str, &str)]) -> Vec<(usize, usize, String)> {
    let files: Vec<_> = sources
        .iter()
        .map(|&(name, source)| (Path::new(name), File::parse(source).unwrap()))
        .collect();
    let mut out: Vec<_> = (0..files.len()).map(|_| vec![]).collect();
    check(&files, &mut out);
    out.into_iter()
        .enumerate()
        .flat_map(|(file, items)| {
            items.into_iter().map(move |d| {
                assert_eq!(d.code, "SA4017");
                (
                    file,
                    d.line,
                    d.message.split_whitespace().next().unwrap().to_owned(),
                )
            })
        })
        .collect()
}

#[test]
fn deep_imports_are_bounded_and_do_not_hide_unrelated_local_calls() {
    let dir = module();
    let root = dir.path();
    for n in 0..20 {
        source(
            root,
            &format!("layer{n}/f.go"),
            &format!(
                "package layer;import next \"example.org/local/layer{}\";func Step(v int)int{{return next.Step(v)}}",
                n + 1
            ),
        );
    }
    source(
        root,
        "layer20/f.go",
        "package layer;func Step(v int)int{return v+1}",
    );
    let client = root.join("main.go");
    let src = r#"package p
import first "example.org/local/layer0"
func local(v int) int {return v+1}
func run(){first.Step(1);local(2)}"#;
    assert_eq!(
        diagnostics(&[(client.to_str().unwrap(), src)]),
        [(0, 4, "local".into())]
    );
}

#[test]
fn direct_calls_cross_files_and_slot_reordering() {
    let out = diagnostics(&[
        (
            "producer.go",
            r#"package p
func pair(n int)(int,int) { return n,n+1 }
func fixed() int {return 7}
func keep(n int) int { return n }"#,
        ),
        (
            "client.go",
            r#"package p
func swap(x int)(int,int) {a,b:=pair(x); return b,a}
func via(x int)(int,int) {return swap(x)}
func work(n int) int {
    via(n)
    fixed()
    keep(n)
    _,_=pair(n)
    a,_:=swap(n)
    return a
}"#,
        ),
        ("other.go", "package other;func work(n int){pair(n)}"),
        ("sub/client.go", "package p;func work(n int){pair(n)}"),
    ]);
    assert_eq!(out, [(1, 5, "via".into())]);
}

#[test]
fn skip_escaped_unknown_recursive_effectful_and_shadowed_calls() {
    let src = r#"package p
var global int
func pure(x int) int {return x+1}
func write(x int) int {global=x; return x+1}
func wrapper(x int) int {return write(x)}
func pointer(p *int) int {*p=1; return *p}
func observe(x int) int { use(x); return x+1 }
func address(x int) int {p:=&x; *p=3; return x+1}
func left(x int) int {return right(x)}
func right(x int) int {return left(x)}
func self(x int) int {return self(x-1)}
func run(x int) {
    write(x); wrapper(x); pointer(&x); observe(x); address(x)
    left(x); right(x); self(x)
    external(x)
    _=[]int{pure(x)}
    go pure(x)
    defer pure(x)
    _=func(){pure:=write; pure(x)}
    pure(x)
}
func other(pure func(int)int) {pure(1)}"#;
    assert_eq!(diagnostics(&[("p.go", src)]), [(0, 20, "pure".into())]);
}

#[test]
fn ignores_benchmark_helpers_and_ambiguous_definitions() {
    let src = r#"package p
import t "testing"
func helper(b *t.B) {inc(1)}
func test(){missing(1)}
func inc(n int) int {return n+1}
func missing(n int) int {return n+1}"#;
    assert!(
        diagnostics(&[
            ("p_test.go", src),
            ("other.go", "package p;func missing(n int) int {return n+2}")
        ])
        .is_empty()
    );
}

#[test]
fn long_graph_is_iterative_and_nested_arguments_are_bounded() {
    let mut src = String::from("package p;func f0(x int) int{return x+1};");
    for i in 1..=3000 {
        src.push_str(&format!("func f{i}(x int)int{{return f{}(x)}};", i - 1));
    }
    src.push_str(&format!(
        "func deep(x int) int{{return {}x{}}};",
        "f0(".repeat(500),
        ")".repeat(500)
    ));
    src.push_str("func run(x int){f3000(x);deep(x)}");
    assert_eq!(diagnostics(&[("p.go", &src)]), [(0, 1, "f3000".into())]);
}
