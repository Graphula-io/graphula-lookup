use std::cmp::Ordering;
use std::fmt;

use crate::error::LookupError;

/// Exact unsigned 512-bit integer `[lo .. hi]` in base `2^64` for overflow-free exact predicates.
/// Holds up to 512 bits, comfortably covering 3-way `i128` products (<= 382 bits) in `halfspace_eval_sign`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct U512(pub [u64; 8]);

impl U512 {
    pub const ZERO: Self = Self([0; 8]);

    pub fn from_u128(v: u128) -> Self {
        Self([v as u64, (v >> 64) as u64, 0, 0, 0, 0, 0, 0])
    }

    pub fn is_zero(&self) -> bool {
        self.0 == [0; 8]
    }

    pub fn add_u512(self, rhs: Self) -> Self {
        let mut out = [0u64; 8];
        let mut carry = 0u128;
        for (i, dst) in out.iter_mut().enumerate() {
            let s = (self.0[i] as u128) + (rhs.0[i] as u128) + carry;
            *dst = s as u64;
            carry = s >> 64;
        }
        Self(out)
    }

    pub fn sub_ge(self, rhs: Self) -> Self {
        let mut out = [0u64; 8];
        let mut borrow = 0u128;
        for (i, dst) in out.iter_mut().enumerate() {
            let a = self.0[i] as u128;
            let b = (rhs.0[i] as u128) + borrow;
            if a >= b {
                *dst = (a - b) as u64;
                borrow = 0;
            } else {
                *dst = ((1u128 << 64) + a - b) as u64;
                borrow = 1;
            }
        }
        Self(out)
    }

    pub fn mul_u128(a: u128, b: u128) -> Self {
        let a0 = a as u64 as u128;
        let a1 = a >> 64;
        let b0 = b as u64 as u128;
        let b1 = b >> 64;

        let p00 = a0 * b0;
        let p01 = a0 * b1;
        let p10 = a1 * b0;
        let p11 = a1 * b1;

        let r0 = p00 as u64;
        let mid1 = (p00 >> 64) + (p01 as u64 as u128) + (p10 as u64 as u128);
        let r1 = mid1 as u64;
        let mid2 = (mid1 >> 64) + (p01 >> 64) + (p10 >> 64) + (p11 as u64 as u128);
        let r2 = mid2 as u64;
        let r3 = ((mid2 >> 64) + (p11 >> 64)) as u64;
        Self([r0, r1, r2, r3, 0, 0, 0, 0])
    }

    pub fn mul_u64(self, rhs: u64) -> Self {
        let mut out = [0u64; 8];
        let mut carry = 0u128;
        let r = rhs as u128;
        for (i, dst) in out.iter_mut().enumerate() {
            let p = (self.0[i] as u128) * r + carry;
            *dst = p as u64;
            carry = p >> 64;
        }
        Self(out)
    }

    pub fn mul_u128_wide(self, rhs: u128) -> Self {
        let lo = self.mul_u64(rhs as u64);
        let hi_raw = self.mul_u64((rhs >> 64) as u64);
        let hi = Self([
            0,
            hi_raw.0[0],
            hi_raw.0[1],
            hi_raw.0[2],
            hi_raw.0[3],
            hi_raw.0[4],
            hi_raw.0[5],
            hi_raw.0[6],
        ]);
        lo.add_u512(hi)
    }
}

impl Ord for U512 {
    fn cmp(&self, other: &Self) -> Ordering {
        for i in (0..8).rev() {
            match self.0[i].cmp(&other.0[i]) {
                Ordering::Equal => continue,
                ord => return ord,
            }
        }
        Ordering::Equal
    }
}

impl PartialOrd for U512 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Exact signed 512-bit integer for overflow-free geometric orientation & half-space predicates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct I512 {
    pub neg: bool,
    pub mag: U512,
}

impl I512 {
    pub const ZERO: Self = Self {
        neg: false,
        mag: U512::ZERO,
    };

    pub fn from_i128(v: i128) -> Self {
        if v == 0 {
            Self::ZERO
        } else {
            Self {
                neg: v < 0,
                mag: U512::from_u128(v.unsigned_abs()),
            }
        }
    }

    pub fn mul_i128(a: i128, b: i128) -> Self {
        if a == 0 || b == 0 {
            return Self::ZERO;
        }
        Self {
            neg: (a < 0) ^ (b < 0),
            mag: U512::mul_u128(a.unsigned_abs(), b.unsigned_abs()),
        }
    }

    pub fn scale_u128(self, rhs: u128) -> Self {
        if self.mag.is_zero() || rhs == 0 {
            return Self::ZERO;
        }
        Self {
            neg: self.neg,
            mag: self.mag.mul_u128_wide(rhs),
        }
    }

    pub fn add_i512(self, rhs: Self) -> Self {
        if self.mag.is_zero() {
            return rhs;
        }
        if rhs.mag.is_zero() {
            return self;
        }
        if self.neg == rhs.neg {
            Self {
                neg: self.neg,
                mag: self.mag.add_u512(rhs.mag),
            }
        } else {
            match self.mag.cmp(&rhs.mag) {
                Ordering::Equal => Self::ZERO,
                Ordering::Greater => Self {
                    neg: self.neg,
                    mag: self.mag.sub_ge(rhs.mag),
                },
                Ordering::Less => Self {
                    neg: rhs.neg,
                    mag: rhs.mag.sub_ge(self.mag),
                },
            }
        }
    }

    pub fn sub_i512(self, rhs: Self) -> Self {
        if rhs.mag.is_zero() {
            return self;
        }
        self.add_i512(Self {
            neg: !rhs.neg,
            mag: rhs.mag,
        })
    }

    pub fn try_to_i128(self) -> Option<i128> {
        if self.mag.0[2..].iter().any(|&w| w != 0) {
            return None;
        }
        let mag128 = (self.mag.0[0] as u128) | ((self.mag.0[1] as u128) << 64);
        if self.neg {
            if mag128 > (i128::MAX as u128) + 1 {
                None
            } else if mag128 == (i128::MAX as u128) + 1 {
                Some(i128::MIN)
            } else {
                Some(-(mag128 as i128))
            }
        } else {
            i128::try_from(mag128).ok()
        }
    }

    pub fn signum(&self) -> i8 {
        if self.mag.is_zero() {
            0
        } else if self.neg {
            -1
        } else {
            1
        }
    }
}

impl Ord for I512 {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.signum(), other.signum()) {
            (a, b) if a != b => a.cmp(&b),
            (0, 0) => Ordering::Equal,
            (1, 1) => self.mag.cmp(&other.mag),
            (-1, -1) => other.mag.cmp(&self.mag),
            _ => unreachable!(),
        }
    }
}

impl PartialOrd for I512 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Arbitrary-precision unsigned integer `[lo .. hi]` in base `2^64` for overflow-free
/// boundary squared-distance comparisons regardless of denominator width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigUInt {
    pub limbs: Vec<u64>,
}

impl BigUInt {
    pub fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    pub fn from_u128(v: u128) -> Self {
        if v == 0 {
            return Self::zero();
        }
        let lo = v as u64;
        let hi = (v >> 64) as u64;
        if hi == 0 {
            Self { limbs: vec![lo] }
        } else {
            Self {
                limbs: vec![lo, hi],
            }
        }
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub fn add_big(&self, rhs: &Self) -> Self {
        let n = self.limbs.len().max(rhs.limbs.len());
        let mut out = Vec::with_capacity(n + 1);
        let mut carry = 0u128;
        for i in 0..n {
            let a = self.limbs.get(i).copied().unwrap_or(0) as u128;
            let b = rhs.limbs.get(i).copied().unwrap_or(0) as u128;
            let s = a + b + carry;
            out.push(s as u64);
            carry = s >> 64;
        }
        if carry > 0 {
            out.push(carry as u64);
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    pub fn sub_ge(&self, rhs: &Self) -> Self {
        let mut out = Vec::with_capacity(self.limbs.len());
        let mut borrow = 0u128;
        for i in 0..self.limbs.len() {
            let a = self.limbs[i] as u128;
            let b = (rhs.limbs.get(i).copied().unwrap_or(0) as u128) + borrow;
            if a >= b {
                out.push((a - b) as u64);
                borrow = 0;
            } else {
                out.push(((1u128 << 64) + a - b) as u64);
                borrow = 1;
            }
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    pub fn mul_big(&self, rhs: &Self) -> Self {
        if self.is_zero() || rhs.is_zero() {
            return Self::zero();
        }
        let mut out = vec![0u64; self.limbs.len() + rhs.limbs.len()];
        for (i, &ai) in self.limbs.iter().enumerate() {
            let mut carry = 0u128;
            let a = ai as u128;
            for (j, &bj) in rhs.limbs.iter().enumerate() {
                let cur = out[i + j] as u128;
                let prod = a * (bj as u128) + cur + carry;
                out[i + j] = prod as u64;
                carry = prod >> 64;
            }
            out[i + rhs.limbs.len()] = ((out[i + rhs.limbs.len()] as u128) + carry) as u64;
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    pub fn is_even(&self) -> bool {
        self.limbs.first().map(|&l| (l & 1) == 0).unwrap_or(true)
    }

    pub fn bit_len(&self) -> usize {
        if self.limbs.is_empty() {
            0
        } else {
            (self.limbs.len() - 1) * 64 + (64 - self.limbs.last().unwrap().leading_zeros() as usize)
        }
    }

    pub fn shr1(&mut self) {
        let mut carry = 0u64;
        for limb in self.limbs.iter_mut().rev() {
            let next_carry = (*limb & 1) << 63;
            *limb = (*limb >> 1) | carry;
            carry = next_carry;
        }
        self.trim();
    }

    pub fn shl1(&mut self) {
        let mut carry = 0u64;
        for limb in self.limbs.iter_mut() {
            let next_carry = *limb >> 63;
            *limb = (*limb << 1) | carry;
            carry = next_carry;
        }
        if carry != 0 {
            self.limbs.push(carry);
        }
        self.trim();
    }

    /// Exact binary Stein's greatest common divisor.
    pub fn gcd(&self, other: &Self) -> Self {
        if self.is_zero() {
            return other.clone();
        }
        if other.is_zero() {
            return self.clone();
        }
        let mut u = self.clone();
        let mut v = other.clone();
        let mut shift = 0usize;
        while u.is_even() && v.is_even() {
            u.shr1();
            v.shr1();
            shift += 1;
        }
        while u.is_even() {
            u.shr1();
        }
        loop {
            while v.is_even() {
                v.shr1();
            }
            if u > v {
                std::mem::swap(&mut u, &mut v);
            }
            v = v.sub_ge(&u);
            if v.is_zero() {
                break;
            }
        }
        for _ in 0..shift {
            u.shl1();
        }
        u
    }

    /// Exact unsigned binary restoring division returning `(quotient, remainder)`.
    pub fn div_rem(&self, rhs: &Self) -> Result<(Self, Self), LookupError> {
        if rhs.is_zero() {
            return Err(LookupError("BigUInt division by zero".to_string()));
        }
        if self < rhs {
            return Ok((Self::zero(), self.clone()));
        }
        if rhs.limbs.len() == 1 && rhs.limbs[0] == 1 {
            return Ok((self.clone(), Self::zero()));
        }
        let nbits = self.bit_len();
        let mut q_limbs = vec![0u64; self.limbs.len()];
        let mut r = Self::zero();
        for bit in (0..nbits).rev() {
            r.shl1();
            if (self.limbs[bit / 64] >> (bit % 64)) & 1 == 1 {
                if r.limbs.is_empty() {
                    r.limbs.push(1);
                } else {
                    r.limbs[0] |= 1;
                }
            }
            if r >= *rhs {
                r = r.sub_ge(rhs);
                q_limbs[bit / 64] |= 1u64 << (bit % 64);
            }
        }
        let mut q = Self { limbs: q_limbs };
        q.trim();
        Ok((q, r))
    }

    pub fn to_u128(&self) -> Option<u128> {
        match self.limbs.len() {
            0 => Some(0),
            1 => Some(self.limbs[0] as u128),
            2 => Some((self.limbs[0] as u128) | ((self.limbs[1] as u128) << 64)),
            _ => None,
        }
    }
}

impl Ord for BigUInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.limbs.len().cmp(&other.limbs.len()) {
            Ordering::Equal => {}
            ord => return ord,
        }
        for i in (0..self.limbs.len()).rev() {
            match self.limbs[i].cmp(&other.limbs[i]) {
                Ordering::Equal => continue,
                ord => return ord,
            }
        }
        Ordering::Equal
    }
}

impl PartialOrd for BigUInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Arbitrary-precision signed integer for exact squared-distance comparisons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigInt {
    pub neg: bool,
    pub mag: BigUInt,
}

impl BigInt {
    pub fn zero() -> Self {
        Self {
            neg: false,
            mag: BigUInt::zero(),
        }
    }

    pub fn from_i128(v: i128) -> Self {
        if v == 0 {
            Self::zero()
        } else {
            Self {
                neg: v < 0,
                mag: BigUInt::from_u128(v.unsigned_abs()),
            }
        }
    }

    pub fn is_zero(&self) -> bool {
        self.mag.is_zero()
    }

    pub fn add_big(&self, rhs: &Self) -> Self {
        if self.is_zero() {
            return rhs.clone();
        }
        if rhs.is_zero() {
            return self.clone();
        }
        if self.neg == rhs.neg {
            Self {
                neg: self.neg,
                mag: self.mag.add_big(&rhs.mag),
            }
        } else {
            match self.mag.cmp(&rhs.mag) {
                Ordering::Equal => Self::zero(),
                Ordering::Greater => Self {
                    neg: self.neg,
                    mag: self.mag.sub_ge(&rhs.mag),
                },
                Ordering::Less => Self {
                    neg: rhs.neg,
                    mag: rhs.mag.sub_ge(&self.mag),
                },
            }
        }
    }

    pub fn sub_big(&self, rhs: &Self) -> Self {
        if rhs.is_zero() {
            return self.clone();
        }
        self.add_big(&Self {
            neg: !rhs.neg,
            mag: rhs.mag.clone(),
        })
    }

    pub fn mul_big(&self, rhs: &Self) -> Self {
        if self.is_zero() || rhs.is_zero() {
            return Self::zero();
        }
        Self {
            neg: self.neg ^ rhs.neg,
            mag: self.mag.mul_big(&rhs.mag),
        }
    }

    pub fn signum(&self) -> i8 {
        if self.is_zero() {
            0
        } else if self.neg {
            -1
        } else {
            1
        }
    }
}

impl Ord for BigInt {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.signum(), other.signum()) {
            (a, b) if a != b => a.cmp(&b),
            (0, 0) => Ordering::Equal,
            (1, 1) => self.mag.cmp(&other.mag),
            (-1, -1) => other.mag.cmp(&self.mag),
            _ => unreachable!(),
        }
    }
}

impl PartialOrd for BigInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Arbitrary-precision unreduced rational (`den > 0`) for exact non-wrapping distance predicates.
#[derive(Debug, Clone)]
pub struct BigRat {
    pub num: BigInt,
    pub den: BigUInt,
}

impl BigRat {
    pub fn from_i128(v: i128) -> Self {
        Self {
            num: BigInt::from_i128(v),
            den: BigUInt::from_u128(1),
        }
    }

    pub fn from_rat(r: Rat) -> Self {
        Self {
            num: BigInt::from_i128(r.num),
            den: BigUInt::from_u128(r.den as u128),
        }
    }

    pub fn is_zero(&self) -> bool {
        self.num.is_zero()
    }

    pub fn neg_br(&self) -> Self {
        if self.is_zero() {
            return Self::from_i128(0);
        }
        Self {
            num: BigInt {
                neg: !self.num.neg,
                mag: self.num.mag.clone(),
            },
            den: self.den.clone(),
        }
    }

    pub fn div_br(&self, rhs: &Self) -> Result<Self, LookupError> {
        if rhs.is_zero() {
            return Err(LookupError("BigRat division by zero".to_string()));
        }
        if self.is_zero() {
            return Ok(Self::from_i128(0));
        }
        Ok(Self {
            num: BigInt {
                neg: self.num.neg ^ rhs.num.neg,
                mag: self.num.mag.mul_big(&rhs.den),
            },
            den: self.den.mul_big(&rhs.num.mag),
        }
        .reduce())
    }

    pub fn reduce(&self) -> Self {
        if self.is_zero() {
            return Self::from_i128(0);
        }
        let g = self.num.mag.gcd(&self.den);
        if g.limbs.len() == 1 && g.limbs[0] == 1 {
            return self.clone();
        }
        let (n, _) = self.num.mag.div_rem(&g).unwrap();
        let (d, _) = self.den.div_rem(&g).unwrap();
        Self {
            num: BigInt {
                neg: self.num.neg,
                mag: n,
            },
            den: d,
        }
    }

    pub fn to_rat(&self) -> Result<Rat, LookupError> {
        if self.is_zero() {
            return Ok(Rat::ZERO);
        }
        let r = self.reduce();
        let d_u = r
            .den
            .to_u128()
            .ok_or_else(|| LookupError("BigRat denominator overflows u128".to_string()))?;
        let d = i128::try_from(d_u)
            .map_err(|_| LookupError("BigRat denominator overflows i128".to_string()))?;
        let n_u = r
            .num
            .mag
            .to_u128()
            .ok_or_else(|| LookupError("BigRat numerator overflows u128".to_string()))?;
        let n = i128::try_from(n_u)
            .map_err(|_| LookupError("BigRat numerator overflows i128".to_string()))?;
        Rat::new(if r.num.neg { -n } else { n }, d)
    }

    pub fn add_br(&self, rhs: &Self) -> Self {
        if self.is_zero() {
            return rhs.clone();
        }
        if rhs.is_zero() {
            return self.clone();
        }
        let rden = BigInt {
            neg: false,
            mag: rhs.den.clone(),
        };
        let lden = BigInt {
            neg: false,
            mag: self.den.clone(),
        };
        Self {
            num: self.num.mul_big(&rden).add_big(&rhs.num.mul_big(&lden)),
            den: self.den.mul_big(&rhs.den),
        }
    }

    pub fn sub_br(&self, rhs: &Self) -> Self {
        if rhs.is_zero() {
            return self.clone();
        }
        self.add_br(&Self {
            num: BigInt {
                neg: !rhs.num.neg,
                mag: rhs.num.mag.clone(),
            },
            den: rhs.den.clone(),
        })
    }

    pub fn mul_br(&self, rhs: &Self) -> Self {
        if self.is_zero() || rhs.is_zero() {
            return Self {
                num: BigInt::zero(),
                den: BigUInt::from_u128(1),
            };
        }
        Self {
            num: self.num.mul_big(&rhs.num),
            den: self.den.mul_big(&rhs.den),
        }
    }

    pub fn cmp_br(&self, other: &Self) -> Ordering {
        let od = BigInt {
            neg: false,
            mag: other.den.clone(),
        };
        let sd = BigInt {
            neg: false,
            mag: self.den.clone(),
        };
        self.num.mul_big(&od).cmp(&other.num.mul_big(&sd))
    }
}

pub fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// Exact reduced rational scalar `num / den` (`den > 0`), compatible with `graphula/v1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rat {
    pub num: i128,
    pub den: i128,
}

impl Rat {
    pub const ZERO: Self = Self { num: 0, den: 1 };
    pub const ONE: Self = Self { num: 1, den: 1 };

    pub fn from_int(v: i128) -> Self {
        Self { num: v, den: 1 }
    }

    #[inline]
    pub fn new(num: i128, den: i128) -> Result<Self, LookupError> {
        if den == 0 {
            return Err(LookupError("division by zero in rational".to_string()));
        }
        if num == 0 {
            return Ok(Self::ZERO);
        }
        if den == 1 {
            if num == i128::MIN {
                return Err(LookupError("rational numerator overflows i128".to_string()));
            }
            return Ok(Self { num, den: 1 });
        }
        let sign = if (num < 0) ^ (den < 0) { -1i128 } else { 1i128 };
        let an = num.unsigned_abs();
        let ad = den.unsigned_abs();
        let g = gcd_u128(an, ad);
        let rn = i128::try_from(an / g)
            .map_err(|_| LookupError("rational numerator overflows i128".to_string()))?;
        let rd = i128::try_from(ad / g)
            .map_err(|_| LookupError("rational denominator overflows i128".to_string()))?;
        Ok(Self {
            num: sign * rn,
            den: rd,
        })
    }

    pub fn parse(raw: &str) -> Result<Self, LookupError> {
        let s = raw.trim();
        if s.is_empty() {
            return Err(LookupError("empty rational string".to_string()));
        }
        if let Some((a, b)) = s.split_once('/') {
            let num = a
                .trim()
                .parse::<i128>()
                .map_err(|_| LookupError(format!("invalid rational numerator '{}'", a)))?;
            let den = b
                .trim()
                .parse::<i128>()
                .map_err(|_| LookupError(format!("invalid rational denominator '{}'", b)))?;
            return Self::new(num, den);
        }
        if let Some((whole_str, frac_str)) = s.split_once('.') {
            if frac_str.is_empty() || !frac_str.bytes().all(|b| b.is_ascii_digit()) {
                return Err(LookupError(format!("invalid decimal rational '{}'", s)));
            }
            let neg = whole_str.starts_with('-');
            let whole_digits = whole_str.strip_prefix(['-', '+']).unwrap_or(whole_str);
            if whole_digits.is_empty() || !whole_digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(LookupError(format!("invalid decimal rational '{}'", s)));
            }
            let mut scale: i128 = 1;
            for _ in 0..frac_str.len() {
                scale = scale
                    .checked_mul(10)
                    .ok_or_else(|| LookupError(format!("decimal precision overflow '{}'", s)))?;
            }
            let whole = whole_digits
                .parse::<i128>()
                .map_err(|_| LookupError(format!("decimal integer overflow '{}'", s)))?;
            let frac = frac_str
                .parse::<i128>()
                .map_err(|_| LookupError(format!("decimal fraction overflow '{}'", s)))?;
            let mag = whole
                .checked_mul(scale)
                .and_then(|v| v.checked_add(frac))
                .ok_or_else(|| LookupError(format!("decimal overflow '{}'", s)))?;
            return Self::new(if neg { -mag } else { mag }, scale);
        }
        let v = s
            .parse::<i128>()
            .map_err(|_| LookupError(format!("invalid integer rational '{}'", s)))?;
        Self::new(v, 1)
    }

    pub fn is_zero(&self) -> bool {
        self.num == 0
    }

    pub fn checked_neg(self) -> Result<Self, LookupError> {
        let n = self
            .num
            .checked_neg()
            .ok_or_else(|| LookupError("rational negation overflow".to_string()))?;
        Ok(Self {
            num: n,
            den: self.den,
        })
    }

    #[inline]
    pub fn checked_add(self, rhs: Self) -> Result<Self, LookupError> {
        if self.num == 0 {
            return Ok(rhs);
        }
        if rhs.num == 0 {
            return Ok(self);
        }
        if self.den == 1 && rhs.den == 1 {
            let num = self
                .num
                .checked_add(rhs.num)
                .filter(|&v| v != i128::MIN)
                .ok_or_else(|| LookupError("rational add overflow".to_string()))?;
            return Ok(Self { num, den: 1 });
        }
        let g = gcd_u128(self.den as u128, rhs.den as u128) as i128;
        let a_den = self.den / g;
        let b_den = rhs.den / g;
        let lhs_term = self
            .num
            .checked_mul(b_den)
            .ok_or_else(|| LookupError("rational add overflow".to_string()))?;
        let rhs_term = rhs
            .num
            .checked_mul(a_den)
            .ok_or_else(|| LookupError("rational add overflow".to_string()))?;
        let num = lhs_term
            .checked_add(rhs_term)
            .ok_or_else(|| LookupError("rational add overflow".to_string()))?;
        let den = self
            .den
            .checked_mul(b_den)
            .ok_or_else(|| LookupError("rational add denominator overflow".to_string()))?;
        Self::new(num, den)
    }

    pub fn checked_sub(self, rhs: Self) -> Result<Self, LookupError> {
        self.checked_add(rhs.checked_neg()?)
    }

    #[inline]
    pub fn checked_mul(self, rhs: Self) -> Result<Self, LookupError> {
        if self.num == 0 || rhs.num == 0 {
            return Ok(Self::ZERO);
        }
        if self.den == 1 && rhs.den == 1 {
            let num = self
                .num
                .checked_mul(rhs.num)
                .filter(|&v| v != i128::MIN)
                .ok_or_else(|| LookupError("rational mul overflow".to_string()))?;
            return Ok(Self { num, den: 1 });
        }
        let g1 = gcd_u128(self.num.unsigned_abs(), rhs.den as u128) as i128;
        let g2 = gcd_u128(rhs.num.unsigned_abs(), self.den as u128) as i128;
        let num = (self.num / g1)
            .checked_mul(rhs.num / g2)
            .ok_or_else(|| LookupError("rational mul overflow".to_string()))?;
        let den = (self.den / g2)
            .checked_mul(rhs.den / g1)
            .ok_or_else(|| LookupError("rational mul denominator overflow".to_string()))?;
        Self::new(num, den)
    }

    pub fn checked_div(self, rhs: Self) -> Result<Self, LookupError> {
        if rhs.num == 0 {
            return Err(LookupError("division by zero".to_string()));
        }
        self.checked_mul(Self::new(rhs.den, rhs.num)?)
    }

    pub fn to_f64(self) -> f64 {
        (self.num as f64) / (self.den as f64)
    }
}

impl Ord for Rat {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        if self.den == other.den {
            return self.num.cmp(&other.num);
        }
        if let (Some(lhs), Some(rhs)) = (
            self.num.checked_mul(other.den),
            other.num.checked_mul(self.den),
        ) {
            return lhs.cmp(&rhs);
        }
        let lhs = I512::mul_i128(self.num, other.den);
        let rhs = I512::mul_i128(other.num, self.den);
        lhs.cmp(&rhs)
    }
}

impl PartialOrd for Rat {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Formats a `Rat` into a `String` using a stack `[u8; 96]` buffer without `std::fmt` overhead.
#[inline]
pub fn rat_to_string(r: Rat) -> String {
    #[inline]
    fn write_u128_dec(buf: &mut [u8], mut pos: usize, mut v: u128) -> usize {
        if v == 0 {
            pos -= 1;
            buf[pos] = b'0';
            return pos;
        }
        while v > 0 {
            pos -= 1;
            buf[pos] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        pos
    }

    let mut buf = [0u8; 96];
    let mut pos = buf.len();
    if r.den != 1 {
        pos = write_u128_dec(&mut buf, pos, r.den as u128);
        pos -= 1;
        buf[pos] = b'/';
    }
    pos = write_u128_dec(&mut buf, pos, r.num.unsigned_abs());
    if r.num < 0 {
        pos -= 1;
        buf[pos] = b'-';
    }
    // Safety: all written bytes are ASCII digits, '-', or '/'.
    String::from_utf8(buf[pos..].to_vec()).unwrap()
}

impl fmt::Display for Rat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

#[inline]
pub fn halfspace_eval_sign_i512(a: i128, b: i128, c: i128, x: Rat, y: Rat) -> Ordering {
    let ax = I512::mul_i128(a, x.num).scale_u128(y.den as u128);
    let by = I512::mul_i128(b, y.num).scale_u128(x.den as u128);
    let rhs = I512::mul_i128(c, x.den).scale_u128(y.den as u128);
    ax.add_i512(by).cmp(&rhs)
}

/// Evaluates `a * (x.num / x.den) + b * (y.num / y.den) - c` exactly with checked `i128` fast
/// paths and `I512` fallback (never wraps for any `i128` inputs; `<= 0` means `a*x + b*y <= c`).
#[inline]
pub fn halfspace_eval_sign(a: i128, b: i128, c: i128, x: Rat, y: Rat) -> Ordering {
    if x.den == y.den {
        if let (Some(ax), Some(by), Some(rhs)) = (
            a.checked_mul(x.num),
            b.checked_mul(y.num),
            c.checked_mul(x.den),
        ) {
            if let Some(lhs) = ax.checked_add(by) {
                return lhs.cmp(&rhs);
            }
        }
    }
    if let (Some(ax), Some(by), Some(rhs)) = (
        a.checked_mul(x.num).and_then(|v| v.checked_mul(y.den)),
        b.checked_mul(y.num).and_then(|v| v.checked_mul(x.den)),
        c.checked_mul(x.den).and_then(|v| v.checked_mul(y.den)),
    ) {
        if let Some(lhs) = ax.checked_add(by) {
            return lhs.cmp(&rhs);
        }
    }
    halfspace_eval_sign_i512(a, b, c, x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_rational_and_i512_predicates() {
        let a = Rat::parse("440/9").unwrap();
        let b = Rat::parse("48.888888888888").unwrap();
        assert!(a > b);

        let c = Rat::parse("-12.25").unwrap();
        assert_eq!(c.to_string(), "-49/4");
        assert_eq!(
            c.checked_add(Rat::parse("1/4").unwrap()).unwrap(),
            Rat::from_int(-12)
        );

        let x = Rat::new(1_000_000_000_001, 1_000_000_000_000).unwrap();
        let y = Rat::new(2_000_000_000_003, 1_000_000_000_000).unwrap();
        assert_eq!(halfspace_eval_sign(3, 7, 17, x, y), Ordering::Greater);
        assert_eq!(halfspace_eval_sign(3, 7, 18, x, y), Ordering::Less);
    }

    #[test]
    fn halfspace_eval_sign_no_wrap_at_max_i128_denominators() {
        // B2 fails-before regression: 38-digit coprime denominators would exceed 256 bits
        // when evaluating 3*x + 7*y - 240.
        let dx = 10_000_000_000_000_000_000_000_000_000_000_000_003_i128; // > 10^37
        let dy = 10_000_000_000_000_000_000_000_000_000_000_000_007_i128;
        let x = Rat::new(10 * dx + 1, dx).unwrap(); // slightly > 10 (< i128::MAX)
        let y = Rat::new(1, dy).unwrap(); // slightly > 0
                                          // 3*(10 + 1/dx) + 7*(1/dy) ≈ 30.0 < 240 (deep healthy)
        assert_eq!(halfspace_eval_sign(3, 7, 240, x, y), Ordering::Less);
        assert_eq!(halfspace_eval_sign(3, 7, 30, x, y), Ordering::Greater);
        // Flip sign: -3*x - 7*y <= -240 is false because -30 > -240
        assert_eq!(halfspace_eval_sign(-3, -7, -240, x, y), Ordering::Greater);
    }

    #[test]
    fn bigrat_comparison_handles_38_digit_denominators() {
        let d1 = 10_000_000_000_000_000_000_000_000_000_000_000_003_i128;
        let d2 = 10_000_000_000_000_000_000_000_000_000_000_000_007_i128;
        let a = BigRat::from_rat(Rat::new(5 * d1 + 1, d1).unwrap());
        let b = BigRat::from_rat(Rat::new(5 * d2 + 2, d2).unwrap());
        // 5 + 1/d1 < 5 + 2/d2 because d1 and d2 differ by only 4 out of 1e37
        assert_eq!(a.cmp_br(&b), Ordering::Less);
    }

    #[test]
    fn fast_paths_match_i512_and_std_fmt_differential() {
        for r in [
            Rat::ZERO,
            Rat::ONE,
            Rat::from_int(-1),
            Rat::new(440, 9).unwrap(),
            Rat::new(-49, 4).unwrap(),
            Rat::from_int(i128::MAX),
            Rat::from_int(i128::MIN),
            Rat::new(i128::MIN + 1, i128::MAX).unwrap(),
        ] {
            assert_eq!(rat_to_string(r), format!("{}", r));
        }

        let vals = [
            Rat::ZERO,
            Rat::from_int(10),
            Rat::new(440, 9).unwrap(),
            Rat::new(-123, 1000).unwrap(),
            Rat::new(
                10_000_000_000_000_000_000_003_i128,
                1_000_000_000_000_000_000_007_i128,
            )
            .unwrap(),
            Rat::new(i128::MAX / 4, 1_000_000_000_000_000_001_i128).unwrap(),
        ];
        let coeffs = [(-3, 7, 240), (3, 7, 240), (0, 1, 75), (9, -4, -17)];
        for &(a, b, c) in &coeffs {
            for &x in &vals {
                for &y in &vals {
                    assert_eq!(
                        halfspace_eval_sign(a, b, c, x, y),
                        halfspace_eval_sign_i512(a, b, c, x, y)
                    );
                }
            }
        }
    }

    #[test]
    fn bigrat_gcd_div_rem_and_to_rat_handle_large_intermediates() {
        let p1 = BigUInt::from_u128(1_000_000_000_000_000_000_000_003_u128);
        let p2 = BigUInt::from_u128(9_876_543_210_987_654_321_u128);
        let scale = BigUInt::from_u128(17_000_000_000_000_000_000_000_007_u128);

        let big_n = p1.mul_big(&scale);
        let big_d = p2.mul_big(&scale);
        // Products exceed 128 bits, yet exact GCD strips `scale` so the reduced Rat fits cleanly.
        assert!(big_n.to_u128().is_none());
        let g = big_n.gcd(&big_d);
        assert_eq!(g, scale);
        let (q, r) = big_n.div_rem(&scale).unwrap();
        assert_eq!(q, p1);
        assert!(r.is_zero());

        let br = BigRat {
            num: BigInt {
                neg: true,
                mag: big_n.clone(),
            },
            den: big_d,
        };
        let reduced = br.to_rat().unwrap();
        assert_eq!(
            reduced,
            Rat::new(
                -(p1.to_u128().unwrap() as i128),
                p2.to_u128().unwrap() as i128
            )
            .unwrap()
        );

        let br_div = BigRat::from_rat(Rat::new(22, 7).unwrap())
            .div_br(&BigRat::from_rat(Rat::new(-11, 14).unwrap()))
            .unwrap();
        assert_eq!(br_div.to_rat().unwrap(), Rat::from_int(-4));
        assert!(BigRat::from_i128(1).div_br(&BigRat::from_i128(0)).is_err());

        let unreduced_overflow = BigRat {
            num: BigInt {
                neg: false,
                mag: big_n,
            },
            den: BigUInt::from_u128(1),
        };
        assert!(unreduced_overflow.to_rat().is_err());
    }
}
