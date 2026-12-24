#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Witness {
    pub args: Vec<Value>,
    pub result: Option<Value>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
    pub pos: Pos,
    pub context: String,
    pub witness: Option<Witness>,
    pub probe: Option<(String, Vec<Value>)>,
    /// Optional machine-readable next step. It is kept separate from
    /// `message` so existing callers that only display code/message still work.
    pub hint: Option<String>,
}
pub type DResult<T> = Result<T, Error>;
impl Error {
    pub fn new(code: &'static str, pos: Pos, message: impl Into<String>) -> Self {
        Self {
            code,
            pos,
            message: message.into(),
            context: String::new(),
            witness: None,
            probe: None,
            hint: None,
        }
    }
    pub fn at(mut self, name: impl Into<String>) -> Self {
        if self.context.is_empty() {
            self.context = name.into();
        }
        self
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        if self.hint.is_none() {
            self.hint = Some(hint.into());
        }
        self
    }
    pub fn with_witness(mut self, args: Vec<Value>, result: Option<Value>) -> Self {
        self.witness = Some(Witness { args, result });
        self
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    I64,
    Bool,
    F32x4,
    Pair,
    Data(u32),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Value {
    I64(i64),
    Bool(bool),
    F32x4([u32; 4]),
    Pair(i64, i64),
    Data(u32, u32),
}
impl Value {
    pub fn json(&self) -> String {
        match self {
            Self::Data(t, i) => crate::data::json(*t, *i),
            Self::I64(x) => x.to_string(),
            Self::Bool(x) => x.to_string(),
            Self::F32x4(v) => format!("{:?}", v.map(f32::from_bits)),
            Self::Pair(a, b) => format!("{{\"first\":{a},\"second\":{b}}}"),
        }
    }
    pub fn ty(self) -> Ty {
        match self {
            Self::Data(t, _) => Ty::Data(t),
            Self::I64(_) => Ty::I64,
            Self::Bool(_) => Ty::Bool,
            Self::F32x4(_) => Ty::F32x4,
            Self::Pair(..) => Ty::Pair,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sig {
    pub params: Vec<Ty>,
    pub ret: Ty,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub functions: Vec<Function>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    pub pos: Pos,
    pub params: Vec<(String, Ty)>,
    pub ret: Ty,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub body: Vec<Stmt>,
}
impl Function {
    pub fn sig(&self) -> Sig {
        Sig {
            params: self.params.iter().map(|p| p.1).collect(),
            ret: self.ret,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub pos: Pos,
    pub kind: ExprKind,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    Lit(Value),
    Var(String),
    Call(String, Vec<Expr>),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stmt {
    pub pos: Pos,
    pub kind: StmtKind,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StmtKind {
    Let(String, bool, Expr),
    Assign(String, Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    Break,
    Assert(Expr),
    Return(Expr),
}
