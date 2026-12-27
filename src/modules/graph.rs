//! A lazy, offline subset of cmd/go/internal/modload.readModGraph. Only
//! follow require edges; no directory listings or dependency replace rules.
use super::{Manifest, Module, manifest::newer};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Mode {
    Root,
    Pruned,
    Full,
}

type Visit = (String, String, Mode);

#[derive(Default)]
struct Graph {
    selected: HashMap<String, String>,
    root_min: HashMap<String, String>,
    seen: HashSet<Visit>,
    pending: Vec<Visit>,
}

impl Graph {
    fn enqueue(&mut self, visit: Visit) {
        if self.seen.insert(visit.clone()) {
            self.pending.push(visit);
        }
    }

    fn require(&mut self, module: &Module, manifest: &Manifest, mode: Mode) {
        // A pre-1.17 module requests an unpruned walk of its entire subgraph.
        let full = mode == Mode::Full || !manifest.pruned;
        for (name, v) in &manifest.versions {
            if module.mains.contains_key(name)
                || module
                    .members
                    .iter()
                    .any(|m| m.excludes.iter().any(|(n, x)| n == name && x == v))
            {
                continue;
            }
            if self.selected.get(name).is_none_or(|prev| newer(v, prev)) {
                self.selected.insert(name.clone(), v.clone());
            }
            if mode == Mode::Root
                && !module.workspace.uses.is_empty()
                && self.root_min.get(name).is_none_or(|prev| newer(prev, v))
            {
                self.root_min.insert(name.clone(), v.clone());
            }
            // A lower version can require something the higher version dropped.
            // Traverse both. A visit is keyed by version AND pruning mode.
            if full || mode == Mode::Root {
                self.enqueue((
                    name.clone(),
                    v.clone(),
                    if full { Mode::Full } else { Mode::Pruned },
                ));
            }
        }
    }
}

impl Module {
    pub(super) fn selected(&self, cache: Option<&Path>) -> &HashMap<String, String> {
        self.graph.get_or_init(|| {
            let mut graph = Graph::default();
            for main in &self.members {
                graph.require(self, main, Mode::Root);
            }
            let mut summaries = HashMap::new();
            loop {
                while let Some((name, version, mode)) = graph.pending.pop() {
                    let Some(path) = self.dependency_path(&name, &version, cache, true) else {
                        continue;
                    };
                    let summary = summaries
                        .entry(path.clone())
                        .or_insert_with(|| Manifest::read(&path, false));
                    if let Some(summary) = summary {
                        graph.require(self, summary, mode);
                    }
                }
                // In a workspace an upgraded root can introduce dependencies
                // absent from the member's pruned requirements. Repeat only
                // for newly selected versions, including cascading upgrades.
                let upgrades: Vec<_> = graph
                    .root_min
                    .iter()
                    .filter_map(|(name, min)| {
                        let selected = graph.selected.get(name)?;
                        newer(selected, min).then(|| (name.clone(), selected.clone(), Mode::Root))
                    })
                    .collect();
                for upgrade in upgrades {
                    graph.enqueue(upgrade);
                }
                if graph.pending.is_empty() {
                    return graph.selected;
                }
            }
        })
    }
}
