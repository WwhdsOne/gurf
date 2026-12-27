use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gurf"))
        .env("PATH", "")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn help_and_version_use_the_short_command() {
    let version = run(&["--version"]);
    assert!(version.status.success());
    assert_eq!(
        version.stdout,
        concat!("gurf ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );
    let help = run(&["--help"]);
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    for command in ["gurf check", "gurf fmt", "gurf stats"] {
        assert!(text.contains(command), "{text}");
    }
}

#[test]
fn check_is_native_and_reports_each_family() {
    let result = run(&[
        "check",
        "--json",
        "tests/testdata/check.go",
        "tests/testdata/example.api",
    ]);
    assert_eq!(result.status.code(), Some(1), "{:?}", result);
    let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    for prefix in [
        "FMT", "V001", "GORM", "GIN", "FIBER", "ZERO", "VET", "STYLE",
    ] {
        assert!(
            data.as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"].as_str().unwrap().starts_with(prefix)),
            "{prefix}: {data}"
        );
    }
}

#[test]
fn formatting_is_opt_in_and_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("example.go");
    let path = p.to_str().unwrap();
    let before = "package p\nfunc f()int{return 1}\n";
    std::fs::write(&p, before).unwrap();
    assert_eq!(run(&["fmt", "--check", path]).status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(path).unwrap(), before);
    assert!(run(&["fmt", "--write", path]).status.success());
    let after = std::fs::read_to_string(path).unwrap();
    assert_eq!(after, "package p\n\nfunc f() int { return 1 }\n");
    assert!(run(&["fmt", "--check", path]).status.success());
    assert!(run(&["fmt", "--write", path]).stdout.is_empty());
    std::fs::write(path, "package broken\nfunc(").unwrap();
    assert_eq!(run(&["fmt", "--write", path]).status.code(), Some(2));
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "package broken\nfunc("
    );
}

#[test]
fn multiple_packages_keep_stable_order_and_counts() {
    let tmp = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for i in (0..16).rev() {
        let dir = tmp.path().join(format!("pkg{i:02}"));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("input.go");
        std::fs::write(&file, "package p\nfunc f(){}\n").unwrap();
        paths.push(file);
    }
    paths.reverse();
    let root = tmp.path().to_str().unwrap();
    let listed = run(&["fmt", "--check", root]);
    assert_eq!(listed.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(listed.stdout)
            .unwrap()
            .lines()
            .map(std::path::PathBuf::from)
            .collect::<Vec<_>>(),
        paths
    );
    let result = run(&["check", "--json", "--stats", root]);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(result.stderr).unwrap().trim(),
        "16 files, 16 findings, 0 formatted, 0 errors"
    );
    let data: Vec<serde_json::Value> = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data.len(), paths.len());
    for (entry, file) in data.iter().zip(&paths) {
        assert_eq!(entry["file"], file.to_str().unwrap());
        assert_eq!(entry["code"], "FMT001");
    }
}

#[test]
fn fix_only_formats_go_and_keeps_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let go = dir.path().join("check.go");
    let api = dir.path().join("example.api");
    std::fs::copy("tests/testdata/check.go", &go).unwrap();
    let api_src = include_str!("testdata/example.api");
    std::fs::write(&api, api_src).unwrap();
    let root = dir.path().to_str().unwrap();
    let fixed = run(&["check", "--fix", "--json", root]);
    assert_eq!(fixed.status.code(), Some(1));
    let findings: Vec<serde_json::Value> = serde_json::from_slice(&fixed.stdout).unwrap();
    assert!(findings.iter().any(|d| d["code"] == "ZERO002"));
    assert!(findings.iter().any(|d| d["code"] == "GIN001"));
    assert!(!findings.iter().any(|d| d["code"] == "FMT001"));
    assert_eq!(std::fs::read_to_string(api).unwrap(), api_src);
    assert!(run(&["fmt", "--check", root]).status.success());
    assert_eq!(run(&["check", "--json", root]).stdout, fixed.stdout);
}

#[test]
fn gofmt_flags_list_diff_simplify_and_write() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("tail.go");
    let path = file.to_str().unwrap();
    let before = "package p\n\nfunc tail(xs []int) []int { return xs[1:len(xs)] }\n";
    let after = "package p\n\nfunc tail(xs []int) []int { return xs[1:] }\n";
    std::fs::write(&file, before).unwrap();
    let list = run(&["fmt", "-l", "-s", path]);
    assert!(list.status.success(), "{list:?}");
    assert_eq!(list.stdout, format!("{path}\n").as_bytes());
    assert_eq!(run(&["fmt", "-s", path]).stdout, after.as_bytes());
    assert_eq!(run(&["fmt", "--check", "-s", path]).status.code(), Some(1));
    let diff = run(&["fmt", "-d", "-s", path]);
    assert_eq!(diff.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(diff.stdout).unwrap(),
        format!(
            "diff {path}.orig {path}\n--- {path}.orig\n+++ {path}\n@@ -1,3 +1,3 @@\n package p\n \n-func tail(xs []int) []int {{ return xs[1:len(xs)] }}\n+func tail(xs []int) []int {{ return xs[1:] }}\n"
        )
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), before);
    for args in [
        ["fmt", "-w", "--check", path],
        ["fmt", "--json", "-d", path],
    ] {
        assert_eq!(run(&args).status.code(), Some(2));
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), before);
    let here = Command::new(env!("CARGO_BIN_EXE_gurf"))
        .env("PATH", "")
        .current_dir(tmp.path())
        .args(["fmt", "-l", "-s", "."])
        .output()
        .unwrap();
    assert_eq!(here.stdout, b"tail.go\n");
    let write = run(&["fmt", "-l", "-w", "-s", path]);
    assert!(write.status.success());
    assert!(write.stderr.is_empty());
    assert_eq!(write.stdout, format!("{path}\n").as_bytes());
    assert_eq!(std::fs::read_to_string(path).unwrap(), after);
    assert!(run(&["fmt", "-d", "-s", path]).stdout.is_empty());
}

#[test]
fn vet_looks_up_structs_in_the_same_module() {
    let tmp = tempfile::tempdir().unwrap();
    let model = tmp.path().join("model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(tmp.path().join("go.mod"), "module example.org/app\n").unwrap();
    std::fs::write(
        model.join("user.go"),
        "package model\n\ntype User struct{ ID int }\n",
    )
    .unwrap();
    let caller = tmp.path().join("api.go");
    std::fs::write(&caller, "package api\n\nimport m \"example.org/app/model\"\n\nvar x = m.User{42}\nvar y = m.User{ID: 42}\n").unwrap();
    let result = run(&["check", "--json", caller.to_str().unwrap()]);
    let entries: Vec<serde_json::Value> = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(entries.len(), 1, "{result:?}");
    assert_eq!(entries[0]["code"], "VET.composites");
    assert_eq!(entries[0]["line"], 5);
    assert_eq!(entries[0]["column"], 9);
}
