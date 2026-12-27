//! Bounded estimate of G101's zxcvbn-go v1.0.4 score. Track character
//! classes and runs without retaining source strings or using word lists.
#[derive(Default)]
pub(super) struct Score {
    classes: u8,
    run_classes: u8,
    first: char,
    last: char,
    step: i8,
    run: usize,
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
        if step == 2 || self.run >= 2 && self.step != step {
            self.finish_run();
        }
        if self.run == 0 {
            self.first = c;
            self.run_classes = 0;
        }
        self.run_classes |= group;
        self.last = c;
        self.run += 1;
        self.step = step;
    }

    fn finish_run(&mut self) {
        let n = std::mem::take(&mut self.run);
        if n < 3 {
            return;
        }
        // The upstream repeat matcher indexes by byte but counts runes.
        self.covered += n;
        self.bits += (n as f64).log2();
        let base = alphabet(self.run_classes).log2();
        if self.step == 0 {
            self.bits += base;
        } else {
            if !matches!(self.first, 'a' | '1') {
                self.bits += base + f64::from(self.first.is_ascii_uppercase());
            }
            self.bits += f64::from(self.step < 0);
        }
    }

    pub(super) fn bits(mut self, n: usize) -> f64 {
        if n == 0 {
            return 0.;
        }
        for _ in 0..self.used {
            self.observe(char::REPLACEMENT_CHARACTER);
        }
        self.finish_run();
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
