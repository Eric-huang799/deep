//! Closed, little-endian encoding of checked instructions. Never store native
//! pointers, executable pages, host handles, or an acceptance verdict.
use super::*;

type Signatures = BTreeMap<String, Sig>;
pub(crate) const LIMIT: usize = 8 << 20;

fn num(out: &mut Vec<u8>, n: usize) {
    if n < u8::MAX as usize {
        out.push(n as u8);
    } else {
        out.push(u8::MAX);
        out.extend((n as u32).to_le_bytes());
    }
}
fn pos(out: &mut Vec<u8>, p: Pos) {
    num(out, p.line);
    num(out, p.col);
}
fn tag(t: Ty) -> u8 {
    match t {
        Ty::I64 => 0,
        Ty::Bool => 1,
        Ty::F32x4 => 2,
        Ty::Pair => 3,
        Ty::Data(_) => 255,
    }
}
fn symbol(out: &mut Vec<u8>, name: &str, sig: &Sig) {
    num(out, name.len());
    out.extend(name.as_bytes());
    num(out, sig.params.len());
    out.extend(sig.params.iter().map(|t| tag(*t)));
    out.push(tag(sig.ret));
}

pub(crate) fn encode<'a>(
    codes: impl Iterator<Item = &'a Code>,
    sigs: &Signatures,
) -> Option<Vec<u8>> {
    if crate::data::typed(sigs) {
        return None;
    }
    let mut out = Vec::new();
    for code in codes {
        symbol(&mut out, &code.name, &code.sig);
        pos(&mut out, code.pos);
        num(&mut out, code.slots);
        num(&mut out, code.instructions.len());
        for (op, p) in &code.instructions {
            // Coordinates are relative to the function declaration. Using
            // the absolute line for an unusual synthetic position would be
            // ambiguous, so simply decline to cache that module.
            num(&mut out, p.line.checked_sub(code.pos.line)?);
            num(&mut out, p.col);
            match op {
                Op::Const(Value::I64(v)) if u16::try_from(*v).is_ok() => {
                    out.push(15);
                    out.extend((*v as u16).to_le_bytes());
                }
                Op::Const(Value::I64(v)) => {
                    out.push(0);
                    out.extend(v.to_le_bytes());
                }
                Op::Const(Value::Bool(v)) => out.extend([1, *v as u8]),
                // Aggregate values are constructed at runtime in this version.
                Op::Const(_) => return None,
                Op::Load(i) => {
                    out.push(2);
                    num(&mut out, *i);
                }
                Op::Store(i) => {
                    out.push(3);
                    num(&mut out, *i);
                }
                Op::Neg => out.push(4),
                Op::Not => out.push(5),
                Op::Binary(b) => out.extend([6, *b as u8]),
                Op::Jump(target) => {
                    out.push(7);
                    num(&mut out, *target);
                }
                Op::Branch { when, keep, target } => {
                    out.extend([8, *when as u8, *keep as u8]);
                    num(&mut out, *target);
                }
                Op::Check("E_REQUIRES", _) => out.push(9),
                Op::Check("E_ENSURES", _) => out.push(10),
                Op::Check("E_ASSERT", _) => out.push(11),
                Op::Check(..) => return None,
                Op::Native(b) => out.extend([
                    12,
                    match b {
                        Native::Pack => 0,
                        Native::Add => 1,
                        Native::Lane => 2,
                        Native::Pair => 3,
                        Native::First => 4,
                        Native::Second => 5,
                        Native::Data(_) => return None,
                    },
                ]),
                Op::Call(name, ..) => {
                    out.push(13);
                    // An import can change even when this module is unchanged.
                    symbol(&mut out, name, sigs.get(name)?);
                }
                Op::Return => out.push(14),
            }
            if out.len() > LIMIT {
                return None;
            }
        }
    }
    Some(out)
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    fn num(&mut self) -> Option<usize> {
        match self.byte()? {
            u8::MAX => Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize),
            x => Some(x as usize),
        }
    }
    fn bounded(&mut self, max: usize) -> Option<usize> {
        let n = self.num()?;
        (n <= max).then_some(n)
    }
    fn pos(&mut self) -> Option<Pos> {
        Some(Pos {
            line: self.bounded(crate::MAX_FILE + 1)?,
            col: self.bounded(crate::MAX_FILE + 1)?,
        })
    }
    fn symbol<'s>(&mut self, sigs: &'s Signatures) -> Option<(String, &'s Sig)> {
        let n = self.bounded(257)?;
        let name = std::str::from_utf8(self.take(n)?).ok()?;
        let sig = sigs.get(name)?;
        if self.num()? != sig.params.len()
            || self
                .take(sig.params.len())?
                .iter()
                .copied()
                .ne(sig.params.iter().map(|t| tag(*t)))
            || self.byte()? != tag(sig.ret)
        {
            return None;
        }
        Some((name.into(), sig))
    }
    fn code(&mut self, sigs: &Signatures) -> Option<Code> {
        use Binary::*;
        let ops = [Add, Sub, Mul, Div, Rem, Eq, Ne, Lt, Le, Gt, Ge];
        let builtin = [
            Native::Pack,
            Native::Add,
            Native::Lane,
            Native::Pair,
            Native::First,
            Native::Second,
        ];
        let (name, sig) = self.symbol(sigs)?;
        let pos = self.pos()?;
        let slots = self.bounded(MAX_SLOTS - 1)?;
        let count = self.bounded(1_000_000)?;
        if count == 0 || count > self.0.len() / 3 || sig.params.len() > slots {
            return None;
        }
        let mut deps = BTreeSet::new();
        let mut instructions = Vec::with_capacity(count);
        for _ in 0..count {
            let p = Pos {
                line: pos.line + self.bounded(crate::MAX_FILE + 1 - pos.line)?,
                col: self.bounded(crate::MAX_FILE + 1)?,
            };
            let op = match self.byte()? {
                15 => Op::Const(Value::I64(
                    u16::from_le_bytes(self.take(2)?.try_into().ok()?) as i64,
                )),
                0 => Op::Const(Value::I64(i64::from_le_bytes(
                    self.take(8)?.try_into().ok()?,
                ))),
                1 => Op::Const(Value::Bool(self.flag()?)),
                2 => Op::Load(self.bounded(slots)?),
                3 => Op::Store(self.bounded(slots.checked_sub(1)?)?),
                4 => Op::Neg,
                5 => Op::Not,
                6 => Op::Binary(*ops.get(self.byte()? as usize)?),
                7 => Op::Jump(self.bounded(count - 1)?),
                8 => Op::Branch {
                    when: self.flag()?,
                    keep: self.flag()?,
                    target: self.bounded(count - 1)?,
                },
                9 => Op::Check("E_REQUIRES", "precondition failed"),
                10 => Op::Check("E_ENSURES", "postcondition failed"),
                11 => Op::Check("E_ASSERT", "assertion failed"),
                12 => Op::Native(*builtin.get(self.byte()? as usize)?),
                13 => {
                    let (target, s) = self.symbol(sigs)?;
                    deps.insert(target.clone());
                    Op::Call(target, s.params.len(), s.ret)
                }
                14 => Op::Return,
                _ => return None,
            };
            instructions.push((op, p));
        }
        if !matches!(instructions.last(), Some((Op::Return, _))) {
            return None;
        }
        Some(Code {
            deps,
            name,
            pos,
            sig: sig.clone(),
            slots,
            instructions,
        })
    }
}
pub(crate) fn decode(
    bytes: &[u8],
    module: &str,
    sigs: &Signatures,
) -> Option<BTreeMap<String, Code>> {
    if bytes.is_empty() || bytes.len() > LIMIT {
        return None;
    }
    let mut r = Reader(bytes);
    let mut codes = BTreeMap::new();
    while !r.0.is_empty() {
        let code = r.code(sigs)?;
        if code.name.split_once('.')?.0 != module || codes.insert(code.name.clone(), code).is_some()
        {
            return None;
        }
    }
    Some(codes)
}
