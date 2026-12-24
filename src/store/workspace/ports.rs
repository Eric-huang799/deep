//! Frozen output schemas. Only checked literals are emitted into another package.
//! An output's position in the manifest determines its position on the wire.
//!
//! A declared field is a scalar (`I64`, `Bool`, `Pair`), `Text`, or a named
//! versioned type: `record Name@N f:T ...`, `type Name@N = Option<T>` or
//! `type Name@N = Result<T,E>`. A value crosses the boundary as a token
//! stream in declaration order; text leaves use a percent-encoded UTF-8 token
//! and Option/Result add a tag token, so spaces, `|` and tags cannot forge
//! another field.
use super::*;
use std::fmt::{self, Write as _};

const MAX_FIELDS: usize = 16;
const MAX_RECORD_FIELDS: usize = 16;
const MAX_NAMED_DEPTH: usize = 4;
const MAX_LEAVES: usize = 64;
const MAX_NAMED: usize = 256;
const MAX_IDENTIFIER: usize = 128;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Kind {
    I64,
    Bool,
    Pair,
    Text,
    Record {
        name: String,
        version: u32,
        fields: Vec<(String, Kind)>,
    },
    Option {
        name: String,
        version: u32,
        some: Box<Kind>,
    },
    Result {
        name: String,
        version: u32,
        ok: Box<Kind>,
        err: Box<Kind>,
    },
}

impl Kind {
    fn name(&self) -> String {
        match self {
            Self::I64 => "I64".into(),
            Self::Bool => "Bool".into(),
            Self::Pair => "Pair".into(),
            Self::Text => "Text".into(),
            Self::Record { name, version, .. }
            | Self::Option { name, version, .. }
            | Self::Result { name, version, .. } => format!("{name}@{version}"),
        }
    }
    fn named(&self) -> Option<(&str, u32)> {
        match self {
            Self::Record { name, version, .. }
            | Self::Option { name, version, .. }
            | Self::Result { name, version, .. } => Some((name, *version)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Literal {
    I64(i64),
    Bool(bool),
    Pair(i64, i64),
    Text(String),
    Record(Vec<Literal>),
    Some(Option<Box<Literal>>),
    Ok(Box<Literal>),
    Err(Box<Literal>),
}

impl Literal {
    fn scalar(&self) -> bool {
        matches!(self, Self::I64(_) | Self::Bool(_) | Self::Pair(..))
    }
    // Deep values have a single canonical encoding, including field order.
    // Do not accept alternate JSON spellings or interpolate unchecked text.
    fn parse(text: &str) -> Option<Self> {
        fn integer(text: &str) -> Option<i64> {
            let value = text.parse::<i64>().ok()?;
            (value.to_string() == text).then_some(value)
        }
        match text {
            "true" => Some(Self::Bool(true)),
            "false" => Some(Self::Bool(false)),
            s if s.starts_with('{') => {
                let (a, b) = s
                    .strip_prefix("{\"first\":")?
                    .strip_suffix('}')?
                    .split_once(",\"second\":")?;
                Some(Self::Pair(integer(a)?, integer(b)?))
            }
            s => integer(s).map(Self::I64),
        }
    }
}
impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::I64(x) => write!(f, "{x}"),
            Self::Bool(x) => write!(f, "{x}"),
            Self::Pair(a, b) => write!(f, r#"{{"first":{a},"second":{b}}}"#),
            Self::Text(s) => write!(f, "{}", quoted(s)),
            Self::Record(_) => write!(f, "{{}}"),
            Self::Some(None) => write!(f, r#"{{"none":true}}"#),
            Self::Some(Some(_)) => write!(f, r#"{{"some":null}}"#),
            Self::Ok(_) => write!(f, r#"{{"ok":null}}"#),
            Self::Err(_) => write!(f, r#"{{"err":null}}"#),
        }
    }
}

// Match Deep's function-name grammar. Pair and Text are contextual type names.
fn function_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_IDENTIFIER
        && !s.as_bytes()[0].is_ascii_digit()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(
            s,
            "module"
                | "fn"
                | "let"
                | "var"
                | "if"
                | "else"
                | "while"
                | "assert"
                | "return"
                | "requires"
                | "ensures"
                | "result"
                | "true"
                | "false"
                | "I64"
                | "Bool"
                | "F32x4"
        )
}

fn leaf_kind(ty: &str) -> Option<Kind> {
    match ty {
        "I64" => Some(Kind::I64),
        "Bool" => Some(Kind::Bool),
        "Pair" => Some(Kind::Pair),
        "Text" => Some(Kind::Text),
        _ => None,
    }
}

// Version is canonical decimal: no sign, leading zero or overflow.
fn version(text: &str) -> Option<u32> {
    let value = text.parse::<u32>().ok()?;
    (value >= 1 && value.to_string() == text).then_some(value)
}

fn record_key(name: &str, version: u32) -> String {
    format!("{name}@{version}")
}

// Generated consumer-side type name. Package and type names are stable, and
// the version keeps two layouts of the same name distinct.
fn consumer_type(package: &str, name: &str, version: u32) -> String {
    format!("{package}__{name}_v{version}")
}

fn json(kind: &Kind, value: &Literal) -> String {
    match (kind, value) {
        (Kind::I64, Literal::I64(x)) => x.to_string(),
        (Kind::Bool, Literal::Bool(x)) => x.to_string(),
        (Kind::Pair, Literal::Pair(a, b)) => format!(r#"{{"first":{a},"second":{b}}}"#),
        (Kind::Text, Literal::Text(s)) => quoted(s),
        (Kind::Record { fields, .. }, Literal::Record(values)) => {
            let parts = fields
                .iter()
                .zip(values)
                .map(|((name, kind), value)| format!("{}:{}", quoted(name), json(kind, value)))
                .collect::<Vec<_>>();
            format!("{{{}}}", parts.join(","))
        }
        (Kind::Option { .. }, Literal::Some(None)) => r#"{"none":true}"#.into(),
        (Kind::Option { some, .. }, Literal::Some(Some(value))) => {
            format!(r#"{{"some":{}}}"#, json(some, value))
        }
        (Kind::Result { ok, .. }, Literal::Ok(value)) => {
            format!(r#"{{"ok":{}}}"#, json(ok, value))
        }
        (Kind::Result { err, .. }, Literal::Err(value)) => {
            format!(r#"{{"err":{}}}"#, json(err, value))
        }
        _ => "null".into(),
    }
}

#[derive(Debug, Default)]
pub(super) struct Schema {
    outputs: BTreeMap<String, Vec<(String, Kind)>>,
    named: BTreeMap<String, Kind>,
}

#[derive(Clone)]
enum RawDecl {
    Record(Vec<(String, String)>),
    Option(String),
    Result(String, String),
}

impl Schema {
    pub(super) fn parse(raw: &str, deps: &BTreeMap<String, Vec<String>>) -> Res<Self> {
        let mut declarations = BTreeMap::new();
        let mut outputs = Vec::new();
        for line in raw.trim_start_matches('\u{feff}').lines() {
            let parts: Vec<_> = line.split_ascii_whitespace().collect();
            match parts.split_first() {
                Some((&"record", rest)) => {
                    let (key, decl) = parse_record(rest)?;
                    insert_decl(&mut declarations, key, decl)?;
                }
                Some((&"type", rest)) => {
                    let (key, decl) = parse_alias(rest)?;
                    insert_decl(&mut declarations, key, decl)?;
                }
                Some((&"output", rest)) => outputs.push(rest.to_vec()),
                _ => {}
            }
        }
        let named = resolve_declarations(&declarations)?;
        let mut schema = Self {
            outputs: BTreeMap::new(),
            named,
        };
        for rest in outputs {
            schema.parse_output(&rest, deps)?;
        }
        // Package IDs can contain "__" already. Check each consumer's actual
        // namespace instead of relying on the separator to guarantee uniqueness.
        for (receiver, links) in deps {
            let mut names = BTreeSet::new();
            let mut types = BTreeMap::new();
            for source in links {
                if !function_name(source) || !names.insert(source.to_owned()) {
                    return Err(graph_error(&format!(
                        "invalid or ambiguous deps.{source} in {receiver}"
                    )));
                }
                for (field, kind) in schema.fields(source) {
                    let name = format!("{source}__{field}");
                    if name.len() > MAX_IDENTIFIER || !names.insert(name) {
                        return Err(graph_error(&format!(
                            "oversized or ambiguous dependency name in {receiver}"
                        )));
                    }
                    collect_types(kind, source, &mut types, receiver)?;
                }
                // At least app.main and one test must fit in the same package.
                if names.len() > 1022 {
                    return Err(graph_error("too many generated dependency functions"));
                }
            }
        }
        Ok(schema)
    }

    fn parse_output(&mut self, rest: &[&str], deps: &BTreeMap<String, Vec<String>>) -> Res<()> {
        let p = rest
            .first()
            .copied()
            .ok_or_else(|| graph_error("expected a package after output"))?;
        if !deps.contains_key(p) {
            return Err(graph_error(&format!("unknown output package {p}")));
        }
        if self.outputs.contains_key(p) {
            return Err(graph_error(&format!(
                "duplicate output declaration for {p}"
            )));
        }
        let mut fields = Vec::new();
        let mut seen = BTreeSet::new();
        for item in &rest[1..] {
            if fields.len() == MAX_FIELDS {
                return Err(graph_error("at most 16 output fields per package"));
            }
            let (field, ty) = item
                .split_once(':')
                .ok_or_else(|| graph_error("expected field:type after output package"))?;
            if !function_name(field) || field == "main" || !seen.insert(field) {
                return Err(graph_error(&format!(
                    "invalid or duplicate output field in {p}"
                )));
            }
            let kind = self.type_kind(ty).ok_or_else(|| {
                graph_error(
                    "output type must be a declared record/Option/Result type, I64, Bool, Pair or Text",
                )
            })?;
            fields.push((field.to_owned(), kind));
        }
        if fields.is_empty() {
            return Err(graph_error("an output declaration needs a named field"));
        }
        self.outputs.insert(p.to_owned(), fields);
        Ok(())
    }

    fn type_kind(&self, ty: &str) -> Option<Kind> {
        if let Some(kind) = leaf_kind(ty) {
            return Some(kind);
        }
        let (name, raw) = ty.split_once('@')?;
        if !function_name(name) {
            return None;
        }
        let version = version(raw)?;
        self.named.get(&record_key(name, version)).cloned()
    }

    fn fields(&self, p: &str) -> &[(String, Kind)] {
        self.outputs.get(p).map_or(&[], Vec::as_slice)
    }

    pub(super) fn request(&self, p: &str) -> Vec<String> {
        self.fields(p)
            .iter()
            .map(|(name, kind)| format!("{name}:{}", self.spec(kind)))
            .collect()
    }

    fn spec(&self, kind: &Kind) -> String {
        match kind {
            Kind::Record {
                name,
                version,
                fields,
            } => {
                let fields = fields
                    .iter()
                    .map(|(field, kind)| format!("{field}:{}", self.spec(kind)))
                    .collect::<Vec<_>>();
                format!("{name}@{version}({})", fields.join(","))
            }
            Kind::Option {
                name,
                version,
                some,
            } => format!("{name}@{version}<{}>", self.spec(some)),
            Kind::Result {
                name,
                version,
                ok,
                err,
            } => format!("{name}@{version}<{},{}>", self.spec(ok), self.spec(err)),
            scalar => scalar.name(),
        }
    }

    pub(super) fn wire(&self, p: &str, text: &str) -> Res<Wire> {
        let chunks: Vec<_> = text.split('|').collect();
        let mut chunks = chunks.into_iter();
        let main = chunks
            .next()
            .and_then(Literal::parse)
            .ok_or_else(|| graph_error("app.main must return I64, Bool or Pair"))?;
        if !main.scalar() {
            return Err(graph_error("app.main must return I64, Bool or Pair"));
        }
        let mut fields = Vec::with_capacity(self.fields(p).len());
        for (name, kind) in self.fields(p) {
            let value = self.parse_value(kind, &mut chunks, name)?;
            fields.push((name.to_owned(), kind.clone(), value));
        }
        if chunks.next().is_some() {
            return Err(graph_error("undeclared package output"));
        }
        Ok(Wire { main, fields })
    }

    fn parse_value(
        &self,
        kind: &Kind,
        chunks: &mut std::vec::IntoIter<&str>,
        field: &str,
    ) -> Res<Literal> {
        match kind {
            Kind::I64 | Kind::Bool | Kind::Pair => {
                let token = chunks
                    .next()
                    .ok_or_else(|| graph_error("missing package output"))?;
                let value = Literal::parse(token).ok_or_else(|| {
                    graph_error(&format!("expected app.{field}() -> {}", kind.name()))
                })?;
                let matches = matches!(
                    (kind, &value),
                    (Kind::I64, Literal::I64(_))
                        | (Kind::Bool, Literal::Bool(_))
                        | (Kind::Pair, Literal::Pair(..))
                );
                if !matches {
                    return Err(graph_error(&format!(
                        "expected app.{field}() -> {}",
                        kind.name()
                    )));
                }
                Ok(value)
            }
            Kind::Text => {
                let token = chunks
                    .next()
                    .ok_or_else(|| graph_error("missing package output"))?;
                let text = crate::pct_decode(token)
                    .ok_or_else(|| graph_error(&format!("expected app.{field}() -> Text")))?;
                // Deep source literals only spell \n, \r and \t. A control
                // character that cannot be emitted is rejected before storage.
                if text
                    .chars()
                    .any(|c| (c < ' ' || c == '\u{7f}') && !matches!(c, '\n' | '\r' | '\t'))
                {
                    return Err(graph_error(&format!(
                        "app.{field}() returned a control character that cannot be copied"
                    )));
                }
                Ok(Literal::Text(text))
            }
            Kind::Record { fields, .. } => {
                let mut values = Vec::with_capacity(fields.len());
                for (name, kind) in fields {
                    values.push(self.parse_value(kind, chunks, &format!("{field}.{name}"))?);
                }
                Ok(Literal::Record(values))
            }
            Kind::Option { some, .. } => {
                let tag = chunks
                    .next()
                    .ok_or_else(|| graph_error("missing Option output"))?;
                match tag {
                    "none" => Ok(Literal::Some(None)),
                    "some" => {
                        let value = self.parse_value(some, chunks, &format!("{field}.some"))?;
                        Ok(Literal::Some(Some(Box::new(value))))
                    }
                    _ => Err(graph_error(&format!(
                        "expected app.{field}() -> {} (some/none)",
                        kind.name()
                    ))),
                }
            }
            Kind::Result { ok, err, .. } => {
                let tag = chunks
                    .next()
                    .ok_or_else(|| graph_error("missing Result output"))?;
                match tag {
                    "ok" => {
                        let value = self.parse_value(ok, chunks, &format!("{field}.ok"))?;
                        Ok(Literal::Ok(Box::new(value)))
                    }
                    "err" => {
                        let value = self.parse_value(err, chunks, &format!("{field}.err"))?;
                        Ok(Literal::Err(Box::new(value)))
                    }
                    _ => Err(graph_error(&format!(
                        "expected app.{field}() -> {} (ok/err)",
                        kind.name()
                    ))),
                }
            }
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub(super) struct Wire {
    main: Literal,
    fields: Vec<(String, Kind, Literal)>,
}
impl Default for Wire {
    // Temporary value during initialization. DAG order overwrites each entry
    // before it can be used as an input.
    fn default() -> Self {
        Self {
            main: Literal::I64(0),
            fields: Vec::new(),
        }
    }
}
impl fmt::Display for Wire {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.main.fmt(f)
    }
}
impl Wire {
    fn push(kind: &Kind, value: &Literal, out: &mut String) {
        match (kind, value) {
            (Kind::Text, Literal::Text(s)) => {
                out.push('|');
                out.push_str(&crate::pct_encode(s));
            }
            (Kind::Record { fields, .. }, Literal::Record(values)) => {
                for ((_, kind), value) in fields.iter().zip(values) {
                    Self::push(kind, value, out);
                }
            }
            (Kind::Option { .. }, Literal::Some(None)) => out.push_str("|none"),
            (Kind::Option { some, .. }, Literal::Some(Some(value))) => {
                out.push_str("|some");
                Self::push(some, value, out);
            }
            (Kind::Result { ok, .. }, Literal::Ok(value)) => {
                out.push_str("|ok");
                Self::push(ok, value, out);
            }
            (Kind::Result { err, .. }, Literal::Err(value)) => {
                out.push_str("|err");
                Self::push(err, value, out);
            }
            (_, scalar) => {
                out.push('|');
                out.push_str(&scalar.to_string());
            }
        }
    }
    pub(super) fn encode(&self) -> String {
        let mut s = self.main.to_string();
        for (_, kind, value) in &self.fields {
            Self::push(kind, value, &mut s);
        }
        s
    }
    pub(super) fn outputs(&self) -> String {
        let fields = self
            .fields
            .iter()
            .map(|(name, kind, value)| format!("{}:{}", quoted(name), json(kind, value)))
            .collect::<Vec<_>>();
        format!("{{{}}}", fields.join(","))
    }
    pub(super) fn has_fields(&self) -> bool {
        !self.fields.is_empty()
    }
    fn emit(&self, out: &mut String, package: &str) {
        let ty = match self.main {
            Literal::Bool(_) => "Bool",
            Literal::Pair(..) => "Pair",
            _ => "I64",
        };
        let _ = write!(out, "fn {package}() -> {ty} {{ return ");
        match &self.main {
            Literal::Pair(a, b) => {
                let _ = write!(out, "native.pair({a}, {b})");
            }
            other => out.push_str(&other.to_string()),
        }
        out.push_str("; }\n");
        for (field, kind, value) in &self.fields {
            emit_function(out, package, field, kind, value);
        }
    }
}

fn source_type(kind: &Kind, package: &str) -> String {
    match kind {
        Kind::I64 => "I64".into(),
        Kind::Bool => "Bool".into(),
        Kind::Pair => "Pair".into(),
        Kind::Text => "Text".into(),
        _ => {
            let (name, version) = kind.named().expect("named kind");
            consumer_type(package, name, version)
        }
    }
}

fn declare(kind: &Kind, package: &str, declared: &mut BTreeSet<String>, out: &mut String) {
    let Some((name, version)) = kind.named() else {
        return;
    };
    let ty = consumer_type(package, name, version);
    if declared.contains(&ty) {
        return;
    }
    match kind {
        Kind::Record { fields, .. } => {
            // Inner declarations come first so every field type is already
            // declared when the outer record is parsed.
            for (_, kind) in fields {
                declare(kind, package, declared, out);
            }
            declared.insert(ty.clone());
            let fields = fields
                .iter()
                .map(|(field, kind)| format!("{field}: {}", source_type(kind, package)))
                .collect::<Vec<_>>();
            let _ = writeln!(out, "record {ty} {{ {} }}", fields.join(", "));
        }
        Kind::Option { some, .. } => {
            declare(some, package, declared, out);
            declared.insert(ty.clone());
            let _ = writeln!(
                out,
                "type {ty} = Option<{}>;",
                source_type(some, package)
            );
        }
        Kind::Result { ok, err, .. } => {
            declare(ok, package, declared, out);
            declare(err, package, declared, out);
            declared.insert(ty.clone());
            let _ = writeln!(
                out,
                "type {ty} = Result<{}, {}>;",
                source_type(ok, package),
                source_type(err, package)
            );
        }
        _ => {}
    }
}

fn collect_types(
    kind: &Kind,
    package: &str,
    types: &mut BTreeMap<String, String>,
    receiver: &str,
) -> Res<()> {
    let Some((name, version)) = kind.named() else {
        return Ok(());
    };
    let generated = consumer_type(package, name, version);
    let source = format!("{package}/{name}@{version}");
    if generated.len() > MAX_IDENTIFIER
        || types
            .get(&generated)
            .is_some_and(|existing| *existing != source)
    {
        return Err(graph_error(&format!(
            "oversized or ambiguous dependency type in {receiver}"
        )));
    }
    // The same type may appear in several output fields or nested in several
    // parents; it is declared once in the generated module.
    types.insert(generated, source);
    match kind {
        Kind::Record { fields, .. } => {
            for (_, kind) in fields {
                collect_types(kind, package, types, receiver)?;
            }
        }
        Kind::Option { some, .. } => collect_types(some, package, types, receiver)?,
        Kind::Result { ok, err, .. } => {
            collect_types(ok, package, types, receiver)?;
            collect_types(err, package, types, receiver)?;
        }
        _ => {}
    }
    Ok(())
}

// Deep string literals accept \\, \", \n, \r and \t escapes. JSON's \uXXXX
// spelling is not part of the language, so generated bridge code uses this.
fn deep_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn emit_function(out: &mut String, package: &str, field: &str, kind: &Kind, value: &Literal) {
    let name = format!("{package}__{field}");
    let ty = source_type(kind, package);
    let _ = write!(out, "fn {name}() -> {ty} {{ return ");
    emit_value(out, kind, value, package);
    out.push_str("; }\n");
}

fn emit_value(out: &mut String, kind: &Kind, value: &Literal, package: &str) {
    match (kind, value) {
        (Kind::I64, Literal::I64(x)) => {
            let _ = write!(out, "{x}");
        }
        (Kind::Bool, Literal::Bool(x)) => {
            let _ = write!(out, "{x}");
        }
        (Kind::Pair, Literal::Pair(a, b)) => {
            let _ = write!(out, "native.pair({a}, {b})");
        }
        (Kind::Text, Literal::Text(s)) => out.push_str(&deep_text(s)),
        (
            Kind::Record {
                name,
                version,
                fields,
            },
            Literal::Record(values),
        ) => {
            out.push_str(&consumer_type(package, name, *version));
            out.push('(');
            for (i, ((_, kind), value)) in fields.iter().zip(values).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                emit_value(out, kind, value, package);
            }
            out.push(')');
        }
        (Kind::Option { name, version, .. }, Literal::Some(None)) => {
            let _ = write!(out, "{}.none()", consumer_type(package, name, *version));
        }
        (Kind::Option { name, version, some }, Literal::Some(Some(value))) => {
            let _ = write!(out, "{}.some(", consumer_type(package, name, *version));
            emit_value(out, some, value, package);
            out.push(')');
        }
        (Kind::Result { name, version, ok, .. }, Literal::Ok(value)) => {
            let _ = write!(out, "{}.ok(", consumer_type(package, name, *version));
            emit_value(out, ok, value, package);
            out.push(')');
        }
        (Kind::Result { name, version, err, .. }, Literal::Err(value)) => {
            let _ = write!(out, "{}.err(", consumer_type(package, name, *version));
            emit_value(out, err, value, package);
            out.push(')');
        }
        _ => out.push('0'),
    }
}

pub(super) fn bridge(links: &[String], state: &State) -> String {
    let mut out = String::from("module deps;\n");
    let mut declared = BTreeSet::new();
    for p in links {
        for (_, kind, _) in &state[p].value.fields {
            declare(kind, p, &mut declared, &mut out);
        }
    }
    for p in links {
        state[p].value.emit(&mut out, p)
    }
    out
}

pub(super) fn outputs(state: &State) -> String {
    let fields = state
        .iter()
        .filter(|(p, u)| crate::is_selected(p) && u.value.has_fields())
        .map(|(p, u)| format!("{}:{}", quoted(p), u.value.outputs()))
        .collect::<Vec<_>>();
    format!("{{{}}}", fields.join(","))
}

fn insert_decl(
    declarations: &mut BTreeMap<String, RawDecl>,
    key: String,
    decl: RawDecl,
) -> Res<()> {
    if declarations.len() >= MAX_NAMED {
        return Err(graph_error("at most 256 record and type declarations"));
    }
    if declarations.insert(key.clone(), decl).is_some() {
        return Err(graph_error(&format!("duplicate declaration {key}")));
    }
    Ok(())
}

fn named_head(head: &str) -> Res<(String, u32)> {
    let (name, raw) = head
        .split_once('@')
        .ok_or_else(|| graph_error("expected NAME@VERSION"))?;
    if !function_name(name) {
        return Err(graph_error("invalid type name"));
    }
    let ver = version(raw).ok_or_else(|| graph_error("invalid type version"))?;
    Ok((name.to_owned(), ver))
}

fn parse_record(rest: &[&str]) -> Res<(String, RawDecl)> {
    let (head, items) = rest
        .split_first()
        .ok_or_else(|| graph_error("expected record NAME@VERSION field:type ..."))?;
    let (name, ver) = named_head(head)?;
    if items.is_empty() || items.len() > MAX_RECORD_FIELDS {
        return Err(graph_error("a record needs 1 to 16 fields"));
    }
    let mut fields = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        let (field, ty) = item
            .split_once(':')
            .ok_or_else(|| graph_error("expected record field:type"))?;
        if !function_name(field) || field == "main" || !seen.insert(field) {
            return Err(graph_error("invalid or duplicate record field"));
        }
        if leaf_kind(ty).is_none() {
            let (n, raw_version) = ty.split_once('@').ok_or_else(|| {
                graph_error("record fields must be scalar, Text or another declared type")
            })?;
            if !function_name(n) || version(raw_version).is_none() {
                return Err(graph_error(
                    "record fields must be scalar, Text or another declared type",
                ));
            }
        }
        fields.push((field.to_owned(), ty.to_owned()));
    }
    Ok((record_key(&name, ver), RawDecl::Record(fields)))
}

// type Name@V = Option<TYPE>  /  type Name@V = Result<OK, ERR>
fn parse_alias(rest: &[&str]) -> Res<(String, RawDecl)> {
    let [head, eq, body] = rest else {
        return Err(graph_error(
            "expected type NAME@VERSION = Option<TYPE> or Result<OK, ERR>",
        ));
    };
    if *eq != "=" {
        return Err(graph_error(
            "expected type NAME@VERSION = Option<TYPE> or Result<OK, ERR>",
        ));
    }
    let (name, version) = named_head(head)?;
    let raw = if let Some(inner) = body.strip_prefix("Option<") {
        let inner = inner
            .strip_suffix('>')
            .ok_or_else(|| graph_error("malformed Option type"))?;
        RawDecl::Option(inner.to_owned())
    } else if let Some(inner) = body.strip_prefix("Result<") {
        let inner = inner
            .strip_suffix('>')
            .ok_or_else(|| graph_error("malformed Result type"))?;
        let (ok, err) = inner
            .split_once(',')
            .ok_or_else(|| graph_error("Result needs two type arguments"))?;
        if ok.contains(',') || err.contains(',') {
            return Err(graph_error("Result needs two type arguments"));
        }
        RawDecl::Result(ok.to_owned(), err.to_owned())
    } else {
        return Err(graph_error(
            "only Option<TYPE> and Result<OK, ERR> type declarations are supported",
        ));
    };
    Ok((record_key(&name, version), raw))
}

fn leaf_count(kind: &Kind) -> usize {
    match kind {
        Kind::Record { fields, .. } => fields.iter().map(|(_, k)| leaf_count(k)).sum(),
        Kind::Option { some, .. } => 1 + leaf_count(some),
        Kind::Result { ok, err, .. } => 1 + leaf_count(ok).max(leaf_count(err)),
        _ => 1,
    }
}

// Resolve declared types after every declaration has been read. Types may be
// written in any order, reference other types, and never form a cycle.
fn resolve_declarations(raw: &BTreeMap<String, RawDecl>) -> Res<BTreeMap<String, Kind>> {
    fn resolve_type(
        token: &str,
        raw: &BTreeMap<String, RawDecl>,
        resolved: &mut BTreeMap<String, Kind>,
        visiting: &mut BTreeSet<String>,
        depth: usize,
    ) -> Res<Kind> {
        if let Some(kind) = leaf_kind(token) {
            return Ok(kind);
        }
        let (name, raw_version) = token
            .split_once('@')
            .ok_or_else(|| graph_error("invalid type reference"))?;
        let version = version(raw_version).ok_or_else(|| graph_error("invalid type reference"))?;
        if !function_name(name) {
            return Err(graph_error("invalid type reference"));
        }
        resolve_named(&record_key(name, version), raw, resolved, visiting, depth)
    }
    fn resolve_named(
        key: &str,
        raw: &BTreeMap<String, RawDecl>,
        resolved: &mut BTreeMap<String, Kind>,
        visiting: &mut BTreeSet<String>,
        depth: usize,
    ) -> Res<Kind> {
        if let Some(kind) = resolved.get(key) {
            return Ok(kind.clone());
        }
        if !visiting.insert(key.to_owned()) {
            return Err(graph_error("type declarations form a cycle"));
        }
        if depth > MAX_NAMED_DEPTH {
            return Err(graph_error("named type nesting exceeds 4 levels"));
        }
        let (name, raw_version) = key.split_once('@').ok_or_else(corrupted)?;
        let version: u32 = raw_version.parse().map_err(|_| corrupted())?;
        let decl = raw
            .get(key)
            .ok_or_else(|| graph_error("type references an undeclared type"))?;
        let kind = match decl {
            RawDecl::Record(fields) => {
                let mut kinds = Vec::with_capacity(fields.len());
                let mut leaves = 0usize;
                for (field, ty) in fields {
                    let kind = resolve_type(ty, raw, resolved, visiting, depth + 1)?;
                    leaves += leaf_count(&kind);
                    if leaves > MAX_LEAVES {
                        return Err(graph_error("a type expands to at most 64 values"));
                    }
                    kinds.push((field.clone(), kind));
                }
                Kind::Record {
                    name: name.to_owned(),
                    version,
                    fields: kinds,
                }
            }
            RawDecl::Option(inner) => {
                let some = resolve_type(inner, raw, resolved, visiting, depth + 1)?;
                if leaf_count(&some) + 1 > MAX_LEAVES {
                    return Err(graph_error("a type expands to at most 64 values"));
                }
                Kind::Option {
                    name: name.to_owned(),
                    version,
                    some: Box::new(some),
                }
            }
            RawDecl::Result(ok, err) => {
                let ok = resolve_type(ok, raw, resolved, visiting, depth + 1)?;
                let err = resolve_type(err, raw, resolved, visiting, depth + 1)?;
                if leaf_count(&ok).max(leaf_count(&err)) + 1 > MAX_LEAVES {
                    return Err(graph_error("a type expands to at most 64 values"));
                }
                Kind::Result {
                    name: name.to_owned(),
                    version,
                    ok: Box::new(ok),
                    err: Box::new(err),
                }
            }
        };
        visiting.remove(key);
        resolved.insert(key.to_owned(), kind.clone());
        Ok(kind)
    }
    let mut resolved = BTreeMap::new();
    for key in raw.keys() {
        resolve_named(key, raw, &mut resolved, &mut BTreeSet::new(), 0)?;
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(raw: &str) -> Schema {
        let deps = BTreeMap::from([
            ("out".to_string(), vec!["src".to_string()]),
            ("src".to_string(), vec![]),
        ]);
        Schema::parse(raw, &deps).unwrap()
    }

    #[test]
    fn canonical_values_round_trip_without_changing_integer_bits() {
        let deps = BTreeMap::from([("trade".into(), vec![])]);
        let schema = Schema::parse("output trade total:I64 paid:Bool split:Pair", &deps).unwrap();
        assert_eq!(
            schema.request("trade"),
            ["total:I64", "paid:Bool", "split:Pair"]
        );
        let raw = r#"false|-9223372036854775808|true|{"first":-9223372036854775808,"second":9223372036854775807}"#;
        let wire = schema.wire("trade", raw).unwrap();
        assert_eq!(wire.encode(), raw);
        assert_eq!(wire.to_string(), "false");
        assert_eq!(
            wire.outputs(),
            r#"{"total":-9223372036854775808,"paid":true,"split":{"first":-9223372036854775808,"second":9223372036854775807}}"#
        );
        let mut bridge = "module deps;\n".to_owned();
        wire.emit(&mut bridge, "trade");
        let p = crate::parser::parse(&bridge).unwrap();
        assert_eq!(p.functions.len(), 4);
        let legacy = Schema::default().wire("x", "-123").unwrap();
        assert!(!legacy.has_fields());
        assert_eq!(legacy.encode(), "-123");
        let mut generated = String::new();
        legacy.emit(&mut generated, "source");
        assert_eq!(generated, "fn source() -> I64 { return -123; }\n");
    }

    #[test]
    fn reject_malformed_tokens_unexpected_count_and_wrong_type() {
        let schema = Schema::default();
        for raw in [
            "",
            " ",
            "00",
            "0001",
            "-0",
            "+1",
            "0;",
            "2.0",
            "9223372036854775808",
            "-9223372036854775809",
            "False",
            "true|false",
            "[1,2,3,4]",
            "1; } fn injection() -> I64 { return 0",
            r#"{"first":2,"second":3 }"#,
            r#"{"second":3,"first":2}"#,
            r#"{"first":3,"second":+1}"#,
        ] {
            assert!(schema.wire("p", raw).is_err(), "{raw}");
        }
        let deps = BTreeMap::from([("p".into(), vec![])]);
        let typed = Schema::parse("output p count:I64 ok:Bool", &deps).unwrap();
        for raw in [
            "1",
            "1|1",
            "1|1|1",
            "1|true|true",
            "1|1|true|0",
            "1|1|true ",
        ] {
            assert!(typed.wire("p", raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn reject_overlapping_import_names_at_the_consumer() {
        let deps = BTreeMap::from([
            ("a".into(), vec![]),
            ("a__x".into(), vec![]),
            ("out".into(), vec!["a".into(), "a__x".into()]),
        ]);
        assert!(Schema::parse("output a x:Bool", &deps).is_err());
        assert!(Schema::parse("output a x__y:Bool\noutput a__x y:I64", &deps).is_err());
        assert!(Schema::parse("output a x:I64", &BTreeMap::from([("a".into(), vec![])])).is_ok());
    }

    #[test]
    fn records_and_text_round_trip_and_emit_consumer_types() {
        let schema = schema("record Item@1 sku:Text count:I64\noutput src item:Item@1 note:Text");
        assert_eq!(
            schema.request("src"),
            ["item:Item@1(sku:Text,count:I64)", "note:Text"]
        );
        // A space, a delimiter and non-ASCII bytes must survive the wire.
        let text = "零件 | ok";
        let raw = format!("7|{}|7|{}", crate::pct_encode("WIDGET"), crate::pct_encode(text));
        let wire = schema.wire("src", &raw).unwrap();
        assert_eq!(wire.encode(), raw);
        assert_eq!(wire.to_string(), "7");
        assert_eq!(
            wire.outputs(),
            r#"{"item":{"sku":"WIDGET","count":7},"note":"零件 | ok"}"#
        );
        let mut generated = String::from("module deps;\n");
        let mut declared = BTreeSet::new();
        for (_, kind, _) in &wire.fields {
            declare(kind, "src", &mut declared, &mut generated);
        }
        wire.emit(&mut generated, "src");
        let declarations = crate::Sources::from([("deps".to_string(), generated.clone())]);
        crate::data::Types::default()
            .prepare(&declarations, true, true)
            .unwrap();
        let p = crate::parser::parse(&generated);
        assert!(p.is_ok(), "{generated} {:?}", p.err());
        let p = p.unwrap();
        assert_eq!(p.functions.len(), 3);
        assert!(generated.contains("record src__Item_v1 { sku: Text, count: I64 }"));
        assert!(generated.contains(r#"fn src__note() -> Text { return "零件 | ok"; }"#));
    }

    #[test]
    fn malformed_record_declarations_and_wires_are_rejected() {
        let deps = BTreeMap::from([("p".into(), vec![])]);
        for raw in [
            "record Bad p x:I64",
            "record P@0 x:I64",
            "record P@01 x:I64",
            "record P@1",
            "record P@1 x",
            "record P@1 x:List",
            "record P@1 x:I64 x:I64",
            "record P@1 main:I64",
            "record P@1 x:Other@1",
            "record P@1 x:I64\nrecord P@1 y:I64",
        ] {
            assert!(Schema::parse(raw, &deps).is_err(), "{raw}");
        }
        let schema = Schema::parse("record P@1 x:I64 t:Text\noutput p one:P@1", &deps).unwrap();
        assert_eq!(schema.request("p"), ["one:P@1(x:I64,t:Text)"]);
        for raw in ["1", "1|1", "1|x|a", "1|1|a|extra"] {
            assert!(schema.wire("p", raw).is_err(), "{raw}");
        }
        assert!(Schema::parse("output p one:Missing@1", &deps).is_err());
    }

    #[test]
    fn nested_records_resolve_and_emit_inner_types_first() {
        let schema = schema(
            "record Address@1 city:Text zip:I64\n\
             record Person@1 name:Text address:Address@1\n\
             output src person:Person@1",
        );
        assert_eq!(
            schema.request("src"),
            ["person:Person@1(name:Text,address:Address@1(city:Text,zip:I64))"]
        );
        // main, then Person.name, Address.city, Address.zip.
        let raw = format!(
            "1|{}|{}|{}",
            crate::pct_encode("Ann"),
            crate::pct_encode("上海"),
            "200000"
        );
        let wire = schema.wire("src", &raw).unwrap();
        assert_eq!(wire.encode(), raw);
        assert_eq!(
            wire.outputs(),
            r#"{"person":{"name":"Ann","address":{"city":"上海","zip":200000}}}"#
        );
        let mut generated = String::from("module deps;\n");
        let mut declared = BTreeSet::new();
        for (_, kind, _) in &wire.fields {
            declare(kind, "src", &mut declared, &mut generated);
        }
        assert!(generated.find("record src__Address_v1").unwrap()
            < generated.find("record src__Person_v1").unwrap());
    }

    #[test]
    fn option_and_result_round_trip_and_reject_bad_tags() {
        let schema = schema(
            "record Item@1 sku:Text\nrecord Problem@1 code:I64\n\
             type Maybe@1 = Option<Item@1>\n\
             type Outcome@1 = Result<Item@1,Problem@1>\n\
             output src maybe:Maybe@1 outcome:Outcome@1",
        );
        assert_eq!(
            schema.request("src"),
            [
                "maybe:Maybe@1<Item@1(sku:Text)>",
                "outcome:Outcome@1<Item@1(sku:Text),Problem@1(code:I64)>"
            ]
        );
        let raw = format!(
            "3|some|{}|ok|{}",
            crate::pct_encode("x"),
            crate::pct_encode("y")
        );
        let wire = schema.wire("src", &raw).unwrap();
        assert_eq!(wire.encode(), raw);
        assert_eq!(
            wire.outputs(),
            r#"{"maybe":{"some":{"sku":"x"}},"outcome":{"ok":{"sku":"y"}}}"#
        );
        let none = schema.wire("src", "3|none|err|9").unwrap();
        assert_eq!(
            none.outputs(),
            r#"{"maybe":{"none":true},"outcome":{"err":{"code":9}}}"#
        );
        for bad in [
            "3|some|",
            "3|some|a|err|x",
            "3|some|a|ok|x|extra",
            "3|maybe|y|ok|z",
            "3|none|maybe|1",
        ] {
            assert!(schema.wire("src", bad).is_err(), "{bad}");
        }
        // Generated TypeScript-like bridge calls the instance constructors.
        let mut generated = String::from("module deps;\n");
        let mut declared = BTreeSet::new();
        for (_, kind, _) in &wire.fields {
            declare(kind, "src", &mut declared, &mut generated);
        }
        wire.emit(&mut generated, "src");
        assert!(generated.contains("type src__Maybe_v1 = Option<src__Item_v1>;"));
        assert!(generated.contains("type src__Outcome_v1 = Result<src__Item_v1, src__Problem_v1>;"));
        assert!(generated.contains("fn src__maybe() -> src__Maybe_v1 { return src__Maybe_v1.some(src__Item_v1(\"x\")); }"));
    }

    #[test]
    fn type_declarations_reject_bad_shapes_cycles_and_overflow() {
        let deps = BTreeMap::from([("p".into(), vec![])]);
        for raw in [
            "type A@1 = Option",
            "type A@1 = Option<>",
            "type A@1 = Option<Missing@1>",
            "type A@1 = Result<One@1>",
            "type A@1 = Map<I64, I64, 4>",
            "type A@1 = Option<I64>\ntype A@1 = Option<Bool>",
            "record A@1 self:A@1",
            "type A@1 = Option<A@1>",
            "type A@1 = Result<A@1,I64>",
            "record A@1 x:B@1\ntype B@1 = Option<A@1>",
            "record A@1 x:List",
            "record A@1 x:I64@0",
        ] {
            assert!(Schema::parse(raw, &deps).is_err(), "{raw}");
        }
        // A record may reference an Option/Result alias and vice versa.
        let ok = schema(
            "record Item@1 sku:Text\n\
             type Maybe@1 = Option<Item@1>\n\
             record Order@1 item:Maybe@1\n\
             type Pair2@1 = Result<Order@1,Text>\n\
             output src order:Order@1 wrap:Pair2@1",
        );
        assert!(ok.request("src")[0].starts_with("order:Order@1(item:Maybe@1<Item@1(sku:Text)>)"));
        // More than 64 expanded leaves is refused.
        let mut wide = String::from("record Wide@1");
        for i in 0..16 {
            wide += &format!(" f{i}:I64");
        }
        let mut decls = wide.clone() + "\n";
        let mut previous = "Wide".to_string();
        for level in 0..3 {
            let name = format!("L{level}");
            let mut fields = String::new();
            for i in 0..4 {
                fields += &format!(" g{i}:{previous}@1");
            }
            decls += &format!("record {name}@1{fields}\n");
            previous = name;
        }
        decls += &format!("output p root:{previous}@1");
        // 16 * 4 * 4 * 4 = 1024 leaves: refused by resolve.
        assert!(Schema::parse(&decls, &deps).is_err());
    }
}
