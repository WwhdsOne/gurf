use std::collections::{HashMap, HashSet};

// A variable is identified by its declaration token, a write by its LHS.
// Only the first read and the last pending write can cross a block boundary.
#[derive(Default)]
struct Block {
    successors: Vec<usize>,
    live: HashSet<usize>,
    pending: HashMap<usize, Option<usize>>,
    overwritten: Vec<usize>,
}

pub(super) struct Flow {
    blocks: Vec<Block>,
    pub current: usize,
}

impl Flow {
    pub fn new() -> Self {
        Self {
            blocks: vec![Block::default()],
            current: 0,
        }
    }
    pub fn fresh(&mut self) -> usize {
        let id = self.blocks.len();
        self.blocks.push(Block::default());
        id
    }
    pub fn edge(&mut self, from: usize, to: usize) {
        self.blocks[from].successors.push(to);
    }
    pub fn then(&mut self, next: usize) {
        self.edge(self.current, next);
        self.current = next;
    }
    pub fn read(&mut self, var: usize) {
        let b = &mut self.blocks[self.current];
        if b.pending.insert(var, None).is_none() {
            b.live.insert(var);
        }
    }
    pub fn write(&mut self, var: usize, at: usize) {
        let b = &mut self.blocks[self.current];
        if let Some(Some(prev)) = b.pending.insert(var, Some(at)) {
            b.overwritten.push(prev);
        }
    }

    // Only reachable predecessors may contribute a live read or a phi input.
    pub fn incoming(&self) -> (Vec<bool>, Vec<Vec<usize>>) {
        let mut incoming = vec![vec![]; self.blocks.len()];
        let mut seen = vec![false; self.blocks.len()];
        let mut stack = vec![0];
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            let b = &self.blocks[i];
            for &j in &b.successors {
                incoming[j].push(i);
                stack.push(j);
            }
        }
        (seen, incoming)
    }

    // A variable stops propagating at the nearest write on each path,
    // including loop backedges.
    pub fn dead(mut self, escaped: &HashSet<usize>) -> Vec<usize> {
        let (seen, incoming) = self.incoming();
        let mut work = vec![];
        for (i, b) in self.blocks.iter().enumerate() {
            if seen[i] {
                work.extend(b.live.iter().map(|&v| (i, v)));
            }
        }
        while let Some((i, var)) = work.pop() {
            for &j in &incoming[i] {
                let b = &mut self.blocks[j];
                if let Some(write) = b.pending.get_mut(&var) {
                    *write = None;
                } else if b.live.insert(var) {
                    work.push((j, var));
                }
            }
        }
        let mut dead = vec![];
        for (i, b) in self.blocks.into_iter().enumerate() {
            if seen[i] {
                dead.extend(b.overwritten);
                for (var, write) in b.pending {
                    if !escaped.contains(&var) {
                        dead.extend(write);
                    }
                }
            }
        }
        dead
    }
}
