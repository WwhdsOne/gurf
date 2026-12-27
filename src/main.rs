mod bodyclose;
mod complexity;
mod composites;
mod config;
mod critic_checks;
mod diff;
mod dupl;
mod errcheck;
mod errorlint;
mod exclusions;
mod exhaustive;
mod extra_vet;
mod formatters;
mod funlen;
mod go_build;
mod gocognit;
mod goconst;
mod gocritic;
mod gofumpt;
mod gorm;
mod gosec;
mod gozero;
mod ineffassign;
mod inline;
mod interfacebloat;
mod lint;
mod misspell;
mod modules;
mod musttag;
mod nestif;
mod nolintlint;
mod patch;
mod prealloc;
mod reporting;
mod revive;
mod run;
mod schema;
mod settings;
mod source;
mod staticcheck;
mod style;
mod tagliatelle;
mod tags;
mod unconvert;
mod unparam;
mod unused;
mod web;
mod whitespace;

use source::{File, Finding};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use walkdir::WalkDir;

const HELP: &str = "gurf — native Rust checks for Go and go-zero
  gurf run [flags] [PATH ...]            Run configurable Go linters (run --help)
  gurf linters                           List available linters
  gurf config verify|path|audit [-c FILE]   Validate or inspect golangci-lint settings
  gurf [PATH ...]                        Validator and framework rules
  gurf check [--fix] [PATH ...]          Also check Go formatting, style and vet rules
  gurf fmt [--check|--write] [PATH ...]  List or format Go files
  gurf fmt [-l] [-d] [-s] [-w] PATH ...  List, diff, simplify or write like gofmt
  gurf stats [PATH ...]                  Count findings by rule
Options: --json for machine-readable output, --stats for totals on stderr
Paths default to . and support ./... . Only --fix, --write and -w change files.
Use fmt --check for CI. Like Go 1.27 gofmt, -l returns 0 and -d returns 1 on differences.
Exit codes: 0 clean, 1 findings, 2 input error.";

#[derive(Clone, Copy, Default)]
struct FormatFlags {
    list: bool,
    diff: bool,
    simplify: bool,
    quiet_write: bool,
    check: bool,
}

#[derive(Default)]
struct Report {
    files: usize,
    errors: Vec<String>,
    text: String,
    formatted: usize,
    by_rule: BTreeMap<String, usize>,
    json: Option<Vec<serde_json::Value>>,
    stats_only: bool,
    fmt_only: bool,
    fmt: FormatFlags,
}

impl Report {
    fn error(&mut self, message: impl std::fmt::Display) {
        self.errors.push(message.to_string());
    }

    fn record(&mut self, path: &Path, line: usize, column: usize, code: &str, message: &str) {
        *self.by_rule.entry(code.to_owned()).or_default() += 1;
        if let Some(data) = &mut self.json {
            data.push(serde_json::json!({"file":path.to_string_lossy(),"line":line,"column":column,"code":code,"message":message}));
        } else if self.fmt_only {
            if !self.fmt.diff || self.fmt.list {
                writeln!(self.text, "{}", path.display()).unwrap();
            }
        } else if !self.stats_only {
            writeln!(
                self.text,
                "{}:{line}:{column}: {code} {message}",
                path.display()
            )
            .unwrap();
        }
    }
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    if let Some("run" | "linters" | "config") = args.peek().and_then(|s| s.to_str()) {
        let cmd = args.next().unwrap();
        return run::execute(cmd.to_str().unwrap(), args.collect());
    }
    let cmd = match args.peek().and_then(|s| s.to_str()) {
        Some("check" | "fmt" | "stats") => args.next().unwrap(),
        _ => "lint".into(),
    };
    let mut report = Report {
        stats_only: cmd == "stats",
        fmt_only: cmd == "fmt",
        ..Default::default()
    };
    let mut roots = Vec::new();
    let (mut write, mut stats) = (false, false);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            Some("-V" | "--version") => {
                println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("--") => {
                roots.extend(args.map(PathBuf::from));
                break;
            }
            Some("--json") if !report.stats_only => report.json = Some(Vec::new()),
            Some("--stats") => stats = true,
            Some("--fix") if cmd == "check" => write = true,
            Some("--write") if report.fmt_only => write = true,
            Some("--check") if report.fmt_only => report.fmt.check = true,
            Some("-l") if report.fmt_only => report.fmt.list = true,
            Some("-d") if report.fmt_only => report.fmt.diff = true,
            Some("-s") if report.fmt_only => report.fmt.simplify = true,
            Some("-w") if report.fmt_only => {
                write = true;
                report.fmt.quiet_write = true;
            }
            Some(flag) if flag.starts_with('-') => {
                eprintln!("Unknown option {flag}\n{HELP}");
                return ExitCode::from(2);
            }
            _ => roots.push(PathBuf::from(arg)),
        }
    }
    if report.fmt.check && write {
        eprintln!("--check conflicts with -w and --write");
        return ExitCode::from(2);
    }
    if report.fmt.diff && report.json.is_some() {
        eprintln!("-d and --json conflict");
        return ExitCode::from(2);
    }
    if report.fmt.quiet_write && roots.is_empty() {
        eprintln!("-w requires a file or directory");
        return ExitCode::from(2);
    }
    if roots.is_empty() {
        roots.push(".".into());
    }
    let files: Vec<_> = collect(roots, &mut report, false).into_iter().collect();
    let legacy = cmd == "lint";
    let workers = thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8);
    if write || workers == 1 || files.len() < 2 {
        scan_packages(&files, legacy, write, &mut report);
    } else {
        // Keep packages intact and merge in path order, even if workers finish out of order.
        thread::scope(|scope| {
            let mut jobs = Vec::new();
            for chunk in files.chunks(files.len().div_ceil(workers)) {
                let mut part = Report {
                    stats_only: report.stats_only,
                    fmt_only: report.fmt_only,
                    fmt: report.fmt,
                    json: report.json.as_ref().map(|_| Vec::new()),
                    ..Default::default()
                };
                jobs.push(scope.spawn(move || {
                    scan_packages(chunk, legacy, false, &mut part);
                    part
                }));
            }
            for job in jobs {
                let part = job.join().unwrap();
                report.files += part.files;
                report.errors.extend(part.errors);
                report.text.push_str(&part.text);
                for (rule, count) in part.by_rule {
                    *report.by_rule.entry(rule).or_default() += count;
                }
                if let (Some(all), Some(items)) = (&mut report.json, part.json) {
                    all.extend(items);
                }
            }
        });
    }
    for error in &report.errors {
        eprintln!("{error}");
    }
    print!("{}", report.text);
    if let Some(data) = report.json.take() {
        println!("{}", serde_json::Value::Array(data));
    }
    if stats || report.stats_only {
        let summary = format!(
            "{} files, {} findings, {} formatted, {} errors",
            report.files,
            report.by_rule.values().sum::<usize>(),
            report.formatted,
            report.errors.len()
        );
        if report.stats_only {
            println!("{summary}");
            for (rule, n) in &report.by_rule {
                println!("{rule}\t{n}");
            }
        } else {
            eprintln!("{summary}");
        }
    }
    ExitCode::from(if !report.errors.is_empty() {
        2
    } else if report.fmt.diff {
        u8::from(!report.by_rule.is_empty() || report.formatted > 0)
    } else {
        u8::from((!report.fmt.list || report.fmt.check) && !report.by_rule.is_empty())
    })
}

fn scan_packages(
    files: &[(PathBuf, BTreeSet<PathBuf>)],
    legacy: bool,
    write: bool,
    report: &mut Report,
) {
    for (dir, paths) in files {
        let mut package = Vec::new();
        for path in paths {
            match scan(path, legacy, write, report) {
                Ok(Some(src)) => package.push((path, src)),
                Ok(None) => (),
                Err(e) => report.error(format!("{}: {e}", path.display())),
            }
        }
        if package.is_empty() {
            continue;
        }
        let sources: Vec<_> = package
            .iter()
            .map(|(path, src)| rasp_go::Source {
                name: path.file_name().unwrap().to_str().unwrap_or("unknown.go"),
                text: src,
            })
            .collect();
        for v in rasp_go::vet(&sources) {
            report.record(
                &dir.join(v.file),
                v.line,
                v.column,
                &format!("VET.{}", v.analyzer),
                &v.message,
            );
        }
    }
}

fn collect(
    roots: Vec<PathBuf>,
    report: &mut Report,
    packages: bool,
) -> BTreeMap<PathBuf, BTreeSet<PathBuf>> {
    let mut files = BTreeMap::new();
    for root in roots {
        let root = if root.ends_with("...") {
            root.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
        } else {
            &root
        };
        let module = packages
            && std::path::absolute(root)
                .is_ok_and(|path| path.ancestors().any(|dir| dir.join("go.mod").is_file()));
        let entries = WalkDir::new(root)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| {
                let name = e.file_name().to_string_lossy();
                e.depth() == 0
                    || !e.file_type().is_dir()
                    || !(name.starts_with('.')
                        || (packages && name.starts_with('_'))
                        || (module && e.path().join("go.mod").is_file())
                        || matches!(&*name, "vendor" | "testdata" | "target" | "node_modules"))
            });
        for item in entries {
            let entry = match item {
                Ok(e) => e,
                Err(e) => {
                    report.error(e);
                    continue;
                }
            };
            if entry.file_type().is_dir() {
                continue;
            }
            let mut path = entry.path();
            if entry.depth() > 0 && report.fmt_only {
                path = path.strip_prefix(".").unwrap_or(path);
            }
            let ext = path.extension().and_then(|s| s.to_str());
            if entry.file_type().is_file()
                && (ext == Some("go") || (!report.fmt_only && ext == Some("api")))
            {
                files
                    .entry(path.parent().unwrap().to_owned())
                    .or_insert_with(BTreeSet::new)
                    .insert(path.to_owned());
            } else if entry.depth() == 0 {
                report.error(format!(
                    "{}: expected a supported source file or directory",
                    path.display()
                ));
            }
        }
    }
    files
}

fn scan(path: &Path, legacy: bool, write: bool, report: &mut Report) -> io::Result<Option<String>> {
    let mut src = fs::read_to_string(path)?;
    let api = path.extension().is_some_and(|ext| ext == "api");
    report.files += 1;
    if !api {
        let flags = report.fmt;
        let formatted = rasp_go::format(
            &src,
            rasp_go::Options {
                simplify: flags.simplify,
            },
        )
        .map_err(|e| io::Error::other(format!("Go syntax or formatting error: {e}")))?;
        if flags.simplify
            && !flags.list
            && !flags.diff
            && !flags.check
            && !write
            && report.json.is_none()
        {
            report.text.push_str(&formatted);
            return Ok(None);
        }
        if formatted != src && !legacy {
            if !write {
                let line = src
                    .split_inclusive('\n')
                    .zip(formatted.split_inclusive('\n'))
                    .take_while(|(a, b)| a == b)
                    .count()
                    + 1;
                report.record(path, line, 1, "FMT001", "file needs Go formatting");
            } else {
                replace(path, &src, &formatted)?;
                report.formatted += 1;
                if report.json.is_none() {
                    if flags.list {
                        writeln!(report.text, "{}", path.display()).unwrap();
                    }
                    if !flags.quiet_write {
                        eprintln!("formatted {}", path.display());
                    }
                }
            }
            if flags.diff {
                report.text.push_str(&diff::unified(path, &src, &formatted));
            }
            if write {
                src = formatted;
            }
        }
        if report.fmt_only {
            return Ok(None);
        }
    }
    let file = File::parse(&src).map_err(io::Error::other)?;
    let mut findings = Vec::new();
    gozero::check(&file, api, &mut findings);
    if !api {
        lint::check(&file, &mut findings);
        gorm::check(&file, &mut findings);
        web::check(&file, &mut findings);
        if !legacy {
            style::check(&file, &mut findings);
            extra_vet::check(&file, &mut findings);
            composites::check(&file, path, &mut findings);
        }
    }
    findings.sort_by_key(|f| (f.line, f.column, f.code));
    for f in findings {
        report.record(path, f.line, f.column, f.code, &f.message);
    }
    Ok((!api && !legacy).then_some(src))
}

fn replace(path: &Path, original: &str, formatted: &str) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    temp.write_all(formatted.as_bytes())?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.permissions().readonly() || fs::read(path)? != original.as_bytes() {
        return Err(io::Error::other(
            "refusing to replace changed or read-only file",
        ));
    }
    temp.as_file().set_permissions(meta.permissions())?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}
