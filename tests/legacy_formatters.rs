use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn gurf(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gurf"))
        .current_dir(root)
        .env("PATH", "")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn v1_formatter_settings_change_diagnostics_without_rewriting_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let path = root.join(".golangci.yml");
    let file = root.join("demo.go");
    for (formatter, setting, src, expected) in [
        (
            "gofmt",
            "simplify: false",
            "package p\n\nvar x = []struct{ N int }{struct{ N int }{1}}\n",
            "FMT001",
        ),
        (
            "goimports",
            "local-prefixes: example.org/one,b.io/team/",
            "package p\n\nimport (\n\t_ \"a.io/a\"\n\t_ \"b.io/team\"\n)\n",
            "GOIMPORTS",
        ),
        (
            "gofumpt",
            "extra-rules: true",
            "package p\n\nfunc f(a int, b int) {}\n",
            "GOFUMPT",
        ),
        (
            "gofumpt",
            "module-path: mylib/core",
            "package p\n\nimport (\n\t\"fmt\"\n\t\"mylib/log\"\n)\n\nfunc f() { fmt.Print(log.Name) }\n",
            "GOFUMPT",
        ),
    ] {
        fs::write(&file, src).unwrap();
        for configured in [false, true] {
            let mut cfg = format!("linters:\n  disable-all: true\n  enable: [{formatter}]\n");
            if configured {
                cfg.push_str(&format!(
                    "linters-settings:\n  {formatter}:\n    {setting}\n"
                ));
            }
            fs::write(&path, &cfg).unwrap();
            let audit = gurf(root, &["config", "audit"]);
            assert!(audit.status.success(), "{cfg}\n{audit:?}");
            let out = gurf(root, &["run", "--strict-config", "--json"]);
            let finding = configured != (formatter == "gofmt");
            assert_eq!(
                out.status.code(),
                Some(i32::from(finding)),
                "{cfg}\n{out:?}"
            );
            if finding {
                let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(rows.len(), 1, "{out:?}");
                assert_eq!(rows[0]["code"], expected);
            }
            assert_eq!(fs::read_to_string(&file).unwrap(), src);
            assert_eq!(fs::read_to_string(&path).unwrap(), cfg);
        }
    }
}

#[test]
fn unsupported_v1_rewrite_rules_still_fail_strict_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join(".golangci.yml"),
        r#"linters:
  disable-all: true
  enable: [gofmt]
linters-settings:
  gofmt:
    rewrite-rules:
      - pattern: 'interface{}'
        replacement: any
"#,
    )
    .unwrap();
    for (args, status) in [(["config", "audit"], 1), (["run", "--strict-config"], 2)] {
        let out = gurf(root, &args);
        assert_eq!(out.status.code(), Some(status), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("formatters.settings.gofmt.rewrite-rules"),
            "{out:?}"
        );
    }
}
