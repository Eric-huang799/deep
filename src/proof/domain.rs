//! The mandatory domain is a pair of inclusive integer endpoints. Optionally
//! keep a relation to up to four immutable inputs addressed by slot:
//!     dot(slope, x) + lo <= den * value <= dot(slope, x) + hi, den > 0.
//! This recovers useful precision after integer rounding. All calculations on
//! these auxiliary coefficients are checked. Losing the relation just gives
//! a wider interval. No floating-point rounding enters the proof.
use super::{Analysis, Pos};

const MIN: i128 = i64::MIN as i128;
const MAX: i128 = i64::MAX as i128;

const TERMS: usize = 4;
#[derive(Clone, Copy)]
struct Line {
    x: [usize; TERMS],
    slope: [i128; TERMS],
    lo: i128,
    hi: i128,
    den: i128,
}

impl Line {
    fn scaled(self, n: i128) -> Option<Self> {
        let a = self.lo.checked_mul(n)?;
        let b = self.hi.checked_mul(n)?;
        let mut slope = self.slope;
        for factor in &mut slope {
            *factor = factor.checked_mul(n)?;
        }
        Some(Self {
            slope,
            lo: a.min(b),
            hi: a.max(b),
            ..self
        })
    }
    fn shifted(self, n: i128) -> Option<Self> {
        let delta = n.checked_mul(self.den)?;
        Some(Self {
            lo: self.lo.checked_add(delta)?,
            hi: self.hi.checked_add(delta)?,
            ..self
        })
    }
    fn plus(self, b: Self) -> Option<Self> {
        let mut u = self.scaled(b.den)?;
        let v = b.scaled(self.den)?;
        for (slot, factor) in v.x.into_iter().zip(v.slope) {
            if factor == 0 {
                continue;
            }
            // Identify parameters by immutable slot, never by spelling.
            // Two aliases of the same input must combine their coefficients.
            // If all four slots are in use, drop the whole relation. Dropping
            // only the extra term could manufacture a false equality.
            let i = (0..TERMS)
                .find(|&i| u.slope[i] != 0 && u.x[i] == slot)
                .or_else(|| u.slope.iter().position(|&s| s == 0))?;
            u.x[i] = slot;
            u.slope[i] = u.slope[i].checked_add(factor)?;
        }
        u.lo = u.lo.checked_add(v.lo)?;
        u.hi = u.hi.checked_add(v.hi)?;
        u.den = self.den.checked_mul(b.den)?;
        Some(u)
    }
    fn divided(self, k: i128, src: Abs) -> Option<Self> {
        // n = q*k + r, with |r| < |k| and sign(r) = sign(n) or r = 0.
        let max_r = self.den.checked_mul(k.abs().checked_sub(1)?)?;
        let q = Self {
            lo: if src.hi > 0 {
                self.lo.checked_sub(max_r)?
            } else {
                self.lo
            },
            hi: if src.lo < 0 {
                self.hi.checked_add(max_r)?
            } else {
                self.hi
            },
            den: self.den.checked_mul(k.abs())?,
            ..self
        };
        if k < 0 {
            q.scaled(-1)
        } else {
            Some(q)
        }
    }
    fn project(self, env: &Env<'_>) -> Option<(i128, i128)> {
        let (mut lo, mut hi) = (self.lo, self.hi);
        for (slot, factor) in self.x.into_iter().zip(self.slope) {
            if factor == 0 {
                continue;
            }
            let p = env.get(slot)?.1;
            let a = p.lo.checked_mul(factor)?;
            let b = p.hi.checked_mul(factor)?;
            lo = lo.checked_add(a.min(b))?;
            hi = hi.checked_add(a.max(b))?;
        }
        // Round lower bounds up and upper bounds down, even across zero.
        Some((
            (lo / self.den).checked_add(i128::from(lo % self.den > 0))?,
            (hi / self.den).checked_sub(i128::from(hi % self.den < 0))?,
        ))
    }
}

pub(super) type Env<'a> = Vec<(&'a str, Abs)>;

#[derive(Clone, Copy)]
pub(super) struct Abs {
    pub lo: i128,
    pub hi: i128,
    line: Option<Line>,
}

impl Abs {
    pub fn parameter(x: usize, boolean: bool) -> Self {
        Self {
            lo: if boolean { 0 } else { MIN },
            hi: if boolean { 1 } else { MAX },
            line: Some(Line {
                x: [x; TERMS],
                slope: [1, 0, 0, 0],
                lo: 0,
                hi: 0,
                den: 1,
            }),
        }
    }
    pub fn constant(n: i128) -> Self {
        Self {
            lo: n,
            hi: n,
            line: None,
        }
    }
    pub fn truth(value: Option<bool>) -> Self {
        match value {
            Some(v) => Self::constant(i128::from(v)),
            None => Self {
                lo: 0,
                hi: 1,
                line: None,
            },
        }
    }
    pub fn hull(self, other: Self) -> Self {
        // Retain an affine relation only when both branches use the same
        // input and scale. The union of their offsets is an overestimate.
        let line = match (self.line, other.line) {
            (Some(a), Some(b)) if a.x == b.x && a.slope == b.slope && a.den == b.den => {
                Some(Line {
                    lo: a.lo.min(b.lo),
                    hi: a.hi.max(b.hi),
                    ..a
                })
            }
            _ => None,
        };
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
            line,
        }
    }
    pub fn exact(self) -> bool {
        self.lo == self.hi
    }
    pub fn clipped(self, lo: i128, hi: i128) -> Option<Self> {
        let (lo, hi) = (self.lo.max(lo), self.hi.min(hi));
        (lo <= hi).then_some(Self { lo, hi, ..self })
    }
    fn sum(self, b: Self, sign: i128) -> Option<Line> {
        if b.exact() {
            self.line?.shifted(b.lo * sign)
        } else if self.exact() {
            b.line?.scaled(sign)?.shifted(self.lo)
        } else {
            self.line?.plus(b.line?.scaled(sign)?)
        }
    }
    fn tighten(self, env: &Env<'_>, pos: Pos) -> Analysis<Self> {
        if let Some((lo, hi)) = self.line.and_then(|line| line.project(env)) {
            self.clipped(lo, hi).ok_or((pos, "inconsistent_bounds"))
        } else {
            Ok(self)
        }
    }
    fn difference(self, b: Self) -> Self {
        Self {
            lo: self.lo - b.hi,
            hi: self.hi - b.lo,
            line: self.sum(b, -1),
        }
    }
    pub fn compare(self, b: Self, op: &str, env: &Env<'_>, pos: Pos) -> Analysis<Option<bool>> {
        // Mathematical subtraction here may use 65 bits. The source itself
        // only compares its operands, so it does not need an I64 subtraction.
        let d = self.difference(b).tighten(env, pos)?;
        let (yes, no) = match op {
            "==" => (d.lo == 0 && d.hi == 0, d.hi < 0 || d.lo > 0),
            "!=" => (d.hi < 0 || d.lo > 0, d.lo == 0 && d.hi == 0),
            "<" => (d.hi < 0, d.lo >= 0),
            "<=" => (d.hi <= 0, d.lo > 0),
            ">" => (d.lo > 0, d.hi <= 0),
            ">=" => (d.lo >= 0, d.hi < 0),
            _ => return Err((pos, "unsupported_comparison")),
        };
        Ok(if yes {
            Some(true)
        } else if no {
            Some(false)
        } else {
            None
        })
    }
    pub fn arithmetic(self, b: Self, op: &str, env: &Env<'_>, pos: Pos) -> Analysis<Self> {
        // Inputs are I64 values, so every endpoint product fits i128.
        if matches!(op, "/" | "%") {
            if b.lo <= 0 && b.hi >= 0 {
                return Err((pos, "possible_zero_divisor"));
            }
            if self.lo == MIN && b.lo <= -1 && b.hi >= -1 {
                return Err((pos, "possible_overflow"));
            }
        }
        let v = match op {
            "+" => Self {
                lo: self.lo + b.lo,
                hi: self.hi + b.hi,
                line: self.sum(b, 1),
            },
            "-" => self.difference(b),
            "*" | "/" => {
                // Division is monotone on each axis for a fixed sign of
                // the other operand. The divisor interval excludes zero.
                let f = |x, y| if op == "*" { x * y } else { x / y };
                let (a, c, d, e) = (
                    f(self.lo, b.lo),
                    f(self.lo, b.hi),
                    f(self.hi, b.lo),
                    f(self.hi, b.hi),
                );
                let line = match (op, self.exact(), b.exact()) {
                    ("*", _, true) => self.line.and_then(|r| r.scaled(b.lo)),
                    ("*", true, _) => b.line.and_then(|r| r.scaled(self.lo)),
                    ("/", _, true) => self.line.and_then(|r| r.divided(b.lo, self)),
                    _ => None,
                };
                Self {
                    lo: a.min(c).min(d).min(e),
                    hi: a.max(c).max(d).max(e),
                    line,
                }
            }
            "%" if self.exact() && b.exact() => Self::constant(self.lo % b.lo),
            "%" => {
                let m = b.lo.abs().max(b.hi.abs()) - 1;
                Self {
                    lo: self.lo.min(0).max(-m),
                    hi: self.hi.max(0).min(m),
                    line: None,
                }
            }
            _ => return Err((pos, "unsupported_operation")),
        }
        .tighten(env, pos)?;
        if v.lo < MIN || v.hi > MAX {
            return Err((pos, "possible_overflow"));
        }
        Ok(v)
    }
}
