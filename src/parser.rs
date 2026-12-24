//! Bounded front end for Deep. Positions are one-based. Only comments
//! and quoted literals contain non-ASCII text, so a column in program text counts source bytes.
use crate::model::*;

const MAX_BYTES: usize = 256 * 1024;
const MAX_TOKENS: usize = 65_536;
const MAX_IDENT: usize = 128;
const MAX_EXPR: usize = 32;
const MAX_BLOCK: usize = 24;

#[derive(Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    pos: Pos,
}

impl Token<'_> {
    fn expected(&self, what: &str) -> Error {
        let found = if self.text.is_empty() {
            "end of file".to_string()
        } else {
            format!("'{}'", self.text)
        };
        Error::new("E1002", self.pos, format!("expected {what}, found {found}"))
    }

    fn number(&self) -> bool {
        self.text.as_bytes().first().is_some_and(u8::is_ascii_digit)
    }
}

fn lex(src: &str, declarations_only: bool) -> DResult<Vec<Token<'_>>> {
    let mut pos = Pos { line: 1, col: 1 };
    if src.len() > MAX_BYTES {
        return Err(Error::new("E1004", pos, "source exceeds 256 KiB"));
    }
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b' ' | b'\t' => {
                i += 1;
                pos.col += 1;
                continue;
            }
            b'\n' | b'\r' => {
                if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                i += 1;
                pos.line += 1;
                pos.col = 1;
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                // Scan to an ASCII boundary before taking the next str slice.
                while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                    i += 1;
                }
                pos.col += i - start;
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                // Rust-style block comments. They nest, like Rust's, and an
                // unclosed comment is a diagnostic rather than EOF.
                let opened = pos;
                let mut depth = 1usize;
                i += 2;
                pos.col += 2;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                        pos.col += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                        pos.col += 2;
                    } else if bytes[i] == b'\n' {
                        i += 1;
                        pos.line += 1;
                        pos.col = 1;
                    } else if bytes[i] == b'\r' {
                        if bytes.get(i + 1) == Some(&b'\n') {
                            i += 1;
                        }
                        i += 1;
                        pos.line += 1;
                        pos.col = 1;
                    } else {
                        i += 1;
                        pos.col += 1;
                    }
                }
                if depth > 0 {
                    return Err(Error::new("E1002", opened, "unclosed block comment"));
                }
                if declarations_only && &src[start..i] == "fn" {
                    break;
                }
                continue;
            }

            b'"' => {
                i += 1;
                loop {
                    match bytes.get(i) {
                        Some(b'"') => {
                            i += 1;
                            break;
                        }
                        Some(b'\\')
                            if matches!(
                                bytes.get(i + 1),
                                Some(b'\\' | b'"' | b'n' | b'r' | b't')
                            ) =>
                        {
                            i += 2
                        }
                        Some(b'\\' | 0..=31) | None => {
                            return Err(Error::new(
                                "E_TEXT",
                                pos,
                                "invalid escape, control character or unclosed Text",
                            ))
                        }
                        _ => i += 1,
                    }
                }
                if i - start > 8194 {
                    return Err(Error::new("E_LIMIT", pos, "string literal too long"));
                }
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if i - start > MAX_IDENT {
                    return Err(Error::new("E1004", pos, "identifier exceeds 128 bytes"));
                }
            }
            b'0'..=b'9' => {
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i - start > 19 {
                    return Err(Error::new("E1003", pos, "I64 literal exceeds 19 digits"));
                }
            }
            _ => {
                if matches!(
                    bytes.get(i..i + 2),
                    Some(b"->" | b"==" | b"!=" | b"<=" | b">=" | b"&&" | b"||")
                ) {
                    i += 2;
                } else if b"(){}[];,:.+-*/%!=<>?".contains(&bytes[i]) {
                    i += 1;
                } else {
                    let ch = src[i..].chars().next().unwrap();
                    return Err(Error::new(
                        "E1001",
                        pos,
                        format!("unsupported character U+{:04X}", ch as u32),
                    ));
                }
            }
        }
        // Declarations precede all functions. The schema pass should not
        // tokenize a whole module again or search its strings and comments.
        if declarations_only && &src[start..i] == "fn" {
            break;
        }
        if tokens.len() == MAX_TOKENS {
            return Err(Error::new("E1004", pos, "module exceeds 65536 tokens"));
        }
        tokens.push(Token {
            text: &src[start..i],
            pos,
        });
        pos.col += i - start;
    }
    tokens.push(Token { text: "", pos });
    Ok(tokens)
}

fn precedence(op: &str) -> u8 {
    match op {
        "||" => 1,
        "&&" => 2,
        "==" | "!=" => 3,
        "<" | "<=" | ">" | ">=" => 4,
        "+" | "-" => 5,
        "*" | "/" | "%" => 6,
        _ => 0,
    }
}

pub fn parse(src: &str) -> DResult<Module> {
    let mut p = Parser {
        tokens: lex(src, false)?,
        cursor: 0,
        ret: "",
    };
    // `module` is the original spelling; `mod` is the Rust-like spelling.
    if !p.take("module") {
        p.expect("mod")?;
    }
    let name = p.ident()?;
    p.expect(";")?;
    p.decls(&name)?;
    let mut functions = Vec::new();
    while !p.peek().text.is_empty() {
        p.take("pub");
        functions.push(p.function()?);
    }
    Ok(Module { name, functions })
}

pub fn declarations(src: &str) -> DResult<Vec<crate::data::Decl>> {
    let mut p = Parser {
        tokens: lex(src, true)?,
        cursor: 0,
        ret: "",
    };
    if !p.take("module") {
        p.expect("mod")?;
    }
    let name = p.ident()?;
    p.expect(";")?;
    p.decls(&name)
}

struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    cursor: usize,
    ret: &'a str,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Token<'a> {
        self.tokens[self.cursor]
    }

    fn take(&mut self, text: &str) -> bool {
        if self.peek().text == text {
            self.cursor += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, text: &str) -> DResult<()> {
        if self.take(text) {
            Ok(())
        } else {
            Err(self.peek().expected(&format!("'{text}'")))
        }
    }

    fn ident(&mut self) -> DResult<String> {
        let t = self.peek();
        if !matches!(
            t.text.as_bytes().first(),
            Some(b'a'..=b'z' | b'A'..=b'Z' | b'_')
        ) || matches!(
            t.text,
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
        ) {
            return Err(t.expected("a non-reserved identifier"));
        }
        self.cursor += 1;
        Ok(t.text.to_string())
    }

    fn capacity(&mut self) -> DResult<usize> {
        let size = self
            .peek()
            .text
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=256).contains(n))
            .ok_or_else(|| self.peek().expected("a capacity in 1..256"))?;
        self.cursor += 1;
        Ok(size)
    }
    // Each instance has an explicit name. No recursive type syntax or
    // implicit instantiation during inference can grow the type graph.
    fn instance(&mut self) -> DResult<crate::data::Def> {
        use crate::data::Def;
        self.expect("=")?;
        let base = self.ident()?;
        self.expect("<")?;
        let first = self.data_name()?;
        let def = match base.as_str() {
            "Option" => Def::Option(first),
            "Result" => {
                self.expect(",")?;
                Def::Result(first, self.data_name()?)
            }
            "List" => {
                self.expect(",")?;
                Def::List(first, self.capacity()?)
            }
            "Map" => {
                self.expect(",")?;
                let value = self.data_name()?;
                self.expect(",")?;
                Def::Map(first, value, self.capacity()?)
            }
            _ => {
                let mut args = vec![first];
                while self.take(",") {
                    if args.len() == 4 {
                        return Err(Error::new(
                            "E_SCHEMA",
                            self.peek().pos,
                            "at most 4 generic arguments",
                        ));
                    }
                    args.push(self.data_name()?);
                }
                Def::Instance(base, args)
            }
        };
        self.expect(">")?;
        self.expect(";")?;
        Ok(def)
    }
    fn decls(&mut self, module: &str) -> DResult<Vec<crate::data::Decl>> {
        use crate::data::{Decl, Def};
        let mut out = vec![];
        // `pub` is accepted before a declaration for Rust familiarity. Deep
        // exports are declared by the workspace `output` lines, not by `pub`.
        while matches!(
            self.peek().text,
            "pub" | "record" | "struct" | "enum" | "list" | "type"
        ) {
            if self.peek().text == "pub" {
                let next = self
                    .tokens
                    .get(self.cursor + 1)
                    .map(|t| t.text)
                    .unwrap_or("");
                if !matches!(next, "record" | "struct" | "enum" | "list" | "type") {
                    break;
                }
                self.cursor += 1;
            }
            if out.len() == 128 {
                return Err(Error::new(
                    "E_SCHEMA",
                    self.peek().pos,
                    "at most 128 type declarations per package",
                ));
            }
            let tag = self.peek();
            let record = tag.text == "record" || tag.text == "struct";
            self.cursor += 1;
            let name = self.ident()?;
            let def = if tag.text == "type" {
                self.instance()?
            } else if tag.text == "list" {
                self.expect("(")?;
                let elt = self.data_name()?;
                self.expect(",")?;
                let size = self.capacity()?;
                self.expect(")")?;
                self.expect(";")?;
                Def::List(elt, size)
            } else {
                let mut params = vec![];
                if record && self.take("<") {
                    loop {
                        let param = self.ident()?;
                        if params.len() == 4
                            || params.contains(&param)
                            || matches!(param.as_str(), "Pair" | "Text")
                        {
                            return Err(Error::new(
                                "E_SCHEMA",
                                tag.pos,
                                "expected 1..4 distinct type parameters",
                            ));
                        }
                        params.push(param);
                        if self.take(">") {
                            break;
                        }
                        self.expect(",")?;
                    }
                }
                self.expect("{")?;
                let mut fields = vec![];
                let mut variants = vec![];
                loop {
                    if fields.len() >= 16 || variants.len() >= 64 {
                        return Err(Error::new(
                            "E_SCHEMA",
                            tag.pos,
                            "at most 16 fields or 64 variants",
                        ));
                    }
                    let field = self.ident()?;
                    if record {
                        self.expect(":")?;
                        fields.push((field, self.data_name()?))
                    } else {
                        variants.push(field)
                    }
                    if self.take("}") {
                        break;
                    }
                    self.expect(",")?;
                    if self.take("}") {
                        break;
                    }
                }
                self.take(";");
                if !params.is_empty() {
                    Def::Template(params, fields)
                } else if record {
                    Def::Record(fields)
                } else {
                    Def::Enum(variants)
                }
            };
            out.push(Decl {
                module: module.into(),
                name,
                def,
            });
        }
        Ok(out)
    }
    fn data_name(&mut self) -> DResult<String> {
        let t = self.peek();
        if self.take("I64") || self.take("i64") {
            Ok("I64".into())
        } else if self.take("Bool") || self.take("bool") {
            Ok("Bool".into())
        } else if matches!(t.text, "str" | "String" | "text") {
            self.cursor += 1;
            Ok("Text".into())
        } else {
            self.ident()
        }
    }
    fn ty(&mut self) -> DResult<Ty> {
        let pos = self.peek().pos;
        if self.take("I64") || self.take("i64") {
            Ok(Ty::I64)
        } else if self.take("Bool") || self.take("bool") {
            Ok(Ty::Bool)
        } else if self.take("F32x4") {
            Ok(Ty::F32x4)
        } else if self.take("Pair") {
            // A contextual type name keeps 0.2 identifiers named Pair valid.
            Ok(Ty::Pair)
        } else if matches!(self.peek().text, "str" | "String" | "text") {
            self.cursor += 1;
            crate::data::ty("Text")
                .ok_or_else(|| Error::new("E_TYPE", pos, "Text type is unavailable"))
        } else {
            if let Some(ty) = crate::data::ty(self.peek().text) {
                self.cursor += 1;
                Ok(ty)
            } else {
                Err(self.peek().expected(
                    "I64, Bool, F32x4, Pair, Text, i64, bool, String or declared data type",
                ))
            }
        }
    }

    fn function(&mut self) -> DResult<Function> {
        self.expect("fn")?;
        let pos = self.peek().pos;
        let name = self.ident()?;
        self.expect("(")?;
        let mut params = Vec::new();
        if !self.take(")") {
            loop {
                let arg = self.ident()?;
                self.expect(":")?;
                params.push((arg, self.ty()?));
                if self.take(")") {
                    break;
                }
                self.expect(",")?;
            }
        }
        self.expect("->")?;
        self.ret = self.peek().text;
        let ret = self.ty()?;
        let mut requires = Vec::new();
        let mut ensures = Vec::new();
        while self.take("requires") {
            requires.push(self.expr()?);
            self.expect(";")?;
        }
        while self.take("ensures") {
            ensures.push(self.expr()?);
            self.expect(";")?;
        }
        let body = self.body_block(1)?;
        Ok(Function {
            name,
            pos,
            params,
            ret,
            requires,
            ensures,
            body,
        })
    }

    fn block(&mut self, depth: usize) -> DResult<Vec<Stmt>> {
        if depth > MAX_BLOCK {
            return Err(Error::new(
                "E1004",
                self.peek().pos,
                "block nesting exceeds 24",
            ));
        }
        self.expect("{")?;
        let mut body = Vec::new();
        while !self.take("}") {
            if self.peek().text.is_empty() {
                return Err(self.peek().expected("'}'"));
            }
            if matches!(self.peek().text, "let" | "var") {
                self.binding(&mut body, depth)?;
            } else {
                body.push(self.statement(depth)?);
            }
        }
        Ok(body)
    }
    // A function body may end in a bare expression, which is the Rust-style
    // spelling of `return expr;`. Nested blocks stay statement-only, so a
    // branch value never silently becomes a function return.
    fn body_block(&mut self, depth: usize) -> DResult<Vec<Stmt>> {
        if depth > MAX_BLOCK {
            return Err(Error::new(
                "E1004",
                self.peek().pos,
                "block nesting exceeds 24",
            ));
        }
        self.expect("{")?;
        let mut body = Vec::new();
        while !self.take("}") {
            let t = self.peek();
            if t.text.is_empty() {
                return Err(t.expected("'}'"));
            }
            if matches!(t.text, "let" | "var") {
                self.binding(&mut body, depth)?;
            } else if self.starts_statement() {
                body.push(self.statement(depth)?);
            } else {
                let value = self.expr()?;
                if self.take(";") {
                    return Err(Error::new(
                        "E1002",
                        t.pos,
                        "a bare expression statement is not a function body; remove the ';' to return it or use 'let'/'return'",
                    ));
                }
                body.push(Stmt {
                    pos: t.pos,
                    kind: StmtKind::Return(value),
                });
                self.expect("}")?;
                return Ok(body);
            }
        }
        Ok(body)
    }
    // True when the next tokens begin a statement. Anything else before the
    // closing brace is a tail expression.
    fn starts_statement(&self) -> bool {
        let t = self.peek().text;
        if matches!(
            t,
            "if" | "while" | "for" | "match" | "return" | "assert" | "break"
        ) {
            return true;
        }
        self.tokens
            .get(self.cursor + 1)
            .is_some_and(|n| n.text == "=")
    }

    // Evaluate the operand exactly once. The hidden receiver operation can
    // only be called on the corresponding sum type, never a lookalike record.
    // Failure goes through the usual return epilogue, including ensures.
    fn binding(&mut self, body: &mut Vec<Stmt>, depth: usize) -> DResult<()> {
        use ExprKind::{Call, Var};
        use StmtKind::{If, Let, Return};
        let token = self.peek();
        self.cursor += 1;
        // `var` is the original mutable binding; `let mut` is the Rust-like
        // spelling. A plain `let` stays immutable.
        let mutable = token.text == "var" || (token.text == "let" && self.take("mut"));
        let name = self.ident()?;
        self.expect("=")?;
        let mut value = self.expr()?;
        let pos = self.peek().pos;
        if self.take("?") {
            let failure = crate::data::failure(self.ret).ok_or_else(|| {
                Error::new(
                    "E_TYPE",
                    pos,
                    "? needs a function returning Option or Result",
                )
                .hint("declare the function to return an Option or Result instance")
            })?;
            let tmp = format!("$try{depth}_{}", body.len());
            let wrap = |kind| Stmt { kind, pos };
            let read = |field: &str| Expr {
                kind: Call(
                    format!("$field:{field}"),
                    vec![Expr {
                        kind: Var(tmp.clone()),
                        pos,
                    }],
                ),
                pos,
            };
            body.push(wrap(Let(tmp.clone(), false, value)));
            let args = if failure == "err" {
                vec![read("error")]
            } else {
                vec![]
            };
            let err = Expr {
                kind: Call(format!("{}.{failure}", self.ret), args),
                pos,
            };
            body.push(wrap(If(
                read(&format!("$fail_{failure}")),
                vec![wrap(Return(err))],
                vec![],
            )));
            value = read("value");
        }
        self.expect(";")?;
        body.push(Stmt {
            kind: Let(name, mutable, value),
            pos: token.pos,
        });
        Ok(())
    }

    // Generated locals use '$' which cannot be spelled by a guest identifier.
    // Capture the collection once. Updating the original variable cannot change
    // the length or position of the current iteration.
    fn each(&mut self, depth: usize, pos: Pos) -> DResult<StmtKind> {
        use ExprKind::{Binary, Call, Lit, Var};
        use StmtKind::*;
        let name = self.ident()?;
        self.expect("in")?;
        let input = self.expr()?;
        let body = self.block(depth + 2)?;
        let items = format!("$items{depth}");
        let cursor = format!("$cursor{depth}");
        let e = |kind| Expr { kind, pos };
        let s = |kind| Stmt { kind, pos };
        let data = e(Var(items.clone()));
        let index = e(Var(cursor.clone()));
        let limit = e(Call("$field:len".into(), vec![data.clone()]));
        let condition = e(Binary("<".into(), Box::new(index.clone()), Box::new(limit)));
        let read = e(Call("$field:$iter".into(), vec![data, index.clone()]));
        let inc = e(Binary(
            "+".into(),
            Box::new(index),
            Box::new(e(Lit(Value::I64(1)))),
        ));
        let mut inner = vec![s(Let(name, false, read))];
        inner.extend(body);
        inner.push(s(Assign(cursor.clone(), inc)));
        Ok(If(
            e(Lit(Value::Bool(true))),
            vec![
                s(Let(items, false, input)),
                s(Let(cursor, true, e(Lit(Value::I64(0))))),
                s(While(condition, inner)),
            ],
            vec![],
        ))
    }
    // Enum arms are complete, unique and checked against one nominal type.
    // Lower to existing checked conditionals. The mandatory comparison before
    // the last arm enforces the scrutinee type even for a one-element enum.
    fn choices(&mut self, depth: usize, pos: Pos) -> DResult<StmtKind> {
        use ExprKind::{Binary, Call, Var};
        use StmtKind::*;
        let value = self.expr()?;
        self.expect("{")?;
        let sep = self.peek().pos;
        let key = self.peek().text;
        let fail = || {
            Error::new(
                "E_MATCH",
                sep,
                "match needs every variant exactly once from one enum, Option or Result",
            )
        };
        let mut remaining = crate::data::variants(key).ok_or_else(fail)?;
        if depth + remaining.len() > MAX_BLOCK {
            return Err(Error::new(
                "E_LIMIT",
                pos,
                "match exceeds branch depth limit",
            ));
        }
        let var = format!("$case{depth}");
        let mut arms = vec![];
        while !self.take("}") {
            let at = self.peek().pos;
            if !self.take(key) {
                return Err(fail());
            }
            self.expect(".")?;
            let tag = self.ident()?;
            let i = remaining.iter().position(|n| *n == tag).ok_or_else(fail)?;
            remaining.remove(i);
            if let Some((test, field)) = crate::data::case(key, &tag) {
                // Lower a payload match to a tag test and a scoped local.
                // The accessor is only evaluated inside the selected arm.
                let read = |method| Expr {
                    kind: Call(
                        format!("{key}.{method}"),
                        vec![Expr {
                            kind: Var(var.clone()),
                            pos: at,
                        }],
                    ),
                    pos: at,
                };
                let binding = if let Some(get) = field {
                    self.expect("(")?;
                    let name = self.ident()?;
                    self.expect(")")?;
                    Some(Stmt {
                        kind: Let(name, false, read(get)),
                        pos: at,
                    })
                } else {
                    if self.take("(") {
                        self.expect(")")?;
                    }
                    None
                };
                let mut body = self.block(depth + arms.len() + 1)?;
                if let Some(stmt) = binding {
                    body.insert(0, stmt);
                }
                arms.push((read(test), body));
                continue;
            }
            let tag = Expr {
                kind: Call(format!("{key}.{tag}"), vec![]),
                pos: at,
            };
            let left = Expr {
                kind: Var(var.clone()),
                pos: at,
            };
            let cond = Expr {
                kind: Binary("==".into(), Box::new(left), Box::new(tag)),
                pos: at,
            };
            arms.push((cond, self.block(depth + arms.len() + 1)?));
        }
        if !remaining.is_empty() {
            return Err(fail());
        }
        let (test, mut tail) = arms.pop().ok_or_else(fail)?;
        tail.insert(
            0,
            Stmt {
                kind: Let(format!("$checked{depth}"), false, test),
                pos,
            },
        );
        while let Some((test, yes)) = arms.pop() {
            tail = vec![Stmt {
                kind: If(test, yes, tail),
                pos,
            }];
        }
        let mut both = tail;
        both.insert(
            0,
            Stmt {
                kind: Let(var, false, value),
                pos,
            },
        );
        // A synthetic lexical scope keeps arms out of subsequent matches.
        Ok(If(
            Expr {
                kind: ExprKind::Lit(Value::Bool(true)),
                pos,
            },
            both,
            vec![],
        ))
    }
    fn statement(&mut self, depth: usize) -> DResult<Stmt> {
        let t = self.peek();
        let syntax = self
            .tokens
            .get(self.cursor + 1)
            .is_some_and(|n| n.text != "=");
        let kind = if syntax && self.take("for") {
            self.each(depth, t.pos)?
        } else if syntax && self.take("match") {
            self.choices(depth, t.pos)?
        } else if self.take("if") {
            let cond = self.expr()?;
            let yes = self.block(depth + 1)?;
            let no = if self.take("else") {
                if self.peek().text == "if" {
                    // Desugar as a nested block, including its depth cost.
                    vec![self.statement(depth + 1)?]
                } else {
                    self.block(depth + 1)?
                }
            } else {
                Vec::new()
            };
            StmtKind::If(cond, yes, no)
        } else if self.take("while") {
            StmtKind::While(self.expr()?, self.block(depth + 1)?)
        } else {
            let simple = if self.take("return") {
                StmtKind::Return(self.expr()?)
            } else if self.take("assert") {
                StmtKind::Assert(self.expr()?)
            } else if t.text == "break" && self.tokens[self.cursor + 1].text == ";" {
                // Only "break;" is new. Old assignments to 'break' still parse.
                self.cursor += 1;
                StmtKind::Break
            } else {
                let name = self.ident()?;
                self.expect("=")?;
                StmtKind::Assign(name, self.expr()?)
            };
            self.expect(";")?;
            simple
        };
        Ok(Stmt { pos: t.pos, kind })
    }

    fn expr(&mut self) -> DResult<Expr> {
        Ok(self.binary(1, 1)?.0)
    }

    // Limit both parser recursion and constructed tree height. A flat chain
    // x+x+x+... only recurses twice while parsing, but builds a deep tree.
    fn binary(&mut self, min: u8, depth: usize) -> DResult<(Expr, usize)> {
        if depth > MAX_EXPR {
            return Err(Error::new(
                "E1004",
                self.peek().pos,
                "expression nesting exceeds 32",
            ));
        }
        let (mut lhs, mut height) = self.prefix(depth)?;
        loop {
            let op = self.peek();
            let prec = precedence(op.text);
            if prec < min {
                return Ok((lhs, height));
            }
            self.cursor += 1;
            let (rhs, right_height) = self.binary(prec + 1, depth + 1)?;
            height = height.max(right_height) + 1;
            Self::check_height(height, op.pos)?;
            lhs = Expr {
                pos: op.pos,
                kind: ExprKind::Binary(op.text.to_string(), Box::new(lhs), Box::new(rhs)),
            };
        }
    }

    // `{ field: ... }` or `{}` directly after a record type name. This
    // disambiguates a brace constructor from a block that follows an
    // expression whose name happens to match a record type.
    fn brace_fields_follow(&self) -> bool {
        let after = match self.tokens.get(self.cursor + 1) {
            Some(token) => token.text,
            None => return false,
        };
        if after == "}" {
            return true;
        }
        matches!(self.tokens.get(self.cursor + 2), Some(token) if token.text == ":")
    }

    fn check_height(height: usize, pos: Pos) -> DResult<()> {
        if height > MAX_EXPR {
            return Err(Error::new(
                "E1004",
                pos,
                "expression tree exceeds 32 levels",
            ));
        }
        Ok(())
    }

    fn prefix(&mut self, depth: usize) -> DResult<(Expr, usize)> {
        let t = self.peek();
        let mut height = 1;
        let kind = if self.take("(") {
            let inner = self.binary(1, depth + 1)?;
            self.expect(")")?;
            return self.postfix(inner.0, inner.1, depth);
        } else if t.text.starts_with('"') {
            self.cursor += 1;
            let mut s = String::new();
            let mut it = t.text[1..t.text.len() - 1].chars();
            while let Some(c) = it.next() {
                s.push(if c == '\\' {
                    match it.next().unwrap() {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        v => v,
                    }
                } else {
                    c
                });
            }
            if s.len() > 4096 {
                return Err(Error::new(
                    "E_LIMIT",
                    t.pos,
                    "Text exceeds 4096 UTF-8 bytes",
                ));
            }
            ExprKind::Call(format!("$literal:{s}"), vec![])
        } else if self.take("-") || self.take("!") {
            // The only I64 whose magnitude is not a representable positive I64.
            if t.text == "-" && self.take("9223372036854775808") {
                ExprKind::Lit(Value::I64(i64::MIN))
            } else {
                let (child, h) = self.binary(7, depth + 1)?;
                height += h;
                ExprKind::Unary(t.text.to_string(), Box::new(child))
            }
        } else if t.number() {
            self.cursor += 1;
            let n = t
                .text
                .parse::<i64>()
                .map_err(|_| Error::new("E1003", t.pos, "literal outside I64 range"))?;
            ExprKind::Lit(Value::I64(n))
        } else if self.take("true") || self.take("false") {
            ExprKind::Lit(Value::Bool(t.text == "true"))
        } else if self.take("result") {
            // Only postconditions bind this reserved variable during checking.
            ExprKind::Var("result".into())
        } else {
            let mut name = self.ident().map_err(|_| t.expected("an expression"))?;
            let qualified = self.take(".");
            if qualified {
                name.push('.');
                name.push_str(&self.ident()?);
            }
            // Rust-style record construction: `Item { sku: "x", count: 2 }`.
            // Fields may be written in any order; the compiler reorders them
            // to the declaration order. The lookahead keeps `if flag { ... }`
            // from being mistaken for a constructor.
            let record = !qualified
                && crate::data::record_shape(&name).is_some()
                && self.peek().text == "{"
                && self.brace_fields_follow();
            if self.take("(") {
                let mut args = Vec::new();
                if !self.take(")") {
                    loop {
                        let (arg, h) = self.binary(1, depth + 1)?;
                        height = height.max(h + 1);
                        args.push(arg);
                        if self.take(")") {
                            break;
                        }
                        self.expect(",")?;
                    }
                }
                if let Some(option) = name
                    .strip_suffix(".lookup")
                    .filter(|n| crate::data::failure(n) == Some("none"))
                {
                    name = format!("$field:$lookup:{option}");
                }
                ExprKind::Call(name, args)
            } else if record {
                self.expect("{")?;
                let shape = crate::data::record_shape(&name).expect("checked above");
                let field_list = || {
                    let names: Vec<&str> = shape.iter().map(|(field, _)| field.as_str()).collect();
                    if names.is_empty() {
                        "this record has no fields".to_string()
                    } else {
                        format!("available fields: {}", names.join(", "))
                    }
                };
                let mut values: Vec<Option<Expr>> = vec![None; shape.len()];
                let mut any = false;
                if !self.take("}") {
                    loop {
                        let field_tok = self.peek();
                        let field = self.ident()?;
                        self.expect(":")?;
                        let (value, h) = self.binary(1, depth + 1)?;
                        height = height.max(h + 1);
                        let index = shape
                            .iter()
                            .position(|(want, _)| *want == field)
                            .ok_or_else(|| {
                                Error::new(
                                    "E_TYPE",
                                    field_tok.pos,
                                    format!("record {name} has no field {field}"),
                                )
                                .hint(field_list())
                            })?;
                        if values[index].is_some() {
                            return Err(Error::new(
                                "E_TYPE",
                                field_tok.pos,
                                format!("record field {field} is set twice"),
                            )
                            .hint("each field may be given only once"));
                        }
                        values[index] = Some(value);
                        any = true;
                        if self.take("}") {
                            break;
                        }
                        self.expect(",")?;
                        if self.take("}") {
                            break;
                        }
                    }
                }
                if !any {
                    return Err(Error::new(
                        "E_TYPE",
                        t.pos,
                        format!("record {name} needs field values"),
                    )
                    .hint(field_list()));
                }
                let mut args = Vec::with_capacity(shape.len());
                let mut missing = Vec::new();
                for ((field, _), value) in shape.iter().zip(values) {
                    match value {
                        Some(value) => args.push(value),
                        None => missing.push(field.clone()),
                    }
                }
                if !missing.is_empty() {
                    return Err(Error::new(
                        "E_TYPE",
                        t.pos,
                        format!("record {name} is missing field(s) {}", missing.join(", ")),
                    )
                    .hint(field_list()));
                }
                ExprKind::Call(name, args)
            } else if qualified {
                let (left, right) = name.split_once('.').unwrap();
                if crate::data::ty(left).is_some() {
                    ExprKind::Call(name, Vec::new())
                } else {
                    height = 2;
                    ExprKind::Call(
                        format!("$field:{right}"),
                        vec![Expr {
                            pos: t.pos,
                            kind: ExprKind::Var(left.into()),
                        }],
                    )
                }
            } else {
                ExprKind::Var(name)
            }
        };
        Self::check_height(height, t.pos)?;
        self.postfix(Expr { pos: t.pos, kind }, height, depth)
    }
    fn postfix(
        &mut self,
        mut lhs: Expr,
        mut height: usize,
        depth: usize,
    ) -> DResult<(Expr, usize)> {
        loop {
            let pos = self.peek().pos;
            let (field, args) = if self.take("[") {
                let (i, h) = self.binary(1, depth + 1)?;
                self.expect("]")?;
                height = height.max(h);
                ("get".to_string(), vec![lhs, i])
            } else if self.take(".") {
                let field = self.ident()?;
                let mut args = vec![lhs];
                // Method-call form: `x.put(k, v)` is the same operation as
                // `Inventory.put(x, k, v)`, resolved from the receiver type.
                if self.take("(") {
                    if !self.take(")") {
                        loop {
                            let (arg, h) = self.binary(1, depth + 1)?;
                            height = height.max(h + 1);
                            args.push(arg);
                            if self.take(")") {
                                break;
                            }
                            self.expect(",")?;
                        }
                    }
                }
                (field, args)
            } else {
                return Ok((lhs, height));
            };
            height += 1;
            Self::check_height(height, pos)?;
            lhs = Expr {
                pos,
                kind: ExprKind::Call(format!("$field:{field}"), args),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn returning(src: &str) -> DResult<Expr> {
        let m = parse(&format!("module m; fn f() -> I64 {{ return {src}; }}"))?;
        match &m.functions[0].body[0].kind {
            StmtKind::Return(expr) => Ok(expr.clone()),
            _ => panic!("expected a return statement"),
        }
    }

    #[test]
    fn contracts_blocks_and_calls() {
        let m = parse(
            "\u{feff}module front; // 注释\r\n\
            fn foo(x: I64, y: Bool) -> I64
                requires x > 0; requires x <= 10;
                ensures result >= x; ensures result != 0;
            {
                let a = 0; var b = 1;
                while b < 3 { b = b + 1; }
                if y { return b; } else { assert b > 0; }
                return math.add(f(), x);
            }",
        )
        .unwrap();
        assert_eq!(m.name, "front");
        let f = &m.functions[0];
        assert_eq!(f.pos, Pos { line: 2, col: 4 });
        assert_eq!(f.params, [("x".into(), Ty::I64), ("y".into(), Ty::Bool)]);
        assert_eq!((f.requires.len(), f.ensures.len()), (2, 2));
        assert!(matches!(f.body[0].kind, StmtKind::Let(_, false, _)));
        assert!(matches!(f.body[1].kind, StmtKind::Let(_, true, _)));
        assert!(matches!(f.body[2].kind, StmtKind::While(..)));
        assert!(matches!(f.body[3].kind, StmtKind::If(..)));
        let StmtKind::Return(expr) = &f.body[4].kind else {
            panic!()
        };
        let ExprKind::Call(name, args) = &expr.kind else {
            panic!()
        };
        assert_eq!(name, "math.add");
        assert!(matches!(&args[0].kind,
            ExprKind::Call(name, args) if name == "f" && args.is_empty()));
    }

    #[test]
    fn precedence_and_associativity() {
        fn operands<'a>(e: &'a Expr, expected: &str) -> (&'a Expr, &'a Expr) {
            let ExprKind::Binary(op, left, right) = &e.kind else {
                panic!()
            };
            assert_eq!(op, expected);
            (left, right)
        }
        let e = returning("!false || a - b - -c * d < e == f && g").unwrap();
        let (neg, and) = operands(&e, "||");
        assert!(matches!(&neg.kind, ExprKind::Unary(op, _) if op == "!"));
        let (eq, _) = operands(and, "&&");
        let (lt, _) = operands(eq, "==");
        let (sub, _) = operands(lt, "<");
        let (left, mul) = operands(sub, "-");
        operands(left, "-");
        let (minus, _) = operands(mul, "*");
        assert!(matches!(&minus.kind, ExprKind::Unary(op, _) if op == "-"));
        let e = returning("(7 + 3) / 2 % 4").unwrap();
        let (div, _) = operands(&e, "%");
        let (add, _) = operands(div, "/");
        operands(add, "+");
    }

    #[test]
    fn integer_boundaries() {
        for n in [i64::MIN, 0, i64::MAX] {
            assert!(matches!(returning(&n.to_string()).unwrap().kind,
                ExprKind::Lit(Value::I64(value)) if value == n));
        }
        for src in [
            "9223372036854775808",
            "-9223372036854775809",
            "12345678901234567890",
        ] {
            assert_eq!(returning(src).unwrap_err().code, "E1003");
        }
    }

    #[test]
    fn positions_and_rejected_constructs() {
        let e = parse("module x; // 中文\r\nfn x() -> I64 {\r\n  return 1\r\n}").unwrap_err();
        assert_eq!((e.code, e.pos), ("E1002", Pos { line: 4, col: 1 }));
        let e = parse("module a;\n  \u{200b}").unwrap_err();
        assert_eq!((e.code, e.pos), ("E1001", Pos { line: 2, col: 3 }));
        for bad in [
            "fn f() -> I64 {}",
            "module result;",
            "module a; fn f(x: F32) -> I64 {}",
            "module a; fn f() -> I64 { let result = 1; }",
            "module a; fn f() -> I64 { g(); }",
            "module a; fn f() -> Bool { return true;",
            "module a; garbage",
        ] {
            assert_eq!(parse(bad).unwrap_err().code, "E1002", "{bad}");
        }
        assert!(returning("a.b").is_ok());
        // Method calls carry their arguments as operation arguments. A bare
        // `a.contains(...)` stays a qualified call until the type checker can
        // tell that `a` is a local value rather than a module.
        let method = returning("(a).contains(\"x\", 2)").unwrap();
        let ExprKind::Call(name, args) = &method.kind else {
            panic!("expected a method call")
        };
        assert_eq!(name, "$field:contains");
        assert_eq!(args.len(), 3);
        assert!(returning("a.b.c()").is_ok());
        for bad in ["", "a +", "a.", "foo(1,)", "(", "1 = 2", "2 3"] {
            assert_eq!(returning(bad).unwrap_err().code, "E1002", "{bad}");
        }
    }

    #[test]
    fn rust_style_surface_parses_to_the_same_core() {
        let src = "/* block /* nested */ */\nmod m;\n\
            pub struct P { a: i64, b: String }\n\
            enum E { A, B }\n\
            type MaybeP = Option<P>;\n\
            pub fn f(p: P) -> i64 {\n\
                let mut n = p.a;\n\
                n = n + 1;\n\
                let q = P { b: \"x\", a: 2 };\n\
                return n + q.a;\n\
            }\n";
        let inputs = crate::Sources::from([("m".to_string(), src.to_string())]);
        crate::data::Types::default()
            .prepare(&inputs, true, true)
            .unwrap();
        let m = parse(src).unwrap_or_else(|e| panic!("{} {} at {:?}", e.code, e.message, e.pos));
        assert_eq!(m.name, "m");
        assert_eq!(m.functions.len(), 1);
        let f = &m.functions[0];
        assert_eq!(f.ret, Ty::I64);
        assert!(matches!(f.body[0].kind, StmtKind::Let(_, true, _)), "let mut");
        assert!(matches!(f.body[1].kind, StmtKind::Assign(..)));
        let StmtKind::Let(name, false, value) = &f.body[2].kind else {
            panic!("expected the immutable q binding")
        };
        assert_eq!(name, "q");
        let ExprKind::Call(constructor, args) = &value.kind else {
            panic!("expected a positional constructor")
        };
        assert_eq!(constructor, "P");
        assert_eq!(args.len(), 2);
        // `b` was written first in the brace form; declaration order is a, b.
        assert!(matches!(args[0].kind, ExprKind::Lit(Value::I64(2))));
        assert!(matches!(&args[1].kind, ExprKind::Call(lit, ..) if lit == "$literal:x"));
        assert!(matches!(f.body[3].kind, StmtKind::Return(_)));
    }

    #[test]
    fn limits_apply_to_flat_and_recursive_inputs() {
        assert!(returning(&format!("{}1", "-".repeat(MAX_EXPR - 1))).is_ok());
        for src in [
            "(".repeat(1000),
            "!".repeat(1000),
            "f(".repeat(1000),
            "1+".repeat(1000),
            "a".repeat(MAX_IDENT + 1),
        ] {
            assert_eq!(returning(&src).unwrap_err().code, "E1004");
        }
        let deep = format!(
            "module m; fn f() -> Bool {{ {}",
            "if true {".repeat(MAX_BLOCK)
        );
        assert_eq!(parse(&deep).unwrap_err().code, "E1004");
        let chain = format!(
            "module m; fn f()->Bool {{ {} {{}} }}",
            "if true {} else ".repeat(1024)
        );
        assert_eq!(parse(&chain).unwrap_err().code, "E1004");
        for src in [";".repeat(MAX_TOKENS + 1), " ".repeat(MAX_BYTES + 1)] {
            assert_eq!(parse(&src).unwrap_err().code, "E1004");
        }
    }
}
