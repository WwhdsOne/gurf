//! Compare offline config validation, strict fixtures and optional module scans.
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const GURF: &str = "../target/release/gurf";
const CHECKS: [&str; 5] = ["gocritic", "musttag", "tagliatelle", "goimports", "gofumpt"];
const FOUR: [&str; 4] = ["revive", "staticcheck", "errcheck", "govet"];
const PAIR: [&str; 2] = ["unused", "ineffassign"];
const COMPLEXITY: [&str; 2] = ["cyclop", "nakedret"];
const MODULES: [&str; 8] = [
    "gin",
    "gorm",
    "fiber",
    "go-zero",
    "go-zero/tools/goctl",
    "gin-vue-admin/server",
    "go-admin",
    "go-zero-looklook",
];
const FIXTURES: &[(&str, bool, &str)] = &[
    (
        "valid.yml",
        true,
        r#"version: "2"
linters:
  default: standard
  settings:
    errcheck:
      check-blank: true
      check-type-assertions: true
      disable-default-exclusions: false
      exclude-functions: [os.Remove]
formatters:
  enable: [gofmt, goimports]
"#,
    ),
    (
        "valid.json",
        true,
        r#"{"version":"2","linters":{"default":"none","enable":["govet","staticcheck"]},"issues":{"uniq-by-line":false}}"#,
    ),
    (
        "valid.toml",
        true,
        r#"version = "2"
[run]
timeout = "2m"
tests = false
[formatters]
enable = ["gofumpt"]
"#,
    ),
    (
        "unknown-key.yml",
        false,
        "version: \"2\"\nlinters:\n  enabel: [govet]\n",
    ),
    (
        "wrong-type.json",
        false,
        r#"{"version":"2","linters":{"settings":{"errcheck":{"check-blank":"sometimes"}}}}"#,
    ),
    (
        "invalid-formatter.toml",
        false,
        "version = \"2\"\n[formatters]\nenable = [\"not-a-formatter\"]\n",
    ),
];

fn repositories() -> PathBuf {
    std::env::var_os("GURF_BENCH_REPOS").map_or_else(|| PathBuf::from("repos"), PathBuf::from)
}

fn verify(tool: &str, path: &Path) -> io::Result<bool> {
    let mut cmd = Command::new(tool);
    if tool == GURF {
        cmd.env("PATH", "");
    }
    let result = cmd.args(["config", "verify", "-c"]).arg(path).output()?;
    if result.status.code().is_none() {
        return Err(io::Error::other(format!(
            "{tool} terminated while reading {}",
            path.display()
        )));
    }
    Ok(result.status.success())
}

// Validate rule selection separately. A valid selector does not imply a native check.
fn verify_gosec(dir: &Path) -> io::Result<()> {
    let schema: serde_json::Value = serde_json::from_str(include_str!("../../../schemas/v2.json"))?;
    let rules = schema["definitions"]["gosec-rules"]["enum"]
        .as_array()
        .unwrap();
    assert!(!rules.is_empty());
    let path = dir.join("gosec.yml");
    let mut matched = 0;
    for selector in ["includes", "excludes"] {
        for rule in rules.iter().map(|id| id.as_str().unwrap()).chain(["G999"]) {
            fs::write(
                &path,
                format!(
                    "version: '2'\nlinters:\n  default: none\n  enable: [gosec]\n  settings:\n    gosec:\n      {selector}: [{rule}]\n"
                ),
            )?;
            let upstream = verify("golangci-lint", &path)?;
            let native = verify(GURF, &path)?;
            if upstream != native || upstream != (rule != "G999") {
                return Err(io::Error::other(format!(
                    "gosec.{selector} {rule} config verify: golangci-lint={upstream}, gurf={native}"
                )));
            }
            matched += 1;
        }
    }
    println!(
        "gosec config verify {matched}/{matched} matched ({} IDs and one invalid ID, includes and excludes)",
        rules.len()
    );
    Ok(())
}

// Match each occurrence by linter, filename, line, byte column, message and severity.
type Key = (String, PathBuf, u64, u64, String, String);

struct Run {
    rows: BTreeMap<Key, usize>,
    elapsed: Duration,
}

fn normalize(file: &Path, dir: &Path, config: &Path) -> io::Result<PathBuf> {
    // The upstream tool reports paths relative to the configuration. Older
    // Gurf builds report them relative to the working directory instead.
    for base in [config.parent().unwrap(), dir] {
        if let Ok(path) = base.join(file).canonicalize()
            && let Ok(relative) = path.strip_prefix(dir)
        {
            return Ok(relative.into());
        }
    }
    Err(io::Error::other(format!(
        "unresolved path {} under {}",
        file.display(),
        dir.display()
    )))
}

fn checked_issues(json: &serde_json::Value, success: bool) -> io::Result<&[serde_json::Value]> {
    let error = &json["Report"]["Error"];
    if !error.is_null() && error != "" {
        return Err(io::Error::other(format!("Report.Error: {error}")));
    }
    let issues = json["Issues"]
        .as_array()
        .ok_or_else(|| io::Error::other("missing Issues array"))?;
    if success != issues.is_empty() {
        return Err(io::Error::other("exit status disagrees with issue count"));
    }
    Ok(issues)
}

fn diagnostics(
    native: bool,
    dir: &Path,
    config: &Path,
    strict: bool,
    work: &Path,
) -> io::Result<Run> {
    let tool = if native { GURF } else { "golangci-lint" };
    let mut cmd = if native {
        let mut c = Command::new(Path::new(GURF).canonicalize()?);
        c.env("PATH", "").args(["run", "--strict-config"]);
        c
    } else {
        let mut c = Command::new(tool);
        c.env("GOPROXY", "off")
            .env("GOTOOLCHAIN", "local")
            .env("GOMAXPROCS", "5")
            .args(["run", "--modules-download-mode=readonly"]);
        c
    };
    if !strict {
        cmd.arg("--output.json.path=stdout");
    }
    cmd.env("CGO_ENABLED", "0")
        .env("GOWORK", work)
        .current_dir(dir)
        .arg("-c")
        .arg(config)
        .args([
            "--concurrency=5",
            "--max-same-issues=0",
            "--max-issues-per-linter=0",
            "--uniq-by-line=false",
            "--show-stats=false",
            "./...",
        ]);
    let start = Instant::now();
    let result = cmd.output()?;
    let elapsed = start.elapsed();
    if !matches!(result.status.code(), Some(0 | 1)) {
        return Err(io::Error::other(format!(
            "{tool} in {} ({}): {}",
            dir.display(),
            result.status,
            String::from_utf8_lossy(&result.stderr)
        )));
    }
    let json: serde_json::Value = serde_json::from_slice(&result.stdout).map_err(|e| {
        io::Error::other(format!(
            "{tool} in {}: {e}; {}",
            dir.display(),
            String::from_utf8_lossy(&result.stderr)
        ))
    })?;
    let issues = checked_issues(&json, result.status.success())
        .map_err(|e| io::Error::other(format!("{tool} in {}: {e}", dir.display())))?;
    let mut rows = BTreeMap::new();
    for i in issues {
        let p = &i["Pos"];
        let mut key: Key = serde_json::from_value(serde_json::json!([
            i["FromLinter"],
            p["Filename"],
            p["Line"],
            p["Column"],
            i["Text"],
            i["Severity"]
                .as_str()
                .ok_or_else(|| io::Error::other("missing severity"))?
        ]))?;
        if !strict {
            key.1 = normalize(&key.1, dir, config)?;
        }
        *rows.entry(key).or_default() += 1;
    }
    Ok(Run { rows, elapsed })
}

fn fixture(name: &str, expected: usize) -> io::Result<()> {
    fixture_in(name, expected, "off", ".golangci.yml")
}

// Keep the word-list discrepancy visible alongside the exact-match fixtures.
fn compare_literal_words() -> io::Result<()> {
    let dir = Path::new("fixtures/literalwords").canonicalize()?;
    for config in [".golangci.yml", "short.yml"] {
        let run = |native| diagnostics(native, &dir, &dir.join(config), true, Path::new("off"));
        let reference = run(false)?;
        let actual = run(true)?;
        let counts = Counts::compare("gosec", &reference, &actual);
        assert!(reference.rows.is_empty());
        assert!(actual.rows.values().sum::<usize>() <= 1);
        assert!(
            actual
                .rows
                .keys()
                .all(|k| k.0 == "gosec" && k.4.starts_with("G101:"))
        );
        println!(
            "fixtures/literalwords ({config}) gosec G101: reference {}, native {}, missing {}, added {}",
            counts.reference,
            counts.native,
            counts.reference - counts.matched,
            counts.native - counts.matched
        );
    }
    Ok(())
}

fn fixture_in(name: &str, expected: usize, workspace: &str, config: &str) -> io::Result<()> {
    let dir = Path::new("fixtures").join(name).canonicalize()?;
    let work = if workspace == "off" {
        PathBuf::from(workspace)
    } else {
        dir.join(workspace).canonicalize()?
    };
    let label = match (workspace, config) {
        ("off", ".golangci.yml") => name.to_owned(),
        ("off", _) => format!("{name} ({config})"),
        _ => format!("{name} ({workspace})"),
    };
    let cfg = dir.join(config);
    let reference = diagnostics(false, &dir, &cfg, true, &work)?.rows;
    let actual = diagnostics(true, &dir, &cfg, true, &work)?.rows;
    assert_eq!(
        reference.values().sum::<usize>(),
        expected,
        "{label} fixture size"
    );
    if name == "expanded" {
        assert!(
            CHECKS
                .iter()
                .all(|check| reference.keys().any(|key| key.0 == *check))
        );
    }
    assert_eq!(reference, actual, "{label} fixture mismatch");
    println!("fixtures/{label} {expected}/{expected} matched including severity and text");
    Ok(())
}

#[derive(Default, Clone, Copy)]
struct Counts {
    reference: usize,
    native: usize,
    matched: usize,
}

impl Counts {
    fn compare(check: &str, reference: &Run, native: &Run) -> Self {
        let mut counts = Self::default();
        for (key, &n) in &reference.rows {
            if key.0 == check {
                counts.reference += n;
                counts.matched += n.min(native.rows.get(key).copied().unwrap_or(0));
            }
        }
        counts.native = native
            .rows
            .iter()
            .filter(|(key, _)| key.0 == check)
            .map(|(_, n)| n)
            .sum();
        counts
    }

    fn line(self, label: &str) -> String {
        format!(
            "{label:<21} {:>8} {:>6} {:>6} {:>7} {:>6}",
            self.reference,
            self.native,
            self.matched,
            self.reference - self.matched,
            self.native - self.matched
        )
    }

    fn add(&mut self, c: Self) {
        self.reference += c.reference;
        self.native += c.native;
        self.matched += c.matched;
    }
}

fn compare_modules(path: &str, checks: &[&str], diff: bool) -> io::Result<()> {
    println!("\n{path}");
    let config = Path::new(path).canonicalize()?;
    let mut totals = BTreeMap::<String, Counts>::new();
    let mut all = Counts::default();
    let mut times = [Duration::ZERO; 2];
    println!(
        "{:<21} {:>8} {:>6} {:>6} {:>7} {:>6} {:>8} {:>8}",
        "module/check", "golangci", "gurf", "exact", "missing", "added", "go-ms", "gurf-ms"
    );
    for module in MODULES {
        let dir = repositories().join(module).canonicalize()?;
        fs::metadata(dir.join("go.mod"))?;
        let reference = diagnostics(false, &dir, &config, false, Path::new("off"))?;
        let native = diagnostics(true, &dir, &config, false, Path::new("off"))?;
        if diff {
            for (sign, left, right) in [("-", &reference, &native), ("+", &native, &reference)] {
                for (key, &count) in &left.rows {
                    let matched = right.rows.get(key).copied().unwrap_or(0);
                    for _ in matched..count {
                        println!("{sign}\t{module}\t{}", serde_json::to_string(key)?);
                    }
                }
            }
        }
        let mut subtotal = Counts::default();
        let names = reference
            .rows
            .keys()
            .chain(native.rows.keys())
            .map(|key| key.0.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        for name in names {
            if !checks.contains(&name) {
                return Err(io::Error::other(format!(
                    "{module}: unexpected check {name}"
                )));
            }
            let counts = Counts::compare(name, &reference, &native);
            totals.entry(name.into()).or_default().add(counts);
            subtotal.add(counts);
        }
        all.add(subtotal);
        times[0] += reference.elapsed;
        times[1] += native.elapsed;
        println!(
            "{} {:>8} {:>8}",
            subtotal.line(module),
            reference.elapsed.as_millis(),
            native.elapsed.as_millis()
        );
    }
    if totals.len() != checks.len() {
        return Err(io::Error::other("expected checker absent from all modules"));
    }
    for (name, total) in totals {
        println!("{}", total.line(&name));
    }
    println!(
        "{} {:>8} {:>8}",
        all.line("total"),
        times[0].as_millis(),
        times[1].as_millis()
    );
    if all.reference != all.matched || all.native != all.matched {
        return Err(io::Error::other(
            "diagnostic mismatch, use --diff for details",
        ));
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut source = None;
    let example = [&CHECKS[..], &FOUR, &PAIR].concat();
    let full = [
        &example[..],
        &COMPLEXITY,
        &["whitespace", "gocyclo", "dogsled", "goconst"],
    ]
    .concat();
    let next = [
        "bodyclose",
        "gosec",
        "misspell",
        "unparam",
        "prealloc",
        "unconvert",
    ];
    let extended = [&full[..], &next].concat();
    let eight = [
        "gocognit",
        "funlen",
        "nestif",
        "dupl",
        "nolintlint",
        "errorlint",
        "exhaustive",
        "interfacebloat",
    ];
    let combined = [&extended[..], &eight].concat();
    let types = [
        "bodyclose",
        "errcheck",
        "errorlint",
        "exhaustive",
        "prealloc",
        "unconvert",
        "unparam",
        "unused",
    ];
    let suites = [
        ("--types", "../testdata/types.yml", &types[..]),
        ("--expanded", "fixtures/expanded/.golangci.yml", &CHECKS[..]),
        ("--four", "fixtures/four.yml", &FOUR),
        ("--pair", "fixtures/standard-pair.yml", &PAIR),
        ("--complexity", "fixtures/complexity.yml", &COMPLEXITY),
        ("--example", "../testdata/example.yml", &example),
        ("--full", "../testdata/full.yml", &full),
        ("--next", "fixtures/next.yml", &next),
        ("--extended", "../testdata/extended.yml", &extended),
        ("--eight", "fixtures/eight.yml", &eight),
        ("--combined", "../testdata/combined.yml", &combined),
    ];
    let mut selected = Vec::new();
    let mut diff = false;
    for arg in std::env::args_os().skip(1) {
        if let Some(&(_, path, checks)) = suites.iter().find(|(flag, _, _)| arg == *flag) {
            selected.push((path, checks));
        } else if arg == "--diff" {
            diff = true;
        } else if arg.to_string_lossy().starts_with('-') || source.replace(arg).is_some() {
            return Err(io::Error::other(
                "usage: config-parity [--expanded] [--four] [--pair] [--complexity] [--example] [--full] [--next] [--extended] [--eight] [--combined] [--types] [--diff] [golangci-lint-source]",
            ));
        }
    }
    std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"))?;
    let tmp = tempfile::tempdir()?;
    let mut cases: Vec<_> = ["gin", "gorm", "fiber", "recipes"]
        .map(|repo| (repositories().join(repo).join(".golangci.yml"), true))
        .into();
    cases.push(("../testdata/example.yml".into(), true));
    for &(name, expected, text) in FIXTURES {
        let path = tmp.path().join(name);
        fs::write(&path, text)?;
        cases.push((path, expected));
    }
    let mut matched = 0;
    for (path, expected) in &cases {
        fs::metadata(path)?;
        let reference = verify("golangci-lint", path)?;
        let native = verify(GURF, path)?;
        let name = path.strip_prefix(tmp.path()).unwrap_or(path);
        let ok = reference == native && reference == *expected;
        matched += usize::from(ok);
        if selected.is_empty() || !ok {
            println!(
                "{} {} golangci-lint={reference} gurf={native} expected={expected}",
                if ok { "PASS" } else { "FAIL" },
                name.display()
            );
        }
    }
    println!("config verify {matched}/{} matched", cases.len());
    if matched != cases.len() {
        return Err(io::Error::other("configuration verification mismatch"));
    }
    fixture("config", 3)?;
    fixture("expanded", 5)?;
    fixture("vet", 10)?;
    fixture("revive", 11)?;
    fixture("errcheck", 8)?;
    fixture("staticcheck", 5)?;
    fixture("unused", 8)?;
    fixture("ineffassign", 5)?;
    fixture("options", 9)?;
    fixture("cyclop", 3)?;
    fixture("nakedret", 4)?;
    fixture("whitespace", 5)?;
    fixture("dogsled", 2)?;
    fixture("gocyclo", 2)?;
    fixture("goconst", 7)?;
    fixture("bodyclose", 3)?;
    fixture("prealloc", 3)?;
    fixture("unparam", 5)?;
    fixture("unconvert", 7)?;
    fixture("misspell", 7)?;
    fixture("gosec", 11)?;
    fixture("gocognit", 2)?;
    fixture("funlen", 2)?;
    fixture("nestif", 2)?;
    fixture("dupl", 2)?;
    fixture("nolintlint", 10)?;
    fixture("errorlint", 5)?;
    fixture("exhaustive", 3)?;
    fixture("interfacebloat", 2)?;
    fixture("genericenum", 11)?;
    fixture("crossgeneric", 15)?;
    fixture("modresolve", 3)?;
    fixture_in("modresolve", 4, "dev.work", ".golangci.yml")?;
    fixture("buildtags", 2)?;
    fixture_in("buildtags", 2, "off", "default.yml")?;
    fixture("apipolicy", 25)?;
    fixture_in("apipolicy", 3, "off", "filter.yml")?;
    fixture("legacyloop", 1)?;
    fixture("genericfunc", 21)?;
    fixture("enumexpr", 7)?;
    fixture("transitive", 3)?;
    fixture("flowpolicy", 24)?;
    fixture_in("flowpolicy", 11, "off", "filter.yml")?;
    fixture("deeptypes", 10)?;
    fixture("bigconst", 4)?;
    fixture("indirect", 23)?;
    fixture("valuepolicy", 35)?;
    fixture_in("valuepolicy", 12, "off", "filter.yml")?;
    fixture("marshalpolicy", 7)?;
    fixture_in("marshalpolicy", 4, "off", "custom.yml")?;
    fixture("precision", 2)?;
    fixture("widetypes", 10)?;
    fixture("deepcalls", 8)?;
    fixture("configpolicy", 38)?;
    fixture_in("configpolicy", 27, "off", "filter.yml")?;
    fixture("nestedargs", 3)?;
    fixture("deepsignature", 4)?;
    fixture("constexpr", 4)?;
    fixture("callpolicy", 38)?;
    fixture_in("callpolicy", 33, "off", "filter.yml")?;
    fixture("inputpolicy", 16)?;
    fixture("archivepolicy", 11)?;
    fixture("walkpolicy", 3)?;
    fixture("httppolicy", 4)?;
    fixture("ssajoins", 17)?;
    fixture("deepoperands", 2)?;
    fixture("extremeexpr", 2)?;
    fixture("literalpolicy", 6)?;
    fixture_in("literalpolicy", 8, "off", "custom.yml")?;
    fixture("logpolicy", 16)?;
    fixture("ssaalias", 8)?;
    fixture("ssacalls", 4)?;
    fixture("argumentpolicy", 10)?;
    fixture("formatpolicy", 14)?;
    fixture_in("formatpolicy", 10, "off", "high.yml")?;
    fixture("literalentropy", 14)?;
    fixture_in("literalentropy", 15, "off", "short.yml")?;
    compare_literal_words()?;
    for (path, checks) in selected {
        compare_modules(path, checks, diff)?;
    }
    if let Some(source) = source {
        verify_gosec(tmp.path())?;
        let src = Path::new(&source);
        let mut accepted = 0;
        let mut total = 0;
        for section in ["pkg/golinters", "pkg/commands/internal/migrate/testdata"] {
            for item in walkdir::WalkDir::new(src.join(section)) {
                let entry = item?;
                let name = entry.file_name().to_string_lossy();
                if !entry.file_type().is_file()
                    || !(if section == "pkg/golinters" {
                        name.ends_with(".yml")
                    } else {
                        name.contains(".golden.")
                    })
                {
                    continue;
                }
                let path = entry.path();
                let upstream = verify("golangci-lint", path)?;
                let native = verify(GURF, path)?;
                if upstream != native {
                    return Err(io::Error::other(format!(
                        "{}: golangci-lint={upstream} gurf={native}",
                        path.display()
                    )));
                }
                total += 1;
                accepted += usize::from(upstream);
            }
        }
        assert!(total > 0, "no upstream configurations found");
        println!(
            "Upstream fixtures: {total}/{total} matched, {accepted} accepted, {} rejected",
            total - accepted
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_failed_or_inconsistent_reports() {
        use serde_json::json;
        let clean = json!({"Issues":[]});
        let findings = json!({"Issues":[{}]});
        assert!(checked_issues(&clean, true).is_ok());
        assert!(checked_issues(&findings, false).is_ok());
        assert!(checked_issues(&clean, false).is_err());
        assert!(checked_issues(&findings, true).is_err());
        assert!(checked_issues(&json!({"Issues":null}), true).is_err());
        let failed = json!({"Issues":[], "Report":{"Error":"failed to load"}});
        assert!(checked_issues(&failed, true).is_err());
    }

    #[test]
    fn resolves_both_path_bases() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .canonicalize()
            .unwrap();
        let dir = root.join("config");
        let cfg = root.join("expanded/.golangci.yml");
        for path in ["../config/input.go", "./input.go"] {
            assert_eq!(
                normalize(Path::new(path), &dir, &cfg).unwrap(),
                Path::new("input.go")
            );
        }
        assert!(normalize(Path::new("print.go"), &dir, &cfg).is_err());
    }

    #[test]
    fn matches_duplicate_diagnostics_one_to_one() {
        let sample = |copies, message: &str| {
            let key = |text: &str| {
                (
                    "gocritic".into(),
                    "x.go".into(),
                    3,
                    4,
                    text.to_owned(),
                    String::new(),
                )
            };
            Run {
                rows: BTreeMap::from([(key("duplicate"), copies), (key(message), 1)]),
                elapsed: Duration::ZERO,
            }
        };
        let counts = Counts::compare("gocritic", &sample(2, "before"), &sample(1, "after"));
        assert_eq!((counts.reference, counts.native, counts.matched), (3, 2, 1));
    }
}
