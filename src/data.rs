//! Immutable data values have nominal types. Only a private handle crosses the
//! native boundary. The request arena interns each distinct value so equality,
//! repeated tests and the second execution backend see the same stable identity.
mod instantiate;
mod standard;
use crate::{model::*, quoted, Sources};
use standard::Std;
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap as Map, HashMap},
    rc::Rc,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Def {
    Record(Vec<(String, String)>),
    Enum(Vec<String>),
    List(String, usize),
    Map(String, String, usize),
    Option(String),
    Result(String, String),
    Template(Vec<String>, Vec<(String, String)>),
    Instance(String, Vec<String>),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Decl {
    pub module: String,
    pub name: String,
    pub def: Def,
}
#[derive(Clone)]
enum Kind {
    Text,
    Record(Vec<String>),
    Enum(Vec<String>),
    List(usize),
    Map(usize),
    Option,
    Result,
}
#[derive(Clone)]
enum Action {
    Record,
    Variant(usize),
    Field(usize),
    Empty,
    Len,
    Get,
    Push,
    Set,
    Literal(String),
    Concat,
    Contains,
    Prefix,
    Slice,
    Find,
    Decimal,
    Format,
    Std(Std),
}
struct Method {
    params: Vec<Ty>,
    ret: Ty,
    action: Action,
}
#[derive(Default)]
struct Registry {
    names: Map<String, u32>,
    kinds: Vec<Kind>,
    routes: Map<String, u32>,
    methods: Vec<Method>,
    literal_bytes: usize,
    defs: Map<String, Def>,
}
#[derive(Default)]
pub struct Types {
    reg: Rc<RefCell<Registry>>,
    decls: Vec<Decl>,
    baseline: Vec<Decl>,
}
thread_local! {
    static ACTIVE:RefCell<Rc<RefCell<Registry>>>=RefCell::default();
    static ARENA:RefCell<Arena>=RefCell::default();
}
fn active<T>(f: impl FnOnce(&Registry) -> T) -> T {
    ACTIVE.with(|s| f(&s.borrow().borrow()))
}
fn bad(msg: impl Into<String>) -> Error {
    Error::new("E_SCHEMA", Pos::default(), msg)
}
fn bound(pos: Pos, msg: &str) -> Error {
    Error::new("E_LIMIT", pos, msg)
}
fn invalid(pos: Pos) -> Error {
    Error::new("E_TYPE", pos, "invalid typed data operation")
}
fn cap(pos: Pos) -> Error {
    Error::new(
        "E_BOUNDS",
        pos,
        "index or capacity outside the declared bounds",
    )
}
pub fn ty(name: &str) -> Option<Ty> {
    active(|r| r.names.get(name).copied().map(Ty::Data))
}
fn ty_name(r: &Registry, ty: Ty) -> Option<String> {
    Some(match ty {
        Ty::I64 => "I64".into(),
        Ty::Bool => "Bool".into(),
        Ty::Pair => "Pair".into(),
        Ty::F32x4 => "F32x4".into(),
        Ty::Data(id) => r
            .names
            .iter()
            .find(|(_, v)| **v == id)
            .map(|(name, _)| name.clone())?,
    })
}
/// Field names and declared type names of one record declaration. A workspace
/// output may only carry a record whose shape is exactly this list.
pub fn record_shape(name: &str) -> Option<Vec<(String, String)>> {
    active(|r| {
        let id = *r.names.get(name)? as usize;
        let Kind::Record(fields) = r.kinds.get(id)? else {
            return None;
        };
        let mut out = Vec::with_capacity(fields.len());
        for field in fields {
            let method = *r.routes.get(&format!("{name}.{field}"))?;
            let ret = r.methods.get(method as usize)?.ret;
            out.push((field.clone(), ty_name(r, ret)?));
        }
        Some(out)
    })
}
/// Field values of an interned record in declaration order. Used only to copy
/// a verified record onto the frozen workspace wire.
pub fn record_values(value: Value) -> Option<Vec<Value>> {
    ARENA.with(|a| match a.borrow().get(value, Pos::default()) {
        Ok(Body::Fields(values)) => Some(values.clone()),
        _ => None,
    })
}
pub fn option_element(name: &str) -> Option<String> {
    active(|r| match r.defs.get(name)? {
        Def::Option(value) => Some(value.clone()),
        _ => None,
    })
}
pub fn result_elements(name: &str) -> Option<(String, String)> {
    active(|r| match r.defs.get(name)? {
        Def::Result(value, error) => Some((value.clone(), error.clone())),
        _ => None,
    })
}
/// Tag and payload of an Option or Result value. `true` means some/ok.
pub fn choice(value: Value) -> Option<(bool, Option<Value>)> {
    ARENA.with(|a| match a.borrow().get(value, Pos::default()) {
        Ok(Body::Choice(tag, payload)) => Some((*tag, *payload)),
        _ => None,
    })
}
pub fn variants(name: &str) -> Option<Vec<String>> {
    active(|r| match r.kinds.get(*r.names.get(name)? as usize)? {
        Kind::Enum(v) => Some(v.clone()),
        Kind::Option => Some(vec!["some".into(), "none".into()]),
        Kind::Result => Some(vec!["ok".into(), "err".into()]),
        _ => None,
    })
}
/// Returns the error constructor to use for a ? binding, when applicable.
pub fn failure(name: &str) -> Option<&'static str> {
    active(|r| match r.kinds.get(*r.names.get(name)? as usize)? {
        Kind::Option => Some("none"),
        Kind::Result => Some("err"),
        _ => None,
    })
}
pub fn case(name: &str, variant: &str) -> Option<(&'static str, Option<&'static str>)> {
    active(
        |r| match (r.kinds.get(*r.names.get(name)? as usize)?, variant) {
            (Kind::Option, "some") => Some(("is_some", Some("value"))),
            (Kind::Option, "none") => Some(("is_none", None)),
            (Kind::Result, "ok") => Some(("is_ok", Some("value"))),
            (Kind::Result, "err") => Some(("is_err", Some("error"))),
            _ => None,
        },
    )
}
pub fn typed(sigs: &Map<String, Sig>) -> bool {
    sigs.values()
        .any(|s| matches!(s.ret, Ty::Data(_)) || s.params.iter().any(|t| matches!(t, Ty::Data(_))))
}
impl Types {
    pub fn prepare(&mut self, inputs: &Sources, pin: bool, project: bool) -> DResult<bool> {
        // The declaration table is frozen independently of synthesized type IDs.
        let mut decls = vec![];
        for (name, src) in inputs {
            decls.extend(crate::parser::declarations(src).map_err(|e| e.at(name))?);
            if decls.len() > 128 {
                return Err(bad("at most 128 type declarations per package"));
            }
        }
        if project && !pin && self.baseline != decls {
            return Err(Error::new(
                "E_FROZEN",
                Pos::default(),
                "data declarations and generic arguments are frozen",
            ));
        }
        let changed = self.decls != decls
            || self.reg.borrow().literal_bytes > 2 << 20
            || self.reg.borrow().methods.len() > 24000;
        if changed || self.reg.borrow().kinds.is_empty() {
            let r = Registry::new(&decls, inputs)?;
            self.reg = Rc::new(RefCell::new(r));
            self.decls = decls;
        }
        if pin {
            self.baseline = self.decls.clone();
        }
        ACTIVE.with(|s| *s.borrow_mut() = self.reg.clone());
        reset_arena();
        Ok(changed)
    }
    pub fn has_decls(&self) -> bool {
        !self.decls.is_empty()
    }
    pub fn description(&self) -> String {
        let entries = self
            .decls
            .iter()
            .map(|d| {
                let v = match &d.def {
                    Def::Record(fs) => format!(
                        "record {} {{ {} }}",
                        d.name,
                        fs.iter()
                            .map(|(n, t)| format!("{n}: {t}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    Def::Enum(vs) => format!("enum {} {{ {} }}", d.name, vs.join(", ")),
                    Def::List(t, n) => format!("list {}({t}, {n});", d.name),
                    Def::Map(k, v, n) => format!("type {} = Map<{k}, {v}, {n}>;", d.name),
                    Def::Option(v) => format!("type {} = Option<{v}>;", d.name),
                    Def::Result(v, e) => format!("type {} = Result<{v}, {e}>;", d.name),
                    Def::Instance(base, args) => {
                        format!("type {} = {base}<{}>;", d.name, args.join(", "))
                    }
                    Def::Template(params, fs) => format!(
                        "record {}<{}> {{ {} }}",
                        d.name,
                        params.join(", "),
                        fs.iter()
                            .map(|(n, t)| format!("{n}: {t}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                };
                quoted(&v)
            })
            .collect::<Vec<_>>();
        format!("[{}]", entries.join(","))
    }
}
impl Registry {
    fn add(&mut self, name: String, params: Vec<Ty>, ret: Ty, action: Action) -> u32 {
        let id = self.methods.len() as u32;
        self.methods.push(Method {
            params,
            ret,
            action,
        });
        self.routes.insert(name, id);
        id
    }
    fn lookup(&self, n: &str) -> DResult<Ty> {
        match n {
            "I64" => Ok(Ty::I64),
            "Bool" => Ok(Ty::Bool),
            "Pair" => Ok(Ty::Pair),
            _ => self
                .names
                .get(n)
                .map(|i| Ty::Data(*i))
                .ok_or_else(|| bad(format!("unknown data type '{n}'"))),
        }
    }
    fn new(decls: &[Decl], inputs: &Sources) -> DResult<Self> {
        use Action::*;
        let mut r = Self::default();
        let text = Ty::Data(0);
        r.names.insert("Text".into(), 0);
        r.kinds.push(Kind::Text);
        for (name, p, ret, act) in [
            ("len", vec![text], Ty::I64, Len),
            ("concat", vec![text, text], text, Concat),
            ("contains", vec![text, text], Ty::Bool, Contains),
            ("starts_with", vec![text, text], Ty::Bool, Prefix),
            ("slice", vec![text, Ty::I64, Ty::I64], text, Slice),
            ("find", vec![text, text], Ty::I64, Find),
            ("parse_i64", vec![text], Ty::I64, Decimal),
            ("from_i64", vec![Ty::I64], text, Format),
        ] {
            r.add(format!("Text.{name}"), p, ret, act);
        }
        r.bind_text(text);
        let concrete = instantiate::expand(decls, inputs)?;
        let decls = concrete.as_ref();
        r.defs = decls
            .iter()
            .map(|d| (d.name.clone(), d.def.clone()))
            .collect();
        for d in decls {
            if matches!(d.name.as_str(), "Pair" | "native")
                || inputs.contains_key(&d.name)
                || r.names
                    .insert(d.name.clone(), r.names.len() as u32)
                    .is_some()
            {
                return Err(
                    bad(format!("duplicate or reserved data type '{}'", d.name)).at(&d.module)
                );
            }
        }
        let mut edges = vec![vec![]; decls.len() + 1];
        for (num, d) in decls.iter().enumerate() {
            let t = Ty::Data(num as u32 + 1);
            let n = &d.name;
            let mut seen = std::collections::BTreeSet::new();
            let mut check = |name: &String| {
                if seen.insert(name.clone()) {
                    Ok(())
                } else {
                    Err(bad(format!("duplicate member {n}.{name}")))
                }
            };
            match &d.def {
                Def::Record(fs) => {
                    let mut params = vec![];
                    for (i, (f, ty)) in fs.iter().enumerate() {
                        check(f)?;
                        let field = r.lookup(ty)?;
                        if let Ty::Data(id) = field {
                            edges[num + 1].push(id as usize)
                        }
                        params.push(field);
                        r.add(format!("{n}.{f}"), vec![t], field, Field(i));
                    }
                    r.add(n.clone(), params, t, Record);
                    r.kinds
                        .push(Kind::Record(fs.iter().map(|(k, _)| k.clone()).collect()));
                }
                Def::Enum(vs) => {
                    for (i, v) in vs.iter().enumerate() {
                        check(v)?;
                        r.add(format!("{n}.{v}"), vec![], t, Variant(i));
                    }
                    r.kinds.push(Kind::Enum(vs.clone()));
                }
                Def::List(ty, size) => {
                    let elt = r.lookup(ty)?;
                    if let Ty::Data(id) = elt {
                        edges[num + 1].push(id as usize)
                    }
                    r.add(format!("{n}.empty"), vec![], t, Empty);
                    r.add(format!("{n}.len"), vec![t], Ty::I64, Len);
                    r.add(format!("{n}.get"), vec![t, Ty::I64], elt, Get);
                    r.add(format!("{n}.push"), vec![t, elt], t, Push);
                    r.add(format!("{n}.set"), vec![t, Ty::I64, elt], t, Set);
                    r.bind_list(n, t, elt, *size);
                    r.kinds.push(Kind::List(*size));
                }
                Def::Map(key, val, size) => {
                    let key = r.lookup(key)?;
                    let val = r.lookup(val)?;
                    if !matches!(key, Ty::Bool | Ty::I64 | Ty::Pair | Ty::Data(0)) {
                        return Err(bad("Map keys must be Bool, I64, Pair or Text").at(&d.module));
                    }
                    for arg in [key, val] {
                        if let Ty::Data(id) = arg {
                            edges[num + 1].push(id as usize);
                        }
                    }
                    r.bind_map(n, t, key, val);
                    r.kinds.push(Kind::Map(*size));
                }
                Def::Option(ok) | Def::Result(ok, _) => {
                    let value = r.lookup(ok)?;
                    let error = if let Def::Result(_, e) = &d.def {
                        Some(r.lookup(e)?)
                    } else {
                        None
                    };
                    for arg in std::iter::once(value).chain(error) {
                        if let Ty::Data(id) = arg {
                            edges[num + 1].push(id as usize);
                        }
                    }
                    r.bind_choice(n, t, value, error);
                    r.kinds.push(if error.is_some() {
                        Kind::Result
                    } else {
                        Kind::Option
                    });
                }
                Def::Instance(..) | Def::Template(..) => {
                    return Err(bad("unexpanded type declaration"))
                }
            }
        }
        // A bound on schema depth bounds recursive value expansion as well.
        let mut depth = vec![0; edges.len()];
        depth[0] = 1;
        for _ in 0..8 {
            for (i, children) in edges.iter().enumerate().skip(1) {
                if children.iter().all(|&j| depth[j] > 0) {
                    depth[i] = 1 + children.iter().map(|&j| depth[j]).max().unwrap_or(0)
                }
            }
        }
        if depth.iter().any(|&n| n == 0 || n > 8) {
            return Err(bad("recursive types or more than 8 levels"));
        }
        Ok(r)
    }
}
pub fn resolve(name: &str, pos: Pos) -> DResult<Option<u32>> {
    if let Some(id) = active(|r| r.routes.get(name).copied()) {
        return Ok(Some(id));
    }
    if let Some(s) = name.strip_prefix("$literal:") {
        return ACTIVE.with(|cell| {
            let inner = cell.borrow();
            let mut r = inner.borrow_mut();
            if r.literal_bytes + s.len() > 4 << 20 || r.methods.len() >= 65536 {
                return Err(bound(pos, "literal table exhausted"));
            }
            r.literal_bytes += s.len();
            Ok(Some(r.add(
                name.into(),
                vec![],
                Ty::Data(0),
                Action::Literal(s.into()),
            )))
        });
    }
    Ok(None)
}
pub fn field(t: Ty, f: &str, pos: Pos) -> DResult<u32> {
    // Only the parser can generate these receiver operations. Binding lookup
    // on demand avoids registering all collection × Option combinations.
    if let Some(option) = f.strip_prefix("$lookup:") {
        return ACTIVE.with(|cell| {
            let inner = cell.borrow();
            let mut r = inner.borrow_mut();
            r.lookup_method(t, option, pos)
        });
    }
    let Ty::Data(id) = t else {
        return Err(invalid(pos));
    };
    active(|r| {
        let type_name = r
            .names
            .iter()
            .find(|(_, v)| **v == id)
            .map(|(name, _)| name.clone());
        let available = |r: &Registry| {
            let Some(name) = &type_name else {
                return String::new();
            };
            let prefix = format!("{name}.");
            let mut names: Vec<&str> = r
                .routes
                .keys()
                .filter_map(|key| key.strip_prefix(&prefix))
                .filter(|method| !method.starts_with('$'))
                .collect();
            names.sort_unstable();
            names.dedup();
            if names.is_empty() {
                String::new()
            } else {
                format!(
                    "available on {name}: {}",
                    names.iter().take(12).cloned().collect::<Vec<_>>().join(", ")
                )
            }
        };
        let op = r
            .names
            .iter()
            .find(|(_, v)| **v == id)
            .and_then(|(name, _)| r.routes.get(&format!("{name}.{f}")))
            .copied()
            .ok_or_else(|| {
                if f.starts_with("$fail") {
                    Error::new("E_TYPE", pos, "? needs matching Option or Result variants")
                        .hint("declare the function to return an Option or Result instance")
                } else if f == "$iter" {
                    Error::new("E_TYPE", pos, "for expects a List or Map")
                        .hint("iterate over a List or Map, or use an index while loop")
                } else {
                    let hint = available(r);
                    let e = Error::new("E_FIELD", pos, format!("unknown field or method '{f}'"));
                    if hint.is_empty() {
                        e
                    } else {
                        e.hint(hint)
                    }
                }
            })?;
        if r.methods[op as usize].params.first() != Some(&t) {
            return Err(invalid(pos));
        }
        Ok(op)
    })
}
pub fn signature(i: u32) -> (Cow<'static, [Ty]>, Ty) {
    active(|r| {
        let m = &r.methods[i as usize];
        (Cow::Owned(m.params.clone()), m.ret)
    })
}
#[derive(Debug, Hash, Eq, PartialEq, Clone)]
enum Body {
    Text(String),
    Fields(Vec<Value>),
    Variant(usize),
    Entries(Vec<(Value, Value)>),
    Choice(bool, Option<Value>),
}
#[derive(Default)]
struct Arena {
    ids: HashMap<(u32, Body), u32>,
    values: Vec<(u32, Body, String)>,
    bytes: usize,
    slots: usize,
}
impl Arena {
    fn get(&self, v: Value, p: Pos) -> DResult<&Body> {
        let Value::Data(t, i) = v else {
            return Err(invalid(p));
        };
        self.values
            .get(i as usize)
            .filter(|x| x.0 == t)
            .map(|x| &x.1)
            .ok_or_else(|| invalid(p))
    }
    fn text(&self, v: Value, p: Pos) -> DResult<&str> {
        if let Body::Text(s) = self.get(v, p)? {
            Ok(s)
        } else {
            Err(invalid(p))
        }
    }
    fn fields(&self, v: Value, p: Pos) -> DResult<&[Value]> {
        if let Body::Fields(s) = self.get(v, p)? {
            Ok(s)
        } else {
            Err(invalid(p))
        }
    }
    fn save(&mut self, r: &Registry, t: Ty, b: Body, p: Pos) -> DResult<Value> {
        let Ty::Data(id) = t else {
            return Err(invalid(p));
        };
        let key = (id, b);
        if let Some(&index) = self.ids.get(&key) {
            return Ok(Value::Data(id, index));
        }
        let mut slots = 1;
        let s = match (&r.kinds[id as usize], &key.1) {
            (Kind::Text, Body::Text(x)) => {
                if x.len() > 4096 {
                    return Err(bound(p, "Text exceeds 4096 UTF-8 bytes"));
                }
                quoted(x)
            }
            (Kind::Enum(names), Body::Variant(i)) => quoted(&names[*i]),
            (Kind::Map(_), Body::Entries(entries)) => {
                slots += 2 * entries.len();
                self.map_json(entries, p)?
            }
            (Kind::Option, Body::Choice(false, None)) => r#"{"none":true}"#.into(),
            (Kind::Option, Body::Choice(true, Some(v))) => {
                format!(r#"{{"some":{}}}"#, self.child_json(*v, p)?)
            }
            (Kind::Result, Body::Choice(tag, Some(v))) => {
                let name = if *tag { "ok" } else { "err" };
                format!(r#"{{"{name}":{}}}"#, self.child_json(*v, p)?)
            }
            (k @ (Kind::Record(_) | Kind::List(_)), Body::Fields(xs)) => {
                let fields = if let Kind::Record(f) = k {
                    Some(f)
                } else {
                    None
                };
                let mut out = String::from(if fields.is_some() { "{" } else { "[" });
                for (i, x) in xs.iter().enumerate() {
                    if i > 0 {
                        out.push(',')
                    }
                    if let Some(names) = fields {
                        out += &quoted(&names[i]);
                        out.push(':');
                    }
                    out += &self.child_json(*x, p)?;
                    if out.len() > 16384 {
                        return Err(bound(p, "expanded data exceeds 16 KiB"));
                    }
                }
                slots += xs.len();
                out.push(if fields.is_some() { '}' } else { ']' });
                out
            }
            _ => return Err(invalid(p)),
        };
        if s.len() > 16384
            || self.bytes + s.len() > 12 << 20
            || self.values.len() >= 65536
            || self.slots + slots > 200000
        {
            return Err(bound(p, "request data budget exceeded"));
        }
        self.bytes += s.len();
        self.slots += slots;
        let index = self.values.len() as u32;
        self.values.push((id, key.1.clone(), s));
        self.ids.insert(key, index);
        Ok(Value::Data(id, index))
    }
    fn eval(&mut self, r: &Registry, m: &Method, x: &[Value], p: Pos) -> DResult<Value> {
        use Action::*;
        use Value::{Bool, I64};
        let idx = |v| match v {
            I64(i) => usize::try_from(i).map_err(|_| cap(p)),
            _ => Err(invalid(p)),
        };
        let b = match &m.action {
            Std(op) => return self.standard(r, *op, m.ret, x, p),
            Literal(s) => Body::Text(s.clone()),
            Format => {
                let I64(n) = x[0] else { return Err(invalid(p)) };
                Body::Text(n.to_string())
            }
            Record => Body::Fields(x.to_vec()),
            Variant(i) => Body::Variant(*i),
            Empty => Body::Fields(vec![]),
            Field(i) => {
                return self
                    .fields(x[0], p)?
                    .get(*i)
                    .copied()
                    .ok_or_else(|| invalid(p))
            }
            Len => {
                return Ok(I64(match self.get(x[0], p)? {
                    Body::Fields(xs) => xs.len(),
                    Body::Text(s) => s.chars().count(),
                    _ => return Err(invalid(p)),
                } as i64))
            }
            Get => {
                return self
                    .fields(x[0], p)?
                    .get(idx(x[1])?)
                    .copied()
                    .ok_or_else(|| cap(p))
            }
            Push | Set => {
                let mut xs = self.fields(x[0], p)?.to_vec();
                if matches!(m.action, Push) {
                    let Ty::Data(id) = m.ret else {
                        return Err(invalid(p));
                    };
                    let Kind::List(size) = r.kinds[id as usize] else {
                        return Err(invalid(p));
                    };
                    if xs.len() >= size {
                        return Err(cap(p));
                    }
                    xs.push(x[1])
                } else {
                    *xs.get_mut(idx(x[1])?).ok_or_else(|| cap(p))? = x[2]
                }
                Body::Fields(xs)
            }
            Concat => Body::Text(self.text(x[0], p)?.to_owned() + self.text(x[1], p)?),
            Prefix => return Ok(Bool(self.text(x[0], p)?.starts_with(self.text(x[1], p)?))),
            Contains => return Ok(Bool(self.text(x[0], p)?.contains(self.text(x[1], p)?))),
            Find => {
                let s = self.text(x[0], p)?;
                return Ok(I64(s
                    .find(self.text(x[1], p)?)
                    .map_or(-1, |i| s[..i].chars().count() as i64)));
            }
            Decimal => {
                return self
                    .text(x[0], p)?
                    .parse::<i64>()
                    .map(I64)
                    .map_err(|_| Error::new("E_NUMERIC", p, "expected a signed decimal I64"))
            }
            Slice => {
                let s = self.text(x[0], p)?;
                let (lo, hi) = (idx(x[1])?, idx(x[2])?);
                if lo > hi || hi > s.chars().count() {
                    return Err(cap(p));
                }
                Body::Text(s.chars().skip(lo).take(hi - lo).collect())
            }
        };
        self.save(r, m.ret, b, p)
    }
}
pub fn execute(id: u32, stack: &mut Vec<Value>, pos: Pos) -> DResult<()> {
    active(|r| {
        let m = r.methods.get(id as usize).ok_or_else(|| invalid(pos))?;
        let start = stack
            .len()
            .checked_sub(m.params.len())
            .ok_or_else(|| invalid(pos))?;
        let x = &stack[start..];
        if x.iter().zip(&m.params).any(|(v, t)| v.ty() != *t) {
            return Err(invalid(pos));
        }
        let value = ARENA.with(|a| a.borrow_mut().eval(r, m, x, pos))?;
        stack.truncate(start);
        stack.push(value);
        Ok(())
    })
}
/// Deep values cannot outlive one invocation. Copy text out before reset.
pub(crate) fn host_text(value: Value) -> DResult<String> {
    if value.ty() != Ty::Data(0) {
        return Err(invalid(Pos::default()));
    }
    ARENA.with(|a| a.borrow().text(value, Pos::default()).map(str::to_owned))
}
pub(crate) fn reset_arena() {
    ARENA.with(|a| *a.borrow_mut() = Arena::default());
}
pub fn text_argument(s: &str) -> DResult<Value> {
    active(|r| {
        ARENA.with(|a| {
            a.borrow_mut()
                .save(r, Ty::Data(0), Body::Text(s.into()), Pos::default())
        })
    })
}
pub fn json(t: u32, i: u32) -> String {
    ARENA.with(|a| {
        a.borrow()
            .values
            .get(i as usize)
            .filter(|x| x.0 == t)
            .map(|x| x.2.clone())
            .unwrap_or_else(|| "null".into())
    })
}
