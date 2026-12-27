//! Read only source packages belonging to the caller's local module. Keep
//! exported summaries, not the imported source files or their SSA graphs.
use super::{File, HashMap, OnceCell, Path, Rc, Summary, declarations, solve};
use crate::{
    composites::{module_root, package_dir},
    go_build::dependency_sources,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
};

struct Exports {
    package: String,
    functions: HashMap<String, Rc<Summary>>,
}

#[derive(Default)]
pub(super) struct Aliases<'s> {
    explicit: OnceCell<HashMap<&'s str, &'s str>>,
    implicit: OnceCell<HashMap<String, &'s str>>,
}

impl<'s> Aliases<'s> {
    pub(super) fn lookup(
        &self,
        resolver: &Resolver,
        f: &File<'s>,
        at: usize,
    ) -> Option<Rc<Summary>> {
        let alias = f.text(at);
        if alias == "_" {
            return None;
        }
        let explicit = self.explicit.get_or_init(|| {
            let mut names = HashMap::new();
            for (token, _, path) in crate::staticcheck::imports(f) {
                let prev = f.text(token - 1);
                if prev != "import" && super::ident(prev) && prev != "_" {
                    names.entry(prev).and_modify(|p| *p = "").or_insert(path);
                }
            }
            names
        });
        let path = if let Some(path) = explicit.get(alias) {
            *path
        } else {
            // The default name is the package clause, not necessarily the
            // path basename. Resolve clauses without summarizing every import.
            let implicit = self.implicit.get_or_init(|| {
                let mut names = HashMap::new();
                for (token, _, path) in crate::staticcheck::imports(f) {
                    let prev = f.text(token - 1);
                    if prev != "import" && (super::ident(prev) || prev == ".") {
                        continue;
                    }
                    if let Some(name) = resolver.name(path) {
                        names.entry(name).and_modify(|p| *p = "").or_insert(path);
                    }
                }
                names
            });
            *implicit.get(alias)?
        };
        let exports = resolver.get(path)?;
        exports.functions.get(f.text(at + 2)).cloned()
    }
}

pub(super) struct Resolver {
    from: PathBuf,
    module: OnceCell<Option<(PathBuf, String)>>,
    cache: RefCell<HashMap<String, Option<Rc<Exports>>>>,
    names: RefCell<HashMap<String, Option<String>>>,
    depth: Cell<usize>,
    bytes: Cell<usize>,
    files: Cell<usize>,
}

impl Resolver {
    pub(super) fn new(dir: Option<&Path>) -> Self {
        Self {
            from: dir
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
                .to_owned(),
            module: OnceCell::new(),
            cache: RefCell::new(HashMap::new()),
            names: RefCell::new(HashMap::new()),
            depth: Cell::new(0),
            bytes: Cell::new(8 * 1024 * 1024),
            files: Cell::new(512),
        }
    }

    fn directory(&self, path: &str) -> Option<PathBuf> {
        let (root, module) = self
            .module
            .get_or_init(|| {
                let abs = self.from.canonicalize().ok()?;
                let (root, name) = module_root(&abs)?;
                Some((root.to_owned(), name))
            })
            .as_ref()?;
        let rest = path.strip_prefix(module)?;
        if !rest.is_empty() && !rest.starts_with('/') {
            return None;
        }
        package_dir(root, rest)
    }

    fn name(&self, path: &str) -> Option<String> {
        if let Some(value) = self.cache.borrow().get(path) {
            return value.as_ref().map(|p| p.package.clone());
        }
        if let Some(value) = self.names.borrow().get(path) {
            return value.clone();
        }
        let dir = self.directory(path)?;
        if self.names.borrow().len() >= 128 {
            return None;
        }
        self.names.borrow_mut().insert(path.into(), None);
        let src = dependency_sources(&dir).ok()?.next()?;
        self.bytes.set(self.bytes.get().checked_sub(src.len())?);
        let f = File::parse(&src).ok()?;
        let name = (f.text(0) == "package").then(|| f.text(1).to_owned());
        self.names.borrow_mut().insert(path.into(), name.clone());
        name
    }

    fn get(&self, path: &str) -> Option<Rc<Exports>> {
        if let Some(value) = self.cache.borrow().get(path) {
            return value.clone();
        }
        if self.depth.get() >= 16 || self.cache.borrow().len() >= 48 {
            return None;
        }
        // Reserve the slot first: re-entry through an invalid import cycle
        // yields unknown rather than a partial purity claim.
        let dir = self.directory(path)?;
        self.cache.borrow_mut().insert(path.into(), None);
        self.depth.set(self.depth.get() + 1);
        let result = self.load(&dir);
        self.depth.set(self.depth.get() - 1);
        let package = Rc::new(result?);
        self.cache
            .borrow_mut()
            .insert(path.into(), Some(package.clone()));
        Some(package)
    }

    fn load(&self, dir: &Path) -> Option<Exports> {
        let mut sources = Vec::new();
        for text in dependency_sources(dir).ok()? {
            self.bytes.set(self.bytes.get().checked_sub(text.len())?);
            self.files.set(self.files.get().checked_sub(1)?);
            sources.push(text);
        }
        let files: Vec<_> = sources
            .iter()
            .map(|src| Some((dir, File::parse(src).ok()?)))
            .collect::<Option<_>>()?;
        let package = files.first()?.1.text(1);
        if files
            .iter()
            .any(|(_, f)| f.text(0) != "package" || f.text(1) != package)
        {
            return None;
        }
        let indexes: Vec<_> = (0..files.len()).collect();
        let (names, functions) = declarations(&files, &indexes);
        let graphs: Vec<_> = indexes.iter().map(|_| OnceCell::new()).collect();
        let aliases: Vec<_> = indexes.iter().map(|_| Aliases::default()).collect();
        let mut roots: Vec<_> = names
            .iter()
            .filter(|(name, _)| name.starts_with(char::is_uppercase))
            .filter_map(|(&name, &id)| Some((name, id?)))
            .collect();
        roots.sort_unstable_by_key(|p| p.1);
        let mut summaries = solve(
            &files,
            &functions,
            &names,
            &graphs,
            roots.iter().map(|p| p.1),
            self,
            &aliases,
        );
        let functions = roots
            .into_iter()
            .filter_map(|(name, id)| Some((name.to_owned(), Rc::new(summaries[id].take()?))))
            .collect();
        Some(Exports {
            package: package.to_owned(),
            functions,
        })
    }
}
