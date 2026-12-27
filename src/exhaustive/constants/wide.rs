//! Go's go/constant switches from exact rationals to a 512-bit binary
//! significand for large floating constants. Keep the exponent separate,
//! even for terms whose exponents differ by billions.
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, Zero};

const PREC: i64 = 512;
#[derive(Clone)]
pub(super) struct Wide {
    pub coeff: BigInt,
    pub shift: i64,
}

impl Wide {
    pub fn from_ratio(q: BigRational) -> Option<Self> {
        let (n, d) = q.into_raw();
        Self::rounded(n, d, 0, PREC)
    }

    // Normalize n/d to 'prec' bits with round-to-nearest, ties-to-even.
    fn rounded(n: BigInt, d: BigInt, mut shift: i64, prec: i64) -> Option<Self> {
        if d.is_zero() {
            return None;
        }
        if n.is_zero() {
            return Some(Self { coeff: n, shift: 0 });
        }
        let negative = n.sign() != d.sign();
        let (mut n, mut d) = (n.abs(), d.abs());
        let offset = prec + d.bits() as i64 - n.bits() as i64;
        if offset >= 0 {
            n <<= offset as usize;
        } else {
            d <<= (-offset) as usize;
        }
        shift -= offset;
        let mut coeff = &n / &d;
        if coeff.bits() > prec as u64 {
            coeff >>= 1usize;
            d <<= 1usize;
            shift += 1;
        }
        let twice = (n - &coeff * &d) << 1usize;
        if twice > d || twice == d && coeff.bit(0) {
            coeff += 1;
            if coeff.bits() > prec as u64 {
                coeff >>= 1usize;
                shift += 1;
            }
        }
        if negative {
            coeff = -coeff;
        }
        Some(Self { coeff, shift })
    }

    pub fn literal(n: BigInt, exp: i64, hex: bool) -> Option<Self> {
        if n.is_zero() {
            return Self::rounded(n, BigInt::one(), 0, PREC);
        }
        i32::try_from(exp.checked_add(n.bits() as i64)?).ok()?;
        if hex || exp == 0 {
            return Self::rounded(n, BigInt::one(), exp, PREC)?.checked();
        }
        // Compute powers of five by squaring with guard bits, as in
        // math/big.Float. Work grows logarithmically with the exponent.
        let mut k = exp.unsigned_abs();
        let start = k.min(27);
        k -= start;
        let mut scale = Self {
            coeff: BigInt::from(5u8).pow(start as u32),
            shift: 0,
        };
        let mut factor = Self {
            coeff: 5.into(),
            shift: 0,
        };
        while k > 0 {
            if k & 1 != 0 {
                scale = Self::rounded(
                    scale.coeff * &factor.coeff,
                    BigInt::one(),
                    scale.shift + factor.shift,
                    PREC + 64,
                )?;
            }
            k >>= 1;
            factor = Self::rounded(
                &factor.coeff * &factor.coeff,
                BigInt::one(),
                2 * factor.shift,
                PREC + 128,
            )?;
        }
        let x = if exp < 0 {
            Self::rounded(n, scale.coeff, exp - scale.shift, PREC)?
        } else {
            Self::rounded(n * scale.coeff, BigInt::one(), exp + scale.shift, PREC)?
        };
        x.checked()
    }

    fn checked(mut self) -> Option<Self> {
        if self.shift + PREC > i32::MAX as i64 {
            return None;
        }
        if self.shift + PREC < i32::MIN as i64 {
            self.coeff = BigInt::zero();
            self.shift = 0;
        }
        Some(self)
    }

    pub fn exponent(&self) -> i64 {
        self.shift + PREC
    }

    pub fn binary(mut self, op: &str, mut rhs: Self) -> Option<Self> {
        let x = match op {
            "+" | "-" => {
                if op == "-" {
                    rhs.coeff = -rhs.coeff;
                }
                if self.coeff.is_zero() {
                    return Some(rhs);
                }
                if rhs.coeff.is_zero() {
                    return Some(self);
                }
                if self.shift < rhs.shift {
                    std::mem::swap(&mut self, &mut rhs);
                }
                let gap = self.shift - rhs.shift;
                if gap > PREC + 1 {
                    return Some(self);
                }
                Self::rounded(
                    (self.coeff << gap as usize) + rhs.coeff,
                    BigInt::one(),
                    rhs.shift,
                    PREC,
                )?
            }
            "*" => Self::rounded(
                self.coeff * rhs.coeff,
                BigInt::one(),
                self.shift + rhs.shift,
                PREC,
            )?,
            "/" => Self::rounded(self.coeff, rhs.coeff, self.shift - rhs.shift, PREC)?,
            _ => return None,
        };
        x.checked()
    }

    // go/constant.ToInt first tests exactness, then tries reducing the
    // precision by four bits towards zero and away from zero. The latter
    // recovers an integer just beyond an inexact arithmetic result.
    pub fn integer(self) -> Option<BigInt> {
        if self.exponent().unsigned_abs() >= super::numbers::RATIONAL_BITS {
            return None;
        }
        if self.shift >= 0 {
            return Some(self.coeff << self.shift as usize);
        }
        let bits = self.shift.unsigned_abs();
        if bits > PREC as u64 {
            return None;
        }
        let exact = |x: &BigInt| x.trailing_zeros().is_none_or(|zeros| zeros >= bits);
        if exact(&self.coeff) {
            return Some(self.coeff >> bits as usize);
        }
        let magnitude = self.coeff.abs();
        let mut rounded = (&magnitude >> 4usize) << 4usize;
        if !exact(&rounded) {
            if rounded == magnitude {
                return None;
            }
            rounded += 16;
            if !exact(&rounded) {
                return None;
            }
        }
        let result = rounded >> bits as usize;
        Some(if self.coeff.is_negative() {
            -result
        } else {
            result
        })
    }

    // Only materialize a compact value for a concrete Go float.
    pub fn concrete(self) -> Option<BigRational> {
        if self.shift + PREC > 1024 {
            return None;
        }
        if self.shift + PREC < -1075 {
            return Some(BigRational::zero());
        }
        Some(if self.shift >= 0 {
            BigRational::from_integer(self.coeff << self.shift as usize)
        } else {
            BigRational::new(self.coeff, BigInt::one() << (-self.shift) as usize)
        })
    }
}
