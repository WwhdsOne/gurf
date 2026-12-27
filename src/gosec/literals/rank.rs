//! Local G101 score adjustment for the upstream English and name frequencies.
//! The trie holds public language data. Analysis retains only trie offsets,
//! case counts and prefix costs, never a query string or a list of matches.
use std::{collections::HashMap, sync::LazyLock};

#[derive(Default)]
struct Node {
    child: u32,
    sibling: u32,
    rank: u16,
    byte: u8,
}

struct Dictionary(Vec<Node>);

impl Dictionary {
    fn step(&self, at: u32, byte: u8) -> Option<u32> {
        let mut next = self.0[at as usize].child;
        while next != 0 {
            let node = &self.0[next as usize];
            if node.byte == byte {
                return Some(next);
            }
            next = node.sibling;
        }
        None
    }

    fn insert(&mut self, word: &str, rank: u16) {
        let mut at = 0;
        for byte in word.bytes() {
            at = self.step(at, byte).unwrap_or_else(|| {
                let id = self.0.len() as u32;
                let sibling = self.0[at as usize].child;
                self.0.push(Node {
                    byte,
                    sibling,
                    ..Node::default()
                });
                self.0[at as usize].child = id;
                id
            });
        }
        let slot = &mut self.0[at as usize].rank;
        if *slot == 0 || rank < *slot {
            *slot = rank;
        }
    }
}

static WORDS: LazyLock<Dictionary> = LazyLock::new(|| {
    let mut dict = Dictionary(vec![Node::default()]);
    for source in [
        include_str!("data/English.json"),
        include_str!("data/FemaleNames.json"),
        include_str!("data/MaleNames.json"),
        include_str!("data/Surnames.json"),
    ] {
        let table: HashMap<&str, Vec<&str>> =
            serde_json::from_str(source).expect("bundled language frequencies");
        for (index, word) in table["List"].iter().enumerate() {
            dict.insert(
                word,
                u16::try_from(index + 1).expect("language rank fits in u16"),
            );
        }
    }
    dict
});

#[derive(Default)]
struct Prefix {
    node: u32,
    before: f64,
    initial_upper: bool,
    upper: u8,
    lower: u8,
    length: u8,
}

impl Prefix {
    fn case_bits(&self) -> f64 {
        if self.upper == 0 {
            return 0.;
        }
        if self.upper == self.length || (self.initial_upper && self.upper == 1) {
            return 1.;
        }
        let n = self.upper + self.lower;
        let mut total: f64 = 1.;
        let mut choose = 1.;
        for k in 1..=self.upper.min(self.lower) {
            choose *= f64::from(n + 1 - k) / f64::from(k);
            total += choose;
        }
        total.log2()
    }
}

#[derive(Default)]
pub(super) struct Ranked {
    cost: f64,
    run: super::entropy::Run,
    before_run: f64,
    // At most one prefix at each depth of the fixed vocabulary.
    active: Vec<Prefix>,
}

impl Ranked {
    pub(super) fn push(&mut self, byte: u8, unit: f64) {
        self.advance(&WORDS, byte, unit);
    }

    fn advance(&mut self, dict: &Dictionary, byte: u8, unit: f64) {
        // A single optimal split can contain both a word and a repeated run.
        if byte.is_ascii() {
            self.run.push(char::from(byte));
            if self.run.starts_here() {
                self.before_run = self.cost;
            }
        } else {
            self.run = Default::default();
        }
        // Normalize typography while looking up English words. Never materialize
        // alternate spellings or retain a copy of a source literal.
        let byte = match byte {
            b'!' | b'1' => b'i',
            b'+' | b'7' => b't',
            b'@' | b'4' => b'a',
            b'0' => b'o',
            b'3' => b'e',
            b'$' | b'5' => b's',
            b'8' => b'b',
            _ => byte,
        };
        let upper = byte.is_ascii_uppercase();
        let lower = byte.is_ascii_lowercase();
        self.active.push(Prefix {
            before: self.cost,
            initial_upper: upper,
            ..Prefix::default()
        });
        self.cost += unit;
        if let Some((_, bits)) = self.run.cost() {
            self.cost = self.cost.min(self.before_run + bits);
        }
        self.active.retain_mut(|p| {
            let Some(id) = dict.step(p.node, byte.to_ascii_lowercase()) else {
                return false;
            };
            p.node = id;
            p.length += 1;
            p.upper += u8::from(upper);
            p.lower += u8::from(lower);
            let node = &dict.0[id as usize];
            // Minimum cost among all splits ending at this byte, not just
            // the longest match. Rank is one-based in each source.
            if node.rank != 0 {
                self.cost = self
                    .cost
                    .min(p.before + f64::from(node.rank).log2() + p.case_bits());
            }
            node.child != 0
        });
    }

    pub(super) fn bits(&self) -> f64 {
        (self.cost * 1000.).round() / 1000.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_labels_take_the_cheapest_split_across_sources() {
        let mut dict = Dictionary(vec![Node::default()]);
        dict.insert("tile", 16);
        dict.insert("tiles", 2);
        dict.insert("sand", 4);
        dict.insert("tile", 4);
        let bits = |text: &str| {
            let mut state = Ranked::default();
            for b in text.bytes() {
                state.advance(&dict, b, 6.);
            }
            state.bits()
        };
        // Extending the first match one character further would miss the second.
        assert_eq!(bits("tilesand"), 4.);
        assert_eq!(bits("TileSAND"), 6.);
        assert_eq!(bits("TiLe"), 5.459);
        assert_eq!(bits("tile.sand"), 10.);
        assert_eq!(bits("+!le.sand"), 10.);
        assert_eq!(bits("tile.XXXX"), 14.7);
        assert_eq!(bits("XXXX.tile"), 14.7);
    }

    #[test]
    fn live_state_is_bounded_by_word_length_not_annotation_size() {
        let mut state = Ranked::default();
        for b in b"artwork".iter().copied().cycle().take(1 << 17) {
            state.push(b, 5.);
            assert!(state.active.len() <= 22);
        }
        assert!(state.bits().is_finite());
    }
}
