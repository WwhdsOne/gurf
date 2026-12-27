use super::*;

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
