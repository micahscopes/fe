//! Lowering from Fe's normalized semantic body to GIR.
//!
//! The input is the same normalized semantic body that the runtime lowering
//! of the EVM pipeline consumes. The caller names the root function; every
//! function it calls becomes one GIR function per semantic instance.
//!
//! What the normalized body looks like for this subset:
//!
//! * The body is in static single assignment form. A value is defined by one
//!   statement, an entry input or a block parameter; a jump passes arguments
//!   to the parameters of its target block. Each value becomes a GIR local
//!   assigned where it is defined; the arguments of a jump become assignments
//!   to the parameter locals on that edge.
//! * A variable that is `mut`, or whose address is taken, is a root: storage
//!   addressed by places. A root becomes a GIR local (or the GIR parameter,
//!   for an owned parameter that is `mut`). `Store` writes a place and `Load`
//!   reads one.
//! * A `mut` or `ref` access is a value that names a place. It has no GIR
//!   representation of its own: the place it reaches is resolved statically
//!   (`NormalizedBody::carrier_target`) wherever it is used. A `mut`
//!   parameter is an access parameter, passed by reference. A view of a place
//!   is read as the place.
//! * Operators on primitives are built-in operations that carry their
//!   overflow behaviour. The only callees the lowering takes for operations are the numeric
//!   externs of the core library (`__add_u32`, ...), as the front end resolves them; every
//!   other callee, a method of a core operator trait included, is lowered as a call.
//! * What can fault becomes a test and `Stmt::Fault(code)` (`FaultKind` has the codes): an
//!   operation with `Overflow::Checked`, a division or remainder by zero (in both overflow
//!   modes), a signed `MIN / -1` in checked mode, a `CheckIndex` statement, an access of a
//!   stage buffer at or past its length, and a `Fail` terminator. The only test left out is that
//!   of an index into a fixed array that is a compile-time constant below its length. How a
//!   fault propagates is the printer's business: GIR has the abort of the invocation.

use std::collections::{BTreeMap, HashMap, HashSet};

use hir::analysis::{
    diagnostics::SpannedHirAnalysisDb,
    semantic::{
        BinaryOp as SBinaryOp, EvalOutcome, NDataPath, NDataProjection, NExpr, NIndex, NOperand,
        NPlace, NPlaceBase, NRootId, NRootKind, NStatementKind, NSuccessor, NTerminatorKind,
        FailReason, NValueDefinition, NValueId, NormalizedBody, Overflow, SConst, SemConstId, SemConstScalar,
        SemConstValue, SemanticInstance, SemanticInstanceKey, UnaryOp as SUnaryOp, CarrierBase,
        check_semantic_accesses, eval_const_ref, normalize_runtime_semantic_body,
        root_semantic_instance_key,
    },
    ty::{
        corelib::{
            NumericExternIntrinsic, RuntimeBuiltinFuncKind, concrete_usize, core_numeric_const_intrinsic,
            resolve_std_trait, runtime_builtin_func_kind,
        },
        ty_check::{BodyOwner, EffectParamSite, LocalBinding},
        ty_def::{CapabilityKind, PrimTy, TyBase, TyData, TyId},
    },
};
use hir::hir_def::attr::ArithmeticMode;
use hir::hir_def::{ArithBinOp, CompBinOp, Func};
use hir::semantic::EffectEnvView;
use num_traits::ToPrimitive;

use crate::gir::*;
use crate::structure::{Cfg, CfgBlock, Term, structure};

/// A reason a function could not be lowered, naming the function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LowerDiag {
    pub function: String,
    pub message: String,
}

impl std::fmt::Display for LowerDiag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "in function `{}`: {}", self.function, self.message)
    }
}

impl std::error::Error for LowerDiag {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LowerStats {
    /// Flag-based exits introduced while structuring (summed over functions).
    pub flag_exits: usize,
}

pub struct Lowered {
    pub module: Module,
    /// Index of the root function in `module.functions`.
    pub root: FuncId,
    pub stats: LowerStats,
    /// The buffers the root binds, when it is a compute stage: an entry whose `uses` clause
    /// names `Invocation`, `ReadBuffer` or `WriteBuffer`. The same value is `module.stage`'s.
    pub manifest: Option<Manifest>,
}

/// Options that change the shape of the output but not its meaning.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Fold single-use temporaries into the expression that reads them.
    pub forward_temps: bool,
    /// Remove no-op exits, empty blocks and dead assignments.
    pub simplify: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            forward_temps: true,
            simplify: true,
        }
    }
}

pub fn lower_function<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
) -> Result<Lowered, LowerDiag> {
    lower_function_with(db, func, Options::default())
}

/// The element types a stage buffer can hold. WGSL has no host-shareable `bool`.
fn buffer_elem_ty<'db>(db: &'db dyn SpannedHirAnalysisDb, ty: TyId<'db>) -> Result<Ty, String> {
    match ty.base_ty(db).data(db) {
        TyData::TyBase(TyBase::Prim(PrimTy::U32)) => Ok(Ty::U32),
        TyData::TyBase(TyBase::Prim(PrimTy::I32)) => Ok(Ty::I32),
        TyData::TyBase(TyBase::Prim(PrimTy::Bool)) => Err(
            "`bool` buffer elements are not supported: WGSL has no host-shareable `bool`".into(),
        ),
        _ => Err(format!(
            "`{}` is not a supported buffer element type (`u32` and `i32` are)",
            ty.pretty_print(db)
        )),
    }
}

/// The buffers a compute stage binds, read from the resolved effect requirements of `func`.
///
/// A requirement is a stage ability when its trait is `std::gpu::Invocation`, `ReadBuffer` or
/// `WriteBuffer`, identified by resolving those paths, not by name. The slot and the element
/// type are the const and type arguments of the requirement's trait instance as the front end
/// resolved them. `Ok(None)` means `func` requires no stage ability.
///
/// One binding is made per slot. Two requirements on a slot must agree on the element type;
/// a slot that is written, alone or beside a read of the same element type, is one
/// `ReadWrite` binding.
pub fn stage_manifest<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
) -> Result<Option<Manifest>, LowerDiag> {
    let fname = func_name(db, func);
    let scope = func.scope();
    let read = resolve_std_trait(db, scope, &["gpu", "ReadBuffer"]);
    let write = resolve_std_trait(db, scope, &["gpu", "WriteBuffer"]);
    let invocation = resolve_std_trait(db, scope, &["gpu", "Invocation"]);
    let mut is_stage = false;
    let mut by_slot: BTreeMap<u32, Binding> = BTreeMap::new();
    for requirement in EffectEnvView::new(EffectParamSite::Func(func, None)).requirements(db) {
        let Some(inst) = requirement.key.key_trait() else {
            continue;
        };
        let def = inst.def(db);
        let is_write = if Some(def) == write {
            true
        } else if Some(def) == read {
            false
        } else {
            is_stage |= Some(def) == invocation;
            continue;
        };
        is_stage = true;
        let what = format!("effect `{}`", requirement.binding_name.data(db));
        let fail = |message: String| LowerDiag {
            function: fname.clone(),
            message: format!("{what}: {message}"),
        };
        let args = inst.args(db);
        let [_, slot, elem] = &args[..] else {
            return Err(fail("expected a slot and an element type argument".into()));
        };
        let slot = concrete_usize(db, *slot)
            .and_then(|s| u32::try_from(s).ok())
            .ok_or_else(|| fail("the buffer slot is not a constant that fits 32 bits".into()))?;
        let elem = buffer_elem_ty(db, *elem).map_err(&fail)?;
        match by_slot.get_mut(&slot) {
            None => {
                by_slot.insert(
                    slot,
                    Binding {
                        slot,
                        elem,
                        access: if is_write { Access::ReadWrite } else { Access::Read },
                    },
                );
            }
            Some(b) if b.elem != elem => {
                return Err(fail(format!(
                    "slot {slot} is required with element type `{}` and with `{elem}`; a slot is one buffer and has one element type",
                    b.elem
                )));
            }
            Some(b) => {
                if is_write {
                    b.access = Access::ReadWrite;
                }
            }
        }
    }
    Ok(is_stage.then(|| Manifest {
        buffers: by_slot.into_values().collect(),
        status: false,
    }))
}

pub fn lower_function_with<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    options: Options,
) -> Result<Lowered, LowerDiag> {
    let fname = func_name(db, func);
    let manifest = stage_manifest(db, func)?;
    if manifest.is_some() && func.params(db).count() != 0 {
        return Err(LowerDiag {
            function: fname,
            message: "a compute stage takes no arguments: its inputs are the abilities in `uses`"
                .into(),
        });
    }
    let key = root_semantic_instance_key(db, BodyOwner::Func(func, None)).map_err(|e| LowerDiag {
        function: fname.clone(),
        message: format!("no root semantic instance: {e:?}"),
    })?;
    let inst = SemanticInstance::new(db, key);
    let mut lw = Lowerer {
        db,
        options,
        module: Module::default(),
        structs: HashMap::new(),
        funcs: HashMap::new(),
        stats: LowerStats::default(),
        manifest: manifest.clone(),
        buf_writers: HashSet::new(),
    };
    let root = lw.lower_instance(inst)?;
    // Whether a fault is reachable from the root decides whether the shader has a status binding.
    let mut manifest = manifest;
    if let Some(manifest) = &mut manifest {
        if lw.module.functions[root].ret.is_some() {
            return Err(LowerDiag {
                function: fname,
                message: "a compute stage returns nothing".into(),
            });
        }
        manifest.status = lw.module.may_fault()[root];
        lw.module.stage = Some(Stage {
            root,
            manifest: manifest.clone(),
        });
    }
    Ok(Lowered {
        module: lw.module,
        root,
        stats: lw.stats,
        manifest,
    })
}


fn func_name<'db>(db: &'db dyn SpannedHirAnalysisDb, func: Func<'db>) -> String {
    func.name(db)
        .to_opt()
        .map(|n| n.data(db).to_string())
        .unwrap_or_else(|| "<anonymous>".to_string())
}

fn owner_name<'db>(db: &'db dyn SpannedHirAnalysisDb, owner: BodyOwner<'db>) -> String {
    match owner {
        BodyOwner::Func(f, _) => func_name(db, f),
        other => format!("{other:?}"),
    }
}

type LResult<T> = Result<T, String>;

struct Lowerer<'db> {
    db: &'db dyn SpannedHirAnalysisDb,
    options: Options,
    module: Module,
    structs: HashMap<TyId<'db>, StructId>,
    funcs: HashMap<SemanticInstanceKey<'db>, (FuncId, bool)>,
    stats: LowerStats,
    /// The buffers of the stage being lowered; none when the root is not a stage.
    manifest: Option<Manifest>,
    /// The functions that write a buffer, directly or through a callee.
    buf_writers: HashSet<FuncId>,
}

/// How a value of the normalized body is represented.
#[derive(Clone, Debug)]
enum Slot<'db> {
    /// Unit, never, or otherwise without runtime representation.
    Erased,
    /// A GIR local.
    Local(usize),
    /// A GIR parameter passed by value.
    Param(usize),
    /// A `mut` or `ref` parameter, passed by reference.
    RefParam,
    /// A view of a place: reading the value reads the place.
    Alias(NPlace<'db>),
    /// A `mut` or `ref` access; the place it reaches is resolved where the
    /// access is used.
    Carrier,
}

/// How a root (addressable storage) of the normalized body is represented.
#[derive(Clone, Debug)]
enum RootSlot {
    /// No runtime representation.
    Erased,
    /// A GIR local.
    Local(usize),
    /// A GIR parameter that the body also writes.
    Param(usize),
    /// Storage this lowering does not support, with the reason.
    Unsupported(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumKind {
    Bool,
    U32,
    I32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Num {
    kind: NumKind,
    /// 8 or 16 for `u8` and `u16`, which live in a 32-bit word and are masked
    /// after arithmetic; 32 otherwise.
    bits: u32,
}

impl Num {
    fn mask(self) -> Option<u32> {
        (self.bits < 32).then(|| (1u32 << self.bits) - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrimOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Neg,
    Not,
    BitNot,
    WrapAdd,
    WrapSub,
    WrapMul,
}

impl PrimOp {
    fn arity(self) -> usize {
        match self {
            PrimOp::Neg | PrimOp::Not | PrimOp::BitNot => 1,
            _ => 2,
        }
    }
}

impl<'db> Lowerer<'db> {
    fn lower_instance(&mut self, inst: SemanticInstance<'db>) -> Result<FuncId, LowerDiag> {
        let key = inst.key(self.db);
        let name = owner_name(self.db, key.owner(self.db));
        if let Some(&(id, done)) = self.funcs.get(&key) {
            if done {
                return Ok(id);
            }
            return Err(LowerDiag {
                function: name,
                message: "the call graph has a cycle (recursion), which is not supported".into(),
            });
        }
        let id = self.module.add_function(Function {
            name: name.clone(),
            params: vec![],
            ret: None,
            locals: vec![],
            body: vec![],
        });
        self.funcs.insert(key, (id, false));
        let (f, writes) = self.lower_body(inst, &name).map_err(|message| LowerDiag {
            function: name.clone(),
            message,
        })?;
        self.module.functions[id] = f;
        if writes {
            self.buf_writers.insert(id);
        }
        self.funcs.get_mut(&key).unwrap().1 = true;
        Ok(id)
    }

    /// The function, and whether it writes a buffer (directly or through a callee).
    fn lower_body(&mut self, inst: SemanticInstance<'db>, name: &str) -> LResult<(Function, bool)> {
        let db = self.db;
        let key = inst.key(db);
        let owner = key.owner(db);
        let BodyOwner::Func(func, _) = owner else {
            return Err("only functions can be lowered".into());
        };
        // An effect provider is passed to a function as a root of its body. One without run-time
        // data (the root provider of the gpu target has none) needs no representation: its
        // operations are ordinary functions that take it as an erased argument. One with data
        // would have to be passed, which this lowering does not do.
        for provider in key.effect_providers(db).providers(db) {
            if !self.is_erased_ty(provider.provider_ty) {
                return Err(format!(
                    "effect provider of type `{}` has run-time data, which is not supported; only providers without any (such as the root provider of the gpu target) are",
                    provider.provider_ty.pretty_print(db)
                ));
            }
        }
        if let Err(diag) = check_semantic_accesses(db, inst) {
            return Err(format!("semantic access checking failed: {diag}"));
        }
        let artifacts = normalize_runtime_semantic_body(db, inst).map_err(|failure| {
            format!(
                "semantic normalization failed: {:?}",
                failure.diagnostic().map(|d| &d.kind)
            )
        })?;
        let body = artifacts.body;
        if body.blocks.is_empty() {
            return Err("function has no body".into());
        }
        let checked = owner.scope().arithmetic_mode(db) == ArithmeticMode::Checked;
        let nvalues = body.values.len();
        let nroots = body.roots.len();
        let mut fl = FnLower {
            lw: self,
            func,
            name: name.to_string(),
            body,
            checked,
            slots: vec![Slot::Erased; nvalues],
            root_slots: vec![RootSlot::Erased; nroots],
            locals: Vec::new(),
            params: Vec::new(),
            param_of_entry: HashMap::new(),
            gir_param: Vec::new(),
            writes: false,
            const_of: HashMap::new(),
            temp_roots: HashMap::new(),
            keep: HashSet::new(),
            temps: 0,
        };
        let f = fl.run()?;
        Ok((f, fl.writes))
    }

    /// The value of `ty` with every word zero: what a function returns after a fault.
    fn zero_expr(&self, ty: &Ty) -> Expr {
        match ty {
            Ty::Bool => Expr::ConstBool(false),
            Ty::U32 => Expr::ConstU32(0),
            Ty::I32 => Expr::ConstI32(0),
            Ty::Array { elem, len } => Expr::ArrayRepeat {
                elem: (**elem).clone(),
                len: *len,
                value: Box::new(self.zero_expr(elem)),
            },
            Ty::Struct(id) => Expr::MakeStruct {
                id: *id,
                fields: self.module.structs[*id]
                    .fields
                    .iter()
                    .map(|(_, t)| self.zero_expr(t))
                    .collect(),
            },
        }
    }

    /// The shader type of `usize`. Shader integers are 32 bits wide, so this
    /// holds only when the compilation target's `usize` is 32 bits.
    fn usize_ty(&self) -> LResult<Ty> {
        let db = self.db;
        let target = db.compilation_settings().target(db);
        match target.usize_bits() {
            32 => Ok(Ty::U32),
            bits => Err(format!(
                "`usize` is {bits} bits under the `{}` compilation target; shader code needs a 32-bit `usize`",
                target.name()
            )),
        }
    }

    fn lower_ty(&mut self, ty: TyId<'db>) -> LResult<Ty> {
        let db = self.db;
        if let Some((_, inner)) = ty.as_capability(db) {
            return self.lower_ty(inner);
        }
        match ty.base_ty(db).data(db) {
            TyData::TyBase(TyBase::Prim(prim)) => match prim {
                PrimTy::Bool => Ok(Ty::Bool),
                PrimTy::U8 | PrimTy::U16 | PrimTy::U32 => Ok(Ty::U32),
                PrimTy::Usize => self.usize_ty(),
                PrimTy::I32 => Ok(Ty::I32),
                PrimTy::Array => {
                    let (_, args) = ty.decompose_ty_app(db);
                    let len = ty
                        .array_len(db)
                        .ok_or_else(|| format!("array type `{}` has no constant length", ty.pretty_print(db)))?;
                    let elem = self.lower_ty(*args.first().ok_or("array without element type")?)?;
                    Ok(Ty::array(elem, len as u32))
                }
                PrimTy::Tuple(_) => self.lower_struct_ty(ty),
                other => Err(format!(
                    "type `{}` ({other:?}) is not supported",
                    ty.pretty_print(db)
                )),
            },
            TyData::TyBase(TyBase::Adt(_)) if ty.is_struct(db) => self.lower_struct_ty(ty),
            _ => Err(format!("type `{}` is not supported", ty.pretty_print(db))),
        }
    }

    fn lower_struct_ty(&mut self, ty: TyId<'db>) -> LResult<Ty> {
        if let Some(&id) = self.structs.get(&ty) {
            return Ok(Ty::Struct(id));
        }
        let db = self.db;
        let field_tys = ty.field_types(db);
        let name = if ty.is_tuple(db) {
            format!("Tuple{}", self.structs.len())
        } else {
            ty.pretty_print(db).to_string()
        };
        let id = self.module.add_struct(&name, vec![]);
        self.structs.insert(ty, id);
        let mut fields = Vec::new();
        for (i, f) in field_tys.into_iter().enumerate() {
            fields.push((format!("f{i}"), self.lower_ty(f)?));
        }
        self.module.structs[id].fields = fields;
        Ok(Ty::Struct(id))
    }

    fn num_of(&self, ty: TyId<'db>) -> LResult<Num> {
        let db = self.db;
        let ty = ty.as_capability(db).map(|(_, t)| t).unwrap_or(ty);
        match ty.base_ty(db).data(db) {
            TyData::TyBase(TyBase::Prim(p)) => Ok(match p {
                PrimTy::Bool => Num { kind: NumKind::Bool, bits: 1 },
                PrimTy::U8 => Num { kind: NumKind::U32, bits: 8 },
                PrimTy::U16 => Num { kind: NumKind::U32, bits: 16 },
                PrimTy::U32 => Num { kind: NumKind::U32, bits: 32 },
                PrimTy::Usize => {
                    self.usize_ty()?;
                    Num { kind: NumKind::U32, bits: 32 }
                }
                PrimTy::I32 => Num { kind: NumKind::I32, bits: 32 },
                other => {
                    return Err(format!("numeric type {other:?} is not supported"));
                }
            }),
            _ => Err(format!("`{}` is not a primitive numeric type", ty.pretty_print(db))),
        }
    }

    fn is_erased_ty(&self, ty: TyId<'db>) -> bool {
        let db = self.db;
        ty.is_never(db) || ty.is_zero_sized(db)
    }

    /// As `is_erased_ty`, and also an access (`mut` or `ref`) to a type without a representation:
    /// there is nothing to reach.
    fn is_erased_value_ty(&self, ty: TyId<'db>) -> bool {
        self.is_erased_ty(ty)
            || ty
                .as_capability(self.db)
                .is_some_and(|(_, inner)| self.is_erased_ty(inner))
    }

    fn const_expr(&mut self, id: SemConstId<'db>) -> LResult<Expr> {
        let db = self.db;
        match id.value(db) {
            SemConstValue::Scalar { ty, value } => match value {
                SemConstScalar::Bool(b) => Ok(Expr::ConstBool(*b)),
                SemConstScalar::Int { value } => match self.num_of(*ty)? {
                    Num { kind: NumKind::I32, .. } => value
                        .to_i32()
                        .map(Expr::ConstI32)
                        .ok_or_else(|| format!("constant {value} does not fit i32")),
                    _ => value
                        .to_u32()
                        .map(Expr::ConstU32)
                        .ok_or_else(|| format!("constant {value} does not fit in 32 bits")),
                },
                SemConstScalar::Bytes(_) => Err("byte-string constants are not supported".into()),
            },
            SemConstValue::Struct { ty, fields } | SemConstValue::Tuple { ty, elems: fields } => {
                let Ty::Struct(sid) = self.lower_ty(*ty)? else {
                    return Err("struct constant of a non-struct type".into());
                };
                let fields = fields
                    .iter()
                    .map(|f| self.const_expr(*f))
                    .collect::<LResult<Vec<_>>>()?;
                Ok(Expr::MakeStruct { id: sid, fields })
            }
            SemConstValue::Array { ty, elems } => {
                let Ty::Array { elem, .. } = self.lower_ty(*ty)? else {
                    return Err("array constant of a non-array type".into());
                };
                let items = elems
                    .iter()
                    .map(|f| self.const_expr(*f))
                    .collect::<LResult<Vec<_>>>()?;
                Ok(Expr::MakeArray { elem: *elem, items })
            }
            SemConstValue::Unit => Err("unit constant used as a value".into()),
            other => Err(format!("constant {other:?} is not supported")),
        }
    }
}

fn vidx(v: NValueId) -> usize {
    v.as_u32() as usize
}

fn bidx(b: hir::analysis::semantic::NBlockId) -> usize {
    b.as_u32() as usize
}

struct FnLower<'a, 'db> {
    lw: &'a mut Lowerer<'db>,
    func: Func<'db>,
    name: String,
    body: NormalizedBody<'db>,
    checked: bool,
    /// One per value of the body.
    slots: Vec<Slot<'db>>,
    /// One per root of the body.
    root_slots: Vec<RootSlot>,
    locals: Vec<LocalDecl>,
    params: Vec<Param>,
    /// The function parameter an entry input of the body stands for.
    param_of_entry: HashMap<u32, usize>,
    /// The GIR parameter of each parameter of the function; none for one without a run-time
    /// representation, which is dropped from the signature.
    gir_param: Vec<Option<usize>>,
    /// Whether this function writes a buffer, directly or through a callee.
    writes: bool,
    /// Values defined by a scalar constant and nothing else: the constant
    /// stands for them everywhere.
    const_of: HashMap<usize, Expr>,
    /// The roots of temporary storage initialized from a value, by value.
    temp_roots: HashMap<usize, Vec<usize>>,
    /// GIR locals that forwarding never folds into a reader: source variables
    /// and block parameters.
    keep: HashSet<usize>,
    temps: usize,
}

impl<'a, 'db> FnLower<'a, 'db> {
    fn db(&self) -> &'db dyn SpannedHirAnalysisDb {
        self.lw.db
    }

    fn run(&mut self) -> LResult<Function> {
        self.classify_values()?;
        self.find_const_values()?;
        let ret = self.return_type()?;
        let n = self.body.blocks.len();
        let mut reachable = vec![false; n];
        for b in self.body.reverse_postorder() {
            reachable[bidx(b)] = true;
        }
        // A block the entry does not reach stays empty; the structuring drops it.
        let mut blocks: Vec<CfgBlock> = (0..n)
            .map(|_| CfgBlock {
                stmts: Vec::new(),
                term: Term::Return(None),
            })
            .collect();
        let mut extra: Vec<CfgBlock> = Vec::new();
        for bi in 0..n {
            if reachable[bi] {
                blocks[bi] = self.lower_block(bi, n, &mut extra, &ret)?;
            }
        }
        blocks.extend(extra);
        let mut cfg = Cfg { blocks, entry: 0 };
        if self.lw.options.forward_temps {
            self.forward_temps(&mut cfg);
        }
        let (stmts, stats) = structure(&self.name, &cfg, &mut self.locals)
            .map_err(|e| e.to_string())?;
        self.lw.stats.flag_exits += stats.flag_exits;
        let mut f = Function {
            name: self.name.clone(),
            params: std::mem::take(&mut self.params),
            ret,
            locals: std::mem::take(&mut self.locals),
            body: stmts,
        };
        if self.lw.options.simplify {
            // A call that writes a buffer or can fault is kept even when its result is unused.
            let mut kept = self.lw.buf_writers.clone();
            for (id, may) in self.lw.module.may_fault().into_iter().enumerate() {
                if may {
                    kept.insert(id);
                }
            }
            crate::simplify::simplify_function_with(&mut f, &kept);
        }
        Ok(f)
    }

    fn return_type(&mut self) -> LResult<Option<Ty>> {
        let mut ret: Option<Ty> = None;
        for b in &self.body.blocks {
            if let NTerminatorKind::Return(Some(op)) = &b.terminator.kind {
                let lty = self.body.values[vidx(op.value)].ty;
                if self.lw.is_erased_ty(lty) {
                    continue;
                }
                let t = self.lw.lower_ty(lty)?;
                match &ret {
                    None => ret = Some(t),
                    Some(r) if *r == t => {}
                    Some(_) => return Err("returns values of different types".into()),
                }
            }
        }
        Ok(ret)
    }

    // ----- values, roots and parameters -----

    fn is_access_ty(&self, ty: TyId<'db>) -> bool {
        ty.as_capability(self.db())
            .is_some_and(|(k, _)| matches!(k, CapabilityKind::Mut | CapabilityKind::Ref))
    }

    fn new_local(&mut self, name: String, ty: Ty) -> usize {
        self.locals.push(LocalDecl { name, ty });
        self.locals.len() - 1
    }

    fn classify_values(&mut self) -> LResult<()> {
        let db = self.db();
        let nparams = self.func.params(db).count();
        // The entry input and the parameter place of each parameter, by position.
        let mut entry_value: Vec<Option<usize>> = vec![None; nparams];
        let mut place_root: Vec<Option<usize>> = vec![None; nparams];
        for (i, v) in self.body.values.iter().enumerate() {
            if let NValueDefinition::EntryParam { param } = v.definition
                && let Some(LocalBinding::Param { idx, .. }) = v.source
                && idx < nparams
            {
                entry_value[idx] = Some(i);
                self.param_of_entry.insert(param, idx);
            }
        }
        for (i, r) in self.body.roots.iter().enumerate() {
            if let NRootKind::ParamPlace { param } = &r.kind
                && (*param as usize) < nparams
            {
                place_root[*param as usize] = Some(i);
            }
        }
        let mut gir_param: Vec<Option<usize>> = vec![None; nparams];
        for idx in 0..nparams {
            let lty = match (entry_value[idx], place_root[idx]) {
                (Some(i), _) => self.body.values[i].ty,
                (None, Some(i)) => self.body.roots[i].ty,
                (None, None) => return Err(format!("parameter {idx} has no local")),
            };
            // A parameter without a representation (an effect provider such as the gpu root)
            // is dropped from the signature, and callers drop the matching argument.
            if self.lw.is_erased_value_ty(lty) {
                continue;
            }
            let by_ref = entry_value[idx].is_some() && self.is_access_ty(lty);
            let ty = self.lw.lower_ty(lty)?;
            let pname = self
                .func
                .params(db)
                .nth(idx)
                .and_then(|p| p.name(db))
                .map(|n| n.data(db).to_string())
                .unwrap_or_else(|| format!("p{idx}"));
            gir_param[idx] = Some(self.params.len());
            self.params.push(Param {
                name: pname,
                ty,
                by_ref,
            });
        }
        let by_body = std::mem::take(&mut self.param_of_entry);
        self.param_of_entry = by_body
            .into_iter()
            .filter_map(|(entry, idx)| gir_param[idx].map(|g| (entry, g)))
            .collect();
        self.gir_param = gir_param;
        // Values stored whole in a root, which the root then holds.
        let mut stored_to_root: HashSet<usize> = HashSet::new();
        for b in &self.body.blocks {
            for s in &b.statements {
                if let NStatementKind::Store { destination, value } = &s.kind
                    && matches!(destination.base, NPlaceBase::Root(_))
                    && destination.path.is_empty()
                {
                    stored_to_root.insert(vidx(value.value));
                }
            }
        }
        // Values.
        for i in 0..self.body.values.len() {
            let ty = self.body.values[i].ty;
            let definition = self.body.values[i].definition;
            // The value an immutable binding is assigned is a named variable,
            // unless the binding is stored in a root of its own, which is then
            // the variable. A value that only carries the identity of a binding
            // it reads (a load or a copy of a parameter) or of a `var` is a
            // temporary.
            let defined_by_source_stmt = match definition {
                NValueDefinition::Statement { block, statement } => self.body.blocks
                    [bidx(block)]
                .statements[statement as usize]
                    .source
                    .is_some(),
                _ => false,
            };
            let is_load = matches!(
                self.body.defining_expr(NValueId::from_u32(i as u32)),
                Some((_, NExpr::Load { .. }))
            );
            let has_source = defined_by_source_stmt
                && !is_load
                && !stored_to_root.contains(&i)
                && self.body.values[i].source.is_some_and(|binding| {
                    matches!(binding, LocalBinding::Local { is_mut: false, .. })
                });
            let slot = match definition {
                _ if self.lw.is_erased_value_ty(ty) => Slot::Erased,
                NValueDefinition::EntryParam { param } => match self.param_of_entry.get(&param) {
                    Some(&idx) if self.params[idx].by_ref => Slot::RefParam,
                    Some(&idx) => Slot::Param(idx),
                    None => {
                        return Err(format!("entry input {param} is not a plain parameter"));
                    }
                },
                _ if self.is_access_ty(ty) => Slot::Carrier,
                _ => {
                    let id = NValueId::from_u32(i as u32);
                    let view = match self.body.defining_expr(id) {
                        Some((_, NExpr::MakeView { place, .. })) => Some(place.clone()),
                        _ => None,
                    };
                    // A copy of an owned parameter value stands for the parameter,
                    // which nothing assigns.
                    let param_copy = match self.body.defining_expr(id) {
                        Some((_, NExpr::Forward { src })) if vidx(src.value) < i => {
                            match self.slots[vidx(src.value)] {
                                Slot::Param(p) => Some(p),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    match (view, param_copy) {
                        (Some(place), _) => Slot::Alias(place),
                        (None, Some(p)) => Slot::Param(p),
                        (None, None) => {
                            let lty = self.lw.lower_ty(ty)?;
                            let is_param = matches!(definition, NValueDefinition::BlockParam { .. });
                            let g = self.new_local(
                                format!("{}{i}", if is_param { "p" } else { "v" }),
                                lty,
                            );
                            if has_source || is_param {
                                self.keep.insert(g);
                            }
                            Slot::Local(g)
                        }
                    }
                }
            };
            self.slots[i] = slot;
        }
        // Roots.
        for i in 0..self.body.roots.len() {
            let kind = self.body.roots[i].kind.clone();
            let ty = self.body.roots[i].ty;
            let slot = match kind {
                NRootKind::ParamPlace { param } => match self.gir_param.get(param as usize) {
                    Some(Some(g)) => RootSlot::Param(*g),
                    Some(None) => RootSlot::Erased,
                    None => RootSlot::Unsupported("a parameter place of an input that is not a parameter"),
                },
                NRootKind::Provider { .. } => {
                    RootSlot::Unsupported("places in effect providers are not supported")
                }
                NRootKind::CapabilityRepresentation { .. } => {
                    RootSlot::Unsupported("capability representation roots are not supported")
                }
                _ if self.lw.is_erased_ty(ty) => RootSlot::Erased,
                NRootKind::LocalSlot { binding } => {
                    let lty = self.lw.lower_ty(ty)?;
                    let g = self.new_local(format!("r{i}"), lty);
                    if binding.is_some() {
                        self.keep.insert(g);
                    }
                    RootSlot::Local(g)
                }
                NRootKind::Temporary { value } => {
                    let lty = self.lw.lower_ty(ty)?;
                    let g = self.new_local(format!("m{i}"), lty);
                    self.temp_roots.entry(vidx(value)).or_default().push(i);
                    RootSlot::Local(g)
                }
            };
            self.root_slots[i] = slot;
        }
        Ok(())
    }

    fn value_ty(&self, v: usize) -> TyId<'db> {
        let ty = self.body.values[v].ty;
        ty.as_capability(self.db()).map(|(_, t)| t).unwrap_or(ty)
    }

    /// The bounds check of an index into an array of constant length: a fault unless the index
    /// is below the length. The only check left out is that of an index that is a compile-time
    /// constant below the length.
    fn check_index(
        &mut self,
        index: NIndex,
        array: TyId<'db>,
        out: &mut Vec<Stmt>,
    ) -> LResult<()> {
        let db = self.db();
        let array = array.as_capability(db).map(|(_, t)| t).unwrap_or(array);
        let len = array
            .array_len(db)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| {
                format!("index into `{}`, which has no length that fits 32 bits", array.pretty_print(db))
            })?;
        let index = match index {
            NIndex::Const(c) => Expr::ConstU32(u32::try_from(c).unwrap_or(u32::MAX)),
            NIndex::Value(v) => {
                let e = self.value_of(vidx(v))?;
                // An index is read as an unsigned word.
                match self.lw.num_of(self.value_ty(vidx(v))) {
                    Ok(Num { kind: NumKind::I32, .. }) => {
                        Expr::Cast { to: Ty::U32, value: Box::new(e) }
                    }
                    _ => e,
                }
            }
        };
        match index {
            Expr::ConstU32(c) if c < len => {}
            Expr::ConstU32(_) => out.push(Stmt::Fault(FaultKind::IndexOutOfBounds.code())),
            index => self.fault_if(
                Expr::bin(BinOp::Ge, index, Expr::ConstU32(len)),
                FaultKind::IndexOutOfBounds,
                out,
            ),
        }
        Ok(())
    }

    fn new_temp(&mut self, ty: Ty) -> usize {
        self.temps += 1;
        let name = format!("t{}", self.temps);
        self.new_local(name, ty)
    }

    /// The value of a body value as an expression.
    fn value_of(&self, v: usize) -> LResult<Expr> {
        if let Some(c) = self.const_of.get(&v) {
            return Ok(c.clone());
        }
        match &self.slots[v] {
            Slot::Local(g) => Ok(Expr::Read(Place::local(*g))),
            Slot::Param(p) => Ok(Expr::Read(Place::param(*p))),
            Slot::Alias(p) => Ok(Expr::Read(self.place(p)?)),
            Slot::Erased => Err(format!("value {v} has no runtime value but is used as a value")),
            Slot::Carrier | Slot::RefParam => Err(format!(
                "an access (value {v}) is used as a value, not as a direct call argument"
            )),
        }
    }

    fn data_steps(&self, path: &NDataPath, out: &mut Place) -> LResult<()> {
        for step in path.iter() {
            match step {
                NDataProjection::Field(i) => out.path.push(Step::Field(usize::from(i.0))),
                NDataProjection::Index(NIndex::Value(v)) => {
                    out.path.push(Step::Index(Box::new(self.value_of(vidx(*v))?)));
                }
                NDataProjection::Index(NIndex::Const(c)) => {
                    out.path.push(Step::Index(Box::new(Expr::ConstU32(*c as u32))));
                }
                other => {
                    return Err(format!("place projection {other:?} is not supported"));
                }
            }
        }
        Ok(())
    }

    fn root_place(&self, root: NRootId) -> LResult<Place> {
        match &self.root_slots[root.as_u32() as usize] {
            RootSlot::Local(g) => Ok(Place::local(*g)),
            RootSlot::Param(p) => Ok(Place::param(*p)),
            RootSlot::Erased => Err("a place in storage without a runtime representation".into()),
            RootSlot::Unsupported(why) => Err((*why).to_string()),
        }
    }

    fn place(&self, p: &NPlace<'db>) -> LResult<Place> {
        let mut out = match p.base {
            NPlaceBase::Root(r) => self.root_place(r)?,
            NPlaceBase::CapabilityTarget { carrier } => self.carrier_place(vidx(carrier))?,
            NPlaceBase::Deref { .. } => {
                return Err("places behind raw pointers are not supported".into());
            }
        };
        self.data_steps(&p.path, &mut out)?;
        Ok(out)
    }

    /// The place an access (a borrow, a view or an access parameter) reaches.
    fn carrier_place(&self, v: usize) -> LResult<Place> {
        let id = NValueId::from_u32(v as u32);
        let target = self
            .body
            .carrier_target(self.db(), id)
            .ok_or_else(|| format!("access value {v} has no statically known place"))?;
        let mut out = match target.base {
            CarrierBase::Root(r) => self.root_place(r)?,
            CarrierBase::Param { param } => Place::param(
                *self
                    .param_of_entry
                    .get(&param)
                    .ok_or_else(|| format!("access input {param} is not a plain parameter"))?,
            ),
            CarrierBase::Grant { .. } => {
                return Err("places granted by a projection call are not supported".into());
            }
            CarrierBase::Raw { .. } => {
                return Err("places behind raw pointers are not supported".into());
            }
        };
        self.data_steps(&target.path, &mut out)?;
        Ok(out)
    }

    fn const_id(&self, c: &SConst<'db>) -> LResult<SemConstId<'db>> {
        match c {
            SConst::Value(v) => Ok(v.value()),
            SConst::Ref(cref) => match eval_const_ref(self.db(), *cref) {
                EvalOutcome::Ready(id) => Ok(id),
                other => Err(format!("constant evaluation failed: {other:?}")),
            },
            other => Err(format!("constant {other:?} is not a runtime value")),
        }
    }

    /// A value defined by a scalar constant and nothing else stands for that
    /// constant everywhere. The assignment itself becomes dead and is removed
    /// later.
    fn find_const_values(&mut self) -> LResult<()> {
        let mut found: Vec<(usize, SConst<'db>)> = Vec::new();
        for b in &self.body.blocks {
            for s in &b.statements {
                if let NStatementKind::Define {
                    result,
                    expr: NExpr::Const(c),
                } = &s.kind
                {
                    let i = vidx(*result);
                    if self.body.values[i].source.is_none() && matches!(self.slots[i], Slot::Local(_)) {
                        found.push((i, c.clone()));
                    }
                }
            }
        }
        for (i, c) in found {
            let Ok(id) = self.const_id(&c) else {
                continue;
            };
            if let Ok(e @ (Expr::ConstBool(_) | Expr::ConstU32(_) | Expr::ConstI32(_))) =
                self.lw.const_expr(id)
            {
                self.const_of.insert(i, e);
            }
        }
        Ok(())
    }

    // ----- blocks -----

    fn lower_block(
        &mut self,
        bi: usize,
        nblocks: usize,
        extra: &mut Vec<CfgBlock>,
        ret: &Option<Ty>,
    ) -> LResult<CfgBlock> {
        let returns_value = ret.is_some();
        let mut out: Vec<Stmt> = Vec::new();
        let nstmts = self.body.blocks[bi].statements.len();
        for si in 0..nstmts {
            let kind = self.body.blocks[bi].statements[si].kind.clone();
            match kind {
                NStatementKind::Define { result, expr } => {
                    self.lower_define(vidx(result), &expr, &mut out)?
                }
                NStatementKind::Store { destination, value } => {
                    if matches!(self.slots[vidx(value.value)], Slot::Erased) {
                        continue;
                    }
                    let place = self.place(&destination)?;
                    let value = self.value_of(vidx(value.value))?;
                    out.push(Stmt::Assign { place, value });
                }
                // The bounds check of an index: the shader language would clamp the access.
                NStatementKind::CheckIndex { index, array } => {
                    self.check_index(index, array, &mut out)?
                }
                // Closing an access and destroying a value that owns nothing on a GPU emit
                // nothing.
                NStatementKind::End { .. } | NStatementKind::Drop { .. } => {}
            }
        }
        let term = match self.body.blocks[bi].terminator.kind.clone() {
            NTerminatorKind::Goto(target) => {
                out.extend(self.edge_assigns(&target)?);
                Term::Goto(bidx(target.block))
            }
            NTerminatorKind::Branch {
                cond,
                then_target,
                else_target,
            } => {
                let cond = self.value_of(vidx(cond.value))?;
                let then_bb = self.branch_target(&then_target, nblocks, extra)?;
                let else_bb = self.branch_target(&else_target, nblocks, extra)?;
                Term::Branch {
                    cond,
                    then_bb,
                    else_bb,
                }
            }
            NTerminatorKind::Return(None) => Term::Return(None),
            NTerminatorKind::Return(Some(op)) => {
                if matches!(self.slots[vidx(op.value)], Slot::Erased) {
                    Term::Return(None)
                } else {
                    Term::Return(Some(self.value_of(vidx(op.value))?))
                }
            }
            NTerminatorKind::MatchEnum { .. } => {
                return Err("enum matches are not supported".into());
            }
            NTerminatorKind::Fail(reason) => {
                let kind = match reason {
                    FailReason::Assert { .. } => FaultKind::AssertFailed,
                };
                out.push(Stmt::Fault(kind.code()));
                // Nothing after the fault runs; the return only closes the block, with a value
                // of the function's result type when it has one.
                Term::Return(ret.as_ref().map(|t| self.lw.zero_expr(t)))
            }
            NTerminatorKind::Unreachable => {
                if returns_value {
                    return Err(
                        "unreachable code in a function that returns a value is not supported".into(),
                    );
                }
                Term::Return(None)
            }
            NTerminatorKind::Yield { .. } => {
                return Err("projections are not supported".into());
            }
        };
        Ok(CfgBlock { stmts: out, term })
    }

    /// The assignments that pass a jump's arguments to the parameters of its
    /// target block. Arguments that read a parameter being assigned are staged
    /// through temporaries, so the assignments act as one parallel copy.
    fn edge_assigns(&mut self, succ: &NSuccessor) -> LResult<Vec<Stmt>> {
        let params = self.body.blocks[bidx(succ.block)].params.clone();
        let mut pairs: Vec<(usize, Expr)> = Vec::new();
        for (p, a) in params.iter().zip(succ.args.iter()) {
            match &self.slots[vidx(*p)] {
                Slot::Erased => {}
                Slot::Local(g) => {
                    let e = self.value_of(vidx(a.value))?;
                    if e != Expr::Read(Place::local(*g)) {
                        pairs.push((*g, e));
                    }
                }
                _ => {
                    return Err("a block parameter that is an access or a place is not supported".into());
                }
            }
        }
        let overlaps = pairs.len() > 1
            && pairs
                .iter()
                .any(|(_, e)| pairs.iter().any(|(g, _)| expr_reads_var(e, Var::Local(*g))));
        let mut out = Vec::new();
        if overlaps {
            let mut staged = Vec::new();
            for (g, e) in pairs {
                let t = self.new_temp(self.locals[g].ty.clone());
                out.push(Stmt::Assign {
                    place: Place::local(t),
                    value: e,
                });
                staged.push((g, t));
            }
            for (g, t) in staged {
                out.push(Stmt::Assign {
                    place: Place::local(g),
                    value: Expr::Read(Place::local(t)),
                });
            }
        } else {
            for (g, e) in pairs {
                out.push(Stmt::Assign {
                    place: Place::local(g),
                    value: e,
                });
            }
        }
        Ok(out)
    }

    /// The block a branch goes to: the successor itself, or a new block that
    /// first passes the arguments.
    fn branch_target(
        &mut self,
        succ: &NSuccessor,
        nblocks: usize,
        extra: &mut Vec<CfgBlock>,
    ) -> LResult<usize> {
        let assigns = self.edge_assigns(succ)?;
        if assigns.is_empty() {
            return Ok(bidx(succ.block));
        }
        let id = nblocks + extra.len();
        extra.push(CfgBlock {
            stmts: assigns,
            term: Term::Goto(bidx(succ.block)),
        });
        Ok(id)
    }

    fn assign_local(&mut self, dst: usize, value: Expr, out: &mut Vec<Stmt>) -> LResult<()> {
        match &self.slots[dst] {
            Slot::Local(g) => {
                out.push(Stmt::Assign {
                    place: Place::local(*g),
                    value,
                });
                Ok(())
            }
            other => Err(format!("cannot assign to value {dst} ({other:?})")),
        }
    }

    fn lower_define(&mut self, dst: usize, expr: &NExpr<'db>, out: &mut Vec<Stmt>) -> LResult<()> {
        self.lower_expr(dst, expr, out)?;
        // Temporary storage initialized from this value.
        if let Some(roots) = self.temp_roots.get(&dst).cloned() {
            for r in roots {
                if let RootSlot::Local(g) = self.root_slots[r] {
                    let value = self.value_of(dst)?;
                    out.push(Stmt::Assign {
                        place: Place::local(g),
                        value,
                    });
                }
            }
        }
        Ok(())
    }

    fn lower_unary(&mut self, op: SUnaryOp, value: &NOperand, out: &mut Vec<Stmt>) -> LResult<Expr> {
        let (prim, overflow) = match op {
            SUnaryOp::Neg(o) => (PrimOp::Neg, Some(o)),
            SUnaryOp::Not => (PrimOp::Not, None),
            SUnaryOp::BitNot => (PrimOp::BitNot, None),
        };
        let v = vidx(value.value);
        let num = self.lw.num_of(self.value_ty(v))?;
        let a = self.value_of(v)?;
        self.with_overflow(overflow, |this| this.prim(prim, num, vec![a], out))
    }

    fn lower_binary(
        &mut self,
        op: SBinaryOp,
        lhs: &NOperand,
        rhs: &NOperand,
        out: &mut Vec<Stmt>,
    ) -> LResult<Expr> {
        let (prim, overflow) = match op {
            SBinaryOp::Add(o) => (PrimOp::Add, Some(o)),
            SBinaryOp::Sub(o) => (PrimOp::Sub, Some(o)),
            SBinaryOp::Mul(o) => (PrimOp::Mul, Some(o)),
            SBinaryOp::Div(o) => (PrimOp::Div, Some(o)),
            SBinaryOp::Rem => (PrimOp::Rem, None),
            SBinaryOp::Shl => (PrimOp::Shl, None),
            SBinaryOp::Shr => (PrimOp::Shr, None),
            SBinaryOp::BitAnd => (PrimOp::And, None),
            SBinaryOp::BitOr => (PrimOp::Or, None),
            SBinaryOp::BitXor => (PrimOp::Xor, None),
            SBinaryOp::Comp(c) => (
                match c {
                    CompBinOp::Eq => PrimOp::Eq,
                    CompBinOp::NotEq => PrimOp::Ne,
                    CompBinOp::Lt => PrimOp::Lt,
                    CompBinOp::LtEq => PrimOp::Le,
                    CompBinOp::Gt => PrimOp::Gt,
                    CompBinOp::GtEq => PrimOp::Ge,
                },
                None,
            ),
            other @ SBinaryOp::Pow(_) => return Err(format!("operator {other:?} is not supported")),
        };
        let l = vidx(lhs.value);
        let num = self.lw.num_of(self.value_ty(l))?;
        let a = self.value_of(l)?;
        let b = self.value_of(vidx(rhs.value))?;
        self.with_overflow(overflow, |this| this.prim(prim, num, vec![a, b], out))
    }

    /// Run `f` with the overflow behaviour an operation names, if it names one.
    fn with_overflow(
        &mut self,
        overflow: Option<Overflow>,
        f: impl FnOnce(&mut Self) -> LResult<Expr>,
    ) -> LResult<Expr> {
        let saved = self.checked;
        if let Some(o) = overflow {
            self.checked = o == Overflow::Checked;
        }
        let result = f(self);
        self.checked = saved;
        result
    }

    fn lower_expr(&mut self, dst: usize, expr: &NExpr<'db>, out: &mut Vec<Stmt>) -> LResult<()> {
        let erased = matches!(self.slots[dst], Slot::Erased);
        match expr {
            // Effect arguments are providers; the callee's own instance key says which, and
            // `lower_body` refuses an instance whose providers have run-time data.
            NExpr::Call { callee, args, .. } => self.lower_call(dst, callee.key, args, out),
            _ if erased => Ok(()),
            NExpr::Borrow { .. } => {
                if matches!(self.slots[dst], Slot::Carrier) {
                    Ok(())
                } else {
                    Err("a borrow that is not held by an access value is not supported".into())
                }
            }
            NExpr::MakeView { .. } => {
                if matches!(self.slots[dst], Slot::Alias(_)) {
                    Ok(())
                } else {
                    Err("a view that is not an alias of its place is not supported".into())
                }
            }
            NExpr::Forward { .. } | NExpr::ProjectValue { .. }
                if matches!(self.slots[dst], Slot::Carrier) =>
            {
                Ok(())
            }
            NExpr::Forward { .. } if matches!(self.slots[dst], Slot::Param(_)) => Ok(()),
            NExpr::Forward { src } => {
                let v = self.value_of(vidx(src.value))?;
                self.assign_local(dst, v, out)
            }
            NExpr::ProjectValue { value, path } => {
                let base = vidx(value.value);
                let mut place = match &self.slots[base] {
                    Slot::Local(g) => Place::local(*g),
                    Slot::Param(p) => Place::param(*p),
                    Slot::Alias(p) => self.place(p)?,
                    other => {
                        return Err(format!("projection of value {base} ({other:?})"));
                    }
                };
                self.data_steps(&path.0, &mut place)?;
                self.assign_local(dst, Expr::Read(place), out)
            }
            NExpr::Load { place, .. } => {
                if matches!(self.slots[dst], Slot::Carrier) {
                    return Err("an access loaded from a place is not supported".into());
                }
                let p = self.place(place)?;
                self.assign_local(dst, Expr::Read(p), out)
            }
            NExpr::Const(c) => {
                let id = self.const_id(c)?;
                let v = self.lw.const_expr(id)?;
                self.assign_local(dst, v, out)
            }
            NExpr::Unary { op, value } => {
                let e = self.lower_unary(*op, value, out)?;
                self.assign_local(dst, e, out)
            }
            NExpr::Binary { op, lhs, rhs } => {
                let e = self.lower_binary(*op, lhs, rhs, out)?;
                self.assign_local(dst, e, out)
            }
            NExpr::ScalarCast { value, to } => {
                let v = vidx(value.value);
                let from = self.lw.num_of(self.value_ty(v))?;
                let to = self.lw.num_of(*to)?;
                let a = self.value_of(v)?;
                let e = self.cast(from, to, a)?;
                self.assign_local(dst, e, out)
            }
            NExpr::ArrayRepeat { ty, value } => {
                let Ty::Array { elem, len } = self.lw.lower_ty(*ty)? else {
                    return Err("array repeat of a non-array type".into());
                };
                let v = self.value_of(vidx(value.value))?;
                self.assign_local(
                    dst,
                    Expr::ArrayRepeat { elem: *elem, len, value: Box::new(v) },
                    out,
                )
            }
            NExpr::AggregateMake { ty, fields } => {
                let t = self.lw.lower_ty(*ty)?;
                let mut vals = Vec::new();
                for f in fields.iter() {
                    vals.push(self.value_of(vidx(f.value))?);
                }
                let e = match t {
                    Ty::Struct(id) => Expr::MakeStruct { id, fields: vals },
                    Ty::Array { elem, .. } => Expr::MakeArray { elem: *elem, items: vals },
                    other => return Err(format!("aggregate of type {other}")),
                };
                self.assign_local(dst, e, out)
            }
            NExpr::EnumMake { .. } | NExpr::GetEnumTag { .. } | NExpr::IsEnumVariant { .. } => {
                Err("enums are not supported".into())
            }
            NExpr::CodeRegionRef { .. }
            | NExpr::CodeRegionOffset { .. }
            | NExpr::CodeRegionLen { .. } => Err("code regions are not supported".into()),
            NExpr::StructuralRepack { .. } => {
                Err("structural repacking of parameters is not supported".into())
            }
            NExpr::PointerCast { .. } => Err("raw pointers are not supported".into()),
        }
    }

    // ----- calls -----

    fn lower_call(
        &mut self,
        dst: usize,
        callee: SemanticInstanceKey<'db>,
        args: &[NOperand],
        out: &mut Vec<Stmt>,
    ) -> LResult<()> {
        let db = self.db();
        let BodyOwner::Func(func, _) = callee.owner(db) else {
            return Err("call to something that is not a function".into());
        };
        if let Some(kind) = runtime_builtin_func_kind(db, func)
            && matches!(
                kind,
                RuntimeBuiltinFuncKind::GpuGlobalX
                    | RuntimeBuiltinFuncKind::GpuLen
                    | RuntimeBuiltinFuncKind::GpuLoad
                    | RuntimeBuiltinFuncKind::GpuStore
            )
        {
            return self.lower_gpu_adapter(dst, kind, callee, args, out);
        }
        if let Some((prim, overflow)) = numeric_extern_prim(db, func) {
            return self.lower_prim_call(dst, prim, overflow, args, out);
        }
        if func.body(db).is_none() {
            let who = owner_name(db, callee.owner(db));
            return Err(format!(
                "call to `{who}`, which has no body here (an unresolved trait method or an unsupported extern)"
            ));
        }
        let inst = SemanticInstance::new(db, callee);
        let id = self
            .lw
            .lower_instance(inst)
            .map_err(|d| format!("in callee `{}`: {}", d.function, d.message))?;
        if self.lw.buf_writers.contains(&id) {
            self.writes = true;
        }
        let params = self.lw.module.functions[id].params.clone();
        // Erased arguments (unit) were not parameters; skip them.
        let live: Vec<&NOperand> = args
            .iter()
            .filter(|a| !matches!(self.slots[vidx(a.value)], Slot::Erased))
            .collect();
        if live.len() != params.len() {
            return Err(format!(
                "call passes {} arguments to a function with {} parameters",
                live.len(),
                params.len()
            ));
        }
        let mut gargs = Vec::new();
        for (a, p) in live.iter().zip(params.iter()) {
            gargs.push(if p.by_ref {
                Arg::Ref(self.carrier_place(vidx(a.value))?)
            } else {
                Arg::Value(self.value_of(vidx(a.value))?)
            });
        }
        let ret_unit = self.lw.module.functions[id].ret.is_none();
        if matches!(self.slots[dst], Slot::Erased) || ret_unit {
            out.push(Stmt::Call { func: id, args: gargs });
            Ok(())
        } else {
            self.assign_local(dst, Expr::Call { func: id, args: gargs }, out)
        }
    }

    /// A call of one of the four adapters of `std::gpu`, identified by the table of built-in
    /// operations (by resolved path, in `hir`). The slot is a constant after instance
    /// resolution: the callee is the library's method of the impl of `ReadBuffer<SLOT, T>` or
    /// `WriteBuffer<SLOT, T>` for the root provider, which passes its const parameter on.
    fn lower_gpu_adapter(
        &mut self,
        dst: usize,
        kind: RuntimeBuiltinFuncKind,
        callee: SemanticInstanceKey<'db>,
        args: &[NOperand],
        out: &mut Vec<Stmt>,
    ) -> LResult<()> {
        let arity = match kind {
            RuntimeBuiltinFuncKind::GpuGlobalX => 0,
            RuntimeBuiltinFuncKind::GpuLen => 1,
            RuntimeBuiltinFuncKind::GpuLoad => 2,
            _ => 3,
        };
        if args.len() != arity {
            return Err(format!("{kind:?} called with {} arguments", args.len()));
        }
        match kind {
            RuntimeBuiltinFuncKind::GpuGlobalX => self.assign_local(dst, Expr::GlobalX, out),
            RuntimeBuiltinFuncKind::GpuLen => {
                let slot = self.slot_arg(&args[0])?;
                self.declared_binding(slot, None, false)?;
                self.assign_local(dst, Expr::BufLen { slot }, out)
            }
            RuntimeBuiltinFuncKind::GpuLoad => {
                let slot = self.slot_arg(&args[0])?;
                let elem = self.adapter_elem(callee)?;
                self.declared_binding(slot, Some(&elem), false)?;
                let index = self.value_of(vidx(args[1].value))?;
                self.buffer_bounds(slot, &index, out);
                self.assign_local(dst, Expr::BufLoad { slot, elem, index: Box::new(index) }, out)
            }
            _ => {
                let slot = self.slot_arg(&args[0])?;
                let elem = self.adapter_elem(callee)?;
                self.declared_binding(slot, Some(&elem), true)?;
                let index = self.value_of(vidx(args[1].value))?;
                let value = self.value_of(vidx(args[2].value))?;
                self.buffer_bounds(slot, &index, out);
                self.writes = true;
                out.push(Stmt::BufStore { slot, elem, index, value });
                Ok(())
            }
        }
    }

    /// An index at or past the length of the buffer is a fault. The shader language would
    /// otherwise clamp a read and drop or clamp a write without saying so.
    fn buffer_bounds(&mut self, slot: u32, index: &Expr, out: &mut Vec<Stmt>) {
        self.fault_if(
            Expr::bin(BinOp::Ge, index.clone(), Expr::BufLen { slot }),
            FaultKind::IndexOutOfBounds,
            out,
        );
    }

    fn slot_arg(&self, a: &NOperand) -> LResult<u32> {
        match self.value_of(vidx(a.value))? {
            Expr::ConstU32(n) => Ok(n),
            other => Err(format!(
                "the slot of a buffer operation is not a constant after instance resolution ({other:?})"
            )),
        }
    }

    /// The element type of a buffer adapter: the type argument of the extern's instance.
    fn adapter_elem(&self, callee: SemanticInstanceKey<'db>) -> LResult<Ty> {
        let db = self.db();
        let [ty] = callee.subst(db).generic_args(db) else {
            return Err("a buffer adapter instance has no element type argument".into());
        };
        buffer_elem_ty(db, *ty)
    }

    /// Check an operation on `slot` against the stage's manifest.
    fn declared_binding(&self, slot: u32, elem: Option<&Ty>, write: bool) -> LResult<()> {
        let Some(manifest) = &self.lw.manifest else {
            return Err("a buffer operation outside a compute stage".into());
        };
        let Some(b) = manifest.buffers.iter().find(|b| b.slot == slot) else {
            return Err(format!("slot {slot} is not among the buffers the stage declares"));
        };
        if let Some(e) = elem
            && *e != b.elem
        {
            return Err(format!(
                "slot {slot} holds `{}` but the operation uses `{e}`",
                b.elem
            ));
        }
        if write && b.access != Access::ReadWrite {
            return Err(format!("slot {slot} is not declared writable"));
        }
        Ok(())
    }

    fn lower_prim_call(
        &mut self,
        dst: usize,
        prim: PrimOp,
        overflow: Option<Overflow>,
        args: &[NOperand],
        out: &mut Vec<Stmt>,
    ) -> LResult<()> {
        if args.len() != prim.arity() {
            return Err(format!("{prim:?} called with {} arguments", args.len()));
        }
        let first = vidx(args[0].value);
        let num = self.lw.num_of(self.value_ty(first))?;
        let mut vals = Vec::new();
        for a in args {
            vals.push(self.value_of(vidx(a.value))?);
        }
        // A shift count may have another type; it is only used as a count.
        let e = self.with_overflow(overflow, |this| this.prim(prim, num, vals, out))?;
        if matches!(self.slots[dst], Slot::Erased) {
            return Ok(());
        }
        self.assign_local(dst, e, out)
    }

    /// Fault with `kind` when `cond` holds. A condition that is a constant is decided here.
    fn fault_if(&mut self, cond: Expr, kind: FaultKind, out: &mut Vec<Stmt>) {
        match cond {
            Expr::ConstBool(false) => {}
            Expr::ConstBool(true) => out.push(Stmt::Fault(kind.code())),
            cond => out.push(Stmt::If {
                cond,
                then: vec![Stmt::Fault(kind.code())],
                els: vec![],
            }),
        }
    }

    fn wrap(&self, num: Num, e: Expr) -> Expr {
        match num.mask() {
            Some(m) => Expr::bin(BinOp::And, e, Expr::ConstU32(m)),
            None => e,
        }
    }

    fn cast(&self, from: Num, to: Num, a: Expr) -> LResult<Expr> {
        use NumKind::*;
        Ok(match (from.kind, to.kind) {
            (Bool, U32) => Expr::Cast { to: Ty::U32, value: Box::new(a) },
            (Bool, I32) => Expr::Cast { to: Ty::I32, value: Box::new(a) },
            (U32, U32) => {
                if to.bits < from.bits {
                    self.wrap(to, a)
                } else {
                    a
                }
            }
            (I32, I32) => a,
            (U32, I32) => Expr::Cast { to: Ty::I32, value: Box::new(a) },
            (I32, U32) => self.wrap(to, Expr::Cast { to: Ty::U32, value: Box::new(a) }),
            (a, b) => return Err(format!("cast from {a:?} to {b:?} is not supported")),
        })
    }

    /// A primitive operation on 32-bit words (or booleans).
    fn prim(&mut self, op: PrimOp, num: Num, v: Vec<Expr>, out: &mut Vec<Stmt>) -> LResult<Expr> {
        use NumKind::*;
        let checked = self.checked;
        let mut v = v.into_iter();
        let a = v.next().unwrap();
        let b = v.next();
        let word = |kind: NumKind| kind != Bool;
        let int_ty = if num.kind == I32 { Ty::I32 } else { Ty::U32 };
        let zero = if num.kind == I32 { Expr::ConstI32(0) } else { Expr::ConstU32(0) };
        let one = if num.kind == I32 { Expr::ConstI32(1) } else { Expr::ConstU32(1) };
        let tmp_for = |this: &mut Self| this.new_temp(int_ty.clone());
        let b_or = |b: Option<Expr>| b.ok_or_else(|| "missing operand".to_string());
        Ok(match op {
            PrimOp::Eq | PrimOp::Ne | PrimOp::Lt | PrimOp::Le | PrimOp::Gt | PrimOp::Ge => {
                let b = b_or(b)?;
                if num.kind == Bool && !matches!(op, PrimOp::Eq | PrimOp::Ne) {
                    return Err("ordering comparison of booleans".into());
                }
                let g = match op {
                    PrimOp::Eq => BinOp::Eq,
                    PrimOp::Ne => BinOp::Ne,
                    PrimOp::Lt => BinOp::Lt,
                    PrimOp::Le => BinOp::Le,
                    PrimOp::Gt => BinOp::Gt,
                    _ => BinOp::Ge,
                };
                Expr::bin(g, a, b)
            }
            PrimOp::And | PrimOp::Or | PrimOp::Xor => {
                let b = b_or(b)?;
                let g = match (op, num.kind) {
                    (PrimOp::And, Bool) => BinOp::LAnd,
                    (PrimOp::Or, Bool) => BinOp::LOr,
                    (PrimOp::Xor, Bool) => BinOp::Ne,
                    (PrimOp::And, _) => BinOp::And,
                    (PrimOp::Or, _) => BinOp::Or,
                    _ => BinOp::Xor,
                };
                Expr::bin(g, a, b)
            }
            PrimOp::Not => {
                if num.kind == Bool {
                    Expr::un(UnOp::Not, a)
                } else {
                    self.wrap(num, Expr::un(UnOp::BitNot, a))
                }
            }
            PrimOp::BitNot => {
                if !word(num.kind) {
                    return Err("bitwise complement of a boolean".into());
                }
                self.wrap(num, Expr::un(UnOp::BitNot, a))
            }
            PrimOp::Neg => {
                if num.kind != I32 {
                    return Err("negation of an unsigned integer".into());
                }
                // Only `i32::MIN` has no negation.
                if checked {
                    self.fault_if(
                        Expr::bin(BinOp::Eq, a.clone(), Expr::ConstI32(i32::MIN)),
                        FaultKind::Overflow,
                        out,
                    );
                }
                Expr::un(UnOp::Neg, a)
            }
            PrimOp::WrapAdd | PrimOp::WrapSub | PrimOp::WrapMul => {
                let b = b_or(b)?;
                let g = match op {
                    PrimOp::WrapAdd => BinOp::Add,
                    PrimOp::WrapSub => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                self.wrap(num, Expr::bin(g, a, b))
            }
            PrimOp::Add | PrimOp::Sub | PrimOp::Mul => {
                let b = b_or(b)?;
                let g = match op {
                    PrimOp::Add => BinOp::Add,
                    PrimOp::Sub => BinOp::Sub,
                    _ => BinOp::Mul,
                };
                if !checked {
                    return Ok(self.wrap(num, Expr::bin(g, a, b)));
                }
                // checked: the wrapping operation plus a test that leads to a fault
                let t = tmp_for(self);
                let tv = Expr::Read(Place::local(t));
                out.push(Stmt::Assign {
                    place: Place::local(t),
                    value: Expr::bin(g, a.clone(), b.clone()),
                });
                // The overflow conditions use 32-bit words only (the shader language has no wider
                // integer), with `t` the wrapped result:
                //   u32 add      t < a
                //   u32 sub      b > a
                //   u8/u16 add, mul   t > mask (the exact product of two 16-bit values fits a word)
                //   u32 mul      a != 0 and t / a != b
                //   i32 add      ((a ^ t) & (b ^ t)) < 0, the operands agree in sign and t does not
                //   i32 sub      ((a ^ b) & (a ^ t)) < 0, the operands differ in sign and t does not match a
                //   i32 mul      a == -1 and b == MIN, or (a not in {0, -1} and t / a != b)
                // A division inside a test has a divisor that is never zero or -1.
                let kind = FaultKind::Overflow;
                match (num.kind, op) {
                    (U32, PrimOp::Add) if num.bits == 32 => {
                        self.fault_if(Expr::bin(BinOp::Lt, tv.clone(), a), kind, out)
                    }
                    (U32, PrimOp::Sub) => self.fault_if(Expr::bin(BinOp::Gt, b, a), kind, out),
                    (U32, PrimOp::Add | PrimOp::Mul) if num.bits < 32 => self.fault_if(
                        Expr::bin(BinOp::Gt, tv.clone(), Expr::ConstU32(num.mask().unwrap())),
                        kind,
                        out,
                    ),
                    (U32, PrimOp::Mul) => {
                        let a_zero = Expr::bin(BinOp::Eq, a.clone(), zero.clone());
                        let safe = Expr::select(a_zero.clone(), one.clone(), a.clone());
                        let back = Expr::bin(BinOp::DivNonZero, tv.clone(), safe);
                        let bad = Expr::bin(
                            BinOp::LAnd,
                            Expr::un(UnOp::Not, a_zero),
                            Expr::bin(BinOp::Ne, back, b),
                        );
                        self.fault_if(bad, kind, out)
                    }
                    (I32, PrimOp::Add) => {
                        let bad = Expr::bin(
                            BinOp::Lt,
                            Expr::bin(
                                BinOp::And,
                                Expr::bin(BinOp::Xor, a, tv.clone()),
                                Expr::bin(BinOp::Xor, b, tv.clone()),
                            ),
                            zero.clone(),
                        );
                        self.fault_if(bad, kind, out)
                    }
                    (I32, PrimOp::Sub) => {
                        let bad = Expr::bin(
                            BinOp::Lt,
                            Expr::bin(
                                BinOp::And,
                                Expr::bin(BinOp::Xor, a.clone(), b),
                                Expr::bin(BinOp::Xor, a, tv.clone()),
                            ),
                            zero.clone(),
                        );
                        self.fault_if(bad, kind, out)
                    }
                    (I32, PrimOp::Mul) => {
                        let a_zero = Expr::bin(BinOp::Eq, a.clone(), zero.clone());
                        let a_neg1 = Expr::bin(BinOp::Eq, a.clone(), Expr::ConstI32(-1));
                        let safe = Expr::select(
                            Expr::bin(BinOp::LOr, a_zero.clone(), a_neg1.clone()),
                            one.clone(),
                            a.clone(),
                        );
                        let back = Expr::bin(BinOp::DivNonZero, tv.clone(), safe);
                        let min_case = Expr::bin(
                            BinOp::LAnd,
                            a_neg1.clone(),
                            Expr::bin(BinOp::Eq, b.clone(), Expr::ConstI32(i32::MIN)),
                        );
                        let general = Expr::bin(
                            BinOp::LAnd,
                            Expr::bin(
                                BinOp::LAnd,
                                Expr::un(UnOp::Not, a_zero),
                                Expr::un(UnOp::Not, a_neg1),
                            ),
                            Expr::bin(BinOp::Ne, back, b),
                        );
                        self.fault_if(Expr::bin(BinOp::LOr, min_case, general), kind, out)
                    }
                    _ => {
                        return Err(format!("checked {op:?} on this type is not supported"));
                    }
                }
                tv
            }
            PrimOp::Div | PrimOp::Rem => {
                let b = b_or(b)?;
                if num.kind == Bool {
                    return Err("division of booleans".into());
                }
                let g = if op == PrimOp::Div { BinOp::DivNonZero } else { BinOp::RemNonZero };
                // Division and remainder by zero fault in both overflow modes.
                self.fault_if(
                    Expr::bin(BinOp::Eq, b.clone(), zero.clone()),
                    FaultKind::DivisionByZero,
                    out,
                );
                let mut divisor = b;
                if num.kind == I32 {
                    // `MIN / -1` is the one signed division whose result does not fit. Checked
                    // division faults. Wrapping division gives `MIN`, and the remainder is 0:
                    // both are what the division by 1 gives, so that is the divisor then.
                    let min_by_neg1 = Expr::bin(
                        BinOp::LAnd,
                        Expr::bin(BinOp::Eq, a.clone(), Expr::ConstI32(i32::MIN)),
                        Expr::bin(BinOp::Eq, divisor.clone(), Expr::ConstI32(-1)),
                    );
                    if op == PrimOp::Div && checked {
                        self.fault_if(min_by_neg1, FaultKind::Overflow, out);
                    } else {
                        divisor = Expr::select(min_by_neg1, one.clone(), divisor);
                    }
                }
                Expr::bin(g, a, divisor)
            }
            PrimOp::Shl | PrimOp::Shr => {
                let b = b_or(b)?;
                if num.kind == Bool {
                    return Err("shift of a boolean".into());
                }
                // The count has the type of the operand and is read as an unsigned word, so a
                // negative count is a large one. There is no fault for a count out of range.
                let b = match b {
                    Expr::ConstI32(c) => Expr::ConstU32(c as u32),
                    b if num.kind == I32 => Expr::Cast { to: Ty::U32, value: Box::new(b) },
                    b => b,
                };
                let g = if op == PrimOp::Shl { BinOp::Shl } else { BinOp::Shr };
                // A count of 32 or more shifts every bit out (or fills with the sign).
                let (count, big) = match &b {
                    Expr::ConstU32(c) => (b.clone(), *c >= 32),
                    _ => (Expr::bin(BinOp::And, b.clone(), Expr::ConstU32(31)), false),
                };
                let in_range = match &b {
                    Expr::ConstU32(c) => Expr::ConstBool(*c < 32),
                    _ => Expr::bin(BinOp::Lt, b.clone(), Expr::ConstU32(32)),
                };
                let const_small = matches!(&b, Expr::ConstU32(c) if *c < 32);
                let r = if const_small {
                    Expr::bin(g, a.clone(), count)
                } else if big {
                    // constant count of 32 or more
                    if op == PrimOp::Shr && num.kind == I32 {
                        Expr::bin(BinOp::Shr, a.clone(), Expr::ConstU32(31))
                    } else {
                        zero.clone()
                    }
                } else if op == PrimOp::Shr && num.kind == I32 {
                    Expr::bin(
                        BinOp::Shr,
                        a.clone(),
                        Expr::select(in_range.clone(), count, Expr::ConstU32(31)),
                    )
                } else {
                    Expr::select(in_range, Expr::bin(g, a.clone(), count), zero.clone())
                };
                if op == PrimOp::Shl { self.wrap(num, r) } else { r }
            }
        })
    }

    // ----- forwarding of single-use temporaries -----

    /// Fold a temporary that is assigned once and read once, in the same
    /// block, into the expression that reads it. Reads of other locals are
    /// not moved past a write to them.
    fn forward_temps(&mut self, cfg: &mut Cfg) {
        let writers = self.lw.buf_writers.clone();
        let nloc = self.locals.len();
        let mut defs = vec![0usize; nloc];
        let mut uses = vec![0usize; nloc];
        let mut def_block: Vec<Option<usize>> = vec![None; nloc];
        let mut use_blocks: Vec<Vec<usize>> = vec![vec![]; nloc];
        for (bi, b) in cfg.blocks.iter().enumerate() {
            for s in &b.stmts {
                count_stmt(s, bi, &mut defs, &mut uses, &mut def_block, &mut use_blocks);
            }
            match &b.term {
                Term::Branch { cond, .. } => count_expr(cond, bi, &mut uses, &mut use_blocks),
                Term::Return(Some(e)) => count_expr(e, bi, &mut uses, &mut use_blocks),
                _ => {}
            }
        }
        // Only compiler temporaries (not source variables, block parameters or flags) qualify.
        let candidate: Vec<bool> = (0..nloc)
            .map(|g| {
                !self.keep.contains(&g)
                    && defs[g] == 1
                    && uses[g] == 1
                    && def_block[g].is_some()
                    && use_blocks[g].iter().all(|&b| Some(b) == def_block[g])
            })
            .collect();
        for b in cfg.blocks.iter_mut() {
            let mut pending: Vec<(usize, Expr)> = Vec::new();
            let mut out: Vec<Stmt> = Vec::new();
            let old = std::mem::take(&mut b.stmts);
            for mut s in old {
                subst_stmt(&mut s, &mut pending);
                if let Stmt::Assign { place, value } = &s
                    && place.path.is_empty()
                    && let Var::Local(t) = place.var
                    && candidate[t]
                    && !has_ref_call(value)
                    && !expr_calls_any(value, &writers)
                {
                    pending.push((t, value.clone()));
                    continue;
                }
                // flush pending definitions that this statement could invalidate
                let writes = stmt_writes(&s);
                let mut keep = Vec::new();
                for (t, e) in pending.drain(..) {
                    if writes.iter().any(|w| expr_reads_var(&e, *w)) || stmt_has_effects(&s, &writers) {
                        out.push(Stmt::Assign { place: Place::local(t), value: e });
                    } else {
                        keep.push((t, e));
                    }
                }
                pending = keep;
                out.push(s);
            }
            match &mut b.term {
                Term::Branch { cond, .. } => subst_expr(cond, &mut pending),
                Term::Return(Some(e)) => subst_expr(e, &mut pending),
                _ => {}
            }
            for (t, e) in pending.drain(..) {
                out.push(Stmt::Assign { place: Place::local(t), value: e });
            }
            b.stmts = out;
        }
    }
}

/// The primitive operation that `func` is, if the front end resolves it to one of the numeric
/// externs of the core library. This is a decision about the declaration, not its spelling: an
/// extern of a program named `__add_u32` is not one. The operand type is not part of the answer;
/// it is the type of the operands at the call. Saturating, overflowing and `pow` externs have no
/// primitive operation here and are refused as unsupported externs.
fn numeric_extern_prim<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
) -> Option<(PrimOp, Option<Overflow>)> {
    use NumericExternIntrinsic as N;
    let intrinsic = core_numeric_const_intrinsic(db, func)?;
    // The checked externs (`__checked_add` ...) check whatever the arithmetic mode of the
    // function that calls them is; the wrapping ones never do.
    let overflow = match intrinsic {
        N::CheckedBinary(_) | N::CheckedNeg => Some(Overflow::Checked),
        N::WrappingBinary(_) => Some(Overflow::Wrapping),
        _ => None,
    };
    Some((match intrinsic {
        N::WrappingBinary(op) => match op {
            ArithBinOp::Add => PrimOp::WrapAdd,
            ArithBinOp::Sub => PrimOp::WrapSub,
            ArithBinOp::Mul => PrimOp::WrapMul,
            ArithBinOp::Div => PrimOp::Div,
            ArithBinOp::Rem => PrimOp::Rem,
            ArithBinOp::LShift => PrimOp::Shl,
            ArithBinOp::RShift => PrimOp::Shr,
            ArithBinOp::BitAnd => PrimOp::And,
            ArithBinOp::BitOr => PrimOp::Or,
            ArithBinOp::BitXor => PrimOp::Xor,
            ArithBinOp::Pow | ArithBinOp::Range => return None,
        },
        N::CheckedBinary(op) => match op {
            ArithBinOp::Add => PrimOp::Add,
            ArithBinOp::Sub => PrimOp::Sub,
            ArithBinOp::Mul => PrimOp::Mul,
            ArithBinOp::Div => PrimOp::Div,
            ArithBinOp::Rem => PrimOp::Rem,
            _ => return None,
        },
        N::Comparison(op) => match op {
            CompBinOp::Eq => PrimOp::Eq,
            CompBinOp::NotEq => PrimOp::Ne,
            CompBinOp::Lt => PrimOp::Lt,
            CompBinOp::LtEq => PrimOp::Le,
            CompBinOp::Gt => PrimOp::Gt,
            CompBinOp::GtEq => PrimOp::Ge,
        },
        N::BoolBinary(op) => match op {
            ArithBinOp::BitAnd => PrimOp::And,
            ArithBinOp::BitOr => PrimOp::Or,
            ArithBinOp::BitXor => PrimOp::Xor,
            _ => return None,
        },
        N::BoolNot => PrimOp::Not,
        N::BitNot => PrimOp::BitNot,
        N::CheckedNeg => PrimOp::Neg,
        N::SaturatingBinary(_) | N::OverflowingBinary(_) => return None,
    }, overflow))
}

// ----- helpers for temporary forwarding -----

fn count_expr(e: &Expr, bi: usize, uses: &mut [usize], use_blocks: &mut [Vec<usize>]) {
    walk_expr(e, &mut |x| {
        if let Expr::Read(p) = x
            && let Var::Local(l) = p.var
        {
            uses[l] += 1;
            use_blocks[l].push(bi);
            if !p.path.is_empty() {
                // a read of part of a local is not a plain use: never forward it
                uses[l] += 1;
            }
        }
    });
}

fn count_stmt(
    s: &Stmt,
    bi: usize,
    defs: &mut [usize],
    uses: &mut [usize],
    def_block: &mut [Option<usize>],
    use_blocks: &mut [Vec<usize>],
) {
    match s {
        Stmt::Assign { place, value } => {
            if let Var::Local(l) = place.var {
                if place.path.is_empty() {
                    defs[l] += 1;
                    def_block[l] = Some(bi);
                } else {
                    // a partial write counts as a second definition and a use
                    defs[l] += 2;
                    uses[l] += 1;
                    use_blocks[l].push(bi);
                }
            }
            for st in &place.path {
                if let Step::Index(i) = st {
                    count_expr(i, bi, uses, use_blocks);
                }
            }
            count_expr(value, bi, uses, use_blocks);
        }
        Stmt::Call { args, .. } => {
            for a in args {
                match a {
                    Arg::Value(e) => count_expr(e, bi, uses, use_blocks),
                    Arg::Ref(p) => {
                        if let Var::Local(l) = p.var {
                            defs[l] += 2;
                            uses[l] += 1;
                            use_blocks[l].push(bi);
                        }
                        for st in &p.path {
                            if let Step::Index(i) = st {
                                count_expr(i, bi, uses, use_blocks);
                            }
                        }
                    }
                }
            }
        }
        Stmt::If { cond, then, els } => {
            count_expr(cond, bi, uses, use_blocks);
            for s in then.iter().chain(els.iter()) {
                count_stmt(s, bi, defs, uses, def_block, use_blocks);
            }
        }
        Stmt::Return(Some(e)) => count_expr(e, bi, uses, use_blocks),
        Stmt::BufStore { index, value, .. } => {
            count_expr(index, bi, uses, use_blocks);
            count_expr(value, bi, uses, use_blocks);
        }
        _ => {}
    }
}

fn walk_expr(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match e {
        Expr::Read(p) => {
            for st in &p.path {
                if let Step::Index(i) = st {
                    walk_expr(i, f);
                }
            }
        }
        Expr::Unary(_, a) => walk_expr(a, f),
        Expr::Binary(_, a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        Expr::Cast { value, .. } | Expr::ArrayRepeat { value, .. } => walk_expr(value, f),
        Expr::BufLoad { index, .. } => walk_expr(index, f),
        Expr::MakeStruct { fields, .. } => fields.iter().for_each(|x| walk_expr(x, f)),
        Expr::MakeArray { items, .. } => items.iter().for_each(|x| walk_expr(x, f)),
        Expr::Call { args, .. } => {
            for a in args {
                match a {
                    Arg::Value(x) => walk_expr(x, f),
                    Arg::Ref(p) => {
                        for st in &p.path {
                            if let Step::Index(i) = st {
                                walk_expr(i, f);
                            }
                        }
                    }
                }
            }
        }
        Expr::Select { cond, a, b } => {
            walk_expr(cond, f);
            walk_expr(a, f);
            walk_expr(b, f);
        }
        _ => {}
    }
}

fn has_ref_call(e: &Expr) -> bool {
    let mut found = false;
    walk_expr(e, &mut |x| {
        if let Expr::Call { args, .. } = x
            && args.iter().any(|a| matches!(a, Arg::Ref(_)))
        {
            found = true;
        }
    });
    found
}

fn expr_reads_var(e: &Expr, v: Var) -> bool {
    let mut found = false;
    walk_expr(e, &mut |x| {
        if let Expr::Read(p) = x
            && p.var == v
        {
            found = true;
        }
    });
    found
}

/// Variables a statement may write.
fn stmt_writes(s: &Stmt) -> Vec<Var> {
    match s {
        Stmt::Assign { place, value } => {
            let mut w = vec![place.var];
            walk_expr(value, &mut |x| {
                if let Expr::Call { args, .. } = x {
                    for a in args {
                        if let Arg::Ref(p) = a {
                            w.push(p.var);
                        }
                    }
                }
            });
            w
        }
        Stmt::Call { args, .. } => args
            .iter()
            .filter_map(|a| match a {
                Arg::Ref(p) => Some(p.var),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

/// Whether moving an expression past `s` could change its value or reorder an effect. A
/// buffer write, or a call that can write one, flushes every pending expression, because a
/// pending expression may read the buffer.
fn stmt_has_effects(s: &Stmt, writers: &HashSet<FuncId>) -> bool {
    match s {
        // A test that only faults changes nothing but the condition it reads.
        Stmt::If { then, els, .. } if els.is_empty() && matches!(then.as_slice(), [Stmt::Fault(_)]) => {
            false
        }
        Stmt::Call { .. } | Stmt::Fault(_) | Stmt::If { .. } | Stmt::BufStore { .. } => true,
        Stmt::Assign { value, .. } => expr_calls_any(value, writers),
        _ => false,
    }
}

/// Whether `e` calls a function in `fns`.
fn expr_calls_any(e: &Expr, fns: &HashSet<FuncId>) -> bool {
    let mut found = false;
    walk_expr(e, &mut |x| {
        if let Expr::Call { func, .. } = x
            && fns.contains(func)
        {
            found = true;
        }
    });
    found
}

fn subst_expr(e: &mut Expr, pending: &mut Vec<(usize, Expr)>) {
    if let Expr::Read(p) = e
        && p.path.is_empty()
        && let Var::Local(l) = p.var
        && let Some(i) = pending.iter().position(|(t, _)| *t == l)
    {
        let (_, v) = pending.remove(i);
        *e = v;
        return;
    }
    match e {
        Expr::Read(p) => {
            for st in &mut p.path {
                if let Step::Index(i) = st {
                    subst_expr(i, pending);
                }
            }
        }
        Expr::Unary(_, a) => subst_expr(a, pending),
        Expr::Binary(_, a, b) => {
            subst_expr(a, pending);
            subst_expr(b, pending);
        }
        Expr::Cast { value, .. } | Expr::ArrayRepeat { value, .. } => subst_expr(value, pending),
        Expr::BufLoad { index, .. } => subst_expr(index, pending),
        Expr::MakeStruct { fields, .. } => fields.iter_mut().for_each(|x| subst_expr(x, pending)),
        Expr::MakeArray { items, .. } => items.iter_mut().for_each(|x| subst_expr(x, pending)),
        Expr::Call { args, .. } => {
            for a in args {
                match a {
                    Arg::Value(x) => subst_expr(x, pending),
                    Arg::Ref(p) => {
                        for st in &mut p.path {
                            if let Step::Index(i) = st {
                                subst_expr(i, pending);
                            }
                        }
                    }
                }
            }
        }
        Expr::Select { cond, a, b } => {
            subst_expr(cond, pending);
            subst_expr(a, pending);
            subst_expr(b, pending);
        }
        _ => {}
    }
}

fn subst_stmt(s: &mut Stmt, pending: &mut Vec<(usize, Expr)>) {
    match s {
        Stmt::Assign { place, value } => {
            for st in &mut place.path {
                if let Step::Index(i) = st {
                    subst_expr(i, pending);
                }
            }
            subst_expr(value, pending);
        }
        Stmt::Call { args, .. } => {
            for a in args {
                match a {
                    Arg::Value(x) => subst_expr(x, pending),
                    Arg::Ref(p) => {
                        for st in &mut p.path {
                            if let Step::Index(i) = st {
                                subst_expr(i, pending);
                            }
                        }
                    }
                }
            }
        }
        Stmt::If { cond, then, els } => {
            subst_expr(cond, pending);
            // Statements nested in a fault test are not rewritten further.
            let _ = (then, els);
        }
        Stmt::Return(Some(e)) => subst_expr(e, pending),
        Stmt::BufStore { index, value, .. } => {
            subst_expr(index, pending);
            subst_expr(value, pending);
        }
        _ => {}
    }
}
