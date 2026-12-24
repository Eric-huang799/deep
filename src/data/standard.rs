//! Checked operations on nominal generic instances. Map entries are sorted by
//! key contents. Allocation order and hash table iteration cannot affect JSON.
use super::*;
use std::cmp::Ordering;
use Ty::{Bool, I64};

const TEXT: Ty = Ty::Data(0);

#[derive(Clone, Copy)]
pub(super) enum Std {
    Trim,
    Upper,
    Lower,
    Suffix,
    Replace,
    Split(usize),
    Join,
    ListContains,
    Reverse,
    Remove,
    Append(usize),
    Sum,
    MapEmpty,
    MapLen,
    KeyAt,
    ValueAt,
    MapContains,
    MapPut,
    MapGet,
    MapOr,
    MapRemove,
    Lookup,
    Make(bool),
    Is(bool),
    Unwrap(bool),
    UnwrapOr,
    Parse(bool),
}

impl Registry {
    fn bind(&mut self, ty: &str, name: &str, params: Vec<Ty>, ret: Ty, action: Std) {
        self.add(format!("{ty}.{name}"), params, ret, Action::Std(action));
    }
    pub(super) fn lookup_method(&mut self, t: Ty, option: &str, p: Pos) -> DResult<u32> {
        let Ty::Data(id) = t else {
            return Err(invalid(p));
        };
        let name = format!("$lookup:{option}:{id}");
        if let Some(&op) = self.routes.get(&name) {
            return Ok(op);
        }
        if !matches!(
            self.kinds.get(id as usize),
            Some(Kind::List(_) | Kind::Map(_))
        ) {
            return Err(Error::new("E_TYPE", p, "lookup expects a List or Map"));
        }
        let receiver = self
            .names
            .iter()
            .find(|(_, v)| **v == id)
            .map(|(n, _)| n)
            .ok_or_else(|| invalid(p))?;
        let get = &self.methods[*self
            .routes
            .get(&format!("{receiver}.get"))
            .ok_or_else(|| invalid(p))? as usize];
        let some = &self.methods[*self
            .routes
            .get(&format!("{option}.some"))
            .ok_or_else(|| invalid(p))? as usize];
        if some.params.as_slice() != [get.ret] {
            return Err(Error::new(
                "E_TYPE",
                p,
                "lookup Option must contain the collection's value type",
            ));
        }
        if self.methods.len() >= 65536 {
            return Err(bound(p, "method table exhausted"));
        }
        Ok(self.add(name, get.params.clone(), some.ret, Action::Std(Std::Lookup)))
    }
    pub(super) fn bind_text(&mut self, t: Ty) {
        use Std::*;
        for (name, op) in [
            ("trim", Trim),
            ("upper_ascii", Upper),
            ("lower_ascii", Lower),
        ] {
            self.bind("Text", name, vec![t], t, op);
        }
        self.bind("Text", "ends_with", vec![t, t], Bool, Suffix);
        self.bind("Text", "replace", vec![t, t, t], t, Replace);
    }
    pub(super) fn bind_map(&mut self, n: &str, t: Ty, k: Ty, v: Ty) {
        use Std::*;
        self.bind(n, "empty", vec![], t, MapEmpty);
        self.bind(n, "len", vec![t], I64, MapLen);
        self.bind(n, "contains", vec![t, k], Bool, MapContains);
        self.bind(n, "put", vec![t, k, v], t, MapPut);
        self.bind(n, "remove", vec![t, k], t, MapRemove);
        self.bind(n, "get", vec![t, k], v, MapGet);
        self.bind(n, "get_or", vec![t, k, v], v, MapOr);
        self.bind(n, "key_at", vec![t, I64], k, KeyAt);
        self.bind(n, "value_at", vec![t, I64], v, ValueAt);
        self.bind(n, "$iter", vec![t, I64], k, KeyAt);
    }
    pub(super) fn bind_list(&mut self, n: &str, t: Ty, v: Ty, size: usize) {
        use Std::*;
        self.add(format!("{n}.$iter"), vec![t, I64], v, Action::Get);
        self.bind(n, "contains", vec![t, v], Bool, ListContains);
        self.bind(n, "reverse", vec![t], t, Reverse);
        self.bind(n, "remove", vec![t, I64], t, Remove);
        self.bind(n, "concat", vec![t, t], t, Append(size));
        if v == TEXT {
            self.bind(n, "split", vec![TEXT, TEXT], t, Split(size));
            self.bind(n, "join", vec![t, TEXT], TEXT, Join);
        }
        if v == I64 {
            self.bind(n, "sum", vec![t], I64, Sum);
        }
    }
    pub(super) fn bind_choice(&mut self, n: &str, t: Ty, v: Ty, error: Option<Ty>) {
        use Std::*;
        let (good, bad) = if let Some(e) = error {
            self.bind(n, "err", vec![e], t, Make(false));
            self.bind(n, "error", vec![t], e, Unwrap(false));
            ("ok", "err")
        } else {
            self.bind(n, "none", vec![], t, Make(false));
            ("some", "none")
        };
        self.bind(n, &format!("$fail_{bad}"), vec![t], Bool, Is(false));
        self.bind(n, good, vec![v], t, Make(true));
        self.bind(n, &format!("is_{good}"), vec![t], Bool, Is(true));
        self.bind(n, &format!("is_{bad}"), vec![t], Bool, Is(false));
        self.bind(n, "value", vec![t], v, Unwrap(true));
        self.bind(n, "unwrap_or", vec![t, v], v, UnwrapOr);
        if v == I64 && error.is_none_or(|e| e == TEXT) {
            self.bind(n, "parse_i64", vec![TEXT], t, Parse(error.is_some()));
        }
    }
}

fn index(v: Value, p: Pos) -> DResult<usize> {
    let Value::I64(i) = v else {
        return Err(invalid(p));
    };
    usize::try_from(i).map_err(|_| cap(p))
}
fn nonempty(s: &str, p: Pos) -> DResult<&str> {
    if s.is_empty() {
        Err(Error::new(
            "E_TEXT",
            p,
            "expected a nonempty separator or search text",
        ))
    } else {
        Ok(s)
    }
}

impl Arena {
    // Access nested data directly. Calling Value::json on a data handle here
    // would try to reborrow the active arena during a mutating operation.
    pub(super) fn child_json(&self, v: Value, p: Pos) -> DResult<Cow<'_, str>> {
        match v {
            Value::Data(t, j) => self
                .values
                .get(j as usize)
                .filter(|o| o.0 == t)
                .map(|o| Cow::Borrowed(o.2.as_str()))
                .ok_or_else(|| invalid(p)),
            _ => Ok(Cow::Owned(v.json())),
        }
    }
    pub(super) fn map_json(&self, entries: &[(Value, Value)], p: Pos) -> DResult<String> {
        let mut out = String::from("[");
        for (i, &(k, v)) in entries.iter().enumerate() {
            if i != 0 {
                out.push(',');
            }
            out += r#"{"key":"#;
            out += &self.child_json(k, p)?;
            out += r#","value":"#;
            out += &self.child_json(v, p)?;
            out.push('}');
            if out.len() > 16384 {
                return Err(bound(p, "expanded data exceeds 16 KiB"));
            }
        }
        out.push(']');
        Ok(out)
    }
    fn compare_key(&self, left: Value, right: Value, p: Pos) -> DResult<Ordering> {
        use Value::*;
        Ok(match (left, right) {
            (I64(a), I64(b)) => a.cmp(&b),
            (Bool(a), Bool(b)) => a.cmp(&b),
            (Pair(a, b), Pair(c, d)) => (a, b).cmp(&(c, d)),
            (Data(0, _), Data(0, _)) => self.text(left, p)?.cmp(self.text(right, p)?),
            _ => return Err(invalid(p)),
        })
    }
    fn position(
        &self,
        items: &[(Value, Value)],
        key: Value,
        p: Pos,
    ) -> DResult<(usize, Option<Value>)> {
        let (mut lo, mut hi) = (0, items.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.compare_key(items[mid].0, key, p)? == Ordering::Less {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Ok((
            lo,
            items
                .get(lo)
                .filter(|entry| entry.0 == key)
                .map(|entry| entry.1),
        ))
    }
    fn map_op(&mut self, r: &Registry, op: Std, x: &[Value], p: Pos) -> DResult<Value> {
        use Std::*;
        let Body::Entries(items) = self.get(x[0], p)? else {
            return Err(invalid(p));
        };
        match op {
            MapLen => return Ok(Value::I64(items.len() as i64)),
            KeyAt | ValueAt => {
                let &(k, v) = items.get(index(x[1], p)?).ok_or_else(|| cap(p))?;
                return Ok(if matches!(op, KeyAt) { k } else { v });
            }
            _ => (),
        }
        let (lo, found) = self.position(items, x[1], p)?;
        match op {
            MapContains => return Ok(Value::Bool(found.is_some())),
            MapGet | MapOr => {
                return match found {
                    Some(value) => Ok(value),
                    None if matches!(op, MapOr) => Ok(x[2]),
                    None => Err(Error::new("E_KEY", p, "key not found in Map")),
                }
            }
            MapRemove if found.is_none() => return Ok(x[0]),
            MapRemove | MapPut => (),
            _ => return Err(invalid(p)),
        }
        let Value::Data(id, _) = x[0] else {
            return Err(invalid(p));
        };
        let Kind::Map(size) = r.kinds[id as usize] else {
            return Err(invalid(p));
        };
        let mut next = items.clone();
        if matches!(op, MapRemove) {
            next.remove(lo);
        } else if found.is_some() {
            next[lo].1 = x[2];
        } else if next.len() < size {
            next.insert(lo, (x[1], x[2]));
        } else {
            return Err(cap(p));
        }
        self.save(r, x[0].ty(), Body::Entries(next), p)
    }
    pub(super) fn standard(
        &mut self,
        r: &Registry,
        op: Std,
        ret: Ty,
        x: &[Value],
        p: Pos,
    ) -> DResult<Value> {
        use Std::*;
        let body = match op {
            Trim => Body::Text(self.text(x[0], p)?.trim().to_owned()),
            Upper => Body::Text(self.text(x[0], p)?.to_ascii_uppercase()),
            Lower => Body::Text(self.text(x[0], p)?.to_ascii_lowercase()),
            Suffix => {
                return Ok(Value::Bool(
                    self.text(x[0], p)?.ends_with(self.text(x[1], p)?),
                ))
            }
            Replace => {
                let s = self.text(x[0], p)?;
                let pat = nonempty(self.text(x[1], p)?, p)?;
                let replacement = self.text(x[2], p)?;
                let extra = replacement.len().saturating_sub(pat.len()) * s.matches(pat).count();
                if s.len() + extra > 4096 {
                    return Err(bound(p, "Text exceeds 4096 UTF-8 bytes"));
                }
                Body::Text(s.replace(pat, replacement))
            }
            Split(size) => {
                let parts: Vec<_> = self
                    .text(x[0], p)?
                    .split(nonempty(self.text(x[1], p)?, p)?)
                    .take(size + 1)
                    .map(str::to_owned)
                    .collect();
                if parts.len() > size {
                    return Err(cap(p));
                }
                Body::Fields(
                    parts
                        .into_iter()
                        .map(|s| self.save(r, TEXT, Body::Text(s), p))
                        .collect::<DResult<_>>()?,
                )
            }
            Join => {
                let sep = self.text(x[1], p)?;
                let mut s = String::new();
                for (i, &v) in self.fields(x[0], p)?.iter().enumerate() {
                    if i > 0 {
                        s += sep;
                    }
                    s += self.text(v, p)?;
                    if s.len() > 4096 {
                        return Err(bound(p, "Text exceeds 4096 UTF-8 bytes"));
                    }
                }
                Body::Text(s)
            }
            ListContains => return Ok(Value::Bool(self.fields(x[0], p)?.contains(&x[1]))),
            Reverse | Remove | Append(_) => {
                let mut items = self.fields(x[0], p)?.to_vec();
                match op {
                    Reverse => items.reverse(),
                    Remove => {
                        let i = index(x[1], p)?;
                        if i >= items.len() {
                            return Err(cap(p));
                        }
                        items.remove(i);
                    }
                    Append(size) => {
                        let rest = self.fields(x[1], p)?;
                        if items.len() + rest.len() > size {
                            return Err(cap(p));
                        }
                        items.extend_from_slice(rest);
                    }
                    _ => return Err(invalid(p)),
                }
                Body::Fields(items)
            }
            Sum => {
                let mut sum = 0i64;
                for &item in self.fields(x[0], p)? {
                    let Value::I64(n) = item else {
                        return Err(invalid(p));
                    };
                    sum = sum
                        .checked_add(n)
                        .ok_or_else(|| Error::new("E_OVERFLOW", p, "I64 arithmetic overflow"))?;
                }
                return Ok(Value::I64(sum));
            }
            MapEmpty => Body::Entries(vec![]),
            MapLen | KeyAt | ValueAt | MapContains | MapPut | MapGet | MapOr | MapRemove => {
                return self.map_op(r, op, x, p);
            }
            Lookup => {
                let found = match self.get(x[0], p)? {
                    Body::Fields(xs) => {
                        let Value::I64(i) = x[1] else {
                            return Err(invalid(p));
                        };
                        usize::try_from(i).ok().and_then(|i| xs.get(i).copied())
                    }
                    Body::Entries(items) => self.position(items, x[1], p)?.1,
                    _ => return Err(invalid(p)),
                };
                Body::Choice(found.is_some(), found)
            }
            Make(tag) => Body::Choice(tag, x.first().copied()),
            Is(_) | Unwrap(_) | UnwrapOr => {
                let Body::Choice(tag, payload) = self.get(x[0], p)? else {
                    return Err(invalid(p));
                };
                return match op {
                    Is(wanted) => Ok(Value::Bool(wanted == *tag)),
                    Unwrap(wanted) if wanted != *tag => Err(Error::new(
                        "E_UNWRAP",
                        p,
                        "value does not contain this payload",
                    )),
                    UnwrapOr if !tag => Ok(x[1]),
                    _ => payload.ok_or_else(|| invalid(p)),
                };
            }
            Parse(with_error) => match self.text(x[0], p)?.parse::<i64>() {
                Ok(n) => Body::Choice(true, Some(Value::I64(n))),
                Err(_) if with_error => {
                    let e = self.save(r, TEXT, Body::Text("invalid I64".into()), p)?;
                    Body::Choice(false, Some(e))
                }
                Err(_) => Body::Choice(false, None),
            },
        };
        self.save(r, ret, body, p)
    }
}
