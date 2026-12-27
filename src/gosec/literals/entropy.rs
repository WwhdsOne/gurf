//! Bounded estimate of G101's zxcvbn-go v1.0.4 score. Track character
//! classes and runs without retaining source strings.
#[derive(Default)]
pub(super) struct Score {
    classes: u8,
    run: Run,
    covered: usize,
    bits: f64,
    date: [u8; 3],
    part: usize,
    pending: [u8; 4],
    used: usize,
}

fn class(c: char) -> u8 {
    if c.is_lowercase() {
        1
    } else if c.is_uppercase() {
        2
    } else if c.is_numeric() {
        4
    } else {
        8
    }
}

fn alphabet(classes: u8) -> f64 {
    [26., 26., 10., 33.]
        .into_iter()
        .enumerate()
        .filter(|(i, _)| classes & (1 << i) != 0)
        .map(|(_, n)| n)
        .sum()
}

impl Score {
    pub(super) fn per_byte(&self) -> f64 {
        let mask = self.classes | if self.used > 0 { 8 } else { 0 };
        alphabet(mask).max(1.).log2()
    }

    // Go truncates bytes before ranging over runes. An incomplete UTF-8
    // suffix contributes one replacement character per remaining byte.
    pub(super) fn push(&mut self, b: u8) {
        if self.used == 0 && b.is_ascii() {
            self.observe(char::from(b));
            return;
        }
        self.pending[self.used] = b;
        self.used += 1;
        while self.used > 0 {
            match std::str::from_utf8(&self.pending[..self.used]) {
                Ok(s) => {
                    let c = s.chars().next().unwrap();
                    self.observe(c);
                    self.used = 0;
                }
                Err(e) if e.error_len().is_none() => break,
                Err(_) => {
                    self.observe(char::REPLACEMENT_CHARACTER);
                    self.pending.copy_within(1..self.used, 0);
                    self.used -= 1;
                }
            }
        }
    }

    fn observe(&mut self, c: char) {
        let group = class(c);
        self.classes |= group;
        if self.part < 3 {
            if c.is_ascii_digit() && self.date[self.part] < 4 {
                self.date[self.part] += 1;
            } else if matches!(c, '-' | '/' | '\\' | '_' | '.' | ' ') {
                self.part += 1;
            } else {
                self.part = 3;
            }
        }
        if let Some((n, bits)) = self.run.push(c) {
            self.covered += n;
            self.bits += bits;
        }
    }

    pub(super) fn bits(mut self, n: usize) -> f64 {
        if n == 0 {
            return 0.;
        }
        for _ in 0..self.used {
            self.observe(char::REPLACEMENT_CHARACTER);
        }
        if let Some((len, bits)) = self.run.cost() {
            self.covered += len;
            self.bits += bits;
        }
        let mut score = self.bits + (n - self.covered) as f64 * alphabet(self.classes).log2();
        // Best-effort date shape: day and month with a year on either side.
        let [a, b, c] = self.date;
        if self.part == 2 && matches!(a.min(c), 1 | 2) && matches!(b, 1 | 2) && a.max(c) >= 2 {
            let years = if a.max(c) > 2 { 119.0f64 } else { 100.0 };
            score = score.min((31. * 12. * years).log2() + 2.);
        }
        (score * 1000.).round() / 1000.
    }
}

#[derive(Default)]
pub(super) struct Run {
    classes: u8,
    first: char,
    last: char,
    step: i8,
    len: usize,
}

impl Run {
    pub(super) fn push(&mut self, c: char) -> Option<(usize, f64)> {
        let group = class(c);
        let step = if c.eq_ignore_ascii_case(&self.last) {
            0
        } else if c.is_ascii_alphanumeric()
            && class(self.last) == group
            && (self.last as u32).abs_diff(c as u32) == 1
        {
            if c > self.last { 1 } else { -1 }
        } else {
            2
        };
        let reset = self.len == 0 || step == 2 || self.len >= 2 && self.step != step;
        let previous = if reset { self.cost() } else { None };
        if reset {
            self.len = 0;
            self.first = c;
            self.classes = 0;
        }
        self.classes |= group;
        self.last = c;
        self.len += 1;
        self.step = step;
        previous
    }

    pub(super) fn starts_here(&self) -> bool {
        self.len == 1
    }

    pub(super) fn cost(&self) -> Option<(usize, f64)> {
        if self.len < 3 {
            return None;
        }
        // The upstream repeat matcher indexes by byte but counts runes.
        let mut bits = (self.len as f64).log2();
        let base = alphabet(self.classes).log2();
        if self.step == 0 {
            bits += base;
        } else {
            if !matches!(self.first, 'a' | '1') {
                bits += base + f64::from(self.first.is_ascii_uppercase());
            }
            bits += f64::from(self.step < 0);
        }
        Some((self.len, bits))
    }
}
