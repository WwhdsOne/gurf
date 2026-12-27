use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn gurf(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gurf"))
        .env("PATH", "")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}
#[test]
fn verify_and_discover_upstream_files_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let child = root.join("service");
    fs::create_dir(&child).unwrap();
    for (ext, text) in [
        (
            "yml",
            "version: '2'\nlinters:\n  enable: [gocyclo]\nformatters:\n  enable: [golines]\n",
        ),
        (
            "json",
            r#"{"version":"2","linters":{"enable":["gocyclo"]},"formatters":{"enable":["golines"]}}"#,
        ),
        (
            "toml",
            "version='2'\n[linters]\nenable=['gocyclo']\n[formatters]\nenable=['golines']\n",
        ),
    ] {
        let path = root.join(format!(".golangci.{ext}"));
        fs::write(&path, text).unwrap();
        let v = gurf(&child, &["config", "verify"]);
        assert!(v.status.success(), "{v:?}");
        let detected = gurf(&child, &["config", "path"]);
        assert!(String::from_utf8_lossy(&detected.stdout).contains(&format!(".golangci.{ext}")));
        let a = gurf(&child, &["config", "audit"]);
        assert_eq!(a.status.code(), Some(1), "{a:?}");
        assert!(String::from_utf8_lossy(&a.stderr).contains("golines"));
        assert_eq!(
            gurf(&child, &["run", "--strict-config"]).status.code(),
            Some(2)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        fs::remove_file(path).unwrap();
    }
}
#[test]
fn migrate_settings_and_paths_without_overwriting_config() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let child = root.join("service");
    fs::create_dir(&child).unwrap();
    let src = "package demo\nimport \"os\"\nfunc Demo() { _ = os.Remove(\"test\") }\n";
    for name in ["keep.go", "skip.go"] {
        fs::write(child.join(name), src).unwrap();
    }
    let yaml = r#"version: "2"
run:
  relative-path-mode: cfg
linters:
  default: none
  enable: [errcheck]
  settings:
    errcheck:
      check-blank: true
  exclusions:
    rules:
      - path: ^service/skip\.go$
        linters: [errcheck]
"#;
    fs::write(root.join(".golangci.yaml"), yaml).unwrap();
    let out = gurf(&child, &["run", "--json", "./..."]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let result: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result.len(), 1, "{out:?}");
    assert!(result[0]["file"].as_str().unwrap().ends_with("keep.go"));
    assert_eq!(
        fs::read_to_string(root.join(".golangci.yaml")).unwrap(),
        yaml
    );
}
#[test]
fn reject_invalid_formatters_and_unknown_sections() {
    let temp = tempfile::tempdir().unwrap();
    for yaml in [
        "version: '2'\nformatters:\n  enable: [bogus]",
        "version: '2'\nrun:\n  bogus: 5",
        "version: '2'\nissues:\n  uniq-by-line: 'bad'",
    ] {
        fs::write(temp.path().join(".golangci.yml"), yaml).unwrap();
        assert!(!gurf(temp.path(), &["config", "verify"]).status.success());
    }
}

#[test]
fn legacy_v1_config_is_translated_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let config = "linters:\n  disable-all: true\n  enable: [errcheck]\nlinters-settings:\n  errcheck:\n    check-blank: true\noutput:\n  formats:\n    - format: json\n      path: stdout\nseverity:\n  default-severity: error\n";
    fs::write(dir.path().join(".golangci.yml"), config).unwrap();
    fs::write(
        dir.path().join("demo.go"),
        "package t\nimport \"os\"\nfunc Work(){ _ = os.Remove(\"hehe\") }\n",
    )
    .unwrap();
    let result = gurf(dir.path(), &["run"]);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let row = &serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()["Issues"][0];
    assert_eq!(row["FromLinter"], "errcheck");
    assert_eq!(row["Severity"], "error");
    assert_eq!(
        fs::read_to_string(dir.path().join(".golangci.yml")).unwrap(),
        config
    );
}

#[test]
fn inspecting_config_does_not_open_a_ci_patch() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".golangci.yml"),
        "version: '2'\nissues:\n  new-from-patch: not-produced-yet.diff\n",
    )
    .unwrap();
    let result = gurf(dir.path(), &["config", "audit"]);
    assert!(result.status.success(), "{result:?}");
    assert!(gurf(dir.path(), &["linters"]).status.success());
    assert_eq!(gurf(dir.path(), &["run"]).status.code(), Some(2));
}

#[test]
fn use_upstream_json_shape_for_severity_and_filtering() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = r#"version: "2"
run:
  tests: false
linters:
  default: none
  enable: [revive]
  settings:
    revive:
      rules:
        - name: increment-decrement
severity:
  default: warning
  rules:
    - linters: [revive]
      severity: error
output:
  path-prefix: service
  formats:
    json:
      path: stdout
"#;
    fs::write(dir.path().join(".golangci.yml"), cfg).unwrap();
    fs::write(
        dir.path().join("code.go"),
        "package t\nfunc F(i int) int { i += 1; return i }\n",
    )
    .unwrap();
    let out = gurf(dir.path(), &["run"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let result: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["Issues"][0]["Severity"], "error");
    assert_eq!(result["Issues"][0]["Pos"]["Filename"], "service/code.go");
}

#[test]
fn revive_severity_is_an_applied_setting() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join(".golangci.yml"), "version: '2'\nlinters:\n  default: none\n  enable: [revive]\n  settings:\n    revive:\n      severity: error\n").unwrap();
    let audit = gurf(temp.path(), &["config", "audit"]);
    assert!(audit.status.success(), "{audit:?}");
}
#[test]
fn expanded_config_runs_all_five_without_go_or_source_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = include_str!("../testdata/expanded.yml");
    let source = r#"package sample

import (
	"encoding/json"
	"example.org/expanded/helper"
	"fmt"
)

type Request struct {
	UserID string `json:"user_id"`
	Order  int
}

//print a request
func Print(v Request) {

	buf, err := json.Marshal(v)

	if err != nil {
		return
	}
	fmt.Println(helper.Label, buf)

}
"#;
    fs::write(root.join(".golangci.yml"), cfg).unwrap();
    fs::write(root.join("print.go"), source).unwrap();
    let audit = gurf(root, &["config", "audit"]);
    assert!(audit.status.success(), "{audit:?}");
    let result = gurf(root, &["run", "--strict-config"]);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let mut rows: Vec<_> = data["Issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["FromLinter"].as_str().unwrap(),
                i["Pos"]["Line"].as_u64().unwrap(),
                i["Pos"]["Column"].as_u64().unwrap(),
                i["Text"].as_str().unwrap(),
            )
        })
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            (
                "gocritic",
                14,
                1,
                "commentFormatting: put a space between `//` and comment text"
            ),
            ("gofumpt", 5, 1, "File is not properly formatted"),
            ("goimports", 5, 1, "File is not properly formatted"),
            (
                "musttag",
                17,
                27,
                "the given struct should be annotated with the `json` tag"
            ),
            (
                "tagliatelle",
                10,
                16,
                "json(camel): got 'user_id' want 'userId'"
            ),
        ]
    );
    assert_eq!(fs::read_to_string(root.join("print.go")).unwrap(), source);
    assert_eq!(fs::read_to_string(root.join(".golangci.yml")).unwrap(), cfg);
}

#[test]
fn run_matches_module_boundaries_and_formatter_exclusions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("go.mod"), "module demo\n").unwrap();
    fs::write(
        root.join(".golangci.yml"),
        r#"version: "2"
linters:
  default: none
  exclusions:
    paths: [skip.go]
formatters:
  enable: [goimports]
  exclusions:
    paths: [also.go]
"#,
    )
    .unwrap();
    for folder in ["nested", "_hidden", "service"] {
        fs::create_dir(root.join(folder)).unwrap();
    }
    fs::write(root.join("nested/go.mod"), "module inner\n").unwrap();
    for path in [
        "skip.go",
        "also.go",
        "nested/x.go",
        "_hidden/x.go",
        "service/s.go",
    ] {
        fs::write(root.join(path), "package demo\nfunc x(){}\n").unwrap();
    }
    let result = gurf(root, &["run", "--json", "./..."]);
    let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data.as_array().unwrap().len(), 1, "{result:?}");
    assert_eq!(data[0]["file"], "service/s.go");
    let nested = gurf(root, &["run", "--json", "./nested/..."]);
    assert!(String::from_utf8_lossy(&nested.stdout).contains("nested/x.go"));
}

#[test]
fn external_config_reports_paths_relative_to_config_and_strict_options() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("ci")).unwrap();
    fs::create_dir(root.join("app")).unwrap();
    fs::write(root.join("app/p.go"), "package p\nfunc f(){}\n").unwrap();
    let cfg = "version: '2'\nlinters:\n  default: none\nformatters:\n  enable: [gofumpt]\n";
    fs::write(root.join("ci/lint.yml"), cfg).unwrap();
    let run = gurf(
        &root.join("app"),
        &["run", "-c", "../ci/lint.yml", "--json"],
    );
    assert!(
        String::from_utf8_lossy(&run.stdout).contains("../app/p.go"),
        "{run:?}"
    );
    fs::write(
        root.join("ci/lint.yml"),
        format!("{cfg}  settings:\n    gofumpt:\n      extra:\n        balance-calls: true\n"),
    )
    .unwrap();
    let strict = gurf(root, &["run", "--strict-config", "-c", "ci/lint.yml"]);
    assert_eq!(strict.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&strict.stderr).contains("balance-calls"));
}

#[test]
fn all_linters_keeps_formatters_opt_in_and_audits_unsupported_checks() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join(".golangci.yml"),"version: '2'\nlinters:\n  default: all\n  settings:\n    gocritic:\n      enable-all: true\nformatters:\n  enable: [goimports]\n").unwrap();
    let audit = gurf(tmp.path(), &["config", "audit"]);
    let enabled = String::from_utf8(audit.stdout).unwrap();
    assert!(enabled.contains("goimports"));
    assert!(
        !enabled.contains("gofmt") && !enabled.contains("gofumpt"),
        "{enabled}"
    );
    assert!(String::from_utf8_lossy(&audit.stderr).contains("gocritic.enable-all"));
}

#[test]
fn misspell_runtime_normalizes_case_without_relaxing_config_verify() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join(".golangci.yml");
    let config = "version: '2'\nlinters:\n  default: none\n  enable: [misspell]\n  settings:\n    misspell:\n      locale: us\n      mode: RESTRICTED\n";
    fs::write(&path, config).unwrap();
    fs::write(
        dir.join("file.go"),
        "package demo\n// Colour\nconst Label = \"Colour\"\n",
    )
    .unwrap();
    assert!(!gurf(dir, &["config", "verify"]).status.success());
    let result = gurf(dir, &["run", "--json", "--strict-config", "./..."]);
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(data.as_array().unwrap().len(), 1);
    assert_eq!(data[0]["line"], 2);
    assert_eq!(data[0]["code"], "MISSPELL");
    assert_eq!(fs::read_to_string(path).unwrap(), config);
}

#[test]
fn query_diagnostics_keep_one_occurrence_per_call_before_line_filtering() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join(".golangci.yml"),"version: '2'\nlinters:\n  default: none\n  enable: [gosec]\n  settings:\n    gosec:\n      includes: [G201, G202]\n").unwrap();
    fs::write(
        dir.join("file.go"),
        r#"package sample
import ("database/sql"; "fmt")
func f(db *sql.DB, field string) {
 query := fmt.Sprintf("SELECT %s FROM catalog",field)
 db.Query(query)
 db.Query(query)
 db.Query("SELECT label FROM catalog WHERE name = ?",field)
}"#,
    )
    .unwrap();
    for (flag, count) in [("--uniq-by-line=false", 2), ("--uniq-by-line=true", 1)] {
        let result = gurf(
            dir,
            &[
                "run",
                "--strict-config",
                "--output.json.path=stdout",
                flag,
                "./...",
            ],
        );
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        let issues = data["Issues"].as_array().unwrap();
        assert_eq!(issues.len(), count);
        assert!(
            issues
                .iter()
                .all(|i| i["Text"] == "G201: SQL string formatting" && i["Pos"]["Line"] == 4)
        );
    }
}

#[test]
fn gosec_warns_on_unimplemented_rules_and_keeps_linter_severity() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let config = dir.join(".golangci.yml");
    let base = "version: '2'\nlinters:\n  default: none\n  enable: [gosec]\n";
    fs::write(&config, base).unwrap();
    fs::write(
        dir.join("file.go"),
        "package demo\nfunc work() error {return nil}\nfunc Run(){ work() }\n",
    )
    .unwrap();
    let strict = gurf(dir, &["run", "--strict-config", "./..."]);
    assert_eq!(strict.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&strict.stderr).contains("gosec"));
    fs::write(
        &config,
        format!("{base}  settings:\n    gosec:\n      includes: [G104]\n"),
    )
    .unwrap();
    let result = gurf(
        dir,
        &[
            "run",
            "--strict-config",
            "--output.json.path=stdout",
            "./...",
        ],
    );
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let issues = data["Issues"].as_array().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0]["Severity"], "low");
    assert_eq!(issues[0]["Text"], "G104: Errors unhandled");
}
