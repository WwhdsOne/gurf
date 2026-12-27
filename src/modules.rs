//! Offline source lookup. Follow explicit module versions, never download missing dependencies.
use std::{
    cell::RefCell,
    collections::HashMap,
    env,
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

mod manifest;
use manifest::{Manifest, Target};

struct Module {
    mains: HashMap<String, PathBuf>,
    base: PathBuf,
    dependencies: Manifest,
    workspace: Manifest,
}

impl Module {
    fn read(dir: &Path) -> Option<Self> {
        Self::read_with(dir, env::var_os("GOWORK").as_deref().map(Path::new))
    }

    fn read_with(dir: &Path, work: Option<&Path>) -> Option<Self> {
        let (root, name) = crate::composites::module_root(dir)?;
        let mut module = Self {
            mains: HashMap::from([(name, root.to_owned())]),
            base: root.to_owned(),
            dependencies: Manifest::default(),
            workspace: Manifest::default(),
        };
        module.dependencies.extend(&root.join("go.mod"))?;
        let work_file = match work.and_then(Path::to_str) {
            Some("off") => None,
            None | Some("" | "auto") => dir
                .ancestors()
                .map(|p| p.join("go.work"))
                .find(|p| p.symlink_metadata().is_ok_and(|m| m.is_file())),
            _ => work.filter(|path| path.is_absolute()).map(Path::to_owned),
        };
        if let Some(path) = work_file {
            let mut work = Manifest::default();
            work.extend(&path)?;
            // A go.work above an unrelated checkout must not change its imports.
            let members: Vec<_> = work
                .uses
                .iter()
                .filter_map(|p| local_module(root, p))
                .collect();
            if members.iter().any(|p| p == root) {
                module.base = path.parent()?.into();
                module.workspace = work;
                for dir in members.into_iter().filter(|p| p != root) {
                    let (_, name) = crate::composites::module_root(&dir)?;
                    module.dependencies.extend(&dir.join("go.mod"))?;
                    module.mains.insert(name, dir);
                }
            }
        }
        Some(module)
    }

    fn resolve(&self, import: &str, cache: Option<&Path>) -> Option<PathBuf> {
        if !valid_import(import) {
            return None;
        }
        // Look for the longest matching module path, including a nested module
        // whose import path is a child of a main module.
        let mut prefix = import;
        loop {
            if let Some(root) = self.mains.get(prefix) {
                return crate::composites::package_dir(root, &import[prefix.len()..]);
            }
            if self.dependencies.versions.contains_key(prefix) {
                break;
            }
            let Some((parent, _)) = prefix.rsplit_once('/') else {
                break;
            };
            prefix = parent;
        }
        let vendor = self.base.join("vendor");
        if vendor.symlink_metadata().is_ok_and(|m| m.is_dir())
            && let Some(pkg) = crate::composites::package_dir(&vendor, &format!("/{import}"))
        {
            return Some(pkg);
        }
        let version = self.dependencies.versions.get(prefix)?;
        let target = self
            .workspace
            .replacement(prefix, version)
            .or_else(|| self.dependencies.replacement(prefix, version));
        let root = match target {
            Some(Target::Local(path)) => local_module(&self.base, path)?,
            Some(Target::Cache(name, v)) => cached_module(cache?, name, v)?,
            None => cached_module(cache?, prefix, version)?,
        };
        crate::composites::package_dir(&root, &import[prefix.len()..])
    }
}

fn valid_import(import: &str) -> bool {
    import.split('/').all(|part| {
        !part.is_empty()
            && !part.starts_with('.')
            && part != "vendor"
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    })
}

// Explicit replacements and workspace members may name siblings or absolute
// directories. Check every new component and require a regular go.mod at the
// selected root. Import suffixes never use these relaxed path rules.
fn local_module(base: &Path, target: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let common = base
        .ancestors()
        .find(|p| target.starts_with(p))
        .or_else(|| target.ancestors().last())?;
    let mut dir = common.to_owned();
    for component in target.strip_prefix(common).ok()?.components() {
        match component {
            Component::CurDir => continue,
            Component::ParentDir => {
                dir.pop();
            }
            Component::Normal(name) => {
                dir.push(name);
                if !dir.symlink_metadata().ok()?.is_dir() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    dir.join("go.mod")
        .symlink_metadata()
        .ok()?
        .is_file()
        .then_some(dir)
}

fn cached_module(cache: &Path, name: &str, version: &str) -> Option<PathBuf> {
    if !valid_import(name)
        || !version.starts_with('v')
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
    {
        return None;
    }
    let mut dir = cache.to_owned();
    let mut escaped = String::new();
    for ch in format!("{name}@{version}").chars() {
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
    Some(dir)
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
    use std::fs;

    fn write(root: &Path, file: &str, src: &str) {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, src).unwrap();
    }

    #[test]
    fn versioned_and_wildcard_replacements_are_selected_by_import_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let app = root.join("app");
        write(
            root,
            "app/go.mod",
            &format!(
                r#"module example.org/app
require (
    example.org/old v1.0.0
    example.org/new v1.0.0 // indirect
    example.org/keep v1.0.1
    example.org/gone v1.0.0
    example.org/fork v1.0.0
)
replace (
    example.org/old => ./absent
    example.org/old v1.0.0 => "../old tree" // selected by version
    example.org/new => "{}"
    example.org/keep v1.0.0 => ./absent
    example.org/gone => ../missing
)
replace example.org/fork => example.org/Fork v1.1.0-RC1
"#,
                root.join("new").display().to_string().replace('\\', "/")
            ),
        );
        for name in ["old tree", "new"] {
            write(root, &format!("{name}/go.mod"), "module example.org/fork\n");
            write(root, &format!("{name}/store/file.go"), "package store\n");
        }
        for dir in ["keep@v1.0.1", "gone@v1.0.0", "!fork@v1.1.0-!r!c1"] {
            fs::create_dir_all(root.join("cache/example.org").join(dir)).unwrap();
        }
        let module = Module::read(&app).unwrap();
        let cache = root.join("cache");
        let resolve = |s| module.resolve(s, Some(&cache));
        assert_eq!(
            resolve("example.org/old/store"),
            Some(root.join("old tree/store"))
        );
        assert_eq!(
            resolve("example.org/new/store"),
            Some(root.join("new/store"))
        );
        assert_eq!(
            resolve("example.org/keep"),
            Some(cache.join("example.org/keep@v1.0.1"))
        );
        assert_eq!(
            resolve("example.org/fork"),
            Some(cache.join("example.org/!fork@v1.1.0-!r!c1"))
        );
        assert_eq!(resolve("example.org/gone"), None);
        assert_eq!(resolve("example.org/old/../new"), None);
    }

    #[test]
    fn workspace_uses_members_and_overrides_relative_to_the_work_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let app = root.join("app");
        write(
            root,
            "app/go.mod",
            "module example.org/app\nrequire example.org/lib v1.0.0\nreplace example.org/lib v1.0.0 => ./lib\n",
        );
        write(root, "app/lib/go.mod", "module example.org/lib\n");
        write(root, "app/tools/go.mod", "module example.org/app/tools\n");
        write(root, "shared/go.mod", "module example.org/lib\n");
        write(
            root,
            "go.work",
            "use (\n./app\n./app/tools\n)\nreplace example.org/lib => ./shared\n",
        );
        write(root, "other.work", "use ./app\n");
        let auto = Module::read_with(&app, None).unwrap();
        assert_eq!(
            auto.resolve("example.org/app/tools", None),
            Some(app.join("tools"))
        );
        assert_eq!(
            auto.resolve("example.org/lib", None),
            Some(root.join("shared"))
        );
        for setting in [Path::new("off"), &root.join("other.work")] {
            let single = Module::read_with(&app, Some(setting)).unwrap();
            assert_eq!(single.resolve("example.org/app/tools", None), None);
            assert_eq!(
                single.resolve("example.org/lib", None),
                Some(app.join("lib"))
            );
        }
    }

    #[test]
    fn workspace_uses_its_own_vendor_tree_and_highest_declared_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let app = root.join("app");
        let cache = root.join("cache");
        write(root, "go.work", "use ./app\nuse ./sibling\n");
        write(
            root,
            "app/go.mod",
            "module app\nrequire example.org/dep v1.9.0\nrequire example.org/pre v1.0.0-rc.10\n",
        );
        write(
            root,
            "sibling/go.mod",
            "module sibling\nrequire example.org/dep v1.10.0 // indirect\nrequire example.org/pre v1.0.0-rc.2\n",
        );
        for dir in ["dep@v1.9.0", "dep@v1.10.0", "pre@v1.0.0-rc.10"] {
            fs::create_dir_all(cache.join("example.org").join(dir)).unwrap();
        }
        let workspace = Module::read_with(&app, Some(Path::new("auto"))).unwrap();
        let resolve = |path| workspace.resolve(path, Some(&cache));
        assert_eq!(
            resolve("example.org/dep"),
            Some(cache.join("example.org/dep@v1.10.0"))
        );
        assert_eq!(
            resolve("example.org/pre"),
            Some(cache.join("example.org/pre@v1.0.0-rc.10"))
        );
        let vendor = "vendor/example.org/dep";
        fs::create_dir_all(app.join(vendor)).unwrap();
        fs::create_dir_all(root.join(vendor)).unwrap();
        assert_eq!(resolve("example.org/dep"), Some(root.join(vendor)));
        let standalone = Module::read_with(&app, Some(Path::new("off"))).unwrap();
        assert_eq!(
            standalone.resolve("example.org/dep", Some(&cache)),
            Some(app.join(vendor))
        );
    }

    #[cfg(unix)]
    #[test]
    fn local_replacement_must_point_to_a_real_module_without_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            root,
            "app/go.mod",
            "module app\nrequire example.org/lib v1.0.0\nreplace example.org/lib => ../lib\n",
        );
        write(root, "actual/go.mod", "module example.org/lib\n");
        std::os::unix::fs::symlink(root.join("actual"), root.join("lib")).unwrap();
        let module = Module::read(&root.join("app")).unwrap();
        assert_eq!(module.resolve("example.org/lib", None), None);
    }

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
