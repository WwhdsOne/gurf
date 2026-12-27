//! Go integer operations and exact untyped decimal/hexadecimal fractions.
//! Bound both operands and results before an exponent or shift allocates.
use super::{Budget, Scalar, wide::Wide};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, ToPrimitive, Zero};

// go/constant preserves rational arithmetic for small fractions.
pub(super) const RATIONAL_BITS: u64 = 1 << 12;

// Going through f64 can turn a value just above or below an f32 midpoint
// into an exact tie. Compare the original fraction only at such midpoints.
fn single_precision(q: &BigRational) -> Option<BigRational> {
    let wide = q.to_f64()?;
    let mut near = wide as f32;
    let other = if wide > f64::from(near) {
        near.next_up()
    } else {
        near.next_down()
    };
    if wide.is_finite() && wide == (f64::from(near) + f64::from(other)) * 0.5 {
        let middle = BigRational::from_float(wide)?;
        if (other > near && q > &middle) || (other < near && q < &middle) {
            near = other;
        }
    }
    BigRational::from_float(near)
}

impl Scalar {
    pub(super) fn number(raw: &str, budget: &mut Budget) -> Option<Self> {
        // Go 1.27 types2/literals.go limits numeric source length.
        if raw.len() > 10_000 {
            return None;
        }
        budget.charge(1 + (raw.len() as u64).div_ceil(16).pow(2))?;
        let clean = raw.replace('_', "");
        let hex = clean.starts_with("0x") || clean.starts_with("0X");
        let is_float = clean.contains('.')
            || if hex {
                clean.contains(['p', 'P'])
            } else {
                clean.contains(['e', 'E'])
            };
        if !is_float {
            let (base, digits) = match clean.as_bytes() {
                [b'0', b'x' | b'X', ..] => (16, &clean[2..]),
                [b'0', b'o' | b'O', ..] => (8, &clean[2..]),
                [b'0', b'b' | b'B', ..] => (2, &clean[2..]),
                [b'0', ..] => (8, clean.as_str()),
                _ => (10, clean.as_str()),
            };
            return Some(Self::Int(BigInt::parse_bytes(digits.as_bytes(), base)?));
        }
        let digits = if hex { &clean[2..] } else { &clean };
        let (mantissa, exponent) =
            if let Some((m, e)) = digits.split_once(if hex { ['p', 'P'] } else { ['e', 'E'] }) {
                (m, e.parse::<i64>().ok()?)
            } else {
                (digits, 0)
            };
        let fraction = mantissa
            .split_once('.')
            .map_or(0, |(_, digits)| digits.len() as i64);
        let exp = exponent.checked_sub(fraction * if hex { 4 } else { 1 })?;
        let significant = BigInt::parse_bytes(
            mantissa.replace('.', "").as_bytes(),
            if hex { 16 } else { 10 },
        )?;
        let magnitude = exp.unsigned_abs();
        let steps = u64::from(magnitude.checked_ilog2().unwrap_or(0));
        budget.charge(64 * (steps + 1))?;
        if magnitude > RATIONAL_BITS + significant.bits() {
            let wide = Wide::literal(significant, exp, hex)?;
            // A literal that underflows is parsed as rational zero. A
            // zero produced by wide arithmetic retains wide precision.
            return Some(if wide.coeff.is_zero() {
                Self::Real(BigRational::zero())
            } else {
                Self::Wide(wide)
            });
        }
        let scale = BigInt::from(if hex { 2 } else { 10 }).pow(magnitude as u32);
        let value = if exp < 0 {
            BigRational::new(significant, scale)
        } else {
            BigRational::from_integer(significant * scale)
        };
        let magnitude = value.numer().bits().abs_diff(value.denom().bits());
        if magnitude >= RATIONAL_BITS - 1 {
            let wide = Wide::from_ratio(value.clone())?;
            if wide.exponent().unsigned_abs() >= RATIONAL_BITS {
                return Some(Self::Wide(wide));
            }
        }
        Some(Self::Real(value))
    }

    pub(super) fn limbs(&self) -> u64 {
        match self {
            Self::Int(n) => n.bits().div_ceil(64),
            Self::Real(q) => (q.numer().bits() + q.denom().bits()).div_ceil(64),
            Self::Wide(_) => 8,
            Self::Text(s) => s.len().div_ceil(8) as u64,
        }
    }

    fn wide(self) -> Option<Wide> {
        if let Self::Wide(w) = self {
            Some(w)
        } else {
            Wide::from_ratio(self.rational()?)
        }
    }

    fn integer(self) -> Option<BigInt> {
        match self {
            Self::Int(n) => Some(n),
            Self::Real(q) if q.is_integer() => Some(q.to_integer()),
            Self::Wide(w) => w.integer(),
            _ => None,
        }
    }
    fn rational(self) -> Option<BigRational> {
        match self {
            Self::Int(n) => Some(BigRational::from_integer(n)),
            Self::Real(q) => Some(q),
            Self::Wide(w) => w.concrete(),
            _ => None,
        }
    }

    pub(super) fn converted(self, base: &str) -> Option<Self> {
        match base {
            "float32" | "float64" => {
                let q = self.rational()?;
                let value = if base == "float32" {
                    single_precision(&q)?
                } else {
                    BigRational::from_float(q.to_f64()?)?
                };
                Some(Self::Real(value))
            }
            "string" => match self {
                Self::Text(_) => Some(self),
                _ => {
                    let ch = self
                        .integer()?
                        .to_u32()
                        .and_then(char::from_u32)
                        .unwrap_or(char::REPLACEMENT_CHARACTER);
                    Some(Self::Text(ch.to_string().into_bytes()))
                }
            },
            _ => Some(Self::Int(self.integer()?)),
        }
    }

    pub(super) fn unary(self, op: &str, base: Option<&str>, word_bits: usize) -> Option<Self> {
        match (op, self) {
            ("+", v) => Some(v),
            ("-", Self::Int(n)) => Some(Self::Int(-n)),
            ("-", Self::Real(q)) => Some(Self::Real(-q)),
            ("-", Self::Wide(mut x)) => {
                x.coeff = -x.coeff;
                Some(Self::Wide(x))
            }
            ("^", Self::Int(n)) => {
                let width: usize = match base {
                    Some("uint8") => 8,
                    Some("uint16") => 16,
                    Some("uint32") => 32,
                    Some("uint64") => 64,
                    Some("uint" | "uintptr") => word_bits,
                    _ => 0,
                };
                let bits = if width == 0 {
                    !n
                } else {
                    (!n) & ((BigInt::one() << width) - 1)
                };
                Some(Self::Int(bits))
            }
            _ => None,
        }
    }
    pub(super) fn binary(self, op: &str, rhs: Self, budget: &mut Budget) -> Option<Self> {
        let (x, y) = (self.limbs() + 1, rhs.limbs() + 1);
        budget.charge(x + y)?;
        if matches!(op, "<<" | ">>") {
            let n = rhs.integer()?.to_usize()?;
            if op == "<<" {
                let limbs = x.checked_add(n.div_ceil(64) as u64)?;
                budget.charge(limbs.checked_mul(limbs)?.div_ceil(16))?;
            }
            let value = self.integer()?;
            return Some(Self::Int(if op == "<<" { value << n } else { value >> n }));
        }
        if matches!(op, "*" | "/" | "%")
            || matches!(self, Self::Real(_))
            || matches!(rhs, Self::Real(_))
        {
            budget.charge(x.checked_mul(y)?)?;
        }
        if matches!(self, Self::Wide(_)) || matches!(rhs, Self::Wide(_)) {
            return Some(Self::Wide(self.wide()?.binary(op, rhs.wide()?)?));
        }
        Some(match (self, rhs) {
            (Self::Int(x), Self::Int(y)) => Self::Int(match op {
                "+" => x + y,
                "-" => x - y,
                "*" => x * y,
                "/" if !y.is_zero() => x / y,
                "%" if !y.is_zero() => x % y,
                "|" => x | y,
                "&" => x & y,
                "^" => x ^ y,
                "&^" => x & !y,
                _ => return None,
            }),
            (Self::Text(mut x), Self::Text(y))
                if op == "+" && x.len() + y.len() <= super::STORAGE_LIMIT =>
            {
                x.extend(y);
                Self::Text(x)
            }
            (a, b) => {
                let (x, y) = (a.rational()?, b.rational()?);
                let result = match op {
                    "+" => x + y,
                    "-" => x - y,
                    "*" => x * y,
                    "/" if !y.is_zero() => x / y,
                    _ => return None,
                };
                if result.numer().bits().max(result.denom().bits()) >= RATIONAL_BITS {
                    Self::Wide(Wide::from_ratio(result)?)
                } else {
                    Self::Real(result)
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn huge_shifts_are_charged_before_allocation() {
        let mut budget = Budget::default();
        let int = |i: u64| Scalar::Int(i.into());
        let shifted = int(1).binary("<<", int(32768), &mut budget).unwrap();
        assert_eq!(shifted.integer().unwrap().bits(), 32769);
        assert!(int(1).binary("<<", int(u64::MAX), &mut budget).is_none());
        assert!(int(1).binary("/", int(0), &mut budget).is_none());
        assert!(Scalar::number("1e2147483647", &mut budget).is_none());
        assert!(Scalar::number("1e9223372036854775807", &mut budget).is_none());
        assert!(Scalar::number("0x1p2147483646", &mut budget).is_some());
        assert!(Scalar::number("0x1p2147483647", &mut budget).is_none());
        assert!(Scalar::number("0x1p-2147483649", &mut budget).is_some());
        assert!(Scalar::number("0x1p-2147483650", &mut budget).is_none());
    }
    #[test]
    fn repeated_squaring_exhausts_work_without_large_allocations() {
        let mut budget = Budget::default();
        let mut x = Scalar::Int(2.into());
        for _ in 0..64 {
            let Some(next) = x.clone().binary("*", x, &mut budget) else {
                return;
            };
            x = next;
        }
        panic!("unbounded multiplication");
    }

    #[test]
    fn rounding_recovery_never_accepts_exact_fractions_or_distant_values() {
        let mut budget = Budget::default();
        let unit = Scalar::Wide(Wide::from_ratio(BigRational::one()).unwrap());
        for (op, exp, sign) in [
            ("+", 511usize, 1i32),
            ("-", 512, 1),
            ("+", 512, -1),
            ("-", 511, -1),
        ] {
            for offset in [1, 15, 16, 17] {
                let fraction =
                    Scalar::Real(BigRational::new(BigInt::from(offset), BigInt::one() << exp));
                let n = if sign < 0 {
                    unit.clone().unary("-", None, 64).unwrap()
                } else {
                    unit.clone()
                };
                let wide = n.binary(op, fraction.clone(), &mut budget).unwrap();
                assert_eq!(wide.integer(), (offset < 16).then(|| sign.into()));
                let exact = Scalar::Int(sign.into())
                    .binary(op, fraction, &mut budget)
                    .unwrap();
                assert!(exact.integer().is_none());
            }
        }
        for exp in [2_000_000_000, -2_000_000_000] {
            let n = Wide::literal(BigInt::one(), exp, true).unwrap();
            assert!(Scalar::Wide(n).integer().is_none());
        }
    }

    #[test]
    fn complements_use_target_word_width_only_for_machine_words() {
        for (base, width, expected) in [
            ("uint", 32, 32),
            ("uintptr", 32, 32),
            ("uint", 64, 64),
            ("uint64", 32, 64),
            ("uint32", 64, 32),
        ] {
            let result = Scalar::Int(BigInt::zero())
                .unary("^", Some(base), width)
                .unwrap()
                .integer()
                .unwrap();
            assert_eq!(result, (BigInt::one() << expected) - 1);
        }
    }
}
