use std::process::{Command, Output};

fn run(path: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gurf"))
        .arg(path)
        .output()
        .unwrap()
}

#[test]
fn catches_both_tag_names_and_reports_original_locations() {
    let output = run("testdata/bad.go");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1), "{:?}", output.stderr);
    assert_eq!(stdout.lines().count(), 4, "{stdout}");
    for (line, rule) in [(4, "V001"), (5, "V002"), (6, "V003"), (7, "V004")] {
        assert!(
            stdout
                .lines()
                .any(|s| s.contains(&format!("bad.go:{line}:")) && s.contains(rule)),
            "{stdout}"
        );
    }
}

#[test]
fn recognizes_quoted_tags_and_nested_collections() {
    let output = run("testdata/nested.go");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout.lines().count(), 2, "{stdout}");
    assert!(
        stdout.contains("V001") && stdout.contains("V002"),
        "{stdout}"
    );
}

#[test]
fn accepts_valid_tags_and_ignores_non_fields() {
    let output = run("testdata/good.go");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
}

#[test]
fn scans_go_directories_and_reports_input_errors_separately() {
    let output = run("testdata/...");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8(output.stdout).unwrap().lines().count(), 6);
    for path in ["testdata/missing.go", "Cargo.toml"] {
        let output = run(path);
        assert_eq!(output.status.code(), Some(2), "{path}");
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn bad_go_syntax_and_findings_do_not_cancel_each_other() {
    let bad = std::env::temp_dir().join(format!("gurf-{}.go", std::process::id()));
    use std::io::Write;
    std::fs::File::create_new(&bad)
        .unwrap()
        .write_all(b"package bad\ntype Oops struct {")
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gurf"))
        .arg(&bad)
        .arg("testdata/bad.go")
        .output()
        .unwrap();
    std::fs::remove_file(bad).unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr).unwrap().contains("syntax"));
    assert!(String::from_utf8(output.stdout).unwrap().contains("V001"));
}
