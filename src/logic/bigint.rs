//! BigInt: integers of any size, as JavaScript's `123n`.
//!
//! A BigInt is a primitive in JavaScript. Here it is a frozen object of kind [`Kind::BigInt`], as a symbol is one
//! of kind `Symbol`: `typeof` says `"bigint"`, `===` compares the numbers, and `0n` is falsy. The integer itself is
//! [`BigInt`], a sign and a magnitude in 32-bit limbs; the operators, `BigInt()`, `BigInt.asIntN`/`asUintN` and
//! the prototype's `toString` and `valueOf` are what the runtime provides.

use crate::logic::jstr::Str;
use std::cmp::Ordering;
use std::rc::Rc;

use super::interp::{Ctl, Interp, R};
use super::value::{Kind, O, V};

/// The most bits a BigInt may have: past this an operation is a `RangeError`, as an engine's limit is. 65536 bits
/// is nearly twenty thousand decimal digits, far more than a page shows, and small enough that the plain
/// algorithms here (multiplying, dividing and writing digits each take time quadratic in the size) stay fast on
/// whatever a program asks for.
pub const MAX_BITS: u64 = 1 << 16;

/// Why text is not a BigInt.
#[derive(Debug, PartialEq, Eq)]
pub enum NotBigInt {
    /// A character that is not a digit, or no digits at all: a `SyntaxError`.
    Syntax,
    /// More digits than [`MAX_BITS`] can hold: a `RangeError`, refused before any of them is read.
    TooLarge,
}

/// An integer of any size: a sign and the magnitude, least significant limb first, with no zero limb at the top.
/// Zero has no limbs and is never negative.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BigInt {
    neg: bool,
    mag: Vec<u32>,
}

impl BigInt {
    pub fn zero() -> BigInt {
        BigInt {
            neg: false,
            mag: Vec::new(),
        }
    }

    fn make(neg: bool, mut mag: Vec<u32>) -> BigInt {
        while mag.last() == Some(&0) {
            mag.pop();
        }
        BigInt {
            neg: neg && !mag.is_empty(),
            mag,
        }
    }

    pub fn from_u64(v: u64) -> BigInt {
        BigInt::make(false, vec![v as u32, (v >> 32) as u32])
    }

    pub fn from_i64(v: i64) -> BigInt {
        BigInt::make(v < 0, BigInt::from_u64(v.unsigned_abs()).mag)
    }

    /// The value modulo 2^64, as the 64 bits of its two's complement (`BigInt64Array` stores this).
    pub fn wrapping_u64(&self) -> u64 {
        let lo = self.mag.first().copied().unwrap_or(0) as u64 | (self.mag.get(1).copied().unwrap_or(0) as u64) << 32;
        if self.neg {
            lo.wrapping_neg()
        } else {
            lo
        }
    }

    pub fn is_zero(&self) -> bool {
        self.mag.is_empty()
    }

    /// The integer a whole, finite number is; `None` for a fraction, NaN or an infinity.
    pub fn from_f64(x: f64) -> Option<BigInt> {
        if !x.is_finite() || x.fract() != 0.0 {
            return None;
        }
        if x.abs() < 18446744073709551616.0 {
            return Some(BigInt::make(x < 0.0, BigInt::from_u64(x.abs() as u64).mag));
        }
        // At least 2^64: the 53 bits of the mantissa, shifted into place.
        let bits = x.to_bits();
        let exp = ((bits >> 52) & 0x7ff) - 1075;
        let mant = (bits & ((1 << 52) - 1)) | (1 << 52);
        let m = BigInt::from_u64(mant).shl(exp);
        Some(BigInt::make(x < 0.0, m.mag))
    }

    fn bit_len(&self) -> u64 {
        match self.mag.last() {
            None => 0,
            Some(top) => (self.mag.len() as u64 - 1) * 32 + (32 - top.leading_zeros() as u64),
        }
    }

    /// The nearest number, ties to even, as `Number(x)` rounds.
    pub fn to_f64(&self) -> f64 {
        let len = self.bit_len();
        let v = if len <= 64 {
            self.low_u64() as f64
        } else {
            // The top 64 bits, with any bit below them kept as the lowest bit, round exactly as the whole would.
            let shift = len - 64;
            let top = self.shr_mag(shift);
            let sticky = self.has_bits_below(shift);
            let t = top.low_u64() | sticky as u64;
            (t as f64) * 2f64.powi(shift.min(2000) as i32)
        };
        if self.neg {
            -v
        } else {
            v
        }
    }

    fn low_u64(&self) -> u64 {
        let lo = self.mag.first().copied().unwrap_or(0) as u64;
        let hi = self.mag.get(1).copied().unwrap_or(0) as u64;
        lo | (hi << 32)
    }

    fn has_bits_below(&self, n: u64) -> bool {
        let limbs = (n / 32) as usize;
        if self.mag.iter().take(limbs).any(|&l| l != 0) {
            return true;
        }
        let bits = n % 32;
        bits > 0 && self.mag.get(limbs).is_some_and(|&l| l & ((1u32 << bits) - 1) != 0)
    }

    /// Digits in `radix` (2 to 36), with an optional sign only for base 10, as a literal or `BigInt("…")` writes
    /// them.
    pub fn parse(text: &str, radix: u32) -> Result<BigInt, NotBigInt> {
        let (neg, digits) = match text.as_bytes().first() {
            Some(b'-') if radix == 10 => (true, &text[1..]),
            Some(b'+') if radix == 10 => (false, &text[1..]),
            _ => (false, text),
        };
        if digits.is_empty() {
            return Err(NotBigInt::Syntax);
        }
        // Each digit is worth at least floor(log2(radix)) bits, so this many cannot fit: refused before the
        // quadratic work of reading them.
        let per_digit = (31 - radix.leading_zeros()) as u64;
        if (digits.len() as u64).saturating_mul(per_digit) > MAX_BITS + per_digit {
            return Err(NotBigInt::TooLarge);
        }
        let mut mag: Vec<u32> = Vec::new();
        for c in digits.chars() {
            let d = c.to_digit(radix).ok_or(NotBigInt::Syntax)?;
            let mut carry = d as u64;
            for limb in mag.iter_mut() {
                let v = (*limb as u64) * radix as u64 + carry;
                *limb = v as u32;
                carry = v >> 32;
            }
            if carry > 0 {
                mag.push(carry as u32);
            }
        }
        let b = BigInt::make(neg, mag);
        if b.bit_len() > MAX_BITS {
            return Err(NotBigInt::TooLarge);
        }
        Ok(b)
    }

    /// StringToBigInt: whitespace around, then a decimal integer with an optional sign, or `0x`/`0o`/`0b` digits;
    /// the empty string is `0n`.
    pub fn from_js_string(text: &str) -> Result<BigInt, NotBigInt> {
        let t = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if t.is_empty() {
            return Ok(BigInt::zero());
        }
        let lower = t.get(..2).map(|p| p.to_ascii_lowercase());
        let radix = match lower.as_deref() {
            Some("0x") => 16,
            Some("0o") => 8,
            Some("0b") => 2,
            _ => 10,
        };
        if radix == 10 {
            BigInt::parse(t, 10)
        } else {
            BigInt::parse(&t[2..], radix)
        }
    }

    /// The digits in `radix` (2 to 36), lower case, with a `-` before a negative one.
    pub fn to_string_radix(&self, radix: u32) -> String {
        if self.is_zero() {
            return "0".into();
        }
        // Divide by the largest power of the radix that fits a limb, and write that many digits per step.
        let mut per = 1u32;
        let mut chunk = radix as u64;
        while chunk * radix as u64 <= u32::MAX as u64 {
            chunk *= radix as u64;
            per += 1;
        }
        let mut mag = self.mag.clone();
        let mut groups: Vec<u32> = Vec::new();
        while !mag.is_empty() {
            let mut rem = 0u64;
            for limb in mag.iter_mut().rev() {
                let cur = (rem << 32) | *limb as u64;
                *limb = (cur / chunk) as u32;
                rem = cur % chunk;
            }
            while mag.last() == Some(&0) {
                mag.pop();
            }
            groups.push(rem as u32);
        }
        let digit = |d: u32| std::char::from_digit(d, radix).unwrap_or('0');
        let mut out = String::new();
        if self.neg {
            out.push('-');
        }
        for (i, g) in groups.iter().rev().enumerate() {
            let mut s: Vec<char> = Vec::new();
            let mut g = *g;
            while g > 0 {
                s.push(digit(g % radix));
                g /= radix;
            }
            if i > 0 {
                while s.len() < per as usize {
                    s.push('0');
                }
            }
            out.extend(s.iter().rev());
        }
        out
    }

    fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
        a.len().cmp(&b.len()).then_with(|| a.iter().rev().cmp(b.iter().rev()))
    }

    fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
        let mut carry = 0u64;
        for i in 0..a.len().max(b.len()) {
            let v = *a.get(i).unwrap_or(&0) as u64 + *b.get(i).unwrap_or(&0) as u64 + carry;
            out.push(v as u32);
            carry = v >> 32;
        }
        out.push(carry as u32);
        out
    }

    /// `a - b` for `a >= b`.
    fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len());
        let mut borrow = 0i64;
        for (i, &x) in a.iter().enumerate() {
            let mut v = x as i64 - *b.get(i).unwrap_or(&0) as i64 - borrow;
            borrow = 0;
            if v < 0 {
                v += 1 << 32;
                borrow = 1;
            }
            out.push(v as u32);
        }
        out
    }

    pub fn neg(&self) -> BigInt {
        BigInt::make(!self.neg, self.mag.clone())
    }

    pub fn add(&self, o: &BigInt) -> BigInt {
        if self.neg == o.neg {
            return BigInt::make(self.neg, BigInt::add_mag(&self.mag, &o.mag));
        }
        match BigInt::cmp_mag(&self.mag, &o.mag) {
            Ordering::Less => BigInt::make(o.neg, BigInt::sub_mag(&o.mag, &self.mag)),
            _ => BigInt::make(self.neg, BigInt::sub_mag(&self.mag, &o.mag)),
        }
    }

    pub fn sub(&self, o: &BigInt) -> BigInt {
        self.add(&o.neg())
    }

    pub fn mul(&self, o: &BigInt) -> BigInt {
        let mut out = vec![0u32; self.mag.len() + o.mag.len()];
        for (i, &x) in self.mag.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &y) in o.mag.iter().enumerate() {
                let v = out[i + j] as u64 + x as u64 * y as u64 + carry;
                out[i + j] = v as u32;
                carry = v >> 32;
            }
            let mut k = i + o.mag.len();
            while carry > 0 {
                let v = out[k] as u64 + carry;
                out[k] = v as u32;
                carry = v >> 32;
                k += 1;
            }
        }
        BigInt::make(self.neg != o.neg, out)
    }

    /// The quotient truncated toward zero and the remainder with the dividend's sign; `None` for a zero divisor.
    pub fn div_rem(&self, o: &BigInt) -> Option<(BigInt, BigInt)> {
        if o.is_zero() {
            return None;
        }
        if BigInt::cmp_mag(&self.mag, &o.mag) == Ordering::Less {
            return Some((BigInt::zero(), self.clone()));
        }
        let (q, r) = if o.mag.len() == 1 {
            let d = o.mag[0] as u64;
            let mut q = self.mag.clone();
            let mut rem = 0u64;
            for limb in q.iter_mut().rev() {
                let cur = (rem << 32) | *limb as u64;
                *limb = (cur / d) as u32;
                rem = cur % d;
            }
            (q, vec![rem as u32])
        } else {
            // Shift and subtract, one bit of the dividend at a time.
            let bits = self.bit_len();
            let mut q = vec![0u32; self.mag.len()];
            let mut r: Vec<u32> = Vec::new();
            for i in (0..bits).rev() {
                // r = r << 1 | bit i
                let mut carry = (self.mag[(i / 32) as usize] >> (i % 32)) & 1;
                for limb in r.iter_mut() {
                    let next = *limb >> 31;
                    *limb = (*limb << 1) | carry;
                    carry = next;
                }
                if carry != 0 {
                    r.push(carry);
                }
                if BigInt::cmp_mag(&r, &o.mag) != Ordering::Less {
                    r = BigInt::sub_mag(&r, &o.mag);
                    while r.last() == Some(&0) {
                        r.pop();
                    }
                    q[(i / 32) as usize] |= 1 << (i % 32);
                }
            }
            (q, r)
        };
        Some((BigInt::make(self.neg != o.neg, q), BigInt::make(self.neg, r)))
    }

    pub fn shl(&self, n: u64) -> BigInt {
        let (limbs, bits) = ((n / 32) as usize, (n % 32) as u32);
        let mut out = vec![0u32; limbs];
        let mut carry = 0u32;
        for &l in &self.mag {
            out.push((l << bits) | carry);
            carry = if bits == 0 { 0 } else { l >> (32 - bits) };
        }
        out.push(carry);
        BigInt::make(self.neg, out)
    }

    fn shr_mag(&self, n: u64) -> BigInt {
        let (limbs, bits) = ((n / 32) as usize, (n % 32) as u32);
        if limbs >= self.mag.len() {
            return BigInt::zero();
        }
        let src = &self.mag[limbs..];
        let out: Vec<u32> = (0..src.len())
            .map(|i| {
                let hi = if bits == 0 {
                    0
                } else {
                    src.get(i + 1).map_or(0, |h| h << (32 - bits))
                };
                (src[i] >> bits) | hi
            })
            .collect();
        BigInt::make(false, out)
    }

    /// `self >> n`, rounding toward negative infinity.
    pub fn shr(&self, n: u64) -> BigInt {
        let q = self.shr_mag(n);
        if self.neg {
            let q = BigInt::make(true, q.mag);
            if self.has_bits_below(n) {
                return q.sub(&BigInt::from_u64(1));
            }
            return if q.is_zero() && !self.is_zero() {
                BigInt::from_i64(-1)
            } else {
                q
            };
        }
        q
    }

    pub fn cmp(&self, o: &BigInt) -> Ordering {
        match (self.neg, o.neg) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => BigInt::cmp_mag(&self.mag, &o.mag),
            (true, true) => BigInt::cmp_mag(&o.mag, &self.mag),
        }
    }

    /// The order between this integer and a number; `None` against NaN.
    pub fn cmp_f64(&self, x: f64) -> Option<Ordering> {
        if x.is_nan() {
            return None;
        }
        if x == f64::INFINITY {
            return Some(Ordering::Less);
        }
        if x == f64::NEG_INFINITY {
            return Some(Ordering::Greater);
        }
        let whole = x.floor();
        let b = BigInt::from_f64(whole)?;
        Some(match self.cmp(&b) {
            // Equal to the whole part: less than x when x has a fraction.
            Ordering::Equal if whole != x => Ordering::Less,
            o => o,
        })
    }

    /// The limbs of the two's complement of this integer, `n` limbs wide.
    fn twos(&self, n: usize) -> Vec<u32> {
        let mut out: Vec<u32> = (0..n).map(|i| *self.mag.get(i).unwrap_or(&0)).collect();
        if self.neg {
            let mut carry = 1u64;
            for l in out.iter_mut() {
                let v = (!*l) as u64 + carry;
                *l = v as u32;
                carry = v >> 32;
            }
        }
        out
    }

    fn from_twos(mut limbs: Vec<u32>) -> BigInt {
        let neg = limbs.last().is_some_and(|&l| l >> 31 == 1);
        if neg {
            let mut carry = 1u64;
            for l in limbs.iter_mut() {
                let v = (!*l) as u64 + carry;
                *l = v as u32;
                carry = v >> 32;
            }
        }
        BigInt::make(neg, limbs)
    }

    pub fn bitwise(&self, o: &BigInt, f: impl Fn(u32, u32) -> u32) -> BigInt {
        let n = self.mag.len().max(o.mag.len()) + 1;
        let (a, b) = (self.twos(n), o.twos(n));
        BigInt::from_twos(a.iter().zip(&b).map(|(&x, &y)| f(x, y)).collect())
    }

    /// `~x`, which is `-x - 1`.
    pub fn not(&self) -> BigInt {
        self.neg().sub(&BigInt::from_u64(1))
    }

    /// `BigInt.asUintN(bits, x)`: the value modulo 2^bits; `None` when that is a negative value made positive in
    /// more than [`MAX_BITS`] bits. A value that already fits is returned as it is, however large `bits` is.
    pub fn as_uint_n(&self, bits: u64) -> Option<BigInt> {
        if !self.neg && self.bit_len() <= bits {
            return Some(self.clone());
        }
        if bits > MAX_BITS {
            return None;
        }
        let n = (bits / 32) as usize + 1;
        let mut limbs = self.twos(n.max(self.mag.len() + 1));
        limbs.truncate(n);
        if let Some(last) = limbs.get_mut((bits / 32) as usize) {
            *last &= (1u32 << (bits % 32)).wrapping_sub(1);
        }
        Some(BigInt::make(false, limbs))
    }

    /// `BigInt.asIntN(bits, x)`: the value modulo 2^bits, read as signed.
    pub fn as_int_n(&self, bits: u64) -> BigInt {
        if bits == 0 {
            return BigInt::zero();
        }
        // A magnitude below 2^(bits-1) is its own value modulo 2^bits, either sign: no work, whatever `bits` is.
        // Otherwise `bits` is at most this value's own size, which is within MAX_BITS.
        if self.bit_len() < bits {
            return self.clone();
        }
        let Some(u) = self.as_uint_n(bits) else {
            return self.clone();
        };
        let top = u.bit_len() == bits;
        if top {
            u.sub(&BigInt::from_u64(1).shl(bits))
        } else {
            u
        }
    }
}

/// The integer a value holds, when it is a BigInt.
pub fn of(v: &V) -> Option<Rc<BigInt>> {
    match v {
        V::Obj(o) => match &o.0.borrow().kind {
            Kind::BigInt(b) => Some(b.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Whether two objects are BigInts of the same value: `===` compares them as numbers, not as objects.
/// Whether two objects that are not the same are still one value: two BigInts of one number, or two symbols of one
/// key. A symbol is known by its key (`desc#n`, unique to each `Symbol()`), so the symbol a property key stands for
/// can be made again from the key (`Reflect.ownKeys`, `Object.getOwnPropertySymbols`) and still be that symbol.
pub fn same(x: &O, y: &O) -> bool {
    // An object being changed (a map that holds itself as a key while `set` looks for one) is neither.
    let (Ok(x), Ok(y)) = (x.0.try_borrow(), y.0.try_borrow()) else {
        return false;
    };
    match (&x.kind, &y.kind) {
        (Kind::BigInt(a), Kind::BigInt(b)) => a == b,
        (Kind::Symbol(a), Kind::Symbol(b)) => a == b,
        (Kind::Wtf(a), Kind::Wtf(b)) => a == b,
        _ => false,
    }
}

pub fn is_bigint(v: &V) -> bool {
    // SAFETY: reads the kind; runs nothing while the borrow lives.
    matches!(v, V::Obj(o) if matches!(unsafe { o.0.peek() }.kind, Kind::BigInt(_)))
}

/// A BigInt value: frozen, as a primitive cannot be given properties.
pub fn value(b: BigInt) -> V {
    let o = O::new(Kind::BigInt(Rc::new(b)), None);
    o.0.borrow_mut().set_frozen(true);
    V::Obj(o)
}

/// The methods a BigInt has, by the name the runtime calls them by.
pub fn method(key: &str) -> Option<&'static str> {
    match key {
        "toString" => Some("bigint.toString"),
        "valueOf" => Some("bigint.valueOf"),
        _ => None,
    }
}

impl Interp<'_> {
    fn bigint_range_error<T>(&self, msg: &str) -> R<T> {
        Err(Ctl::Throw(self.error("RangeError", msg)))
    }

    fn checked(&self, b: BigInt) -> R<V> {
        if b.bit_len() > MAX_BITS {
            return self.bigint_range_error("Maximum BigInt size exceeded");
        }
        Ok(value(b))
    }

    /// An operator with a BigInt on either side, or `None` when neither is one (the caller goes on as for
    /// numbers). Mixing a BigInt with a number in arithmetic is a `TypeError`, as in JavaScript.
    pub(crate) fn bigint_binary(&self, op: &str, l: &V, r: &V) -> R<Option<V>> {
        // `Object(1n)` takes part as the BigInt it holds.
        let held = |v: &V| match v {
            // SAFETY: reads kinds; runs nothing while the borrow lives.
            V::Obj(o) => matches!(&unsafe { o.0.peek() }.kind, Kind::Prim(p) if is_bigint(p)),
            _ => false,
        };
        if !(is_bigint(l) || is_bigint(r) || held(l) || held(r)) {
            return Ok(None);
        }
        match op {
            "===" | "!==" | "in" | "instanceof" => return Ok(None),
            "==" | "!=" => {
                let eq = self.bigint_loose_eq(l, r)?;
                return Ok(Some(V::Bool(eq == (op == "=="))));
            }
            "<" | ">" | "<=" | ">=" => {
                let (lp, rp) = (self.to_primitive_number(l)?, self.to_primitive_number(r)?);
                let ord = self.bigint_order(&lp, &rp)?;
                return Ok(Some(V::Bool(match (op, ord) {
                    (_, None) => false,
                    ("<", Some(o)) => o.is_lt(),
                    (">", Some(o)) => o.is_gt(),
                    ("<=", Some(o)) => o.is_le(),
                    (_, Some(o)) => o.is_ge(),
                })));
            }
            _ => {}
        }
        // `+` asks for a primitive with no hint, every other operator for a number.
        let (lp, rp) = if op == "+" {
            (self.to_primitive(l)?, self.to_primitive(r)?)
        } else {
            (self.to_primitive_number(l)?, self.to_primitive_number(r)?)
        };
        // A string on either side of `+` joins: the BigInt is written as its digits.
        if op == "+" && (matches!(lp, V::Str(_)) || matches!(rp, V::Str(_))) {
            return Ok(None);
        }
        let (Some(a), Some(b)) = (of(&lp), of(&rp)) else {
            return Err(Ctl::Throw(self.error(
                "TypeError",
                "Cannot mix BigInt and other types, use explicit conversions",
            )));
        };
        let shift = |b: &BigInt| -> R<Option<u64>> {
            // A shift wider than any BigInt can be: zero (or -1) to the right, too large to the left.
            if b.mag.len() > 2 {
                return Ok(None);
            }
            Ok(Some(b.low_u64()))
        };
        Ok(Some(match op {
            "+" => self.checked(a.add(&b))?,
            "-" => self.checked(a.sub(&b))?,
            "*" => {
                if a.bit_len() + b.bit_len() > MAX_BITS + 1 {
                    return self.bigint_range_error("Maximum BigInt size exceeded");
                }
                self.checked(a.mul(&b))?
            }
            "/" | "%" => match a.div_rem(&b) {
                None => return self.bigint_range_error("Division by zero"),
                Some((q, r)) => value(if op == "/" { q } else { r }),
            },
            "**" => {
                if b.neg {
                    return self.bigint_range_error("Exponent must be non-negative");
                }
                let one = BigInt::from_u64(1);
                if b.is_zero() {
                    return Ok(Some(value(one)));
                }
                // 0, 1 and -1 stay small however large the exponent.
                if a.is_zero() || a.mag == [1] {
                    let odd = b.mag.first().is_some_and(|l| l & 1 == 1);
                    return Ok(Some(value(if a.neg && !odd { one } else { (*a).clone() })));
                }
                // The result has at most bit_len * e bits: refused before any of the work when that is too many.
                let e = shift(&b)?.filter(|e| a.bit_len().saturating_mul(*e) <= MAX_BITS);
                let Some(mut e) = e else {
                    return self.bigint_range_error("Maximum BigInt size exceeded");
                };
                let (mut base, mut out) = ((*a).clone(), one);
                while e > 0 {
                    if e & 1 == 1 {
                        out = out.mul(&base);
                    }
                    e >>= 1;
                    if e > 0 {
                        base = base.mul(&base);
                    }
                }
                self.checked(out)?
            }
            "&" => value(a.bitwise(&b, |x, y| x & y)),
            "|" => value(a.bitwise(&b, |x, y| x | y)),
            "^" => value(a.bitwise(&b, |x, y| x ^ y)),
            "<<" | ">>" => {
                // `a << -n` is `a >> n`.
                let left = (op == "<<") != b.neg;
                match shift(&b)? {
                    Some(n) if left => {
                        if a.is_zero() {
                            return Ok(Some(value(BigInt::zero())));
                        }
                        if a.bit_len().saturating_add(n) > MAX_BITS {
                            return self.bigint_range_error("Maximum BigInt size exceeded");
                        }
                        value(a.shl(n))
                    }
                    Some(n) => value(a.shr(n)),
                    None if left && !a.is_zero() => return self.bigint_range_error("Maximum BigInt size exceeded"),
                    None if left => value(BigInt::zero()),
                    None => value(if a.neg { BigInt::from_i64(-1) } else { BigInt::zero() }),
                }
            }
            ">>>" => {
                return Err(Ctl::Throw(
                    self.error("TypeError", "BigInts have no unsigned right shift, use >> instead"),
                ))
            }
            _ => return Ok(None),
        }))
    }

    /// `==` with a BigInt on at least one side.
    fn bigint_loose_eq(&self, l: &V, r: &V) -> R<bool> {
        let (b, other) = match of(l) {
            Some(b) => (b, r),
            None => (of(r).unwrap_or_else(|| Rc::new(BigInt::zero())), l),
        };
        Ok(match other {
            V::Undef | V::Null => false,
            V::Num(x) => b.cmp_f64(*x) == Some(Ordering::Equal),
            V::Bool(x) => b.cmp_f64(if *x { 1.0 } else { 0.0 }) == Some(Ordering::Equal),
            V::Str(s) => BigInt::from_js_string(s).is_ok_and(|s| s == *b),
            V::Obj(_) => match of(other) {
                Some(o) => *o == *b,
                None => {
                    if matches!(other.type_of(), "symbol" | "string") {
                        return Ok(false);
                    }
                    let p = self.to_primitive(other)?;
                    self.bigint_loose_eq(&value((*b).clone()), &p)?
                }
            },
        })
    }

    /// The order of two primitives, one of them a BigInt; `None` when they cannot be ordered (NaN, a string that
    /// is not an integer).
    fn bigint_order(&self, l: &V, r: &V) -> R<Option<Ordering>> {
        let as_big = |v: &V| -> R<Result<Rc<BigInt>, f64>> {
            Ok(match v {
                // A string that is not an integer (or too long to be one) has no order with a BigInt.
                V::Str(s) => match BigInt::from_js_string(s) {
                    Ok(b) => Ok(Rc::new(b)),
                    Err(_) => Err(f64::NAN),
                },
                _ => match of(v) {
                    Some(b) => Ok(b),
                    None => Err(self.to_num(v)?),
                },
            })
        };
        Ok(match (as_big(l)?, as_big(r)?) {
            (Ok(a), Ok(b)) => Some(a.cmp(&b)),
            (Ok(a), Err(x)) => a.cmp_f64(x),
            (Err(x), Ok(b)) => b.cmp_f64(x).map(Ordering::reverse),
            (Err(x), Err(y)) => x.partial_cmp(&y),
        })
    }

    /// `-x`: a BigInt negated, anything else made a number first.
    pub(crate) fn negate(&self, v: &V) -> R<V> {
        let v = &self.to_primitive_number(v)?;
        match of(v) {
            Some(b) => Ok(value(b.neg())),
            None => Ok(V::Num(-self.to_num(v)?)),
        }
    }

    /// `~x` of a BigInt, or `None` for anything else.
    pub(crate) fn bigint_not(&self, v: &V) -> Option<V> {
        of(v).map(|b| value(b.not()))
    }

    /// What `x++` or `x--` reads and writes: the old value made numeric, and the new one.
    pub(crate) fn step(&self, v: &V, inc: bool) -> R<(V, V)> {
        let v = &self.to_primitive_number(v)?;
        match of(v) {
            Some(b) => {
                let one = BigInt::from_u64(1);
                let new = if inc { b.add(&one) } else { b.sub(&one) };
                Ok((value((*b).clone()), value(new)))
            }
            None => {
                let old = self.to_num(v)?;
                Ok((V::Num(old), V::Num(if inc { old + 1.0 } else { old - 1.0 })))
            }
        }
    }

    /// `Number(x)`, which writes a BigInt as the nearest number where every other conversion refuses one.
    pub(crate) fn number_of(&self, v: &V) -> R<f64> {
        match of(v) {
            Some(b) => Ok(b.to_f64()),
            None => self.to_num(v),
        }
    }

    /// `BigInt(x)`, `BigInt.asIntN`, `BigInt.asUintN` and the methods of a BigInt.
    pub(crate) fn bigint_native(&self, name: &str, this: &V, args: &[V]) -> R<V> {
        let a = |i: usize| args.get(i).cloned().unwrap_or(V::Undef);
        match name {
            "BigInt" => {
                let p = self.to_primitive(&a(0))?;
                match &p {
                    V::Num(x) => match BigInt::from_f64(*x) {
                        Some(b) => self.checked(b),
                        None => self.bigint_range_error(&format!(
                            "The number {} cannot be converted to a BigInt because it is not an integer",
                            super::value::num_to_str(*x)
                        )),
                    },
                    V::Bool(b) => Ok(value(BigInt::from_u64(*b as u64))),
                    V::Str(s) => {
                        let b = self.string_to_bigint(s)?;
                        self.checked(b)
                    }
                    _ if is_bigint(&p) => Ok(p),
                    _ => Err(Ctl::Throw(self.error(
                        "TypeError",
                        &format!("Cannot convert {} to a BigInt", self.describe(&p)),
                    ))),
                }
            }
            "BigInt.asIntN" | "BigInt.asUintN" => {
                let bits = self.to_index(&a(0))?;
                let x = self.to_bigint(&a(1))?;
                let out = if name == "BigInt.asIntN" {
                    Some(x.as_int_n(bits))
                } else {
                    x.as_uint_n(bits)
                };
                match out {
                    Some(b) => self.checked(b),
                    None => self.bigint_range_error("Maximum BigInt size exceeded"),
                }
            }
            "bigint.toString" | "bigint.valueOf" => {
                // `Object(1n)` holds its BigInt the way `new Number(1)` holds its number.
                let wrapped = match this {
                    V::Obj(o) => match &o.0.borrow().kind {
                        Kind::Prim(v) if is_bigint(v) => Some(v.clone()),
                        _ => None,
                    },
                    _ => None,
                };
                let this = &wrapped.unwrap_or_else(|| this.clone());
                let Some(b) = of(this) else {
                    return Err(Ctl::Throw(self.error(
                        "TypeError",
                        &format!("BigInt.prototype.{} requires that 'this' be a BigInt", &name[7..]),
                    )));
                };
                if name == "bigint.valueOf" {
                    return Ok(this.clone());
                }
                let radix = match a(0) {
                    V::Undef => 10.0,
                    r => self.to_num(&r)?.trunc(),
                };
                if !(2.0..=36.0).contains(&radix) {
                    return self.bigint_range_error("toString() radix must be between 2 and 36");
                }
                Ok(V::Str(Str::from(b.to_string_radix(radix as u32))))
            }
            _ => self.unsupported(format!("{name} is not implemented in lyite")),
        }
    }

    /// ToBigInt: a BigInt, a boolean, or a string of an integer; anything else is a `TypeError` (or a
    /// `SyntaxError` for a string that is not an integer).
    pub(crate) fn to_bigint(&self, v: &V) -> R<Rc<BigInt>> {
        let p = self.to_primitive(v)?;
        if let Some(b) = of(&p) {
            return Ok(b);
        }
        match &p {
            V::Bool(b) => Ok(Rc::new(BigInt::from_u64(*b as u64))),
            V::Str(s) => self.string_to_bigint(s).map(Rc::new),
            _ => Err(Ctl::Throw(self.error(
                "TypeError",
                &format!("Cannot convert {} to a BigInt", self.describe(&p)),
            ))),
        }
    }

    /// StringToBigInt as `BigInt("…")` throws for it: a `SyntaxError` for text that is not an integer, a
    /// `RangeError` for one too large to hold.
    fn string_to_bigint(&self, s: &str) -> R<BigInt> {
        match BigInt::from_js_string(s) {
            Ok(b) => Ok(b),
            Err(NotBigInt::TooLarge) => self.bigint_range_error("Maximum BigInt size exceeded"),
            Err(NotBigInt::Syntax) => Err(Ctl::Throw(
                self.error("SyntaxError", &format!("Cannot convert {s} to a BigInt")),
            )),
        }
    }

    /// ToIndex: a whole number from 0 to 2^53 - 1.
    fn to_index(&self, v: &V) -> R<u64> {
        let n = match v {
            V::Undef => 0.0,
            _ => self.to_num(v)?,
        };
        let n = if n.is_nan() { 0.0 } else { n.trunc() };
        if !(0.0..=9007199254740991.0).contains(&n) {
            return self.bigint_range_error("Invalid value: not (convertible to) a safe integer");
        }
        Ok(n as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::BigInt;

    fn b(s: &str) -> BigInt {
        BigInt::parse(s, 10).unwrap()
    }

    #[test]
    fn arithmetic_matches_javascript() {
        assert_eq!(
            b("123456789012345678901234567890")
                .mul(&b("-987654321"))
                .to_string_radix(10),
            "-121932631124828532112482853211126352690"
        );
        let (q, r) = b("-7").div_rem(&b("2")).unwrap();
        assert_eq!(
            (q.to_string_radix(10), r.to_string_radix(10)),
            ("-3".into(), "-1".into())
        );
        let big = b("340282366920938463463374607431768211457");
        let (q, r) = big.div_rem(&b("18446744073709551617")).unwrap();
        assert_eq!(q.mul(&b("18446744073709551617")).add(&r), big);
        assert_eq!(b("255").to_string_radix(16), "ff");
        assert_eq!(BigInt::from_js_string("  0x1F ").unwrap(), b("31"));
        assert_eq!(BigInt::from_js_string("-0x1F"), Err(super::NotBigInt::Syntax));
        assert_eq!(b("-5").shr(1).to_string_radix(10), "-3");
        assert_eq!(b("-1").bitwise(&b("255"), |x, y| x & y), b("255"));
        assert_eq!(b("-6").bitwise(&b("3"), |x, y| x | y), b("-5"));
        assert_eq!(b("255").as_int_n(8), b("-1"));
        assert_eq!(b("-1").as_uint_n(64), Some(b("18446744073709551615")));
        assert_eq!(b("9007199254740993").to_f64(), 9007199254740992.0);
        assert_eq!(BigInt::from_f64(1e20).unwrap(), b("100000000000000000000"));
        assert_eq!(b("10").cmp_f64(10.5), Some(std::cmp::Ordering::Less));
    }

    #[test]
    fn sizes_past_the_limit_are_refused_before_the_work() {
        use super::{NotBigInt, MAX_BITS};
        // asIntN / asUintN with a huge width: nothing is allocated for it. A value that fits is itself; a negative
        // one made positive in that many bits is refused.
        let huge = (1u64 << 53) - 1;
        assert_eq!(b("12345").as_uint_n(huge), Some(b("12345")));
        assert_eq!(b("-12345").as_int_n(huge), b("-12345"));
        assert_eq!(b("12345").as_int_n(huge), b("12345"));
        assert_eq!(b("-1").as_uint_n(huge), None);
        assert_eq!(b("-1").as_uint_n(MAX_BITS + 1), None);
        // Text with more digits than the limit holds is refused without being read.
        let digits = "9".repeat((MAX_BITS / 3 + 10) as usize);
        assert_eq!(BigInt::from_js_string(&digits), Err(NotBigInt::TooLarge));
        assert_eq!(
            BigInt::parse(&"1".repeat((MAX_BITS + 2) as usize), 2),
            Err(NotBigInt::TooLarge)
        );
        // The largest that fits still reads.
        assert!(BigInt::parse(&"1".repeat(MAX_BITS as usize), 2).is_ok());
    }
}
