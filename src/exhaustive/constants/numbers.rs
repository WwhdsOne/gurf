//! Go integer operations and exact untyped decimal/hexadecimal fractions.
//! Bound both operands and results before an exponent or shift allocates.
use super::Scalar;
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, ToPrimitive, Zero};

const MAX_BITS: u64 = 8192;
const MAX_EXP: u32 = 2048;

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
    pub(super) fn number(raw: &str) -> Option<Self> {
        if raw.len() > 4096 {
            return None;
        }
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
            return Self::Int(BigInt::parse_bytes(digits.as_bytes(), base)?).bounded();
        }
        let digits = if hex { &clean[2..] } else { &clean };
        let (mantissa, exponent) =
            if let Some((m, e)) = digits.split_once(if hex { ['p', 'P'] } else { ['e', 'E'] }) {
                (m, e.parse::<i32>().ok()?)
            } else {
                (digits, 0)
            };
        let fraction = mantissa
            .split_once('.')
            .map_or(0, |(_, digits)| digits.len() as i32);
        let exp = exponent.checked_sub(fraction * if hex { 4 } else { 1 })?;
        if exp.unsigned_abs() > MAX_EXP {
            return None;
        }
        let significant = BigInt::parse_bytes(
            mantissa.replace('.', "").as_bytes(),
            if hex { 16 } else { 10 },
        )?;
        let scale = BigInt::from(if hex { 2 } else { 10 }).pow(exp.unsigned_abs());
        let value = if exp < 0 {
            BigRational::new(significant, scale)
        } else {
            BigRational::from_integer(significant * scale)
        };
        Self::Real(value).bounded()
    }

    fn bounded(self) -> Option<Self> {
        let ok = match &self {
            Self::Int(n) => n.bits() <= MAX_BITS,
            Self::Real(n) => n.numer().bits() <= MAX_BITS && n.denom().bits() <= MAX_BITS,
            Self::Text(s) => s.len() <= 65536,
        };
        ok.then_some(self)
    }

    fn integer(self) -> Option<BigInt> {
        match self {
            Self::Int(n) => Some(n),
            Self::Real(q) if q.is_integer() => Some(q.to_integer()),
            _ => None,
        }
    }
    fn rational(self) -> Option<BigRational> {
        match self {
            Self::Int(n) => Some(BigRational::from_integer(n)),
            Self::Real(q) => Some(q),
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

    pub(super) fn unary(self, op: &str, base: Option<&str>) -> Option<Self> {
        match (op, self) {
            ("+", v) => Some(v),
            ("-", Self::Int(n)) => Some(Self::Int(-n)),
            ("-", Self::Real(q)) => Some(Self::Real(-q)),
            ("^", Self::Int(n)) => {
                let width: usize = match base {
                    Some("uint8") => 8,
                    Some("uint16") => 16,
                    Some("uint32") => 32,
                    Some("uint64" | "uint" | "uintptr") => 64,
                    _ => 0,
                };
                let bits = if width == 0 {
                    !n
                } else {
                    (!n) & ((BigInt::one() << width) - 1)
                };
                Self::Int(bits).bounded()
            }
            _ => None,
        }
    }
    pub(super) fn binary(self, op: &str, rhs: Self) -> Option<Self> {
        if matches!(op, "<<" | ">>") {
            let n = rhs.integer()?.to_usize()?;
            if n > MAX_BITS as usize {
                return None;
            }
            let x = self.integer()?;
            return Self::Int(if op == "<<" { x << n } else { x >> n }).bounded();
        }
        match (self, rhs) {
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
            (Self::Text(mut x), Self::Text(y)) if op == "+" && x.len() + y.len() <= 65536 => {
                x.extend(y);
                Self::Text(x)
            }
            (a, b) => {
                let (x, y) = (a.rational()?, b.rational()?);
                Self::Real(match op {
                    "+" => x + y,
                    "-" => x - y,
                    "*" => x * y,
                    "/" if !y.is_zero() => x / y,
                    _ => return None,
                })
            }
        }
        .bounded()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_excessive_expansion_and_zero_divisors() {
        assert!(Scalar::number("1e2147483647").is_none());
        assert!(Scalar::number("0x1p-2147483648").is_none());
        assert!(
            Scalar::number("1")
                .unwrap()
                .binary("<<", Scalar::number("4294967296").unwrap())
                .is_none()
        );
        assert!(
            Scalar::number("1.5")
                .unwrap()
                .binary("/", Scalar::number("0").unwrap())
                .is_none()
        );
    }
}
