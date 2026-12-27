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

mod graph;
mod manifest;
use manifest::{Manifest, Target};
use std::sync::{Arc, Mutex, OnceLock};

struct Module {
    mains: HashMap<String, PathBuf>,
    base: PathBuf,
    members: Vec<Manifest>,
    workspace: Manifest,
    graph: OnceLock<HashMap<String, String>>,
}

impl Module {
    fn read(dir: &Path) -> Option<Arc<Self>> {
        Self::read_with(dir, env::var_os("GOWORK").as_deref().map(Path::new))
    }

    fn read_with(dir: &Path, work: Option<&Path>) -> Option<Arc<Self>> {
        let (root, name) = crate::composites::module_root(dir)?;
        let work_file = match work.and_then(Path::to_str) {
            Some("off") => None,
            None | Some("" | "auto") => dir
                .ancestors()
                .map(|p| p.join("go.work"))
                .find(|p| p.symlink_metadata().is_ok_and(|m| m.is_file())),
            _ => work.filter(|path| path.is_absolute()).map(Path::to_owned),
        };
        // Directory workers share one lazy graph per module and workspace.
        // Do not hold a global lock while reading files from disk.
        type Key = (PathBuf, Option<PathBuf>);
        static MODULES: LazyLock<Mutex<HashMap<Key, Arc<Module>>>> = LazyLock::new(Mutex::default);
        let key = (root.to_owned(), work_file);
        if let Some(module) = MODULES.lock().ok()?.get(&key) {
            return Some(module.clone());
        }
        let mut module = Self {
            mains: HashMap::from([(name, root.to_owned())]),
            base: root.to_owned(),
            members: vec![Manifest::read(&root.join("go.mod"), true)?],
            workspace: Manifest::default(),
            graph: OnceLock::new(),
        };
        if let Some(path) = &key.1 {
            let work = Manifest::read(path, true)?;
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
                    module
                        .members
                        .push(Manifest::read(&dir.join("go.mod"), true)?);
                    module.mains.insert(name, dir);
                }
            }
        }
        Some(
            MODULES
                .lock()
                .ok()?
                .entry(key)
                .or_insert_with(|| Arc::new(module))
                .clone(),
        )
    }

    fn resolve(&self, import: &str, cache: Option<&Path>) -> Option<PathBuf> {
        if !valid_import(import) {
            return None;
        }
        let prefixes = || std::iter::successors(Some(import), |s| s.rsplit_once('/').map(|p| p.0));
        let mut declared = false;
        let mut replaced = false;
        for prefix in prefixes() {
            if let Some(root) = self.mains.get(prefix) {
                if let Some(path) = crate::composites::package_dir(root, &import[prefix.len()..]) {
                    return Some(path);
                }
                break;
            }
            replaced |=
                self.workspace.replaces(prefix) || self.members.iter().any(|m| m.replaces(prefix));
            if self.members.iter().any(|m| m.versions.contains_key(prefix)) {
                declared = true;
                break;
            }
        }
        let vendor = self.base.join("vendor");
        if vendor.symlink_metadata().is_ok_and(|m| m.is_dir())
            && let Some(pkg) = crate::composites::package_dir(&vendor, &format!("/{import}"))
        {
            return Some(pkg);
        }
        if !declared && !replaced && !import.split('/').next()?.contains('.') {
            return None; // Standard library.
        }
        // A tidy, pruned main module already declares its selected versions.
        let main = self.members.first()?;
        let versions = if declared
            && main.pruned
            && self.workspace.uses.is_empty()
            && main.excludes.is_empty()
        {
            &main.versions
        } else {
            self.selected(cache)
        };
        let (name, version) = prefixes().find_map(|n| versions.get(n).map(|v| (n, v)))?;
        let root = self.dependency_path(name, version, cache, false)?;
        crate::composites::package_dir(&root, &import[name.len()..])
    }

    fn dependency_path(
        &self,
        name: &str,
        version: &str,
        cache: Option<&Path>,
        manifest: bool,
    ) -> Option<PathBuf> {
        let resolve = |target: &Target| match target {
            Target::Local(path) => {
                let root = local_module(&self.base, path)?;
                Some(if manifest { root.join("go.mod") } else { root })
            }
            Target::Cache(name, v) => cached_module(cache?, name, v, manifest),
        };
        if let Some(target) = self.workspace.replacement(name, version) {
            return resolve(target);
        }
        let mut targets = self
            .members
            .iter()
            .filter_map(|m| m.replacement(name, version));
        let Some(first) = targets.next() else {
            return cached_module(cache?, name, version, manifest);
        };
        // Go rejects diverging member replacements without a workspace
        // override. Don't make the inferred API depend on the caller's module.
        let root = resolve(first)?;
        targets
            .all(|t| resolve(t).as_ref() == Some(&root))
            .then_some(root)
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

fn cached_module(cache: &Path, name: &str, version: &str, manifest: bool) -> Option<PathBuf> {
    if !valid_import(name)
        || !version.starts_with('v')
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
    {
        return None;
    }
    let mut escaped = String::new();
    for ch in format!("{name}@{version}").chars() {
        if ch.is_ascii_uppercase() {
            escaped.push('!');
        }
        escaped.push(ch.to_ascii_lowercase());
    }
    let checked = |path: &str| {
        let mut dir = cache.to_owned();
        for part in path.split('/') {
            dir.push(part);
            if !dir.symlink_metadata().ok()?.is_dir() {
                return None;
            }
        }
        Some(dir)
    };
    // Go often caches only the .mod for a version displaced by a later
    // requirement. Its edges still participate in minimal version selection.
    if manifest {
        let (module, v) = escaped.rsplit_once('@')?;
        if let Some(dir) = checked(&format!("cache/download/{module}/@v")) {
            let file = dir.join(format!("{v}.mod"));
            if file.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Some(file);
            }
        }
    }
    let dir = checked(&escaped)?;
    Some(if manifest { dir.join("go.mod") } else { dir })
}

pub fn package_dir(dir: &Path, import: &str) -> Option<PathBuf> {
    type Last = Option<(PathBuf, Option<Arc<Module>>)>;
    thread_local! {
        static MODULE: RefCell<Last> = const { RefCell::new(None) };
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
    fn old_graph_follows_metadata_only_versions_and_breaks_cycles() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let cache = root.join("mods");
        write(
            root,
            "app/go.mod",
            "module app\ngo 1.16\nrequire example.org/A v1.0.0\nrequire example.org/b v1.0.0\nreplace example.org/b => ../b\nexclude example.org/c v1.3.0\n",
        );
        write(
            root,
            "b/go.mod",
            "module example.org/b\nrequire example.org/A v1.1.0\nrequire example.org/c v1.3.0\nreplace example.org/c => ./wrong\n",
        );
        write(root, "b/wrong/go.mod", "module example.org/c\n");
        write(
            &cache,
            "cache/download/example.org/!a/@v/v1.0.0.mod",
            "module example.org/A\nrequire example.org/c v1.2.0\n",
        );
        write(
            &cache,
            "example.org/!a@v1.1.0/go.mod",
            "module example.org/A\nrequire example.org/c v1.1.0\n",
        );
        write(
            &cache,
            "example.org/c@v1.2.0/go.mod",
            "module example.org/c\nrequire example.org/b v1.0.0\n",
        );
        let m = Module::read(&root.join("app")).unwrap();
        assert_eq!(
            m.resolve("example.org/A", Some(&cache)),
            Some(cache.join("example.org/!a@v1.1.0"))
        );
        assert_eq!(
            m.resolve("example.org/c", Some(&cache)),
            Some(cache.join("example.org/c@v1.2.0"))
        );
    }

    #[test]
    fn pruned_module_defers_graph_until_an_unknown_external_import() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            root,
            "app/go.mod",
            "module app\ngo 1.20\nrequire example.org/a v1.0.0\n",
        );
        for (name, next) in [("a", "b"), ("b", "c"), ("c", "a")] {
            write(
                root,
                &format!("example.org/{name}@v1.0.0/go.mod"),
                &format!("module example.org/{name}\ngo 1.20\nrequire example.org/{next} v1.0.0\n"),
            );
        }
        let m = Module::read(&root.join("app")).unwrap();
        assert_eq!(m.resolve("net/http", Some(root)), None);
        assert_eq!(
            m.resolve("example.org/a", Some(root)),
            Some(root.join("example.org/a@v1.0.0"))
        );
        assert!(m.graph.get().is_none());
        assert_eq!(
            m.resolve("example.org/b", Some(root)),
            Some(root.join("example.org/b@v1.0.0"))
        );
        assert_eq!(m.resolve("example.org/c", Some(root)), None);
    }

    #[test]
    fn workspace_reloads_upgraded_roots_and_their_dependencies() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "go.work", "go 1.22\nuse ./one\nuse ./two\n");
        write(
            root,
            "one/go.mod",
            "module one\ngo 1.22\nrequire x.org/a v1.0.0\nrequire x.org/b v1.0.0\n",
        );
        write(
            root,
            "two/go.mod",
            "module two\ngo 1.22\nrequire x.org/a v1.1.0\n",
        );
        for (name, version, deps) in [
            ("a", "1.0", ""),
            ("a", "1.1", "require x.org/c v1.0.0"),
            ("c", "1.0", "require x.org/b v1.2.0"),
            ("b", "1.0", ""),
            ("b", "1.2", "require x.org/d v1.0.0"),
            ("d", "1.0", "require x.org/b v1.2.0"),
        ] {
            write(
                root,
                &format!("x.org/{name}@v{version}.0/go.mod"),
                &format!("module x.org/{name}\ngo 1.22\n{deps}\n"),
            );
        }
        let m = Module::read_with(&root.join("one"), None).unwrap();
        assert_eq!(
            m.resolve("x.org/b", Some(root)),
            Some(root.join("x.org/b@v1.2.0"))
        );
        assert_eq!(
            m.resolve("x.org/d", Some(root)),
            Some(root.join("x.org/d@v1.0.0"))
        );
    }

    #[test]
    fn conflicting_member_replacements_require_an_override() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for member in ["a", "b"] {
            write(
                root,
                &format!("{member}/go.mod"),
                &format!("module {member}\nrequire x.org/lib v1.0.0\nreplace x.org/lib => ./lib\n"),
            );
            write(root, &format!("{member}/lib/go.mod"), "module x.org/lib\n");
        }
        write(root, "go.work", "use ./a\nuse ./b\n");
        write(
            root,
            "fixed.work",
            "use ./a\nuse ./b\nreplace x.org/lib => ./a/lib\n",
        );
        for member in ["a", "b"] {
            let dir = root.join(member);
            let conflict = Module::read_with(&dir, None).unwrap();
            assert_eq!(conflict.resolve("x.org/lib", None), None);
            let fixed = Module::read_with(&dir, Some(&root.join("fixed.work"))).unwrap();
            assert_eq!(fixed.resolve("x.org/lib", None), Some(root.join("a/lib")));
        }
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
