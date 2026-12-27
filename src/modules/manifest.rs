//! The module and workspace directives that select offline source directories.
use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) enum Target {
    Local(PathBuf),
    Cache(String, String),
}

#[derive(Default)]
pub(super) struct Manifest {
    pub uses: Vec<PathBuf>,
    pub versions: HashMap<String, String>,
    replacements: HashMap<String, HashMap<String, Target>>,
}

impl Manifest {
    pub fn replacement(&self, name: &str, version: &str) -> Option<&Target> {
        let rules = self.replacements.get(name)?;
        rules.get(version).or_else(|| rules.get(""))
    }

    pub fn extend(&mut self, path: &Path) -> Option<()> {
        if !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        let base = path.parent()?;
        let src = fs::read_to_string(path).ok()?;
        let mut block = String::new();
        for line in src.lines() {
            // Most lines are plain requirements, often hundreds per module.
            let tokens;
            let fields: Vec<&str> = if line.contains(['"', '(', ')']) {
                tokens = words(line)?;
                tokens.iter().map(AsRef::as_ref).collect()
            } else {
                line.split_once("//")
                    .map_or(line, |(head, _)| head)
                    .split_whitespace()
                    .collect()
            };
            let (kind, args) = match fields.as_slice() {
                [] => continue,
                [kind, "("] => {
                    block = kind.to_string();
                    continue;
                }
                [")"] => {
                    block.clear();
                    continue;
                }
                [kind, args @ ..] if block.is_empty() => (*kind, args),
                args => (block.as_str(), args),
            };
            match (kind, args) {
                ("use", [dir]) => self.uses.push(base.join(dir)),
                ("require", [name, version]) => {
                    // Workspace members may require different versions of one dependency.
                    if self.versions.get(*name).is_none_or(|v| newer(version, v)) {
                        self.versions.insert(name.to_string(), version.to_string());
                    }
                }
                ("replace", [name, rest @ ..]) => {
                    let (version, to) = match rest {
                        ["=>", to @ ..] => ("", to),
                        [v, "=>", to @ ..] => (*v, to),
                        _ => return None,
                    };
                    let target = match to {
                        [dir]
                            if Path::new(dir).is_absolute()
                                || Path::new(dir).starts_with(".")
                                || Path::new(dir).starts_with("..") =>
                        {
                            Target::Local(base.join(dir))
                        }
                        [module, v] => Target::Cache(module.to_string(), v.to_string()),
                        _ => return None,
                    };
                    self.replacements
                        .entry(name.to_string())
                        .or_default()
                        .insert(version.into(), target);
                }
                _ => {}
            }
        }
        Some(())
    }
}

// Quoted paths may contain spaces and even "//". Strip comments only outside them.
fn words(mut line: &str) -> Option<Vec<Cow<'_, str>>> {
    let mut result = Vec::new();
    loop {
        line = line.trim_start();
        if line.is_empty() || line.starts_with("//") {
            return Some(result);
        }
        if let Some(body) = line.strip_prefix('"') {
            let mut chars = body.char_indices();
            loop {
                match chars.next()? {
                    (end, '"') => {
                        result.push(Cow::Owned(crate::tags::unescape(&body[..end])?));
                        line = &body[end + 1..];
                        break;
                    }
                    (_, '\\') => {
                        chars.next()?;
                    }
                    _ => {}
                }
            }
        } else {
            let plain = line.split_once("//").map_or(line, |(head, _)| head);
            let len = plain
                .find(|c: char| c.is_whitespace() || matches!(c, '(' | ')'))
                .unwrap_or(plain.len())
                .max(1);
            result.push(Cow::Borrowed(&line[..len]));
            line = &line[len..];
        }
    }
}

// Compare canonical Go versions numerically, ignoring build metadata. Release
// versions sort above pre-releases with the same major, minor and patch.
fn newer(a: &str, b: &str) -> bool {
    fn parts(v: &str) -> (&str, Option<&str>) {
        let v = v
            .trim_start_matches('v')
            .split('+')
            .next()
            .unwrap_or_default();
        v.split_once('-')
            .map_or((v, None), |(v, pre)| (v, Some(pre)))
    }
    fn identifiers(v: &str) -> impl Iterator<Item = (bool, usize, &str)> {
        v.split('.').map(|s| {
            let numeric = s.bytes().all(|b| b.is_ascii_digit());
            (!numeric, if numeric { s.len() } else { 0 }, s)
        })
    }
    let ((av, ap), (bv, bp)) = (parts(a), parts(b));
    match identifiers(av).cmp(identifiers(bv)) {
        Ordering::Equal => match (ap, bp) {
            (None, Some(_)) => true,
            (Some(a), Some(b)) => identifiers(a).cmp(identifiers(b)).is_gt(),
            _ => false,
        },
        ord => ord.is_gt(),
    }
}
