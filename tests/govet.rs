use std::{fs, process::Command};
fn lint(dir: &std::path::Path, selectors: &str) -> Vec<(u64, u64, String)> {
    fs::write(dir.join(".golangci.yml"), format!("version: '2'\nlinters:\n  default: none\n  enable: [govet]\n  settings:\n    govet:\n      disable-all: true\n      enable: [{selectors}]\nissues:\n  uniq-by-line: false\n")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gurf"))
        .current_dir(dir)
        .env("PATH", "")
        .args([
            "run",
            "--strict-config",
            "--output.json.path",
            "stdout",
            "./...",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    data["Issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["Pos"]["Line"].as_u64().unwrap(),
                item["Pos"]["Column"].as_u64().unwrap(),
                item["Text"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn inline_uses_import_aliases_and_distinguishes_calls_from_function_values() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("go.mod"), "module demo\n\ngo 1.27.1\n").unwrap();
    fs::create_dir(dir.join("lib")).unwrap();
    fs::write(dir.join("lib/base.go"),"package lib\nconst New = 2\n//go:fix inline\nconst Old = New\n//go:fix inline\ntype Alias = int\n//go:fix inline\nfunc Add(a int) int {return a+1}\n").unwrap();
    fs::write(
        dir.join("app.go"),
        r#"package app
import (
    ref "reflect"
    ex "demo/lib"
)
//go:fix inline
func twice(v int) int { return 2*v }
func use(){
    _ = ref.Ptr
    _ = ref.PtrTo
    _ = ref.PtrTo(ref.TypeOf(1))
    _ = ex.Old
    var n ex.Alias
    _ = twice(ex.Add(n))
}
func shadow(ref struct{ Ptr int }) int { return ref.Ptr }
"#,
    )
    .unwrap();
    assert_eq!(
        lint(dir, "inline"),
        [
            (9, 9, "inline: Constant ref.Ptr should be inlined".into()),
            (
                11,
                9,
                "inline: Call of reflect.PtrTo should be inlined".into()
            ),
            (12, 9, "inline: Constant ex.Old should be inlined".into()),
            (
                13,
                11,
                "inline: Type alias ex.Alias should be inlined".into()
            ),
            (14, 9, "inline: Call of app.twice should be inlined".into()),
            (14, 15, "inline: Call of lib.Add should be inlined".into()),
        ]
    );
}

#[test]
fn go_version_and_message_text_match_the_analyzer() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("go.mod"), "module demo\n\ngo 1.26.0\n").unwrap();
    fs::write(
        dir.join("app.go"),
        r#"package app
import ("context"; "fmt"; "io/ioutil")
func f(msg string){
    _, _ = ioutil.ReadFile(msg)
    fmt.Printf(msg)
    _, _ = context.WithCancel(context.Background())
}"#,
    )
    .unwrap();
    assert_eq!(lint(dir,"inline,printf,lostcancel"),[
        (4,27,"inline: cannot inline call to ioutil.ReadFile (declared using go1.27.1) into a file using go1.26.0".into()),
        (5,16,"printf: non-constant format string in call to fmt.Printf".into()),
        (6,8,"lostcancel: the cancel function returned by context.WithCancel should be called, not discarded, to avoid a context leak".into()),
    ]);
}

#[test]
fn run_chooses_the_target_platform_and_build_tags_before_parsing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join(".golangci.yml"),
        "version: '2'\nrun:\n  build-tags: [unit]\nlinters:\n  default: none\n  enable: [govet]\n",
    )
    .unwrap();
    let src = "package p\nimport \"reflect\"\nvar _ = reflect.Ptr\n";
    fs::write(
        root.join("unit_linux_amd64.go"),
        format!("//go:build unit && (linux || windows) && !integration\n\n{src}"),
    )
    .unwrap();
    fs::write(
        root.join("integration.go"),
        format!("// +build integration,linux\n\n{src}"),
    )
    .unwrap();
    fs::write(root.join("unit_windows_test.go"), "invalid").unwrap();
    fs::write(root.join("unit_linux_arm64.go"), "invalid").unwrap();
    let run = |args: &[&str]| {
        let r = Command::new(env!("CARGO_BIN_EXE_gurf"))
            .env("PATH", "")
            .env("GOOS", "linux")
            .env("GOARCH", "amd64")
            .current_dir(root)
            .args(["run", "--json", "--strict-config", "--show-stats=true"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(r.status.code(), Some(1), "{r:?}");
        assert!(
            String::from_utf8_lossy(&r.stderr).contains("1 files, 1 issues"),
            "{r:?}"
        );
        let x: serde_json::Value = serde_json::from_slice(&r.stdout).unwrap();
        assert_eq!(x.as_array().unwrap().len(), 1, "{x}");
        x[0]["file"].as_str().unwrap().to_owned()
    };
    assert_eq!(run(&["./..."]), "unit_linux_amd64.go");
    assert_eq!(
        run(&["--build-tags=integration", "./..."]),
        "integration.go"
    );
}
