use crate::{exclusions::Exclusions, reporting::Reporting, schema, settings::Settings};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

pub const STANDARD: &[&str] = &["errcheck", "govet", "ineffassign", "staticcheck", "unused"];
const FAST: &[&str] = &[
    "gocognit",
    "funlen",
    "nestif",
    "dupl",
    "nolintlint",
    "interfacebloat",
    "misspell",
    "cyclop",
    "dogsled",
    "gocyclo",
    "ineffassign",
    "nakedret",
    "whitespace",
];
pub const EXTRA: &[&str] = &[
    "gocognit",
    "funlen",
    "nestif",
    "dupl",
    "nolintlint",
    "errorlint",
    "exhaustive",
    "interfacebloat",
    "gosec",
    "misspell",
    "bodyclose",
    "prealloc",
    "unparam",
    "unconvert",
    "cyclop",
    "dogsled",
    "goconst",
    "gocyclo",
    "nakedret",
    "whitespace",
    "revive",
    "gocritic",
    "musttag",
    "tagliatelle",
    "validator",
    "gin",
    "gorm",
    "fiber",
    "gozero",
];
pub const FORMATTERS: &[&str] = &["gofmt", "goimports", "gofumpt"];

fn known(name: &str) -> bool {
    STANDARD.contains(&name) || EXTRA.contains(&name) || FORMATTERS.contains(&name)
}

pub struct Config {
    pub target: crate::go_build::Target,
    pub enabled: BTreeSet<String>,
    pub tests: bool,
    pub unique: bool,
    pub max_per: usize,
    pub max_same: usize,
    pub exit_code: u8,
    pub json: bool,
    pub stats: bool,
    pub whole: bool,
    pub patch: Option<crate::patch::Patch>,
    pub roots: Vec<PathBuf>,
    pub raw: Value,
    pub base: PathBuf,
    pub warnings: Vec<String>,
    pub strict: bool,
    pub workers: usize,
    pub settings: Settings,
    pub exclusions: Exclusions,
    pub fmt_exclusions: Exclusions,
    pub reporting: Reporting,
}

fn option<'a>(name: &str, value: Option<&'a str>) -> Result<&'a str, String> {
    value
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("{name} needs a value"))
}

fn names(value: &str) -> Result<Vec<String>, String> {
    value
        .split(',')
        .map(|s| {
            let s = s.trim();
            if known(s) {
                Ok(s.to_owned())
            } else {
                Err(format!("unknown linter '{s}' (see gurf linters)"))
            }
        })
        .collect()
}

fn list(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn base_dir(root: &Path, config: Option<&Path>, mode: &str) -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let start = root.canonicalize().unwrap_or_else(|_| cwd.clone());
    let base = match mode {
        "cfg" => config
            .and_then(Path::parent)
            .and_then(|p| p.canonicalize().ok()),
        "gomod" | "gitroot" => {
            let marker = if mode == "gomod" { "go.mod" } else { ".git" };
            start
                .ancestors()
                .find(|p| p.join(marker).exists())
                .map(Path::to_owned)
        }
        _ => None,
    };
    Ok(base.unwrap_or(cwd))
}

pub fn locate(args: &[std::ffi::OsString]) -> Result<PathBuf, String> {
    let mut args = args.iter();
    match args.next().and_then(|s| s.to_str()) {
        None => {
            schema::discover(Path::new(".")).ok_or("no golangci-lint configuration found".into())
        }
        Some("-c" | "--config") => args
            .next()
            .map(PathBuf::from)
            .ok_or("--config needs a path".into()),
        Some(s) if s.starts_with("--config=") => Ok(s["--config=".len()..].into()),
        _ => Err("use gurf config verify [-c FILE] or gurf config path".into()),
    }
}

impl Config {
    pub fn parse(
        args: impl Iterator<Item = std::ffi::OsString>,
        scanning: bool,
    ) -> Result<Self, String> {
        let mut roots = Vec::<PathBuf>::new();
        let mut args = args;
        let mut explicit = None;
        let mut skip = false;
        let mut flags = Vec::new();
        while let Some(arg) = args.next() {
            let Some(s) = arg.to_str().filter(|s| s.starts_with('-')) else {
                roots.push(arg.into());
                continue;
            };
            if s == "--" {
                roots.extend(args.map(PathBuf::from));
                break;
            }
            let (name, raw) = s.split_once('=').map_or((s, None), |(k, v)| (k, Some(v)));
            let key = match name {
                "-E" => "enable",
                "-D" => "disable",
                "-c" => "config",
                "-j" => "concurrency",
                _ => name
                    .strip_prefix("--")
                    .ok_or_else(|| format!("unknown flag {name}"))?,
            };
            let flag = matches!(
                key,
                "tests"
                    | "uniq-by-line"
                    | "json"
                    | "stats"
                    | "show-stats"
                    | "no-config"
                    | "whole-files"
                    | "strict-config"
                    | "fast-only"
            );
            let value = if flag {
                raw.unwrap_or("true").to_owned()
            } else if let Some(v) = raw {
                option(name, Some(v))?.to_owned()
            } else {
                let next = args.next();
                option(name, next.as_ref().and_then(|s| s.to_str()))?.to_owned()
            };
            if key == "config" {
                explicit = Some(PathBuf::from(value))
            } else if key == "no-config" {
                skip = value.parse().map_err(|_| "invalid --no-config value")?
            } else {
                flags.push((key.to_owned(), value))
            }
        }
        if roots.is_empty() {
            roots.push(".".into())
        }
        if skip && explicit.is_some() {
            return Err("--config conflicts with --no-config".into());
        }
        let first = &roots[0];
        let root = if first.ends_with("...") {
            first
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
        } else {
            first
        };
        let path = if skip {
            None
        } else {
            explicit.or_else(|| schema::discover(root))
        };
        let mut raw = match &path {
            Some(p) => schema::read(p, true).map_err(|e| format!("{}: {e}", p.display()))?,
            None => json!({}),
        };
        let mut warnings = Vec::new();
        if path.is_some() {
            schema::upgrade(&mut raw, &mut warnings);
        }
        let base = base_dir(
            root,
            path.as_deref(),
            raw["run"]["relative-path-mode"].as_str().unwrap_or("cfg"),
        )?;
        let settings = Settings::parse(&raw["linters"]["settings"])?;
        warnings.extend(settings.warnings());
        let exclusions = Exclusions::parse(&raw["linters"]["exclusions"])?;
        let fmt_exclusions = Exclusions::parse(&raw["formatters"]["exclusions"])?;
        for area in ["linters", "formatters"] {
            if raw[area]["exclusions"]["warn-unused"] == true {
                warnings.push(format!("{area}.exclusions.warn-unused"))
            }
            if let Some(items) = raw[area]["settings"].as_object() {
                for (name, config) in items {
                    match (area, name.as_str()) {
                        (
                            "linters",
                            "staticcheck" | "revive" | "govet" | "errcheck" | "ineffassign"
                            | "unused" | "cyclop" | "nakedret" | "dogsled" | "gocyclo"
                            | "whitespace",
                        )
                        | ("formatters", "gofmt" | "goimports") => {}
                        ("linters", "bodyclose") => {
                            warnings.extend(crate::bodyclose::warnings(config))
                        }
                        ("linters", "prealloc") => {
                            warnings.extend(crate::prealloc::warnings(config))
                        }
                        ("linters", "unparam") => warnings.extend(crate::unparam::warnings(config)),
                        ("linters", "unconvert") => {
                            warnings.extend(crate::unconvert::warnings(config))
                        }
                        ("linters", "misspell") => {
                            warnings.extend(crate::misspell::warnings(config))
                        }
                        ("linters", "gocognit") => {
                            warnings.extend(crate::gocognit::warnings(config))
                        }
                        ("linters", "funlen") => warnings.extend(crate::funlen::warnings(config)),
                        ("linters", "nestif") => warnings.extend(crate::nestif::warnings(config)),
                        ("linters", "dupl") => warnings.extend(crate::dupl::warnings(config)),
                        ("linters", "errorlint") => {
                            warnings.extend(crate::errorlint::warnings(config))
                        }
                        ("linters", "exhaustive") => {
                            warnings.extend(crate::exhaustive::warnings(config))
                        }
                        ("linters", "interfacebloat") => {
                            warnings.extend(crate::interfacebloat::warnings(config))
                        }
                        ("linters", "gosec" | "nolintlint") => (),
                        ("linters", "goconst") => warnings.extend(crate::goconst::warnings(config)),
                        ("linters", "gocritic") => {
                            warnings.extend(crate::gocritic::warnings(config))
                        }
                        ("linters", "musttag") => warnings.extend(crate::musttag::warnings(config)),
                        ("linters", "tagliatelle") => {
                            warnings.extend(crate::tagliatelle::warnings(config))
                        }
                        ("formatters", "gofumpt") => {
                            for key in ["balance-calls", "clothe-returns"] {
                                if config["extra"][key] == true {
                                    warnings
                                        .push(format!("formatters.settings.gofumpt.extra.{key}"));
                                }
                            }
                        }
                        _ => warnings.push(format!("{area}.settings.{name}")),
                    }
                }
            }
        }
        if raw["formatters"]["settings"]["gofmt"]
            .get("rewrite-rules")
            .is_some()
        {
            warnings.push("formatters.settings.gofmt.rewrite-rules".into());
        }
        for (section, keys) in [
            (
                "run",
                &[
                    "timeout",
                    "go",
                    "modules-download-mode",
                    "allow-parallel-runners",
                    "allow-serial-runners",
                    "enable-build-vcs",
                ][..],
            ),
            (
                "issues",
                &["new", "new-from-merge-base", "new-from-rev", "fix"][..],
            ),
        ] {
            for key in keys {
                if let Some(value) = raw[section].get(*key)
                    && value != false
                    && value != ""
                {
                    warnings.push(format!("{section}.{key}"));
                }
            }
        }
        let mut preset = raw["linters"]["default"]
            .as_str()
            .unwrap_or("standard")
            .to_owned();
        let mut add: Vec<_> = list(&raw["linters"]["enable"])
            .chain(list(&raw["formatters"]["enable"]))
            .map(str::to_owned)
            .collect();
        let mut remove: Vec<_> = list(&raw["linters"]["disable"])
            .map(str::to_owned)
            .collect();
        let mut only = vec![];
        let mut fast = false;
        let mut opts = vec![];
        for (section, keys) in [
            ("run", &["tests", "issues-exit-code", "concurrency"][..]),
            (
                "issues",
                &[
                    "uniq-by-line",
                    "max-issues-per-linter",
                    "max-same-issues",
                    "whole-files",
                    "new-from-patch",
                ][..],
            ),
            ("output", &["show-stats"][..]),
        ] {
            for key in keys {
                if let Some(v) = raw[section].get(*key) {
                    opts.push((
                        key.to_string(),
                        v.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| v.to_string()),
                    ));
                }
            }
        }
        let mut cfg = Config {
            target: crate::go_build::Target::new(&raw["run"]["build-tags"]),
            enabled: BTreeSet::new(),
            tests: true,
            unique: true,
            max_per: 50,
            max_same: 3,
            exit_code: 1,
            json: false,
            stats: false,
            whole: false,
            patch: None,
            roots,
            strict: false,
            workers: 0,
            base,
            raw,
            warnings,
            settings,
            exclusions,
            fmt_exclusions,
            reporting: Reporting::parse(&Value::Null)?,
        };
        for (key, v) in opts.into_iter().chain(flags) {
            let invalid = || format!("invalid value '{v}' for --{key}");
            match key.as_str() {
                "default" => preset = v,
                "build-tags" => {
                    cfg.target = crate::go_build::Target::new(&json!(
                        v.split([',', ' '])
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                    ))
                }
                "strict-config" => cfg.strict = v.parse().map_err(|_| invalid())?,
                "fast-only" => fast = v.parse().map_err(|_| invalid())?,
                "concurrency" => cfg.workers = v.parse().map_err(|_| invalid())?,
                "output.json.path" => cfg.raw["output"]["formats"]["json"]["path"] = v.into(),
                "enable" => add.extend(names(&v)?),
                "disable" => remove.extend(names(&v)?),
                "enable-only" => only.extend(names(&v)?),
                "tests" => cfg.tests = v.parse().map_err(|_| invalid())?,
                "uniq-by-line" => cfg.unique = v.parse().map_err(|_| invalid())?,
                "max-issues-per-linter" => cfg.max_per = v.parse().map_err(|_| invalid())?,
                "max-same-issues" => cfg.max_same = v.parse().map_err(|_| invalid())?,
                "issues-exit-code" => cfg.exit_code = v.parse().map_err(|_| invalid())?,
                "json" => cfg.json = v.parse().map_err(|_| invalid())?,
                "stats" | "show-stats" => cfg.stats = v.parse().map_err(|_| invalid())?,
                "whole-files" => cfg.whole = v.parse().map_err(|_| invalid())?,
                "new-from-patch" if !scanning || v.is_empty() => (),
                "new-from-patch" => {
                    cfg.patch = Some(crate::patch::Patch::parse(
                        &fs::read_to_string(&v).map_err(|e| format!("{v}: {e}"))?,
                    )?)
                }
                _ => return Err(format!("unknown flag --{key}")),
            }
        }
        if scanning && cfg.whole && cfg.patch.is_none() {
            return Err("--whole-files needs --new-from-patch".into());
        }
        if !matches!(preset.as_str(), "standard" | "all" | "none" | "fast") {
            return Err(format!("unknown default set '{preset}'"));
        }
        if !only.is_empty() {
            // golangci-lint rebuilds the linter selection for --enable-only.
            fast = false;
            cfg.enabled.extend(only)
        } else {
            if matches!(preset.as_str(), "all" | "fast") {
                cfg.warnings.push(format!(
                    "linters.default={preset} includes upstream-only linters"
                ));
            }
            if preset == "fast" {
                cfg.enabled.extend(FAST.iter().map(|s| s.to_string()));
            } else if preset != "none" {
                cfg.enabled.extend(STANDARD.iter().map(|s| s.to_string()))
            }
            if preset == "all" {
                cfg.enabled.extend(EXTRA.iter().map(|s| s.to_string()))
            }
            cfg.enabled.extend(add);
            for item in remove {
                cfg.enabled.remove(&item);
            }
        }
        cfg.enabled.retain(|name| {
            let implemented = known(name);
            if !implemented {
                cfg.warnings.push(format!("linter/formatter {name}"))
            }
            implemented
        });
        if fast {
            cfg.enabled
                .retain(|s| FAST.contains(&s.as_str()) || FORMATTERS.contains(&s.as_str()));
        }
        if cfg.enabled.contains("gosec") {
            cfg.warnings.extend(crate::gosec::warnings(
                &cfg.raw["linters"]["settings"]["gosec"],
            ));
        }
        cfg.reporting = Reporting::parse(&cfg.raw)?;
        cfg.warnings.extend(cfg.reporting.warnings());
        cfg.warnings.sort();
        cfg.warnings.dedup();
        Ok(cfg)
    }
}
