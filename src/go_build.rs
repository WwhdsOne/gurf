//! Select files for "run" under the target Go build constraints.
use std::{cell::OnceCell, collections::BTreeSet, env, fs, path::Path, sync::Arc};

pub fn module_minor(dir: &std::path::Path) -> u32 {
    std::path::absolute(dir)
        .ok()
        .and_then(|dir| {
            let (root, _) = crate::composites::module_root(&dir)?;
            let contents = std::fs::read_to_string(root.join("go.mod")).ok()?;
            contents.lines().find_map(|line| {
                let mut parts = line.split_whitespace();
                if parts.next()? != "go" {
                    return None;
                }
                parts
                    .next()?
                    .strip_prefix("1.")?
                    .split('.')
                    .next()?
                    .parse()
                    .ok()
            })
        })
        .unwrap_or(u32::MAX)
}

const SYSTEMS: &str = "aix android darwin dragonfly freebsd hurd illumos ios js linux nacl netbsd openbsd plan9 solaris wasip1 windows zos";
const ARCHES: &str = "386 amd64 amd64p32 arm armbe arm64 arm64be loong64 mips mipsle mips64 mips64le mips64p32 mips64p32le ppc ppc64 ppc64le riscv riscv64 s390 s390x sparc sparc64 wasm";

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Target {
    tags: BTreeSet<String>,
    word_bits: usize,
}

// Match go/types gcArchSizes. In particular Go's wasm has 64-bit ints.
fn arch_bits(arch: &str) -> usize {
    match arch {
        "386" | "amd64p32" | "arm" | "mips" | "mipsle" => 32,
        _ => 64,
    }
}

pub fn word_bits() -> usize {
    import_target().word_bits
}

// A scan worker processes exactly one build configuration. Dependency
// indexes are shared between workers and must also be keyed by this target.
thread_local! {
    static IMPORT_TARGET: OnceCell<Arc<Target>> = const { OnceCell::new() };
}

pub fn import_target() -> Arc<Target> {
    IMPORT_TARGET.with(|slot| {
        slot.get_or_init(|| Arc::new(Target::new(&serde_json::Value::Null)))
            .clone()
    })
}

pub fn dependency_sources(dir: &Path) -> std::io::Result<impl Iterator<Item = String>> {
    let target = import_target();
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.ends_with(".go")
            && !name.ends_with("_test.go")
            && !name.starts_with(['.', '_'])
            && target.filename(name)
            && entry.file_type()?.is_file()
        {
            files.push(entry.path());
        }
    }
    files.sort_unstable();
    Ok(files.into_iter().filter_map(move |path| {
        let text = fs::read_to_string(path).ok()?;
        target.source(&text).ok()?.then_some(text)
    }))
}

impl Target {
    pub fn init_worker(&self) {
        IMPORT_TARGET.with(|slot| assert!(slot.set(Arc::new(self.clone())).is_ok()));
    }

    pub fn new(extra: &serde_json::Value) -> Self {
        let os = env::var("GOOS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                match env::consts::OS {
                    "macos" => "darwin",
                    other => other,
                }
                .into()
            });
        let arch = env::var("GOARCH")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| {
                match env::consts::ARCH {
                    "x86_64" => "amd64",
                    "x86" => "386",
                    "aarch64" => "arm64",
                    "powerpc64" => "ppc64",
                    "wasm32" => "wasm",
                    other => other,
                }
                .into()
            });
        let word_bits = arch_bits(&arch);
        let mut tags = BTreeSet::from([os.clone(), arch, "gc".to_owned()]);
        if matches!(
            os.as_str(),
            "aix"
                | "android"
                | "darwin"
                | "dragonfly"
                | "freebsd"
                | "hurd"
                | "illumos"
                | "ios"
                | "linux"
                | "netbsd"
                | "openbsd"
                | "solaris"
        ) {
            tags.insert("unix".into());
        }
        if let Some(also) = match os.as_str() {
            "android" => Some("linux"),
            "ios" => Some("darwin"),
            "illumos" => Some("solaris"),
            _ => None,
        } {
            tags.insert(also.into());
        }
        if env::var("CGO_ENABLED").as_deref() == Ok("1") {
            tags.insert("cgo".into());
        }
        tags.extend((1..=27).map(|minor| format!("go1.{minor}")));
        tags.extend(
            extra
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned)),
        );
        Self { tags, word_bits }
    }

    pub fn filename(&self, file: &str) -> bool {
        let stem = file.split('.').next().unwrap_or_default();
        let stem = stem.strip_suffix("_test").unwrap_or(stem);
        let Some((head, end)) = stem.rsplit_once('_') else {
            return true;
        };
        let os = if ARCHES.split_whitespace().any(|a| a == end) {
            if !self.tags.contains(end) {
                return false;
            }
            let Some((_, s)) = head.rsplit_once('_') else {
                return true;
            };
            s
        } else {
            end
        };
        !SYSTEMS.split_whitespace().any(|s| s == os) || self.tags.contains(os)
    }

    pub fn source(&self, src: &str) -> Result<bool, &'static str> {
        let mut modern = None;
        let mut legacy = true;
        // Only legacy directives separated from the package docs by a blank line count.
        let mut legacy_pending = true;
        let mut in_block = false;
        let mut legacy_open = true;
        for mut line in src.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.is_empty() && legacy_open {
                legacy = legacy_pending;
                continue;
            }
            if in_block || line.starts_with("/*") {
                legacy_open = false;
                while in_block || line.starts_with("/*") {
                    let rest = if in_block { line } else { &line[2..] };
                    let Some((_, after)) = rest.split_once("*/") else {
                        in_block = true;
                        break;
                    };
                    line = after.trim_start();
                    in_block = false;
                }
                if in_block || line.is_empty() || line.starts_with("//") {
                    continue;
                }
            }
            if line.is_empty() {
                continue;
            }
            let Some(comment) = line.strip_prefix("//") else {
                break;
            };
            if let Some(expr) = comment
                .strip_prefix("go:build")
                .filter(|s| s.starts_with(char::is_whitespace) || s.is_empty())
            {
                if modern.is_some() {
                    return Err("multiple //go:build comments");
                }
                let mut text = expr;
                let selected = self
                    .expression(&mut text, 0, 0)
                    .ok_or("invalid //go:build expression")?;
                if !text.trim().is_empty() {
                    return Err("invalid //go:build expression");
                }
                modern = Some(selected);
            } else if let Some(expr) = comment.trim_start().strip_prefix("+build ") {
                legacy_pending &= expr.split_whitespace().any(|group| {
                    group.split(',').all(|term| match term.strip_prefix('!') {
                        Some(tag) => !self.tags.contains(tag),
                        None => self.tags.contains(term),
                    })
                });
            }
        }
        Ok(modern.unwrap_or(legacy))
    }

    fn expression(&self, text: &mut &str, precedence: u8, depth: u8) -> Option<bool> {
        if depth > 96 {
            return None;
        }
        *text = text.trim_start();
        let mut matched = if let Some(rest) = text.strip_prefix('!') {
            *text = rest;
            if text.trim_start().starts_with('!') {
                return None;
            }
            !self.expression(text, 2, depth + 1)?
        } else if let Some(rest) = text.strip_prefix('(') {
            *text = rest;
            let value = self.expression(text, 0, depth + 1)?;
            *text = text.trim_start().strip_prefix(')')?;
            value
        } else {
            let n = text
                .find(|c: char| !c.is_alphanumeric() && c != '_' && c != '.')
                .unwrap_or(text.len());
            if n == 0 {
                return None;
            }
            let (tag, rest) = text.split_at(n);
            *text = rest;
            self.tags.contains(tag)
        };
        loop {
            *text = text.trim_start();
            if precedence < 2 && text.starts_with("&&") {
                *text = &text[2..];
                matched &= self.expression(text, 2, depth + 1)?;
            } else if precedence == 0 && text.starts_with("||") {
                *text = &text[2..];
                matched |= self.expression(text, 1, depth + 1)?;
            } else {
                return Some(matched);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gc_word_sizes_follow_the_architecture() {
        for arch in ["386", "amd64p32", "arm", "mips", "mipsle"] {
            assert_eq!(arch_bits(arch), 32);
        }
        for arch in ["amd64", "arm64", "wasm"] {
            assert_eq!(arch_bits(arch), 64);
        }
    }

    #[test]
    fn build_directives_respect_comment_boundaries() {
        let t = Target {
            tags: BTreeSet::new(),
            word_bits: 64,
        };
        assert_eq!(t.source("/*\n//go:build never\n*/\npackage p"), Ok(true));
        assert_eq!(
            t.source("/* License */\n\n//go:build never\n\npackage p"),
            Ok(false)
        );
        assert_eq!(t.source("// +build never\npackage p"), Ok(true));
        assert_eq!(t.source("// +build never\n\npackage p"), Ok(false));
    }

    #[test]
    fn tags_are_parsed_even_on_the_short_circuit_path() {
        let t = Target {
            tags: ["a", "b"].map(str::to_owned).into(),
            word_bits: 64,
        };
        for (expr, expected) in [
            ("a || missing && !b", true),
            ("(a || missing) && !b", false),
            ("!c && b", true),
        ] {
            assert_eq!(
                t.source(&format!("//go:build {expr}\n\npackage p")),
                Ok(expected)
            );
        }
        for expr in ["a || (", "b &&", "!!abc", "abc xy", "a | b"] {
            assert!(t.source(&format!("//go:build {expr}")).is_err());
        }
    }
}
