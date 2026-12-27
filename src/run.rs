use crate::{
    File, Report,
    config::{Config, EXTRA, FORMATTERS, STANDARD},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
};

const HELP: &str = "gurf run [flags] [PATH ...]              Run Go linters
  gurf linters [flags]                  List enabled and disabled linters
  -c, --config FILE                     Read golangci-lint YAML, JSON or TOML
  --no-config                           Ignore discovered configuration
  --strict-config                       Stop on unimplemented settings
  --default standard|all|none|fast       Choose a starting set
  -E, --enable NAMES   -D, --disable NAMES   --enable-only NAMES
  --tests=false                         Skip _test.go files
  --build-tags TAGS                     Select Go files by comma-separated build tags
  --new-from-patch FILE [--whole-files] Only report changes in a unified diff
  --max-issues-per-linter N             Default 50, 0 for unlimited
  --max-same-issues N                   Default 3, 0 for unlimited
  --uniq-by-line=false                  Keep multiple issues on one line
  -j, --concurrency N   --fast-only   --issues-exit-code N
  --json   --stats   --output.json.path stdout|stderr
Names can be comma-separated. Use //nolint:name for intentional exceptions.";

pub fn execute(cmd: &str, mut args: Vec<std::ffi::OsString>) -> ExitCode {
    if args
        .iter()
        .take_while(|v| *v != "--")
        .any(|v| v == "--help" || v == "-h")
    {
        if cmd == "config" {
            println!("gurf config verify|path|audit [-c FILE]");
        } else {
            println!("{HELP}");
        }
        return ExitCode::SUCCESS;
    }
    if cmd == "config" {
        let action = args.first().and_then(|s| s.to_str()).unwrap_or("");
        if matches!(action, "path" | "verify") {
            let result = crate::config::locate(&args[1..]).and_then(|p| {
                if action == "path" {
                    if !p.is_file() {
                        return Err(format!("{}: file not found", p.display()));
                    }
                    println!("{}", p.display());
                } else {
                    crate::schema::read(&p, false).map_err(|e| format!("{}: {e}", p.display()))?;
                }
                Ok(())
            });
            return match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("gurf: {e}");
                    ExitCode::from(3)
                }
            };
        }
        if action != "audit" {
            eprintln!("use gurf config verify|path|audit [-c FILE]");
            return ExitCode::from(2);
        }
        args.remove(0);
    }
    let cfg = match Config::parse(args.into_iter(), cmd == "run") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("gurf: {e}");
            return ExitCode::from(2);
        }
    };
    if !cfg.warnings.is_empty() {
        eprintln!(
            "gurf: configuration includes settings without a native equivalent:\n  {}",
            cfg.warnings.join("\n  ")
        );
        if cfg.strict {
            return ExitCode::from(2);
        }
    }
    if cmd == "config" {
        println!(
            "Enabled in Gurf: {}",
            cfg.enabled.iter().cloned().collect::<Vec<_>>().join(", ")
        );
        return ExitCode::from(u8::from(!cfg.warnings.is_empty()));
    }
    if cmd == "linters" {
        for (enabled, label) in [(true, "Enabled"), (false, "Disabled")] {
            println!("{label} linters");
            for name in STANDARD.iter().chain(EXTRA).chain(FORMATTERS) {
                if cfg.enabled.contains(*name) == enabled {
                    println!("  {name}")
                }
            }
        }
        return ExitCode::SUCCESS;
    }
    if cfg.enabled.is_empty() && !cfg.warnings.is_empty() {
        eprintln!("gurf: no runnable linters left in this configuration");
        return ExitCode::from(2);
    }
    let mut report = Report {
        json: cfg.json.then(Vec::new),
        ..Default::default()
    };
    let mut groups: Vec<_> = crate::collect(cfg.roots.clone(), &mut report, true)
        .into_iter()
        .collect();
    for (_, paths) in &mut groups {
        paths.retain(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            if name.ends_with(".api") {
                return cfg.enabled.contains("gozero");
            }
            (cfg.tests || !name.ends_with("_test.go"))
                && !name.starts_with(['.', '_'])
                && (cfg.roots.contains(path) || cfg.target.filename(&name))
        });
    }
    groups.retain(|(_, paths)| !paths.is_empty());
    let cfg = &cfg;
    let workers = if cfg.workers == 0 {
        thread::available_parallelism()
            .map_or(1, usize::from)
            .min(8)
    } else {
        cfg.workers.min(64)
    };
    let mut visible = vec![];
    let mut totals = BTreeMap::<&str, usize>::new();
    let mut repeats = HashMap::<String, usize>::new();
    let mut lines = HashSet::new();
    // Apply limits after workers join so file order decides which issues are printed.
    thread::scope(|scope| {
        let jobs: Vec<_> = groups
            .chunks(groups.len().div_ceil(workers).max(1))
            .map(|chunk| {
                scope.spawn(move || {
                    cfg.target.init_worker();
                    let mut results = vec![];
                    let mut errors = vec![];
                    let mut scanned = 0;
                    for (dir, paths) in chunk {
                        scanned += analyze(cfg, dir, paths, &mut results, &mut errors);
                    }
                    (results, errors, scanned)
                })
            })
            .collect();
        for job in jobs {
            let (results, errors, scanned) = job.join().unwrap();
            report.files += scanned;
            report.errors.extend(errors);
            for issue in results {
                let Issue {
                    path,
                    line,
                    linter,
                    ref message,
                    ..
                } = issue;
                if cfg
                    .patch
                    .as_ref()
                    .is_some_and(|p| !p.matches(path, line, cfg.whole))
                {
                    continue;
                }
                if cfg.unique && !lines.insert((path, line)) {
                    continue;
                }
                let count = totals.entry(linter).or_default();
                if cfg.max_per > 0 && *count >= cfg.max_per {
                    continue;
                }
                let same = repeats
                    .entry(crate::reporting::issue_text(linter, &issue.code, message))
                    .or_default();
                if cfg.max_same > 0 && *same >= cfg.max_same {
                    continue;
                }
                *same += 1;
                *count += 1;
                visible.push(issue);
            }
        }
    });
    for err in &report.errors {
        eprintln!("{err}")
    }
    cfg.reporting.sort(&mut visible);
    if cfg.json || !cfg.reporting.print_json(&visible) {
        for issue in &visible {
            let shown = cfg.reporting.issue_path(issue);
            report.record(
                &shown,
                issue.line,
                issue.column,
                &issue.code,
                &issue.message,
            );
        }
        if let Some(data) = report.json {
            println!("{}", serde_json::Value::Array(data))
        } else {
            print!("{}", report.text)
        }
    }
    if cfg.stats {
        eprintln!(
            "{} files, {} issues, {} errors",
            report.files,
            totals.values().sum::<usize>(),
            report.errors.len()
        );
        for (linter, n) in totals {
            if n > 0 {
                eprintln!("{linter}\t{n}")
            }
        }
    }
    if !report.errors.is_empty() {
        ExitCode::from(2)
    } else if visible.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(cfg.exit_code)
    }
}

pub(crate) struct Issue<'a> {
    pub(crate) path: &'a Path,
    pub(crate) line: usize,
    pub(crate) column: usize,
    pub(crate) linter: &'static str,
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) expected_nolint: Option<String>,
    pub(crate) source: String,
    pub(crate) relative: String,
}

fn relative_path(path: &Path, base: &Path) -> String {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    for (parents, dir) in base.ancestors().enumerate() {
        if let Ok(rest) = full.strip_prefix(dir) {
            return format!(
                "{}{}",
                "../".repeat(parents),
                rest.to_string_lossy().replace('\\', "/")
            );
        }
    }
    full.to_string_lossy().into_owned()
}

fn analyze<'a>(
    cfg: &Config,
    dir: &Path,
    paths: &'a BTreeSet<PathBuf>,
    issues: &mut Vec<Issue<'a>>,
    errors: &mut Vec<String>,
) -> usize {
    let enabled = |name: &str| cfg.enabled.contains(name);
    let mut inputs = vec![];
    for path in paths {
        let src = match fs::read_to_string(path) {
            Ok(src) => src,
            Err(e) => {
                errors.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        if path.extension().is_some_and(|ext| ext == "go") && !cfg.roots.contains(path) {
            match cfg.target.source(&src) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    errors.push(format!("{}: {e}", path.display()));
                    continue;
                }
            }
        }
        inputs.push((path.as_path(), src));
    }
    let mut files = vec![];
    let mut sources = vec![];
    let mut findings = vec![];
    for (path, src) in &inputs {
        match File::parse(src) {
            Ok(f) => {
                let mut out = Vec::new();
                if path.extension().is_some_and(|e| e == "go") {
                    if let Err(e) = crate::formatters::check(&f, cfg, &mut out) {
                        errors.push(format!("{}: {e}", path.display()));
                        continue;
                    }
                    sources.push(rasp_go::Source {
                        name: path.file_name().unwrap().to_str().unwrap_or("unknown.go"),
                        text: src,
                    });
                }
                files.push((*path, f));
                findings.push(out);
            }
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    let mut vets = if enabled("govet") && !sources.is_empty() {
        rasp_go::vet(&sources)
    } else {
        vec![]
    };
    let settings = &cfg.raw["linters"]["settings"];
    if enabled("dupl") || enabled("funlen") {
        let mut asts = Vec::with_capacity(files.len());
        for ((path, file), out) in files.iter().zip(&mut findings) {
            let mut ast = None;
            if path.extension().is_some_and(|e| e == "go") {
                // gosyn reports character offsets, so keep one character for a leading BOM.
                let clean = file.src.strip_prefix('\u{feff}').map(|s| format!(" {s}"));
                match gosyn::parse_source(clean.as_deref().unwrap_or(file.src)) {
                    Ok(tree) => {
                        if enabled("funlen") {
                            crate::funlen::check(file, out, &settings["funlen"], &tree);
                        }
                        ast = Some(tree);
                    }
                    Err(e) => errors.push(format!("{}: {e}", path.display())),
                }
            }
            asts.push(ast);
        }
        if enabled("dupl") {
            crate::dupl::check_package(&files, &mut findings, &settings["dupl"], &asts);
        }
    }
    if enabled("errorlint") {
        crate::errorlint::check_package(&files, &mut findings, &settings["errorlint"]);
    }
    if enabled("exhaustive") {
        crate::exhaustive::check_package(&files, &mut findings, &settings["exhaustive"]);
    }
    if enabled("unused")
        && cfg.roots.iter().any(|r| r.ends_with("...") || r.is_dir())
        && files.len() == inputs.len()
    {
        for (index, f) in crate::unused::check_with_settings(&files, &settings["unused"]) {
            findings[index].push(f)
        }
    }
    if enabled("cyclop") || enabled("nakedret") {
        crate::complexity::check_package(
            &files,
            &mut findings,
            enabled("cyclop").then_some(&settings["cyclop"]),
            enabled("nakedret").then_some(&settings["nakedret"]),
        );
    }
    if enabled("govet") && cfg.settings.allows("VET.inline") {
        crate::inline::check_package(dir, &files, &mut findings);
    }
    if enabled("revive") {
        crate::revive::check_package(&files, &mut findings, &settings["revive"]);
    }
    if enabled("staticcheck") {
        crate::staticcheck::check_package(&files, &mut findings, &settings["staticcheck"]);
    }
    let unchecked = enabled("gosec") && crate::gosec::enabled(&settings["gosec"], "G104");
    if enabled("gosec")
        && crate::gosec::enabled(&settings["gosec"], "G601")
        && crate::go_build::module_minor(dir) < 22
    {
        for ((path, file), out) in files.iter().zip(&mut findings) {
            if path.extension().is_some_and(|e| e == "go") {
                crate::gosec::legacy_range(file, out, &settings["gosec"]);
            }
        }
    }
    if enabled("errcheck") || unchecked {
        crate::errcheck::check_package(
            &files,
            &mut findings,
            enabled("errcheck").then_some(&settings["errcheck"]),
            unchecked.then_some(&settings["gosec"]),
        );
    }
    let marshal = enabled("gosec") && crate::gosec::enabled(&settings["gosec"], "G117");
    if enabled("musttag") || marshal {
        crate::musttag::check_package(
            &files,
            &mut findings,
            enabled("musttag").then_some(&settings["musttag"]),
            marshal.then_some(&settings["gosec"]),
        );
    }
    if enabled("bodyclose") {
        crate::bodyclose::check_package(&files, &mut findings, &settings["bodyclose"]);
    }
    if enabled("prealloc") {
        crate::prealloc::check_package(&files, &mut findings, &settings["prealloc"]);
    }
    if enabled("unparam") {
        crate::unparam::check_package(&files, &mut findings, &settings["unparam"]);
    }
    let conversions = enabled("gosec") && crate::gosec::enabled(&settings["gosec"], "G115");
    if enabled("unconvert") || conversions {
        crate::unconvert::check_package(
            &files,
            &mut findings,
            enabled("unconvert").then_some(&settings["unconvert"]),
            conversions.then_some(&settings["gosec"]),
        );
    }
    if enabled("misspell") {
        crate::misspell::check_package(&files, &mut findings, &settings["misspell"]);
    }
    if enabled("goconst") {
        crate::goconst::check_package(&files, &mut findings, &settings["goconst"]);
    }
    for ((path, file), mut out) in files.into_iter().zip(findings) {
        let api = path.extension().is_some_and(|e| e == "api");
        if enabled("gozero") {
            crate::gozero::check(&file, api, &mut out)
        }
        if !api {
            if enabled("validator") {
                crate::lint::check(&file, &mut out)
            }
            if enabled("gorm") {
                crate::gorm::check(&file, &mut out)
            }
            if enabled("gin") || enabled("fiber") {
                crate::web::check(&file, &mut out)
            }
            if enabled("gocritic") {
                crate::gocritic::check(&file, &mut out, &settings["gocritic"])
            }
            if enabled("tagliatelle") {
                crate::tagliatelle::check_in_package(&file, &mut out, &settings["tagliatelle"], dir)
            }
            if enabled("govet") {
                crate::extra_vet::check(&file, &mut out);
                crate::composites::check(&file, path, &mut out);
            }
            if enabled("ineffassign") {
                crate::ineffassign::configured(&file, &mut out, &settings["ineffassign"])
            }
            if enabled("dogsled") {
                crate::complexity::dogsled(&file, &mut out, &settings["dogsled"])
            }
            if enabled("gocyclo") {
                crate::complexity::gocyclo(&file, &mut out, &settings["gocyclo"])
            }
            if enabled("gosec") {
                crate::gosec::check(&file, &mut out, &settings["gosec"]);
            }
            if enabled("gocognit") {
                crate::gocognit::check(&file, &mut out, &settings["gocognit"]);
            }
            if enabled("nestif") {
                crate::nestif::check(&file, &mut out, &settings["nestif"]);
            }
            if enabled("interfacebloat") {
                crate::interfacebloat::check(&file, &mut out, &settings["interfacebloat"]);
            }
            if enabled("whitespace") {
                crate::whitespace::check(&file, &mut out, &settings["whitespace"])
            }
        }
        let start = issues.len();
        let generated = !api && cfg.exclusions.generated(file.src);
        let relative = relative_path(path, &cfg.base);
        // Distinct duplicate blocks and SQL calls may point to the same source expression.
        let mut seen = HashSet::new();
        let mut push =
            |line: usize, column: usize, code: &str, message: &str, expected: Option<&str>| {
                let linter = family(code);
                if !enabled(linter) || !cfg.settings.allows(code) {
                    return None;
                }
                let source = file
                    .src
                    .lines()
                    .nth(line.saturating_sub(1))
                    .unwrap_or_default();
                let text = crate::reporting::issue_text(linter, code, message);
                // "run" applies the linters' generated-file policy to formatters too.
                if FORMATTERS.contains(&linter)
                    && cfg
                        .fmt_exclusions
                        .skip(&relative, linter, &text, source, false)
                {
                    return None;
                }
                if !cfg
                    .exclusions
                    .skip(&relative, linter, &text, source, generated)
                {
                    if let Some(group) = suppression(&file, line, linter) {
                        return Some((group, linter));
                    }
                    if linter != "dupl"
                        && !matches!(code, "G201" | "G202")
                        && !seen.insert((line, column, linter, text))
                    {
                        return None;
                    }
                    issues.push(Issue {
                        path,
                        line,
                        column,
                        linter,
                        code: code.to_owned(),
                        message: message.to_owned(),
                        source: source.to_owned(),
                        expected_nolint: expected.map(str::to_owned),
                        relative: relative.clone(),
                    })
                }
                None
            };
        let mut used = Vec::new();
        for f in out {
            used.extend(push(f.line, f.column, f.code, &f.message, None));
        }
        vets.retain(|v| {
            if dir.join(&v.file) != path {
                return true;
            }
            used.extend(push(
                v.line,
                v.column,
                &format!("VET.{}", v.analyzer),
                &v.message,
                None,
            ));
            false
        });
        if !api && enabled("nolintlint") {
            crate::nolintlint::check(
                &file,
                &cfg.enabled,
                &settings["nolintlint"],
                &used,
                |f, expected| {
                    push(f.line, f.column, f.code, &f.message, expected);
                },
            );
        }
        issues[start..]
            .sort_by(|a, b| (a.line, a.column, &a.code).cmp(&(b.line, b.column, &b.code)));
    }
    inputs.len()
}

fn family(code: &str) -> &'static str {
    match code {
        "FMT001" => "gofmt",
        "GOIMPORTS" => "goimports",
        "GOFUMPT" => "gofumpt",
        "GOCRITIC" => "gocritic",
        "MUSTTAG" => "musttag",
        "TAGLIATELLE" => "tagliatelle",
        "ERRCHECK" => "errcheck",
        "INEFFASSIGN" => "ineffassign",
        "CYCLOP" => "cyclop",
        "DOGSLED" => "dogsled",
        "GOCOGNIT" => "gocognit",
        "FUNLEN" => "funlen",
        "NESTIF" => "nestif",
        "DUPL" => "dupl",
        "NOLINTLINT" => "nolintlint",
        "ERRORLINT" => "errorlint",
        "EXHAUSTIVE" => "exhaustive",
        "INTERFACEBLOAT" => "interfacebloat",
        "BODYCLOSE" => "bodyclose",
        "PREALLOC" => "prealloc",
        "UNPARAM" => "unparam",
        "UNCONVERT" => "unconvert",
        code if crate::gosec::RULES.contains(&code) => "gosec",
        "MISSPELL" => "misspell",
        "GOCONST" => "goconst",
        "GOCYCLO" => "gocyclo",
        "WHITESPACE" => "whitespace",
        "NAKEDRET" => "nakedret",
        "UNUSED" => "unused",
        s if s.starts_with("VET.") => "govet",
        s if s.starts_with("STYLE") || s.starts_with("REVIVE.") => "revive",
        s if s.starts_with("GIN") => "gin",
        s if s.starts_with("GORM") => "gorm",
        s if s.starts_with("FIBER") => "fiber",
        s if s.starts_with("ZERO") => "gozero",
        s if s.starts_with('V') => "validator",
        _ => "staticcheck",
    }
}

fn if_end(file: &File<'_>, mut i: usize) -> Option<usize> {
    loop {
        let body = crate::ineffassign::control_body(file, i + 1, file.tokens.len())?;
        let close = file.pair(body)?;
        if file.text(close + 1) != "else" {
            return Some(close);
        }
        i = close + 2;
        match file.text(i) {
            "if" => continue,
            "{" => return file.pair(i),
            _ => return None,
        }
    }
}

fn suppression(file: &File<'_>, line: usize, linter: &str) -> Option<usize> {
    let applies = |rule: &&str| {
        rule.strip_prefix(':')
            .map_or(linter != "nolintlint", |names| {
                names
                    .split("//")
                    .next()
                    .unwrap()
                    .split(',')
                    .map(str::trim)
                    .any(|s| {
                        s.eq_ignore_ascii_case(linter)
                            || (linter != "nolintlint" && s.eq_ignore_ascii_case("all"))
                    })
            })
    };
    for (index, comment) in file.directives.iter().enumerate() {
        if comment.line > line {
            break;
        }
        // golangci-lint matches all directives inline but expands only
        // the first directive in a comment group to the next syntax node.
        if line <= comment.end {
            if comment.directives.iter().any(applies) {
                return Some(index);
            }
            continue;
        }
        if !applies(&comment.directives[0]) {
            continue;
        }
        let i = file.tokens.partition_point(|t| t.start < comment.start);
        if i > 0 && file.tokens[i - 1].line == comment.line {
            continue;
        }
        let Some(next) = file.tokens.get(i) else {
            continue;
        };
        if next.line != comment.end + 1 || file.column(comment.start) != file.column(next.start) {
            continue;
        }
        if next.line == line || next.text == "package" {
            return Some(index);
        }
        if next.text == "if" && if_end(file, i).is_some_and(|end| file.tokens[end].line >= line) {
            return Some(index);
        }
        if next.text == "func"
            && let Some((_, args)) = crate::revive::signature(file, i)
            && let Some(body) = crate::revive::function_body(file, file.pair(args).unwrap() + 1)
            && file.tokens[file.pair(body).unwrap()].line >= line
        {
            return Some(index);
        }
        let mut j = i;
        while j < file.tokens.len() && file.tokens[j].line == next.line {
            if let Some(end) = file.pair(j).filter(|&end| end > j) {
                if file.tokens[end].line >= line {
                    return Some(index);
                }
                j = end
            }
            j += 1
        }
    }
    None
}
