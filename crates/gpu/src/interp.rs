//! An interpreter for GIR. Operations are exactly as defined in `gir.rs`:
//! arithmetic wraps, shift counts must already be in range, and a division by
//! zero or an out-of-range index is an error (the lowering is responsible for
//! guarding them). `Fault(code)` is not such an error but a result: `EvalError::Fault` is the
//! ordinary way for an invocation to end.

use crate::gir::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvalError {
    OutOfRange { index: u32, len: usize },
    DivByZero,
    ShiftCount(u32),
    TypeMismatch(String),
    OutOfFuel,
    Fault(u32),
    Malformed(String),
}

impl std::fmt::Display for EvalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for EvalError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOutput {
    pub ret: Option<Val>,
    /// For each parameter, its final value if it is `by_ref`.
    pub refs: Vec<Option<Val>>,
}

#[derive(Clone, Debug)]
struct Addr {
    frame: usize,
    var: Var,
    path: Vec<usize>,
}

#[derive(Clone, Debug)]
enum PSlot {
    Val(Val),
    Ref(Addr),
}

struct Frame {
    locals: Vec<Val>,
    params: Vec<PSlot>,
}

enum Flow {
    Next,
    Leave(u32),
    Break,
    Continue,
    Return(Option<Val>),
}

pub fn default_val(module: &Module, ty: &Ty) -> Val {
    match ty {
        Ty::Bool => Val::Bool(false),
        Ty::U32 => Val::U32(0),
        Ty::I32 => Val::I32(0),
        Ty::Array { elem, len } => Val::Array(vec![default_val(module, elem); *len as usize]),
        Ty::Struct(id) => Val::Struct(
            module.structs[*id]
                .fields
                .iter()
                .map(|(_, t)| default_val(module, t))
                .collect(),
        ),
    }
}

/// The buffers and invocation position a stage runs against. Each buffer is a vector of 32-bit
/// words (a signed element is its bit pattern).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StageState {
    pub buffers: std::collections::BTreeMap<u32, Vec<u32>>,
    pub global_x: u32,
}

struct Interp<'m> {
    module: &'m Module,
    frames: Vec<Frame>,
    fuel: u64,
    stage: StageState,
}

/// Run `func` with `args`. A `by_ref` parameter receives its argument as the
/// initial value of a caller-owned place and is reported in `RunOutput::refs`.
pub fn run(module: &Module, func: FuncId, args: Vec<Val>) -> Result<RunOutput, EvalError> {
    run_with_fuel(module, func, args, 50_000_000)
}

pub fn run_with_fuel(
    module: &Module,
    func: FuncId,
    args: Vec<Val>,
    fuel: u64,
) -> Result<RunOutput, EvalError> {
    let f = &module.functions[func];
    if f.params.len() != args.len() {
        return Err(EvalError::Malformed(format!(
            "{} expects {} arguments, got {}",
            f.name,
            f.params.len(),
            args.len()
        )));
    }
    let mut it = Interp {
        module,
        frames: vec![Frame {
            locals: args.clone(),
            params: Vec::new(),
        }],
        fuel,
        stage: StageState::default(),
    };
    let mut slots = Vec::new();
    for (i, (p, a)) in f.params.iter().zip(args).enumerate() {
        slots.push(if p.by_ref {
            PSlot::Ref(Addr {
                frame: 0,
                var: Var::Local(i),
                path: Vec::new(),
            })
        } else {
            PSlot::Val(a)
        });
    }
    let ret = it.call(func, slots)?;
    let refs = f
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| p.by_ref.then(|| it.frames[0].locals[i].clone()))
        .collect();
    Ok(RunOutput { ret, refs })
}

/// Run the stage whose root function is `func` once, for the invocation `state.global_x`,
/// against `state.buffers`. An index outside a buffer is an error.
pub fn run_stage(module: &Module, func: FuncId, state: &mut StageState) -> Result<(), EvalError> {
    let f = &module.functions[func];
    if !f.params.is_empty() || f.ret.is_some() {
        return Err(EvalError::Malformed(format!(
            "{} is not a stage root: it has parameters or a result",
            f.name
        )));
    }
    let mut it = Interp {
        module,
        frames: Vec::new(),
        fuel: 50_000_000,
        stage: std::mem::take(state),
    };
    let result = it.call(func, Vec::new());
    *state = it.stage;
    result.map(|_| ())
}

/// What a dispatch of a stage did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    /// Every invocation finished.
    Completed,
    /// At least one invocation faulted. `code` is that of the lowest-numbered one; the buffers
    /// are unspecified, as they are on a device.
    Faulted { code: u32, invocation: u32 },
}

impl Dispatch {
    pub fn faulted(self) -> bool {
        matches!(self, Dispatch::Faulted { .. })
    }
}

/// Run the stage whose root is `func` for the invocations `0..invocations`, in increasing order,
/// and report whether any of them faulted. Every invocation runs, as on a device. An error that
/// is not a `Fault` (an index outside a buffer that the lowering should have guarded, say) is
/// returned as an error: it is a defect, not a result.
pub fn run_dispatch(
    module: &Module,
    func: FuncId,
    state: &mut StageState,
    invocations: u32,
) -> Result<Dispatch, EvalError> {
    let mut first = None;
    for x in 0..invocations {
        state.global_x = x;
        match run_stage(module, func, state) {
            Ok(()) => {}
            Err(EvalError::Fault(code)) => {
                first.get_or_insert((code, x));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(match first {
        None => Dispatch::Completed,
        Some((code, invocation)) => Dispatch::Faulted { code, invocation },
    })
}

impl<'m> Interp<'m> {
    fn buffer(&self, slot: u32) -> Result<&Vec<u32>, EvalError> {
        self.stage
            .buffers
            .get(&slot)
            .ok_or_else(|| EvalError::Malformed(format!("no buffer is bound at slot {slot}")))
    }

    fn call(&mut self, func: FuncId, params: Vec<PSlot>) -> Result<Option<Val>, EvalError> {
        let module = self.module;
        let f = &module.functions[func];
        let locals = f
            .locals
            .iter()
            .map(|l| default_val(module, &l.ty))
            .collect();
        self.frames.push(Frame { locals, params });
        let idx = self.frames.len() - 1;
        let flow = self.exec(idx, &f.body)?;
        self.frames.pop();
        match flow {
            Flow::Return(v) => Ok(v),
            Flow::Next => {
                if f.ret.is_some() {
                    Err(EvalError::Malformed(format!(
                        "{} fell off the end with a result type",
                        f.name
                    )))
                } else {
                    Ok(None)
                }
            }
            _ => Err(EvalError::Malformed(format!(
                "{}: break, continue or leave escaped the function",
                f.name
            ))),
        }
    }

    fn exec(&mut self, fr: usize, body: &[Stmt]) -> Result<Flow, EvalError> {
        for s in body {
            match self.exec_stmt(fr, s)? {
                Flow::Next => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Next)
    }

    fn tick(&mut self) -> Result<(), EvalError> {
        if self.fuel == 0 {
            return Err(EvalError::OutOfFuel);
        }
        self.fuel -= 1;
        Ok(())
    }

    fn exec_stmt(&mut self, fr: usize, s: &Stmt) -> Result<Flow, EvalError> {
        self.tick()?;
        match s {
            Stmt::Assign { place, value } => {
                let v = self.eval(fr, value)?;
                let a = self.resolve(fr, place)?;
                *self.slot_mut(&a)? = v;
                Ok(Flow::Next)
            }
            Stmt::If { cond, then, els } => {
                let c = self.eval_bool(fr, cond)?;
                self.exec(fr, if c { then } else { els })
            }
            Stmt::Loop { body } => loop {
                self.tick()?;
                match self.exec(fr, body)? {
                    Flow::Next | Flow::Continue => {}
                    Flow::Break => return Ok(Flow::Next),
                    other => return Ok(other),
                }
            },
            Stmt::Block { body } => Ok(match self.exec(fr, body)? {
                Flow::Leave(0) => Flow::Next,
                Flow::Leave(n) => Flow::Leave(n - 1),
                other => other,
            }),
            Stmt::Leave(d) => Ok(Flow::Leave(*d)),
            Stmt::Break => Ok(Flow::Break),
            Stmt::Continue => Ok(Flow::Continue),
            Stmt::Return(e) => {
                let v = match e {
                    Some(e) => Some(self.eval(fr, e)?),
                    None => None,
                };
                Ok(Flow::Return(v))
            }
            Stmt::Call { func, args } => {
                self.eval_call(fr, *func, args)?;
                Ok(Flow::Next)
            }
            Stmt::Fault(c) => Err(EvalError::Fault(*c)),
            Stmt::BufStore {
                slot,
                elem,
                index,
                value,
            } => {
                let index = self.eval(fr, index)?;
                let value = self.eval(fr, value)?;
                let Val::U32(i) = index else {
                    return Err(EvalError::TypeMismatch(format!("buffer index {index:?}")));
                };
                let word = match (elem, value) {
                    (Ty::U32, Val::U32(w)) => w,
                    (Ty::I32, Val::I32(w)) => w as u32,
                    (elem, value) => {
                        return Err(EvalError::TypeMismatch(format!(
                            "store {value:?} as {elem}"
                        )));
                    }
                };
                let words = self.stage.buffers.get_mut(slot).ok_or_else(|| {
                    EvalError::Malformed(format!("no buffer is bound at slot {slot}"))
                })?;
                let len = words.len();
                *words
                    .get_mut(i as usize)
                    .ok_or(EvalError::OutOfRange { index: i, len })? = word;
                Ok(Flow::Next)
            }
        }
    }

    fn eval_call(
        &mut self,
        fr: usize,
        func: FuncId,
        args: &[Arg],
    ) -> Result<Option<Val>, EvalError> {
        let module = self.module;
        let f = &module.functions[func];
        if f.params.len() != args.len() {
            return Err(EvalError::Malformed(format!(
                "arity mismatch calling {}",
                f.name
            )));
        }
        let mut slots = Vec::new();
        for (p, a) in f.params.iter().zip(args) {
            slots.push(match (p.by_ref, a) {
                (false, Arg::Value(e)) => PSlot::Val(self.eval(fr, e)?),
                (true, Arg::Ref(pl)) => PSlot::Ref(self.resolve(fr, pl)?),
                _ => {
                    return Err(EvalError::Malformed(format!(
                        "argument kind mismatch for parameter {} of {}",
                        p.name, f.name
                    )));
                }
            });
        }
        self.call(func, slots)
    }

    fn resolve(&mut self, fr: usize, place: &Place) -> Result<Addr, EvalError> {
        let mut steps = Vec::new();
        for s in &place.path {
            steps.push(match s {
                Step::Field(i) => *i,
                Step::Index(e) => match self.eval(fr, e)? {
                    Val::U32(i) => i as usize,
                    Val::I32(i) => i as u32 as usize,
                    other => return Err(EvalError::TypeMismatch(format!("index {other:?}"))),
                },
            });
        }
        let mut addr = match place.var {
            Var::Local(i) => Addr {
                frame: fr,
                var: Var::Local(i),
                path: Vec::new(),
            },
            Var::Param(i) => match &self.frames[fr].params[i] {
                PSlot::Ref(a) => a.clone(),
                PSlot::Val(_) => Addr {
                    frame: fr,
                    var: Var::Param(i),
                    path: Vec::new(),
                },
            },
        };
        addr.path.extend(steps);
        Ok(addr)
    }

    fn slot_mut(&mut self, a: &Addr) -> Result<&mut Val, EvalError> {
        let frame = &mut self.frames[a.frame];
        let mut cur: &mut Val = match a.var {
            Var::Local(i) => &mut frame.locals[i],
            Var::Param(i) => match &mut frame.params[i] {
                PSlot::Val(v) => v,
                PSlot::Ref(_) => return Err(EvalError::Malformed("unresolved reference".into())),
            },
        };
        for &i in &a.path {
            cur = match cur {
                Val::Array(v) => {
                    let len = v.len();
                    v.get_mut(i).ok_or(EvalError::OutOfRange {
                        index: i as u32,
                        len,
                    })?
                }
                Val::Struct(v) => {
                    let len = v.len();
                    v.get_mut(i).ok_or(EvalError::OutOfRange {
                        index: i as u32,
                        len,
                    })?
                }
                other => {
                    return Err(EvalError::TypeMismatch(format!(
                        "projection into {other:?}"
                    )));
                }
            };
        }
        Ok(cur)
    }

    fn read(&mut self, fr: usize, place: &Place) -> Result<Val, EvalError> {
        let a = self.resolve(fr, place)?;
        Ok(self.slot_mut(&a)?.clone())
    }

    fn eval_bool(&mut self, fr: usize, e: &Expr) -> Result<bool, EvalError> {
        match self.eval(fr, e)? {
            Val::Bool(b) => Ok(b),
            other => Err(EvalError::TypeMismatch(format!("condition {other:?}"))),
        }
    }

    fn eval(&mut self, fr: usize, e: &Expr) -> Result<Val, EvalError> {
        match e {
            Expr::ConstBool(b) => Ok(Val::Bool(*b)),
            Expr::ConstU32(w) => Ok(Val::U32(*w)),
            Expr::ConstI32(w) => Ok(Val::I32(*w)),
            Expr::Read(p) => self.read(fr, p),
            Expr::Unary(op, a) => {
                let a = self.eval(fr, a)?;
                unary(*op, a)
            }
            Expr::Binary(op, a, b) => {
                let a = self.eval(fr, a)?;
                let b = self.eval(fr, b)?;
                binary(*op, a, b)
            }
            Expr::Cast { to, value } => {
                let v = self.eval(fr, value)?;
                cast(to, v)
            }
            Expr::MakeStruct { fields, .. } => Ok(Val::Struct(
                fields
                    .iter()
                    .map(|f| self.eval(fr, f))
                    .collect::<Result<_, _>>()?,
            )),
            Expr::MakeArray { items, .. } => Ok(Val::Array(
                items
                    .iter()
                    .map(|f| self.eval(fr, f))
                    .collect::<Result<_, _>>()?,
            )),
            Expr::ArrayRepeat { len, value, .. } => {
                let v = self.eval(fr, value)?;
                Ok(Val::Array(vec![v; *len as usize]))
            }
            Expr::Call { func, args } => self
                .eval_call(fr, *func, args)?
                .ok_or_else(|| EvalError::Malformed("call without result used as value".into())),
            Expr::Select { cond, a, b } => {
                let c = self.eval_bool(fr, cond)?;
                let a = self.eval(fr, a)?;
                let b = self.eval(fr, b)?;
                Ok(if c { a } else { b })
            }
            Expr::GlobalX => Ok(Val::U32(self.stage.global_x)),
            Expr::BufLen { slot } => Ok(Val::U32(self.buffer(*slot)?.len() as u32)),
            Expr::BufLoad { slot, elem, index } => {
                let index = self.eval(fr, index)?;
                let Val::U32(i) = index else {
                    return Err(EvalError::TypeMismatch(format!("buffer index {index:?}")));
                };
                let words = self.buffer(*slot)?;
                let w = *words.get(i as usize).ok_or(EvalError::OutOfRange {
                    index: i,
                    len: words.len(),
                })?;
                match elem {
                    Ty::U32 => Ok(Val::U32(w)),
                    Ty::I32 => Ok(Val::I32(w as i32)),
                    other => Err(EvalError::TypeMismatch(format!(
                        "buffer element type {other}"
                    ))),
                }
            }
        }
    }
}

fn unary(op: UnOp, a: Val) -> Result<Val, EvalError> {
    Ok(match (op, a) {
        (UnOp::Neg, Val::U32(x)) => Val::U32(x.wrapping_neg()),
        (UnOp::Neg, Val::I32(x)) => Val::I32(x.wrapping_neg()),
        (UnOp::Not, Val::Bool(x)) => Val::Bool(!x),
        (UnOp::BitNot, Val::U32(x)) => Val::U32(!x),
        (UnOp::BitNot, Val::I32(x)) => Val::I32(!x),
        (op, a) => return Err(EvalError::TypeMismatch(format!("{op:?} {a:?}"))),
    })
}

fn word(v: &Val) -> Option<u32> {
    match v {
        Val::U32(x) => Some(*x),
        Val::I32(x) => Some(*x as u32),
        _ => None,
    }
}

pub(crate) fn binary(op: BinOp, a: Val, b: Val) -> Result<Val, EvalError> {
    use BinOp::*;
    if let (Val::Bool(x), Val::Bool(y)) = (&a, &b) {
        return Ok(Val::Bool(match op {
            LAnd => *x && *y,
            LOr => *x || *y,
            Eq => x == y,
            Ne => x != y,
            _ => return Err(EvalError::TypeMismatch(format!("{op:?} on bools"))),
        }));
    }
    if matches!(op, Shl | Shr) {
        let count = word(&b).ok_or_else(|| EvalError::TypeMismatch("shift count".into()))?;
        if count > 31 {
            return Err(EvalError::ShiftCount(count));
        }
        return Ok(match (op, a) {
            (Shl, Val::U32(x)) => Val::U32(x << count),
            (Shl, Val::I32(x)) => Val::I32(x << count),
            (Shr, Val::U32(x)) => Val::U32(x >> count),
            (Shr, Val::I32(x)) => Val::I32(x >> count),
            (op, a) => return Err(EvalError::TypeMismatch(format!("{op:?} {a:?}"))),
        });
    }
    match (a, b) {
        (Val::U32(x), Val::U32(y)) => Ok(match op {
            Add => Val::U32(x.wrapping_add(y)),
            Sub => Val::U32(x.wrapping_sub(y)),
            Mul => Val::U32(x.wrapping_mul(y)),
            DivNonZero => Val::U32(x.checked_div(y).ok_or(EvalError::DivByZero)?),
            RemNonZero => Val::U32(x.checked_rem(y).ok_or(EvalError::DivByZero)?),
            And => Val::U32(x & y),
            Or => Val::U32(x | y),
            Xor => Val::U32(x ^ y),
            Eq => Val::Bool(x == y),
            Ne => Val::Bool(x != y),
            Lt => Val::Bool(x < y),
            Le => Val::Bool(x <= y),
            Gt => Val::Bool(x > y),
            Ge => Val::Bool(x >= y),
            op => return Err(EvalError::TypeMismatch(format!("{op:?} on u32"))),
        }),
        (Val::I32(x), Val::I32(y)) => Ok(match op {
            Add => Val::I32(x.wrapping_add(y)),
            Sub => Val::I32(x.wrapping_sub(y)),
            Mul => Val::I32(x.wrapping_mul(y)),
            DivNonZero => {
                if y == 0 {
                    return Err(EvalError::DivByZero);
                }
                Val::I32(x.wrapping_div(y))
            }
            RemNonZero => {
                if y == 0 {
                    return Err(EvalError::DivByZero);
                }
                Val::I32(x.wrapping_rem(y))
            }
            And => Val::I32(x & y),
            Or => Val::I32(x | y),
            Xor => Val::I32(x ^ y),
            Eq => Val::Bool(x == y),
            Ne => Val::Bool(x != y),
            Lt => Val::Bool(x < y),
            Le => Val::Bool(x <= y),
            Gt => Val::Bool(x > y),
            Ge => Val::Bool(x >= y),
            op => return Err(EvalError::TypeMismatch(format!("{op:?} on i32"))),
        }),
        (a, b) => Err(EvalError::TypeMismatch(format!("{op:?} {a:?} {b:?}"))),
    }
}

fn cast(to: &Ty, v: Val) -> Result<Val, EvalError> {
    Ok(match (to, v) {
        (Ty::U32, Val::U32(x)) => Val::U32(x),
        (Ty::U32, Val::I32(x)) => Val::U32(x as u32),
        (Ty::U32, Val::Bool(b)) => Val::U32(b as u32),
        (Ty::I32, Val::I32(x)) => Val::I32(x),
        (Ty::I32, Val::U32(x)) => Val::I32(x as i32),
        (Ty::I32, Val::Bool(b)) => Val::I32(b as i32),
        (to, v) => return Err(EvalError::TypeMismatch(format!("cast {v:?} to {to}"))),
    })
}

/// A running activation of one function whose statements are fed in by the
/// caller. Used to execute block graphs one block at a time.
pub struct Session<'m> {
    it: Interp<'m>,
}

impl<'m> Session<'m> {
    /// Arguments of `by_ref` parameters are placed in caller-owned storage.
    pub fn new(module: &'m Module, func: FuncId, args: Vec<Val>) -> Session<'m> {
        let f = &module.functions[func];
        let mut slots = Vec::new();
        for (i, (p, a)) in f.params.iter().zip(args.iter()).enumerate() {
            slots.push(if p.by_ref {
                PSlot::Ref(Addr {
                    frame: 0,
                    var: Var::Local(i),
                    path: Vec::new(),
                })
            } else {
                PSlot::Val(a.clone())
            });
        }
        let locals = f
            .locals
            .iter()
            .map(|l| default_val(module, &l.ty))
            .collect();
        Session {
            it: Interp {
                module,
                frames: vec![
                    Frame {
                        locals: args,
                        params: Vec::new(),
                    },
                    Frame {
                        locals,
                        params: slots,
                    },
                ],
                fuel: 10_000_000,
                stage: StageState::default(),
            },
        }
    }

    /// Run straight-line statements (no exits).
    pub fn exec(&mut self, stmts: &[Stmt]) -> Result<(), EvalError> {
        match self.it.exec(1, stmts)? {
            Flow::Next => Ok(()),
            _ => Err(EvalError::Malformed("exit in a straight-line block".into())),
        }
    }

    pub fn eval(&mut self, e: &Expr) -> Result<Val, EvalError> {
        self.it.tick()?;
        self.it.eval(1, e)
    }
}
