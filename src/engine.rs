//! Machine code is private to one worker. Only typed instructions can be restored.
//! Dynamic calls resolve by qualified name.
use crate::{
    bytecode::{self, Code},
    list,
    model::*,
    parser, quoted, Sources,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
    time::Instant,
};
const FUEL: u64 = 1_000_000;
use crate::bytecode::jit;
#[repr(u8)]
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    Vm = 0,
    Native = 1,
    #[default]
    Verify = 2,
}
impl Backend {
    fn name(self) -> &'static str {
        match self {
            Self::Vm => "vm",
            Self::Native => "native",
            Self::Verify => "verify",
        }
    }
}
type Map<T> = BTreeMap<String, T>;
#[path = "rows.rs"]
mod rows;

fn err(code: &'static str, msg: impl Into<String>) -> Error {
    Error::new(code, Pos::default(), msg)
}
// A workspace output kind as declared by the frozen manifest. Records are
// checked against the producer's own declaration before any value is copied.
#[derive(Clone, Debug)]
enum PortKind {
    Scalar(Ty),
    Text(Ty),
    Record {
        name: String,
        ty: Ty,
        fields: Vec<(String, PortKind)>,
    },
    Option {
        name: String,
        ty: Ty,
        some: Box<PortKind>,
    },
    Result {
        name: String,
        ty: Ty,
        ok: Box<PortKind>,
        err: Box<PortKind>,
    },
}
impl PortKind {
    fn label(&self) -> String {
        match self {
            Self::Scalar(Ty::I64) => "I64".into(),
            Self::Scalar(Ty::Bool) => "Bool".into(),
            Self::Scalar(Ty::Pair) => "Pair".into(),
            Self::Text(_) => "Text".into(),
            Self::Record { name, .. }
            | Self::Option { name, .. }
            | Self::Result { name, .. } => name.clone(),
            Self::Scalar(_) => "scalar".into(),
        }
    }
    // Source-level type name of this port, compared with the producer's
    // declaration of an Option/Result element or record field.
    fn source_name(&self) -> String {
        match self {
            Self::Scalar(Ty::I64) => "I64".into(),
            Self::Scalar(Ty::Bool) => "Bool".into(),
            Self::Scalar(Ty::Pair) => "Pair".into(),
            Self::Text(_) => "Text".into(),
            Self::Record { name, .. }
            | Self::Option { name, .. }
            | Self::Result { name, .. } => name.clone(),
            Self::Scalar(_) => "scalar".into(),
        }
    }
}
fn text_type() -> DResult<Ty> {
    crate::data::ty("Text").ok_or_else(|| err("E_GRAPH", "Text type is unavailable"))
}
// Recursive parser for the host's port specification:
//   Type := I64 | Bool | Pair | Text
//         | Name@V ( field : Type , ... )       record
//         | Name@V < Type >                     Option alias
//         | Name@V < Type , Type >              Result alias
// Every layer is checked against the producer's own declaration just like a
// top-level record, so the receiver never sees a shape the producer lacks.
struct PortSpec<'a> {
    bytes: &'a [u8],
    at: usize,
    depth: usize,
}
impl<'a> PortSpec<'a> {
    fn word(&mut self) -> &'a str {
        let start = self.at;
        while self
            .bytes
            .get(self.at)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            self.at += 1;
        }
        std::str::from_utf8(&self.bytes[start..self.at]).unwrap_or("")
    }
    fn take(&mut self, c: u8) -> bool {
        if self.bytes.get(self.at) == Some(&c) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn kind(&mut self) -> DResult<PortKind> {
        if self.depth > 8 {
            return Err(err("E_GRAPH", "record output nesting is too deep"));
        }
        let word = self.word();
        match word {
            "I64" => Ok(PortKind::Scalar(Ty::I64)),
            "Bool" => Ok(PortKind::Scalar(Ty::Bool)),
            "Pair" => Ok(PortKind::Scalar(Ty::Pair)),
            "Text" => Ok(PortKind::Text(text_type()?)),
            name if !name.is_empty() => {
                if !self.take(b'@') {
                    return Err(err("E_GRAPH", "malformed output declaration"));
                }
                let start = self.at;
                while self.bytes.get(self.at).is_some_and(|b| b.is_ascii_digit()) {
                    self.at += 1;
                }
                let version = std::str::from_utf8(&self.bytes[start..self.at]).unwrap_or("");
                if version.is_empty() {
                    return Err(err("E_GRAPH", "malformed output record version"));
                }
                if self.take(b'(') {
                    self.depth += 1;
                    let mut fields = Vec::new();
                    if !self.take(b')') {
                        loop {
                            let field = self.word();
                            if field.is_empty() || !self.take(b':') {
                                return Err(err("E_GRAPH", "malformed record output"));
                            }
                            let kind = self.kind()?;
                            fields.push((field.to_owned(), kind));
                            if self.take(b')') {
                                break;
                            }
                            if !self.take(b',') {
                                return Err(err("E_GRAPH", "malformed record output"));
                            }
                        }
                    }
                    self.depth -= 1;
                    if fields.is_empty() || fields.len() > 16 {
                        return Err(err("E_GRAPH", "a record needs 1 to 16 fields"));
                    }
                    let ty = crate::data::ty(name).ok_or_else(|| {
                        err(
                            "E_GRAPH",
                            format!("output record {name} is missing from the package"),
                        )
                    })?;
                    let shape = crate::data::record_shape(name).ok_or_else(|| {
                        err("E_GRAPH", format!("output type {name} is not a record"))
                    })?;
                    if fields.len() != shape.len() {
                        return Err(err(
                            "E_GRAPH",
                            format!("output record {name} has a different field list"),
                        ));
                    }
                    for ((field, kind), (want, declared)) in fields.iter().zip(&shape) {
                        if field != want {
                            return Err(err(
                                "E_GRAPH",
                                format!("output record {name} has different field names or order"),
                            ));
                        }
                        let expected = kind.source_name();
                        if *declared != expected {
                            return Err(err(
                                "E_GRAPH",
                                format!(
                                    "output record field {name}.{field} has type {declared}, not {expected}"
                                ),
                            ));
                        }
                    }
                    Ok(PortKind::Record {
                        name: name.to_owned(),
                        ty,
                        fields,
                    })
                } else if self.take(b'<') {
                    self.depth += 1;
                    let first = self.kind()?;
                    let second = if self.take(b',') {
                        Some(self.kind()?)
                    } else {
                        None
                    };
                    if !self.take(b'>') {
                        return Err(err("E_GRAPH", "malformed Option/Result output"));
                    }
                    self.depth -= 1;
                    let ty = crate::data::ty(name).ok_or_else(|| {
                        err(
                            "E_GRAPH",
                            format!("output type {name} is missing from the package"),
                        )
                    })?;
                    match second {
                        None => {
                            let element = crate::data::option_element(name).ok_or_else(|| {
                                err(
                                    "E_GRAPH",
                                    format!("output type {name} is not an Option alias"),
                                )
                            })?;
                            if element != first.source_name() {
                                return Err(err(
                                    "E_GRAPH",
                                    format!(
                                        "Option {name} carries {element}, not {}",
                                        first.source_name()
                                    ),
                                ));
                            }
                            Ok(PortKind::Option {
                                name: name.to_owned(),
                                ty,
                                some: Box::new(first),
                            })
                        }
                        Some(second) => {
                            let (ok_name, err_name) =
                                crate::data::result_elements(name).ok_or_else(|| {
                                    err(
                                        "E_GRAPH",
                                        format!("output type {name} is not a Result alias"),
                                    )
                                })?;
                            if ok_name != first.source_name() || err_name != second.source_name() {
                                return Err(err(
                                    "E_GRAPH",
                                    format!(
                                        "Result {name} carries {ok_name}/{err_name}, not {}/{}",
                                        first.source_name(),
                                        second.source_name()
                                    ),
                                ));
                            }
                            Ok(PortKind::Result {
                                name: name.to_owned(),
                                ty,
                                ok: Box::new(first),
                                err: Box::new(second),
                            })
                        }
                    }
                } else {
                    Err(err("E_GRAPH", "malformed output declaration"))
                }
            }
            _ => Err(err("E_GRAPH", "malformed output declaration")),
        }
    }
}
fn parse_port_kind(spec: &str) -> DResult<PortKind> {
    let mut parser = PortSpec {
        bytes: spec.as_bytes(),
        at: 0,
        depth: 0,
    };
    let kind = parser.kind()?;
    if parser.at != parser.bytes.len() {
        return Err(err("E_GRAPH", "malformed output declaration"));
    }
    Ok(kind)
}
fn port_type(kind: &PortKind) -> Ty {
    match kind {
        PortKind::Scalar(ty) | PortKind::Text(ty) => *ty,
        PortKind::Record { ty, .. }
        | PortKind::Option { ty, .. }
        | PortKind::Result { ty, .. } => *ty,
    }
}
// Copy one verified value into the host's flattened wire. Scalars keep the
// legacy spelling; text is percent encoded; records append their fields in
// declaration order so the host can rebuild the public JSON object.
fn emit_port(kind: &PortKind, value: Value, out: &mut String, name: &str) -> DResult<()> {
    match kind {
        PortKind::Scalar(expected) => {
            if value.ty() != *expected {
                return Err(err("E_GRAPH", format!("{name} has the wrong output type")));
            }
            out.push('|');
            out.push_str(&value.json());
        }
        PortKind::Text(expected) => {
            if value.ty() != *expected {
                return Err(err("E_GRAPH", format!("{name} must return Text")));
            }
            let text = crate::data::host_text(value).map_err(|e| e.at(name))?;
            out.push('|');
            out.push_str(&crate::pct_encode(&text));
        }
        PortKind::Record { fields, .. } => {
            let values = crate::data::record_values(value).ok_or_else(|| {
                err("E_GRAPH", format!("{name} must return the declared record"))
            })?;
            if values.len() != fields.len() {
                return Err(err(
                    "E_GRAPH",
                    format!("{name} returned a different record shape"),
                ));
            }
            for ((field, kind), value) in fields.iter().zip(values) {
                emit_port(kind, value, out, &format!("{name}.{field}"))?;
            }
        }
        PortKind::Option { some, .. } => {
            let (tag, payload) = crate::data::choice(value).ok_or_else(|| {
                err("E_GRAPH", format!("{name} must return the declared Option"))
            })?;
            if tag {
                let payload = payload
                    .ok_or_else(|| err("E_GRAPH", format!("{name} returned a broken Option")))?;
                out.push_str("|some");
                emit_port(some, payload, out, &format!("{name}.some"))?;
            } else {
                out.push_str("|none");
            }
        }
        PortKind::Result { ok, err: bad, .. } => {
            let (tag, payload) = crate::data::choice(value).ok_or_else(|| {
                err("E_GRAPH", format!("{name} must return the declared Result"))
            })?;
            let payload = payload
                .ok_or_else(|| err("E_GRAPH", format!("{name} returned a broken Result")))?;
            if tag {
                out.push_str("|ok");
                emit_port(ok, payload, out, &format!("{name}.ok"))?;
            } else {
                out.push_str("|err");
                emit_port(bad, payload, out, &format!("{name}.err"))?;
            }
        }
    }
    Ok(())
}
fn argument(text: &str) -> DResult<Value> {
    if let Some(s) = text.strip_prefix("text:") {
        return crate::data::text_argument(s);
    }

    fn integer(s: &str) -> DResult<i64> {
        s.parse().map_err(|_| {
            err(
                "E_ARGUMENT",
                "expected I64, Bool, a Pair written as a,b or text:VALUE",
            )
        })
    }
    match text {
        "true" => Ok(Value::Bool(true)),
        "false" => Ok(Value::Bool(false)),
        _ => match text.split_once(',') {
            Some((a, b)) => Ok(Value::Pair(integer(a)?, integer(b)?)),
            None => Ok(Value::I64(integer(text)?)),
        },
    }
}
fn expr(e: &mut Expr, p: &mut Vec<Pos>, clear: bool) {
    p.push(e.pos);
    if clear {
        e.pos = Pos::default();
    }
    match &mut e.kind {
        ExprKind::Binary(_, a, b) => {
            expr(a, p, clear);
            expr(b, p, clear)
        }
        ExprKind::Unary(_, a) => expr(a, p, clear),
        ExprKind::Call(_, args) => {
            for a in args {
                expr(a, p, clear)
            }
        }
        _ => (),
    }
}
fn block(stmts: &mut [Stmt], p: &mut Vec<Pos>) {
    for s in stmts {
        p.push(s.pos);
        match &mut s.kind {
            StmtKind::If(e, a, b) => {
                expr(e, p, false);
                block(a, p);
                block(b, p)
            }
            StmtKind::While(e, b) => {
                expr(e, p, false);
                block(b, p)
            }
            StmtKind::Break => (),
            StmtKind::Let(_, _, e)
            | StmtKind::Assign(_, e)
            | StmtKind::Assert(e)
            | StmtKind::Return(e) => expr(e, p, false),
        }
    }
}
// Compare the canonical AST lazily. A position-free deep copy of every
// statement costs more than checking the first differing operand on demand.
fn equivalent(a: &Expr, b: &Expr) -> bool {
    use ExprKind::*;
    match (&a.kind, &b.kind) {
        (Lit(a), Lit(b)) => a == b,
        (Var(a), Var(b)) => a == b,
        (Call(f, x), Call(g, y)) => {
            f == g && x.len() == y.len() && x.iter().zip(y).all(|(a, b)| equivalent(a, b))
        }
        (Unary(f, a), Unary(g, b)) => f == g && equivalent(a, b),
        (Binary(f, a, b), Binary(g, c, d)) => f == g && equivalent(a, c) && equivalent(b, d),
        _ => false,
    }
}
fn same_body(a: &[Stmt], b: &[Stmt]) -> bool {
    use StmtKind::*;
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (&a.kind, &b.kind) {
            (If(x, a, b), If(y, c, d)) => equivalent(x, y) && same_body(a, c) && same_body(b, d),
            (While(x, a), While(y, b)) => equivalent(x, y) && same_body(a, b),
            (Break, Break) => true,
            (Let(m, x, a), Let(n, y, b)) => m == n && x == y && equivalent(a, b),
            (Assign(m, a), Assign(n, b)) => m == n && equivalent(a, b),
            (Assert(a), Assert(b)) | (Return(a), Return(b)) => equivalent(a, b),
            _ => false,
        })
}
struct Item {
    summary: std::cell::OnceCell<crate::assurance::Brief>,
    raw: Function,
    key: Function,
    positions: Vec<Pos>,
}
impl Item {
    fn same(&self, other: &Self) -> bool {
        self.key == other.key && same_body(&self.raw.body, &other.raw.body)
    }
    fn new(mut raw: Function) -> Self {
        let mut key = Function {
            name: raw.name.clone(),
            params: raw.params.clone(),
            ret: raw.ret,
            requires: raw.requires.clone(),
            ensures: raw.ensures.clone(),
            pos: Pos::default(),
            body: Vec::new(),
        };
        let mut positions = vec![raw.pos];
        for e in key.requires.iter_mut().chain(&mut key.ensures) {
            expr(e, &mut positions, true)
        }
        block(&mut raw.body, &mut positions);
        Self {
            summary: Default::default(),
            raw,
            key,
            positions,
        }
    }
}
fn has_call(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Call(n, args)
            if n.starts_with("$literal:")
                || n.starts_with("$field:")
                || n.split_once('.')
                    .is_some_and(|(t, _)| crate::data::ty(t).is_some()) =>
        {
            args.iter().any(has_call)
        }
        ExprKind::Call(..) => true,
        ExprKind::Unary(_, a) => has_call(a),
        ExprKind::Binary(_, a, b) => has_call(a) || has_call(b),
        _ => false,
    }
}
struct Unit {
    src: String,
    items: Vec<Rc<Item>>,
}
struct Variant {
    item: Rc<Item>,
    machine: Option<jit::Compiled>,
    code: Code,
    needs: Map<Sig>,
}
impl Variant {
    // A soft eviction estimate in addition to the kernel's hard process limit.
    fn retained(&self) -> usize {
        1024 + self.item.positions.len() * 768
            + self.item.raw.params.len() * 352
            + self
                .needs
                .iter()
                .map(|(n, s)| n.len() + s.params.len() + 128)
                .sum::<usize>()
            + self
                .machine
                .as_ref()
                .map_or(0, |m| m.bytes().next_multiple_of(4096) * 2)
    }
}
#[derive(Default)]
pub struct Engine {
    types: crate::data::Types,
    pub evidence: String,
    pub wire: String,
    // Each entry is keyed by exact source bytes, either the current source or
    // the preceding P frame. A prior body is reusable only on AST equality.
    pub cache_input: Option<Map<(bool, Vec<u8>)>>,
    pub cache_output: Map<Vec<u8>>,
    pub cache_stats: (usize, usize),
    pinned_units: Map<Rc<Unit>>,
    backend: Backend,
    root: Map<Function>,
    checks: Option<String>,
    units: Map<Rc<Unit>>,
    variants: Map<VecDeque<Variant>>,
}
impl Engine {
    pub fn new(backend: Backend) -> Self {
        Self {
            backend,
            ..Self::default()
        }
    }
    fn parse(&mut self, inputs: &Sources) -> DResult<(Map<Rc<Item>>, Vec<String>)> {
        let mut parsed = Vec::new();
        let mut items = Map::new();
        let mut names = BTreeSet::new();
        if inputs.keys().any(|k| !names.insert(k.to_ascii_lowercase())) {
            return Err(err(
                "E_MODULE",
                "module names must be unique ignoring ASCII case",
            ));
        }
        self.units.retain(|n, _| inputs.contains_key(n));
        for (name, s) in inputs {
            if name == "native" {
                return Err(err("E_FROZEN", "module native is reserved"));
            }
            if self.units.get(name).is_none_or(|u| u.src != *s) {
                let m = parser::parse(s).map_err(|e| e.at(name))?;
                if m.name != *name {
                    return Err(err(
                        "E_MODULE",
                        format!("expected module {name}, found {}", m.name),
                    )
                    .at(name));
                }
                let unit = Unit {
                    src: s.clone(),
                    items: m
                        .functions
                        .into_iter()
                        .map(|f| Rc::new(Item::new(f)))
                        .collect(),
                };
                self.units.insert(name.clone(), Rc::new(unit));
                parsed.push(name.clone());
            }
            for it in &self.units[name].items {
                if (it.raw.name != "Text" && crate::data::ty(&it.raw.name).is_some())
                    || crate::data::ty(name).is_some()
                {
                    return Err(Error::new(
                        "E_SCHEMA",
                        it.raw.pos,
                        "data name collides with a function or module",
                    )
                    .at(name));
                }
                let key = format!("{}.{}", name, it.raw.name);
                if items.insert(key.clone(), it.clone()).is_some() {
                    return Err(Error::new("E_DUPLICATE", it.raw.pos, "duplicate function").at(key));
                }
                if items.len() > 1024 {
                    return Err(err("E_LIMIT", "project exceeds 1024 functions"));
                }
            }
        }
        Ok((items, parsed))
    }
    // Pin the owner's initial interfaces and acceptance module. Expression
    // calls in pinned contracts would let edits change a predicate indirectly.
    fn policy(&mut self, items: &Map<Rc<Item>>, inputs: &Sources, pin: bool) -> DResult<()> {
        let tests = inputs
            .get("checks")
            .ok_or_else(|| err("E_POLICY", "project needs checks.deep"))?;
        if pin {
            self.root.clear();
            self.checks = Some(tests.clone());
            for (name, it) in items {
                if it.key.requires.iter().chain(&it.key.ensures).any(has_call) {
                    return Err(Error::new(
                        "E_POLICY",
                        it.raw.pos,
                        "pinned contracts cannot call replaceable functions",
                    )
                    .at(name));
                }
                self.root.insert(name.clone(), it.key.clone());
            }
            return Ok(());
        }
        if self.checks.as_ref() != Some(tests) {
            return Err(err("E_FROZEN", "checks.deep is frozen"));
        }
        for (name, f) in &self.root {
            let it = items
                .get(name)
                .ok_or_else(|| err("E_FROZEN", "missing pinned function").at(name))?;
            let g = &it.key;
            if f.params != g.params
                || f.ret != g.ret
                || f.requires != g.requires
                || f.ensures != g.ensures
            {
                return Err(Error::new(
                    "E_FROZEN",
                    it.raw.pos,
                    "pinned signature or contract changed",
                )
                .at(name));
            }
        }
        Ok(())
    }
    // P = pin initial project; V = validate and execute; R/C = single file.
    pub fn evaluate(&mut self, mode: u8, inputs: &Sources, args: &[String]) -> DResult<String> {
        let snapshot = mode == b'B';
        let mode = if snapshot { b'V' } else { mode };
        self.evidence.clear();
        self.wire.clear();
        self.cache_stats = (0, 0);
        self.cache_output.clear();
        let cache = self
            .cache_input
            .take()
            .filter(|_| mode == b'V' && self.backend == Backend::Verify);
        let start = Instant::now();
        // Evict across functions too: repeated edits must not retain a large
        // historical body for every small function in the current project.
        const CACHE_TARGET: usize = 48 * 1024 * 1024;
        if self
            .variants
            .values()
            .flatten()
            .map(Variant::retained)
            .sum::<usize>()
            > CACHE_TARGET
        {
            for variants in self.variants.values_mut() {
                variants.truncate(1)
            }
        }
        let project = matches!(mode, b'P' | b'V' | b'I' | b'Q' | b'X' | b'T' | b'U');
        if self
            .types
            .prepare(inputs, snapshot || mode == b'P', project)?
        {
            self.units.clear();
            self.variants.clear();
        }
        let (items, parsed) = self.parse(inputs)?;
        if project {
            self.policy(&items, inputs, snapshot || mode == b'P')?;
        }
        if snapshot {
            self.pinned_units.clear();
        }
        if mode == b'P' {
            self.pinned_units = self.units.clone();
            return Ok(String::new());
        }
        let sigs: Map<_> = items
            .iter()
            .map(|(n, it)| (n.clone(), it.key.sig()))
            .collect();
        let mut disk = Map::new();
        let mut dirty = BTreeSet::new();
        if let Some(cache) = cache.filter(|_| !self.types.has_decls() && !crate::data::typed(&sigs))
        {
            for (module, u) in &self.units {
                let mut exact = false;
                if let Some((base, bytes)) = cache.get(module) {
                    let source = if *base {
                        self.pinned_units.get(module)
                    } else {
                        Some(u)
                    };
                    if let (Some(source), Some(mut codes)) =
                        (source, bytecode::cache::decode(bytes, module, &sigs))
                    {
                        exact = !*base && source.items.len() == codes.len();
                        for item in &source.items {
                            let name = format!("{module}.{}", item.raw.name);
                            if let Some(code) = codes.remove(&name) {
                                disk.insert(name, (item.clone(), code));
                            } else {
                                exact = false;
                            }
                        }
                    }
                }
                if !exact {
                    dirty.insert(module.clone());
                }
            }
        }
        let mut compiled = Vec::new();
        let mut reused = Vec::new();
        let mut history_left = CACHE_TARGET;
        self.variants.retain(|n, _| items.contains_key(n));
        for (name, it) in &items {
            let variants = self.variants.entry(name.clone()).or_default();
            let hit = variants.iter().position(|v| {
                (Rc::ptr_eq(&v.item, it) || v.item.same(it))
                    && v.needs.iter().all(|(n, s)| sigs.get(n) == Some(s))
            });
            match hit {
                Some(i) => {
                    let mut v = variants.remove(i).unwrap();
                    if v.item.positions != it.positions {
                        let map = v
                            .item
                            .positions
                            .iter()
                            .zip(&it.positions)
                            .map(|(a, b)| ((a.line, a.col), *b))
                            .collect();
                        v.code.remap(&map);
                        v.item = it.clone();
                    }
                    variants.push_front(v);
                    reused.push(name.clone());
                }
                None => {
                    let module = name.split_once('.').unwrap().0;
                    // Memory reuse takes priority. A disk hit still has to pass
                    // the independent native layout check and receive fresh
                    // code pages. Invalid entries behave like cache misses.
                    let loaded = disk.remove(name).and_then(|(old, mut code)| {
                        if !Rc::ptr_eq(&old, it) && !old.same(it) {
                            return None;
                        }
                        if old.positions != it.positions {
                            let mapping = old
                                .positions
                                .iter()
                                .zip(&it.positions)
                                .map(|(a, b)| ((a.line, a.col), *b))
                                .collect();
                            code.remap(&mapping);
                        }
                        let machine = jit::compile(&code).ok()?;
                        Some((code, Some(machine)))
                    });
                    let (code, machine) = if let Some(pair) = loaded {
                        reused.push(name.clone());
                        self.cache_stats.0 += 1;
                        pair
                    } else {
                        self.cache_stats.1 += 1;
                        compiled.push(name.clone());
                        let code =
                            bytecode::compile(module, &it.raw, &sigs).map_err(|e| e.at(name))?;
                        let machine = if self.backend == Backend::Vm {
                            None
                        } else {
                            Some(jit::compile(&code).map_err(|e| e.at(name))?)
                        };
                        (code, machine)
                    };
                    let needs = code
                        .deps
                        .iter()
                        .map(|n| (n.clone(), sigs[n].clone()))
                        .collect();
                    variants.push_front(Variant {
                        item: it.clone(),
                        machine,
                        code,
                        needs,
                    });
                    variants.truncate(3);
                }
            };
            // Keep the active image. Fit older implementations into a
            // bounded rollback cache, evicting the least recent ones first.
            let keep = variants
                .iter()
                .take_while(|v| {
                    if let Some(next) = history_left.checked_sub(v.retained()) {
                        history_left = next;
                        true
                    } else {
                        history_left = 0;
                        false
                    }
                })
                .count()
                .max(1);
            variants.truncate(keep);
        }
        // Every live name has just been validated. Borrow the current variant,
        // without copying its instructions or embedding other functions.
        let program: Map<_> = self
            .variants
            .iter()
            .map(|(name, v)| (name.clone(), &v[0].code))
            .collect();
        let native: jit::Image = self
            .variants
            .iter()
            .filter_map(|(n, v)| v[0].machine.as_ref().map(|c| (n.clone(), (&v[0].code, c))))
            .collect();
        let emitted: usize = native.values().map(|(_, m)| m.bytes()).sum();
        let build = start.elapsed().as_micros();
        let mut output = if crate::compact() {
            format!(
                "\"backend\":{},\"compiled_count\":{},\"reused_count\":{}",
                quoted(self.backend.name()),
                compiled.len(),
                reused.len()
            )
        } else {
            let mut output = format!(
                "\"parsed\":{},\"compiled\":{},\"reused\":{},\"build_us\":{}",
                list(&parsed),
                list(&compiled),
                list(&reused),
                build
            );
            output += &format!(
                ",\"backend\":{},\"native_bytes\":{emitted}",
                quoted(self.backend.name())
            );
            output
        };
        if mode == b'C' {
            return Ok(output);
        }
        let plans = if project {
            crate::inspect::directives(&inputs["checks"], &sigs)?
        } else {
            vec![]
        };
        if matches!(mode, b'T' | b'F' | b'X') {
            let name = &args[0];
            let item = items
                .get(name)
                .ok_or_else(|| err("E_ENTRY", "unknown function").at(name))?;
            let defs = items
                .iter()
                .map(|(k, item)| (k.as_str(), &item.raw))
                .collect();
            let report = crate::proof::checked_in(name, &item.raw, &program, &defs);
            if mode != b'X' {
                let proved = report.proved();
                let verdict = report.verdict();
                let mut out = format!(r#""proved":{proved},"verdict":"{verdict}""#);
                if !proved {
                    // Keep the full report available, while giving scripts a
                    // conventional error code and message to branch on.
                    out += r#","code":"E_PROOF","message":"static proof is not established""#;
                }
                out += &format!(r#","static_proof":{}"#, report.json());
                return Ok(out);
            }
            let impact =
                crate::with_format(true, || crate::inspect::impact(&program, name, &plans))?;
            let scope = crate::assurance::context(inputs, &program, name, &self.types)?;
            return Ok(format!(
                r#"{impact},{scope},"static_proof":{}"#,
                report.brief()
            ));
        }
        if mode == b'I' {
            return crate::inspect::impact(&program, &args[0], &plans);
        }
        let static_report = if mode == b'V' {
            let gates = crate::assurance::gates(&inputs["checks"])?;
            Some(crate::assurance::verify(
                &program,
                self.variants.iter().map(|(k, variants)| {
                    let i = &variants[0].item;
                    (k, &i.raw, &i.summary)
                }),
                &gates,
            )?)
        } else {
            None
        };
        let locate = |mut e: Error| {
            if e.code == "E_PROPERTY" || e.code == "E_DOMAIN" {
                if let Some(item) = items.get(&e.context) {
                    e.pos = item.raw.pos
                }
            }
            e
        };
        let _observation =
            crate::coverage::Scope::start(mode == b'V' && self.backend == Backend::Verify);
        let mut actual = vec![];
        let entry = if matches!(mode, b'A' | b'U') {
            for a in &args[1..] {
                actual.push(argument(a)?);
            }
            if mode == b'U' {
                args[0].clone()
            } else {
                format!("{}.{}", inputs.keys().next().unwrap(), args[0])
            }
        } else if project {
            "app.main".to_string()
        } else {
            format!("{}.main", inputs.keys().next().unwrap())
        };
        if !matches!(mode, b'A' | b'Q' | b'U')
            && sigs.get(&entry).is_none_or(|s| !s.params.is_empty())
        {
            return Err(err("E_ENTRY", "expected a zero-argument main function").at(entry));
        }
        let mut fuel = FUEL;
        let mut vm_ns = 0u128;
        let mut native_ns = 0u128;
        let mut execute = |name: &str, args: Vec<Value>| -> DResult<Value> {
            let mut reference_fuel = fuel;
            let mut reference = None;
            if self.backend != Backend::Native {
                let now = Instant::now();
                let result = bytecode::run(&program, name, args.clone(), &mut reference_fuel);
                vm_ns += now.elapsed().as_nanos();
                if self.backend == Backend::Vm {
                    fuel = reference_fuel;
                    return result;
                }
                reference = Some(result);
            }
            let now = Instant::now();
            let result = jit::run(&native, name, args, &mut fuel);
            native_ns += now.elapsed().as_nanos();
            if let Some(expected) = reference {
                if result != expected || fuel != reference_fuel {
                    return Err(err("E_BACKEND_MISMATCH",format!("reference {expected:?} ({reference_fuel} left), native {result:?} ({fuel} left)")).at(name));
                }
            }
            result
        };
        if mode == b'Q' {
            let parts: Vec<_> = args.iter().map(String::as_str).collect();
            let property = plans.iter().any(|p| p.is_property(parts[0]));
            let plan = crate::inspect::Range::parse(&parts, property, &sigs)?;
            let summary = plan.run(&mut execute).map_err(locate)?;
            return Ok(format!(
                r#""backend":{},{}"#,
                quoted(self.backend.name()),
                summary
            ));
        }
        let result = execute(&entry, actual).map_err(|e| e.at(&entry))?;
        // Named outputs are evaluated under the same budget, observation
        // scope and backend agreement checks as main and the acceptance suite.
        if mode == b'V' {
            // Shape is insufficient: a nominal record can have fields named
            // first and second. Only an explicitly declared scalar, Text or
            // workspace record may cross an edge. The main value stays a
            // scalar; ordinary project replies still use full JSON.
            self.wire = match result {
                Value::I64(_) | Value::Bool(_) | Value::Pair(..) => result.json(),
                _ => "unsupported".into(),
            };
            for spec in args {
                let (field, spec) = spec
                    .split_once(':')
                    .ok_or_else(|| err("E_GRAPH", "malformed output declaration"))?;
                let name = format!("app.{field}");
                let kind = parse_port_kind(spec)?;
                let expected = port_type(&kind);
                if sigs
                    .get(&name)
                    .is_none_or(|s| !s.params.is_empty() || s.ret != expected)
                {
                    return Err(
                        err("E_GRAPH", format!("expected {name}() -> {}", kind.label()))
                            .at(name),
                    );
                }
                let value = execute(&name, vec![]).map_err(|e| e.at(&name))?;
                if value.ty() != expected {
                    return Err(
                        err("E_GRAPH", format!("{name} returned an unexpected value type"))
                            .at(name),
                    );
                }
                emit_port(&kind, value, &mut self.wire, &name).map_err(|e| e.at(&name))?;
            }
        }
        let mut tests = Vec::new();
        let project = project && mode != b'U';
        if project {
            for (n, s) in sigs.iter().filter(|(n, _)| n.starts_with("checks.test_")) {
                if s.ret != Ty::Bool || !s.params.is_empty() {
                    return Err(err("E_TEST", "tests must have type () -> Bool").at(n));
                }
                if execute(n, vec![]).map_err(|e| e.at(n))? != Value::Bool(true) {
                    return Err(Error::new(
                        "E_TEST",
                        items[n].raw.pos,
                        "acceptance check returned false",
                    )
                    .at(n));
                }
                tests.push(n.clone());
            }
            if tests.is_empty() {
                return Err(err(
                    "E_TEST",
                    "at least one checks.test_*() -> Bool is required",
                ));
            }
        }
        let mut ranges = vec![];
        if project {
            for plan in plans {
                let fields = plan.run(&mut execute).map_err(locate)?;
                ranges.push(format!("{{{fields}}}"))
            }
            if self.backend == Backend::Verify {
                self.evidence = crate::coverage::record(&program, &tests, &ranges, FUEL - fuel);
                if let Some((summary, details, reused)) = static_report {
                    let (s, d) = self.evidence.split_once('\n').unwrap();
                    self.evidence = format!("{s},{summary}\n{d},{details}");
                    if !crate::compact() {
                        output += &format!(r#",{summary},"static_reused":{reused}"#);
                    }
                }
                if self.evidence.len() > 4 * 1024 * 1024 {
                    return Err(err("E_LIMIT", "verification record exceeds 4 MiB"));
                }
            }
            if !ranges.is_empty() {
                output += &format!(r#","sweep_count":{}"#, ranges.len());
            }
        }
        // Publish only after owner policy, both backends and the full
        // acceptance suite have succeeded. Cache misses never skip tests.
        let mut available = bytecode::cache::LIMIT;
        for module in dirty {
            let codes = self.units[&module]
                .items
                .iter()
                .map(|it| program[&format!("{module}.{}", it.raw.name)]);
            if let Some(bytes) =
                bytecode::cache::encode(codes, &sigs).filter(|b| b.len() <= available)
            {
                available -= bytes.len();
                self.cache_output.insert(module, bytes);
            }
        }
        let val = result.json();
        if crate::compact() {
            return Ok(format!(
                "{output},\"value\":{val},\"test_count\":{}",
                tests.len()
            ));
        }
        output += &format!(
            ",\"entry\":{},\"value\":{},\"tests\":{},\"fuel_used\":{}",
            quoted(&entry),
            val,
            list(&tests),
            FUEL - fuel
        );
        output += &format!(",\"vm_ns\":{vm_ns},\"native_ns\":{native_ns}");
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn one(src: &str) -> Sources {
        Sources::from([("m".into(), format!("module m;\n{src}"))])
    }
    #[test]
    fn pairs_freeze_like_scalar_values_and_reuse_warm_code() {
        let mut e = Engine::default();
        let sources = |body: &str| {
            Sources::from([
            ("app".into(), format!("module app;fn main()->{body}")),
            ("checks".into(), "module checks;fn test_values()->Bool { return app.main() == native.pair(11,15); }".into()),
        ])
        };
        let ok = sources("Pair {while true { break; } return native.pair(11,15);}");
        e.evaluate(b'P', &ok, &[]).unwrap();
        let validate = |e: &mut Engine, src: &Sources| e.evaluate(b'V', src, &[]);
        assert!(validate(&mut e, &ok)
            .unwrap()
            .contains(r#""value":{"first":11,"second":15}"#));
        assert_eq!(
            validate(&mut e, &sources("I64 { return 11015; }"))
                .unwrap_err()
                .code,
            "E_FROZEN"
        );
        assert_eq!(
            validate(&mut e, &sources("Pair { return native.pair(11,14); }"))
                .unwrap_err()
                .code,
            "E_TEST"
        );
        let moved = sources("Pair {\nwhile true { break; } return native.pair(11,15);}");
        assert!(validate(&mut e, &moved)
            .unwrap()
            .contains(r#""compiled":[]"#));
    }
    #[test]
    fn remap_diagnostics_after_a_comment_edit() {
        let mut e = Engine::default();
        for (prefix, line) in [("", 2), ("// moved\n\n", 4), ("\n", 3)] {
            let src = one(&format!("{prefix}fn main()->I64{{return 1/0;}}"));
            let err = e.evaluate(b'R', &src, &[]).unwrap_err();
            assert_eq!(err.code, "E_DIV_ZERO");
            assert_eq!(err.pos.line, line);
            assert_eq!(e.variants["m.main"].len(), 1);
        }
    }
    #[test]
    fn changed_or_missing_callee_invalidates_warm_caller() {
        let mut e = Engine::default();
        let src = |func: &str| one(&format!("fn main()->I64{{return z();}} {func}"));
        let good = src("fn z()->I64{return 2;}");
        e.evaluate(b'R', &good, &[]).unwrap();
        for (text, code) in [
            ("fn z()->Bool{return true;}", "E_TYPE"),
            ("", "E_UNAUTHORIZED_CALL"),
        ] {
            let bad = src(text);
            let err = e.evaluate(b'R', &bad, &[]).unwrap_err();
            assert_eq!(err.code, code);
            assert_eq!(
                err,
                Engine::default().evaluate(b'R', &bad, &[]).unwrap_err()
            );
            assert!(e
                .evaluate(b'R', &good, &[])
                .unwrap()
                .contains("\"value\":2"));
        }
    }
}
