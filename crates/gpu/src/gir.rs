//! GIR: a small structured description of shader code.
//!
//! There is no jump and no pointer type. Control flow is `If`, `Loop`,
//! `Block` (a breakable block), `Leave`, `Break`, `Continue` and `Return`.
//! Every operation is total; a fault is the explicit statement `Fault(code)`, which ends the
//! whole invocation (every function on the call stack) with that code.

use std::fmt;

/// Index into `Module::structs`.
pub type StructId = usize;
/// Index into `Module::functions`.
pub type FuncId = usize;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ty {
    Bool,
    U32,
    I32,
    Array { elem: Box<Ty>, len: u32 },
    Struct(StructId),
}

impl Ty {
    pub fn array(elem: Ty, len: u32) -> Ty {
        Ty::Array {
            elem: Box::new(elem),
            len,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub ty: Ty,
    /// A reference to a caller's local place. Callers pass a `Place`.
    pub by_ref: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalDecl {
    pub name: String,
    pub ty: Ty,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Option<Ty>,
    pub locals: Vec<LocalDecl>,
    pub body: Vec<Stmt>,
}

/// The root of a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Var {
    Local(usize),
    Param(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Field(usize),
    Index(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub var: Var,
    pub path: Vec<Step>,
}

impl Place {
    pub fn local(i: usize) -> Place {
        Place {
            var: Var::Local(i),
            path: Vec::new(),
        }
    }

    pub fn param(i: usize) -> Place {
        Place {
            var: Var::Param(i),
            path: Vec::new(),
        }
    }

    pub fn field(mut self, i: usize) -> Place {
        self.path.push(Step::Field(i));
        self
    }

    pub fn index(mut self, e: Expr) -> Place {
        self.path.push(Step::Index(Box::new(e)));
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnOp {
    /// Wrapping negation of a 32-bit word.
    Neg,
    /// Boolean negation.
    Not,
    /// Bitwise complement.
    BitNot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BinOp {
    // wrapping arithmetic
    Add,
    Sub,
    Mul,
    // the divisor must be non-zero; the lowering guards it
    DivNonZero,
    RemNonZero,
    And,
    Or,
    Xor,
    /// Shift count must already be in 0..=31.
    Shl,
    /// Shift count must already be in 0..=31. Arithmetic for `I32`.
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// Boolean conjunction without short-circuit.
    LAnd,
    /// Boolean disjunction without short-circuit.
    LOr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arg {
    Value(Expr),
    /// The caller's place, for a `by_ref` parameter.
    Ref(Place),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    ConstBool(bool),
    ConstU32(u32),
    ConstI32(i32),
    Read(Place),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// Reinterpretation between `U32` and `I32`, or `Bool` to a word (0 or 1).
    Cast {
        to: Ty,
        value: Box<Expr>,
    },
    MakeStruct {
        id: StructId,
        fields: Vec<Expr>,
    },
    MakeArray {
        elem: Ty,
        items: Vec<Expr>,
    },
    ArrayRepeat {
        elem: Ty,
        len: u32,
        value: Box<Expr>,
    },
    Call {
        func: FuncId,
        args: Vec<Arg>,
    },
    /// Both arms are evaluated.
    Select {
        cond: Box<Expr>,
        a: Box<Expr>,
        b: Box<Expr>,
    },
    /// The x position of this invocation in the dispatch space (stage modules only).
    GlobalX,
    /// The number of elements of the buffer bound at `slot` (stage modules only).
    BufLen {
        slot: u32,
    },
    /// The element of the buffer bound at `slot` (stage modules only). `elem` is `U32`
    /// or `I32`.
    BufLoad {
        slot: u32,
        elem: Ty,
        index: Box<Expr>,
    },
}

impl Expr {
    pub fn read(p: Place) -> Expr {
        Expr::Read(p)
    }

    pub fn bin(op: BinOp, a: Expr, b: Expr) -> Expr {
        Expr::Binary(op, Box::new(a), Box::new(b))
    }

    pub fn un(op: UnOp, a: Expr) -> Expr {
        Expr::Unary(op, Box::new(a))
    }

    pub fn select(c: Expr, a: Expr, b: Expr) -> Expr {
        Expr::Select {
            cond: Box::new(c),
            a: Box::new(a),
            b: Box::new(b),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stmt {
    Assign {
        place: Place,
        value: Expr,
    },
    If {
        cond: Expr,
        then: Vec<Stmt>,
        els: Vec<Stmt>,
    },
    Loop {
        body: Vec<Stmt>,
    },
    /// A breakable block. `Leave(0)` inside it leaves the block.
    Block {
        body: Vec<Stmt>,
    },
    /// Leave the enclosing `Block` that is `depth` blocks out. Only blocks are
    /// counted. May pass through loops.
    Leave(u32),
    /// Leave the innermost enclosing loop.
    Break,
    /// Go to the next iteration of the innermost enclosing loop.
    Continue,
    Return(Option<Expr>),
    /// A call whose result is unused.
    Call {
        func: FuncId,
        args: Vec<Arg>,
    },
    /// Ends the invocation with this code, whatever the call depth. The meaning is an abort:
    /// nothing after it runs. A target without exceptions turns it into a flag and early
    /// returns (see `Module::may_fault` and the printer). The codes are `FaultKind::code`.
    Fault(u32),
    /// Update one element of the buffer bound at `slot` (stage modules only).
    BufStore {
        slot: u32,
        elem: Ty,
        index: Expr,
        value: Expr,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComputeEntry {
    /// The kernel function, with its buffer interface checked by lowering.
    pub(crate) kernel: FuncId,
}

/// How a stage uses a buffer. WGSL has no write-only storage, so a buffer that is written is
/// `ReadWrite`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Access {
    Read,
    ReadWrite,
}

/// One buffer a stage binds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub slot: u32,
    /// `U32` or `I32`.
    pub elem: Ty,
    pub access: Access,
}

/// The buffers a stage binds, in increasing slot order, one binding per slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub buffers: Vec<Binding>,
    /// True if a fault is reachable from the stage root. The shader then has one more binding,
    /// `@group(1) @binding(0)`, a storage buffer of one `atomic<u32>` that receives the code of
    /// a fault. No invocation writing it means no invocation faulted. False means the shader has
    /// no such binding (and no fault variable).
    pub status: bool,
}

/// The kinds of fault reported by GPU code.
///
/// The normalized body names no number: an operation with `Overflow::Checked`, a division,
/// a `CheckIndex` statement and an `assert` failure (`FailReason::Assert`) each imply one. The
/// numbers are the `Panic(code)` values of the Fe language: `0x11` in the documentation of
/// `hir::analysis::semantic::Overflow::Checked`, `0x12` in that of `BinaryOp`, `0x01` in that of
/// `FailReason::Assert`, and `0x32` for an index out of bounds as the Sonatina lowering emits it
/// (`crates/codegen/src/sonatina/lower_runtime.rs`, `PANIC_INDEX_OUT_OF_BOUNDS`). That file
/// keeps its constants private, and this crate does not depend on it, so they are repeated here.
/// A message of an `assert` has no number: a failing `assert` with a message gets the code of
/// one without. Executed `Unreachable` terminators use a separate GPU status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FaultKind {
    AssertFailed,
    Unreachable,
    Overflow,
    DivisionByZero,
    IndexOutOfBounds,
}

impl FaultKind {
    pub const ALL: [FaultKind; 5] = [
        FaultKind::AssertFailed,
        FaultKind::Unreachable,
        FaultKind::Overflow,
        FaultKind::DivisionByZero,
        FaultKind::IndexOutOfBounds,
    ];

    /// The code a shader reports. Never zero: zero in the status word means no fault.
    pub const fn code(self) -> u32 {
        match self {
            FaultKind::AssertFailed => 0x01,
            FaultKind::Unreachable => 0x02,
            FaultKind::Overflow => 0x11,
            FaultKind::DivisionByZero => 0x12,
            FaultKind::IndexOutOfBounds => 0x32,
        }
    }

    pub fn from_code(code: u32) -> Option<FaultKind> {
        FaultKind::ALL.into_iter().find(|k| k.code() == code)
    }
}

/// A compute stage: the root function runs once per invocation, with no arguments and no
/// result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub root: FuncId,
    pub manifest: Manifest,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Module {
    pub structs: Vec<StructDef>,
    pub functions: Vec<Function>,
    /// Struct layouts reserved for function-local enum storage.
    pub enum_structs: std::collections::HashSet<StructId>,
    pub entry: Option<ComputeEntry>,
    /// Set for a compute stage written as an entry with buffer abilities.
    pub stage: Option<Stage>,
}

impl Module {
    pub(crate) fn contains_enum(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Array { elem, .. } => self.contains_enum(elem),
            Ty::Struct(id) => {
                self.enum_structs.contains(id)
                    || self.structs[*id]
                        .fields
                        .iter()
                        .any(|(_, field)| self.contains_enum(field))
            }
            _ => false,
        }
    }

    pub fn add_struct(&mut self, name: &str, fields: Vec<(String, Ty)>) -> StructId {
        self.structs.push(StructDef {
            name: name.to_string(),
            fields,
        });
        self.structs.len() - 1
    }

    pub fn add_function(&mut self, f: Function) -> FuncId {
        self.functions.push(f);
        self.functions.len() - 1
    }

    /// Number of statements, counting nested ones, plus one per `If`/`Loop`/`Block`.
    pub fn statement_count(&self) -> usize {
        fn count(body: &[Stmt]) -> usize {
            body.iter()
                .map(|s| {
                    1 + match s {
                        Stmt::If { then, els, .. } => count(then) + count(els),
                        Stmt::Loop { body } | Stmt::Block { body } => count(body),
                        _ => 0,
                    }
                })
                .sum()
        }
        self.functions.iter().map(|f| count(&f.body)).sum()
    }

    /// True if some function contains a `Fault` statement.
    pub fn has_fault(&self) -> bool {
        fn any(body: &[Stmt]) -> bool {
            body.iter().any(|s| match s {
                Stmt::Fault(_) => true,
                Stmt::If { then, els, .. } => any(then) || any(els),
                Stmt::Loop { body } | Stmt::Block { body } => any(body),
                _ => false,
            })
        }
        self.functions.iter().any(|f| any(&f.body))
    }

    /// For each function, whether a fault is reachable from it: it contains a `Fault`, or it
    /// calls a function that can fault. Calls are searched in every expression and statement.
    pub fn may_fault(&self) -> Vec<bool> {
        fn scan(body: &[Stmt], direct: &mut bool, calls: &mut Vec<FuncId>) {
            for s in body {
                match s {
                    Stmt::Fault(_) => *direct = true,
                    Stmt::Call { func, .. } => calls.push(*func),
                    _ => {}
                }
                s.each_expr(&mut |e| {
                    visit_expr(e, &mut |x| {
                        if let Expr::Call { func, .. } = x {
                            calls.push(*func);
                        }
                    })
                });
                match s {
                    Stmt::If { then, els, .. } => {
                        scan(then, direct, calls);
                        scan(els, direct, calls);
                    }
                    Stmt::Loop { body } | Stmt::Block { body } => scan(body, direct, calls),
                    _ => {}
                }
            }
        }
        let n = self.functions.len();
        let mut may = vec![false; n];
        let mut calls: Vec<Vec<FuncId>> = vec![Vec::new(); n];
        for (i, f) in self.functions.iter().enumerate() {
            scan(&f.body, &mut may[i], &mut calls[i]);
        }
        loop {
            let mut changed = false;
            for i in 0..n {
                if !may[i] && calls[i].iter().any(|&c| may[c]) {
                    may[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        may
    }

    pub fn max_params(&self) -> usize {
        self.functions
            .iter()
            .map(|f| f.params.len())
            .max()
            .unwrap_or(0)
    }
}

/// A runtime value, used by the interpreter and by tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Val {
    Bool(bool),
    U32(u32),
    I32(i32),
    Array(Vec<Val>),
    Struct(Vec<Val>),
}

impl Val {
    /// Flatten to a list of words (booleans as 0 or 1; signed words as their bit pattern).
    pub fn words(&self, out: &mut Vec<u32>) {
        match self {
            Val::Bool(b) => out.push(*b as u32),
            Val::U32(w) => out.push(*w),
            Val::I32(w) => out.push(*w as u32),
            Val::Array(v) | Val::Struct(v) => v.iter().for_each(|x| x.words(out)),
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Bool => write!(f, "bool"),
            Ty::U32 => write!(f, "u32"),
            Ty::I32 => write!(f, "i32"),
            Ty::Array { elem, len } => write!(f, "[{elem}; {len}]"),
            Ty::Struct(id) => write!(f, "struct#{id}"),
        }
    }
}

impl Module {
    /// The type of the value stored at `p` in `f`.
    pub fn place_ty(&self, f: &Function, p: &Place) -> Ty {
        let mut ty = match p.var {
            Var::Local(i) => f.locals[i].ty.clone(),
            Var::Param(i) => f.params[i].ty.clone(),
        };
        for s in &p.path {
            ty = match (s, ty) {
                (Step::Field(i), Ty::Struct(id)) => self.structs[id].fields[*i].1.clone(),
                (Step::Index(_), Ty::Array { elem, .. }) => *elem,
                (s, t) => panic!("ill-typed place step {s:?} on {t}"),
            };
        }
        ty
    }

    /// The type of `e` in `f`.
    pub fn expr_ty(&self, f: &Function, e: &Expr) -> Ty {
        match e {
            Expr::ConstBool(_) => Ty::Bool,
            Expr::ConstU32(_) => Ty::U32,
            Expr::ConstI32(_) => Ty::I32,
            Expr::Read(p) => self.place_ty(f, p),
            Expr::Unary(_, a) => self.expr_ty(f, a),
            Expr::Binary(op, a, _) => match op {
                BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::LAnd
                | BinOp::LOr => Ty::Bool,
                _ => self.expr_ty(f, a),
            },
            Expr::Cast { to, .. } => to.clone(),
            Expr::MakeStruct { id, .. } => Ty::Struct(*id),
            Expr::MakeArray { elem, items } => Ty::array(elem.clone(), items.len() as u32),
            Expr::ArrayRepeat { elem, len, .. } => Ty::array(elem.clone(), *len),
            Expr::Call { func, .. } => self.functions[*func]
                .ret
                .clone()
                .expect("call used as a value has a result type"),
            Expr::Select { a, .. } => self.expr_ty(f, a),
            Expr::GlobalX | Expr::BufLen { .. } => Ty::U32,
            Expr::BufLoad { elem, .. } => elem.clone(),
        }
    }
}

/// Call `f` on `e` and on every expression inside it, including the index expressions of
/// places and the arguments of calls.
pub fn visit_expr(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    let place = |p: &Place, f: &mut dyn FnMut(&Expr)| {
        for s in &p.path {
            if let Step::Index(i) = s {
                visit_expr(i, f);
            }
        }
    };
    match e {
        Expr::Read(p) => place(p, f),
        Expr::Unary(_, a) => visit_expr(a, f),
        Expr::Binary(_, a, b) => {
            visit_expr(a, f);
            visit_expr(b, f);
        }
        Expr::Cast { value, .. } | Expr::ArrayRepeat { value, .. } => visit_expr(value, f),
        Expr::MakeStruct { fields, .. } => fields.iter().for_each(|x| visit_expr(x, f)),
        Expr::MakeArray { items, .. } => items.iter().for_each(|x| visit_expr(x, f)),
        Expr::Call { args, .. } => {
            for a in args {
                match a {
                    Arg::Value(x) => visit_expr(x, f),
                    Arg::Ref(p) => place(p, f),
                }
            }
        }
        Expr::Select { cond, a, b } => {
            visit_expr(cond, f);
            visit_expr(a, f);
            visit_expr(b, f);
        }
        Expr::BufLoad { index, .. } => visit_expr(index, f),
        Expr::ConstBool(_)
        | Expr::ConstU32(_)
        | Expr::ConstI32(_)
        | Expr::GlobalX
        | Expr::BufLen { .. } => {}
    }
}

impl Stmt {
    /// Call `f` on each expression that this statement evaluates itself: the value and the
    /// place indices of an assignment, a condition, a returned value, call arguments, and the
    /// operands of a buffer store. Statements nested in `If`, `Loop` and `Block` are not visited.
    pub fn each_expr(&self, f: &mut dyn FnMut(&Expr)) {
        let steps = |p: &Place, f: &mut dyn FnMut(&Expr)| {
            for s in &p.path {
                if let Step::Index(i) = s {
                    f(i);
                }
            }
        };
        match self {
            Stmt::Assign { place, value } => {
                steps(place, f);
                f(value);
            }
            Stmt::If { cond, .. } => f(cond),
            Stmt::Return(Some(e)) => f(e),
            Stmt::Call { args, .. } => {
                for a in args {
                    match a {
                        Arg::Value(x) => f(x),
                        Arg::Ref(p) => steps(p, f),
                    }
                }
            }
            Stmt::BufStore { index, value, .. } => {
                f(index);
                f(value);
            }
            _ => {}
        }
    }
}
