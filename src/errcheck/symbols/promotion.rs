//! Find the nearest declaring type before substituting a member signature.
use super::{Bindings, HashMap, HashSet, Project, parts};

#[derive(Clone, Copy, Default)]
struct Path {
    pointer: bool,
    multiple: bool,
}

type Level = HashMap<String, Path>;

fn add(level: &mut Level, ty: String, path: Path) {
    level
        .entry(ty)
        .and_modify(|p| p.multiple = true)
        .or_insert(path);
}

impl Project<'_> {
    pub(super) fn owner(&mut self, receiver: &str, member: &str) -> Option<(String, bool)> {
        let ty = self.unalias(receiver.to_owned());
        let pointer = ty.starts_with('*');
        let key = ty.trim_start_matches('*');
        let (base, _) = parts(key);
        let (pkg, _) = base.rsplit_once('.')?;
        let api = self.api(pkg);
        let direct = format!("{base}.{member}");
        let interface = api.interfaces.contains(base);
        if pointer && interface {
            return None;
        }
        if api.funcs.contains_key(&direct) || api.values.contains_key(&direct) {
            return Some((key.to_owned(), pointer));
        }
        if !api.embedded.contains_key(base) {
            return None;
        }
        let mut pending = Level::from([(ty, Path::default())]);
        let mut visited = HashSet::new();
        let mut budget = 256 * 1024;
        while !pending.is_empty() {
            // Multiple paths at this depth are ambiguous. A path to a
            // previously visited depth is shadowed or cyclic.
            let mut level = Level::new();
            for (ty, mut path) in pending.drain() {
                let ty = self.unalias(ty);
                path.pointer |= ty.starts_with('*');
                let key = ty.trim_start_matches('*');
                if !visited.contains(key) {
                    add(&mut level, key.to_owned(), path);
                }
            }
            let mut owner = None;
            for (ty, path) in &level {
                let (base, _) = parts(ty);
                let declared = if let Some((pkg, _)) = base.rsplit_once('.') {
                    let api = self.api(pkg);
                    let key = format!("{base}.{member}");
                    api.funcs.contains_key(&key) || api.values.contains_key(&key)
                } else {
                    base == "error" && member == "Error"
                };
                if declared {
                    // Go coalesces identical method specifications when
                    // interfaces embed the same interface via multiple paths.
                    if interface {
                        return Some((ty.clone(), path.pointer));
                    }
                    if owner.is_some() || path.multiple {
                        return None;
                    }
                    owner = Some((ty.clone(), path.pointer));
                }
            }
            if owner.is_some() {
                return owner;
            }
            // Only materialize the next level when no direct match exists.
            for (ty, path) in level {
                let (base, args) = parts(&ty);
                let Some((pkg, _)) = base.rsplit_once('.') else {
                    continue;
                };
                let api = self.api(pkg);
                if let Some(parents) = api.embedded.get(base) {
                    let bindings = api
                        .parameters
                        .get(base)
                        .map_or_else(Bindings::default, |p| p.bind(args));
                    for parent in parents {
                        let child = bindings.apply(parent);
                        let cost = child.len() + std::mem::size_of::<(String, Path)>();
                        if cost > budget {
                            return None;
                        }
                        budget -= cost;
                        add(&mut pending, child, path);
                    }
                }
                visited.insert(ty);
            }
        }
        None
    }
}
