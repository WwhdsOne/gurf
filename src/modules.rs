//! Offline source lookup. Follow explicit module versions, never download missing dependencies.
use std::{
    cell::RefCell,
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

static CACHE: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    if let Some(cache) = env::var_os("GOMODCACHE").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(cache));
    }
    let path = env::var_os("GOPATH")
        .and_then(|p| env::split_paths(&p).find(|p| p.is_absolute()))
        .or_else(|| env::home_dir().map(|p| p.join("go")))?;
    Some(path.join("pkg/mod"))
});

struct Module {
    root: PathBuf,
    name: String,
    versions: HashMap<String, String>,
}

impl Module {
    fn read(dir: &Path) -> Option<Self> {
        let (root, name) = crate::composites::module_root(dir)?;
        let mut versions = HashMap::new();
        let mut block = "";
        let manifest = fs::read_to_string(root.join("go.mod")).ok()?;
        let mut replaces = Vec::new();
        for line in manifest.lines() {
            let mut words = line.split("//").next()?.split_whitespace();
            let Some(first) = words.next() else { continue };
            if first == ")" {
                block = "";
                continue;
            }
            let (kind, path) = if block.is_empty() {
                let Some(p) = words.next() else { continue };
                if p == "(" {
                    block = first;
                    continue;
                }
                (first, p)
            } else {
                (block, first)
            };
            let path = path.trim_matches('"');
            match kind {
                "require" => {
                    if let Some(version) = words.next() {
                        versions.insert(path.to_owned(), version.to_owned());
                    }
                }
                "replace" => replaces.push(path),
                _ => {}
            }
        }
        // Never interpret a replace directive as permission to read an arbitrary local path.
        for path in replaces {
            versions.remove(path);
        }
        Some(Self {
            root: root.into(),
            name,
            versions,
        })
    }

    fn resolve(&self, import: &str, cache: Option<&Path>) -> Option<PathBuf> {
        if import.split('/').any(|part| {
            part.is_empty()
                || part.starts_with('.')
                || part == "vendor"
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        }) {
            return None;
        }
        if let Some(rest) = import.strip_prefix(&self.name)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return crate::composites::package_dir(&self.root, rest);
        }
        let vendor = self.root.join("vendor");
        if vendor.symlink_metadata().is_ok_and(|m| m.is_dir())
            && let Some(pkg) = crate::composites::package_dir(&vendor, &format!("/{import}"))
        {
            return Some(pkg);
        }
        let mut prefix = import;
        while let Some((parent, _)) = prefix.rsplit_once('/') {
            if let Some(version) = self.versions.get(prefix) {
                if !version.starts_with('v')
                    || !version
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
                {
                    return None;
                }
                let mut dir = cache?.to_owned();
                let mut escaped = String::new();
                for ch in format!("{prefix}@{version}").chars() {
                    if ch.is_ascii_uppercase() {
                        escaped.push('!');
                    }
                    escaped.push(ch.to_ascii_lowercase());
                }
                for part in escaped.split('/') {
                    dir.push(part);
                    if !dir.symlink_metadata().ok()?.is_dir() {
                        return None;
                    }
                }
                return crate::composites::package_dir(&dir, &import[prefix.len()..]);
            }
            prefix = parent;
        }
        None
    }
}

pub fn package_dir(dir: &Path, import: &str) -> Option<PathBuf> {
    thread_local! {
        static MODULE:RefCell<Option<(PathBuf,Option<Module>)>>=const{RefCell::new(None)};
    }
    MODULE.with_borrow_mut(|last| {
        if last.as_ref().is_none_or(|(prev, _)| prev != dir) {
            *last = Some((dir.into(), Module::read(&std::path::absolute(dir).ok()?)));
        }
        last.as_ref()?.1.as_ref()?.resolve(import, CACHE.as_deref())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolve_offline_without_escaping_the_selected_module() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let cache = root.join("cache");
        for dir in [
            "client",
            "nested",
            "cache/example.org/!a/lib@v1.2.3/child",
            "vendor/org.io/local/utils",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(
            root.join("go.mod"),
            "module app\nrequire (\nexample.org/A/lib v1.2.3 // indirect\norg.io/local v0.5.0\n)\n",
        )
        .unwrap();
        fs::write(root.join("nested/go.mod"), "module nested\n").unwrap();
        let m = Module::read(&root.join("client")).unwrap();
        let resolve = |s: &str| m.resolve(s, Some(&cache));
        assert_eq!(resolve("app/client"), Some(root.join("client")));
        assert_eq!(
            resolve("org.io/local/utils"),
            Some(root.join("vendor/org.io/local/utils"))
        );
        assert_eq!(
            resolve("example.org/A/lib/child"),
            Some(cache.join("example.org/!a/lib@v1.2.3/child"))
        );
        for bad in [
            "app/nested",
            "app/..",
            "app/vendor/org.io/local",
            "app/client/../../etc",
            "app//client",
            "example.org/A/lib/../lib",
            "appx/client",
        ] {
            assert_eq!(resolve(bad), None, "{bad}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("client"), root.join("redirect")).unwrap();
            assert_eq!(resolve("app/redirect"), None);
        }
    }
}
