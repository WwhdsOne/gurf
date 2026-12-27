use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gurf"))
        .env("PATH", "")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn rows(result: Output) -> Vec<serde_json::Value> {
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn select_rules_and_handle_directives_as_comments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("demo.go"),
        r#"package demo
import "os"
//nolint:errcheck
func ignored() {
    os.Remove("ignore")
}
func Run() {
    os.Remove("x") //nolint:errcheck // intentional
    os.Remove("//nolint:errcheck")
    //nolint:revive
    os.Remove("y")
    //nolint
    os.Remove("z")
    n := 0
    n += 1
    _ = n
}
"#,
    )
    .unwrap();
    let result = rows(run(
        root,
        &["run", "--enable-only=errcheck", "--json", "./..."],
    ));
    assert_eq!(
        result
            .iter()
            .map(|i| i["line"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [9, 11]
    );
    assert!(result.iter().all(|i| i["code"] == "ERRCHECK"));
    let selected = rows(run(
        root,
        &[
            "run",
            "--default",
            "none",
            "-E",
            "revive,errcheck",
            "-D",
            "errcheck",
            "--json",
        ],
    ));
    assert_eq!(
        selected
            .iter()
            .map(|x| x["code"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["REVIVE.package-comments", "REVIVE.exported", "STYLE001"]
    );
    assert_eq!(
        run(root, &["run", "--enable-only", "errchek"])
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn config_limits_and_flags_apply_across_directories() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for pkg in ["a", "b"] {
        let folder = root.join(pkg);
        fs::create_dir(&folder).unwrap();
        fs::write(
            folder.join("input.go"),
            "package demo\nimport \"os\"\nfunc Run() { os.Remove(\"x\"); os.Remove(\"y\") }\n",
        )
        .unwrap();
        fs::write(
            folder.join("input_test.go"),
            "package demo\nimport \"os\"\nfunc TestMe() { os.Remove(\"test\") }\n",
        )
        .unwrap();
    }
    fs::write(root.join(".golangci.yml"), "version: \"2\"\nlinters:\n  default: none\n  enable: [errcheck]\nrun:\n  tests: false\nissues:\n  max-issues-per-linter: 1\n").unwrap();
    let limited = rows(run(root, &["run", "--json"]));
    assert_eq!(limited.len(), 1);
    let all = rows(run(
        root,
        &[
            "run",
            "--json",
            "--max-issues-per-linter=0",
            "--max-same-issues=0",
            "--uniq-by-line=false",
        ],
    ));
    assert_eq!(all.len(), 4);
    let tests = rows(run(
        root,
        &[
            "run",
            "--no-config",
            "--enable-only",
            "errcheck",
            "--json",
            "--max-same-issues=0",
        ],
    ));
    assert_eq!(tests.len(), 4);
    assert_eq!(
        run(root, &["run", "--issues-exit-code=7"]).status.code(),
        Some(7)
    );
    assert_eq!(
        run(root, &["run", "-c", "missing.yml"]).status.code(),
        Some(2)
    );
    let linters = run(root, &["linters"]);
    assert!(linters.status.success());
    assert!(String::from_utf8_lossy(&linters.stdout).contains("errcheck"));
}

#[test]
fn unused_checks_whole_packages_not_just_one_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("a.go"),
        "package a\nfunc dead() {}\nfunc live() {}\nfunc init() {}\nfunc viaSelf() { viaSelf() }\n",
    )
    .unwrap();
    fs::write(root.join("b.go"), "package a\nfunc Exported() { live() }\n").unwrap();
    let result = rows(run(root, &["run", "--enable-only", "unused", "--json"]));
    assert_eq!(result.len(), 2, "{result:?}");
    assert!(result.iter().all(|i| i["code"] == "UNUSED"));
    let subset = run(root, &["run", "--enable-only", "unused", "a.go"]);
    assert!(!String::from_utf8_lossy(&subset.stdout).contains("func live "));
}

#[test]
fn diff_filters_new_lines_without_running_git() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let src =
        "package x\nimport \"os\"\nfunc Work(){\n os.Remove(\"one\")\n os.Remove(\"two\")\n}\n";
    for f in ["a.go", "b.go"] {
        fs::write(root.join(f), src).unwrap();
    }
    let patch = "diff --git a/a.go b/a.go\n--- a/a.go\n+++ b/a.go\n@@ -3,3 +3,4 @@\n func Work(){\n  os.Remove(\"one\")\n+ os.Remove(\"two\")\n }\n";
    fs::write(root.join("patch.diff"), patch).unwrap();
    let args = [
        "run",
        "--enable-only=errcheck",
        "--json",
        "--new-from-patch",
        "patch.diff",
    ];
    let changed = rows(run(root, &args));
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["line"], 5);
    let mut all = args.to_vec();
    all.push("--whole-files");
    let changed = rows(run(root, &all));
    assert_eq!(changed.len(), 2);
    assert!(
        changed
            .iter()
            .all(|v| v["file"].as_str().unwrap().ends_with("a.go"))
    );
    assert_eq!(run(root, &["run", "--whole-files"]).status.code(), Some(2));
}

#[test]
fn malformed_or_unsupported_config_does_not_silently_change_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for bad in [
        "not: [yaml",
        "version: 2\nlinters:\n  enbale: [govet]",
        "version: 1",
        "version: 2\nrun: {tests: 1}",
    ] {
        fs::write(root.join(".golangci.yaml"), bad).unwrap();
        let out = run(root, &["run"]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains(".golangci.yaml"));
        assert!(run(root, &["run", "--no-config"]).status.success());
    }
}

#[test]
fn repeated_messages_at_one_position_are_deduplicated_independently_of_line_filter() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("demo.go"),"package demo\ntype Record struct { Kind string `json:\",default=yaml,options=[json,yaml]\"` }\n").unwrap();
    let output = rows(run(
        tmp.path(),
        &[
            "run",
            "--enable-only=staticcheck",
            "--max-same-issues=0",
            "--uniq-by-line=false",
            "--json",
        ],
    ));
    let unique = output
        .iter()
        .map(|i| i["message"].as_str().unwrap())
        .collect::<std::collections::HashSet<_>>();
    assert!(unique.len() > 2);
    assert_eq!(unique.len(), output.len());
}

#[test]
fn explicit_revive_rule_selection_and_level_are_applied_to_json() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join(".golangci.yml"),"version: '2'\nlinters:\n  default: none\n  enable: [revive]\n  settings:\n    revive:\n      rules:\n        - name: unused-parameter\n          severity: error\n").unwrap();
    fs::write(
        tmp.path().join("p.go"),
        "package p\nfunc F(unused int) { println(1) }\n",
    )
    .unwrap();
    let result = run(
        tmp.path(),
        &["run", "--strict-config", "--output.json.path=stdout"],
    );
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data["Issues"].as_array().unwrap().len(), 1);
    assert_eq!(data["Issues"][0]["Severity"], "error");
    assert!(
        data["Issues"][0]["Text"]
            .as_str()
            .unwrap()
            .starts_with("unused-parameter: ")
    );
}

#[test]
fn nolint_accepts_spaces_and_groups_but_respects_indentation() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("main.go"),
        r#"package demo
import "os"
// nolint:ERRCHECK
// Remove is best effort.
func Remove(
    path string,
) {
    os.Remove(path)
}
func Other() {
    os.Remove("a") // nolint:errcheck // intentional
    os.Remove("b") // nolint with explanation
    os.Remove("c") // nolintfoo
    // nolint:errcheck

    os.Remove("d")
  // nolint:errcheck
    os.Remove("e")
}"#,
    )
    .unwrap();
    let result = rows(run(
        tmp.path(),
        &["run", "--enable-only=errcheck", "--json", "./..."],
    ));
    assert_eq!(
        result
            .iter()
            .map(|r| r["line"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [13, 16, 18]
    );
}

#[test]
fn nolint_includes_all_if_branches_but_not_the_next_statement() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("main.go"),
        r#"package demo
func branch(x int, ok bool) {
    // nolint:ineffassign
    if ok {
        x = 1
    } else if x > 0 {
        x = 2
    } else {
        x = 3
    }
    x = 4
}
func multiline(x int, ok bool) {
    //nolint:ineffassign
    if n := []int{1}; ok &&
        len(n) > 0 {
        x = 1
    }
    x = 2
}"#,
    )
    .unwrap();
    let result = rows(run(
        tmp.path(),
        &[
            "run",
            "--enable-only=ineffassign",
            "--json",
            "--max-same-issues=0",
        ],
    ));
    assert_eq!(
        result
            .iter()
            .map(|r| r["line"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [11, 19]
    );
}

#[test]
fn nolint_expands_only_the_first_directive_in_a_comment_group() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("main.go"),
        r#"package demo
//nolint:whitespace
//nolint:ineffassign
func first(x int) {

    x = 1
}
//nolint:ineffassign
//nolint:whitespace
func second(x int) {

    x = 2
}
//nolint:whitespace,ineffassign
/* combined
   justification */
func third(x int) {

    x = 3
}
//nolint:ineffassign
/* detached */

func fourth(x int) {
    x = 4
}"#,
    )
    .unwrap();
    let result = rows(run(
        tmp.path(),
        &["run", "--enable-only=ineffassign,whitespace", "--json"],
    ));
    let mut diagnostics = result
        .iter()
        .map(|r| (r["line"].as_u64().unwrap(), r["code"].as_str().unwrap()))
        .collect::<Vec<_>>();
    diagnostics.sort_unstable();
    assert_eq!(
        diagnostics,
        [(6, "INEFFASSIGN"), (10, "WHITESPACE"), (25, "INEFFASSIGN")]
    );
}

#[test]
fn nolintlint_counts_suppressions_after_exclusions_and_before_limits() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("input.go"),
        r#"package p
func save() error {return nil}
//nolint:errcheck
func f() {
 save()
}
func g() {
 save() //nolint:errcheck,ineffassign
 _ = 1 //nolint:errcheck
 _ = "//nolint:errcheck"
 _ = 2 //nolint:revive
 _ = 3 //nolint:nolintlint
 _ = 4 //nolint
}
"#,
    )
    .unwrap();
    let cfg =
        "version: '2'\nlinters:\n  default: none\n  enable: [nolintlint,errcheck,ineffassign]\n";
    let check = |extra: &str| {
        fs::write(dir.join(".golangci.yml"), format!("{cfg}{extra}")).unwrap();
        let res = run(
            dir,
            &[
                "run",
                "--strict-config",
                "--output.json.path=stdout",
                "--uniq-by-line=false",
                "./...",
            ],
        );
        let report: serde_json::Value = serde_json::from_slice(&res.stdout).unwrap();
        report["Issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                assert_eq!(row["ExpectNoLint"], true);
                (
                    row["Pos"]["Line"].as_u64().unwrap(),
                    row["ExpectedNoLintLinter"].as_str().unwrap().to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        check(""),
        [
            (8, "ineffassign".to_owned()),
            (9, "errcheck".to_owned()),
            (13, String::new())
        ]
    );
    assert_eq!(
        check("  exclusions:\n    rules:\n      - linters: [errcheck]\n        path: input.go\n")
            .len(),
        5
    );
    assert!(check("  settings:\n    nolintlint:\n      allow-unused: true\n").is_empty());
}

#[test]
fn fast_filter_validates_names_and_respects_enable_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join(".golangci.yml"),
        "version: '2'\nlinters:\n  default: all\n",
    )
    .unwrap();
    let output = run(
        dir,
        &["config", "audit", "--fast-only", "--enable-only=unparam"],
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "Enabled in Gurf: unparam"
    );
    for flag in ["--default=fast", "--default=all", "--enable=typo"] {
        let output = run(
            dir,
            &["run", "--no-config", "--strict-config", "--fast-only", flag],
        );
        assert_eq!(output.status.code(), Some(2), "{flag} {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains(flag.split_once('=').unwrap().1));
    }
}

#[test]
fn fast_preset_and_filter_select_registered_syntax_checks() {
    let tmp = tempfile::tempdir().unwrap();
    for flags in [
        vec!["linters", "--no-config", "--default=fast"],
        vec!["linters", "--no-config", "--default=all", "--fast-only"],
    ] {
        let output = run(tmp.path(), &flags);
        assert!(output.status.success(), "{output:?}");
        let names = String::from_utf8(output.stdout).unwrap();
        let mut fast = names
            .split_once("Disabled linters")
            .unwrap()
            .0
            .lines()
            .skip(1)
            .map(str::trim)
            .collect::<Vec<_>>();
        fast.sort_unstable();
        assert_eq!(
            fast,
            [
                "cyclop",
                "dogsled",
                "dupl",
                "funlen",
                "gocognit",
                "gocyclo",
                "ineffassign",
                "interfacebloat",
                "misspell",
                "nakedret",
                "nestif",
                "nolintlint",
                "whitespace"
            ]
        );
    }
}
