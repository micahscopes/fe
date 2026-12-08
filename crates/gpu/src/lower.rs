//! Lowering from Fe's normalized semantic body to GIR.
//!
//! The input is the same normalized semantic body that the runtime lowering
//! of the EVM pipeline consumes. A root function is found by name; every
//! function it calls becomes one GIR function per semantic instance.
//!
//! What the normalized body looks like for this subset (observed, not assumed):
//!
//! * Operators on primitives are calls to the declaration of a core trait
//!   method (`Add::add`, `Ord::lt`, ...). The implementation is not resolved;
//!   the declaration, the argument type and the arithmetic mode of the calling
//!   function decide the GIR operation.
//! * A view parameter is a carrier local with a `Param` root; a `mut`
//!   parameter is a carrier local of capability type, and places rooted at it
//!   are written `CarrierDerefLocal`.
//! * `mut x` at a call site is a `Borrow` into a fresh carrier local, which
//!   is then the argument.

use std::collections::{HashMap, HashSet};

use common::ingot::IngotKind;
use hir::analysis::{
    diagnostics::SpannedHirAnalysisDb,
    semantic::{
        NBorrowRoot, NExpr, NOperand, NSPlace, NSPlaceRoot, NSStmtKind, NSTerminatorKind,
        NormalizedBindingLowering, NormalizedSemanticBody, SConst, SemConstId, SemConstScalar,
        SemConstValue, SemanticInstance, SemanticInstanceKey, check_semantic_borrows,
        check_semantic_noesc, eval_const_ref, get_or_build_semantic_instance,
        normalize_semantic_body, owner_effect_bindings, root_semantic_instance_key,
    },
    ty::{
        ty_check::BodyOwner,
        ty_def::{PrimTy, TyBase, TyData, TyId},
    },
};
use hir::hir_def::{ArithBinOp, BinOp as HBinOp, CompBinOp, Func, LogicalBinOp, UnOp as HUnOp};
use hir::hir_def::attr::ArithmeticMode;
use hir::projection::{IndexSource, Projection};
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

/// Find a function of `top_mod` by name.
pub fn find_func<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    top_mod: hir::hir_def::TopLevelMod<'db>,
    name: &str,
) -> Option<Func<'db>> {
    use hir::hir_def::HirIngot;
    top_mod.all_funcs(db).iter().copied().find(|f| {
        f.name(db)
            .to_opt()
            .is_some_and(|n| n.data(db).as_str() == name)
    })
}

pub fn lower_function<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
) -> Result<Lowered, LowerDiag> {
    lower_function_with(db, func, Options::default())
}

pub fn lower_function_with<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    options: Options,
) -> Result<Lowered, LowerDiag> {
    let fname = func_name(db, func);
    let key = root_semantic_instance_key(db, BodyOwner::Func(func)).map_err(|e| LowerDiag {
        function: fname.clone(),
        message: format!("no root semantic instance: {e:?}"),
    })?;
    let inst = get_or_build_semantic_instance(db, key);
    let mut lw = Lowerer {
        db,
        options,
        module: Module::default(),
        structs: HashMap::new(),
        funcs: HashMap::new(),
        faults: Vec::new(),
        stats: LowerStats::default(),
    };
    let root = lw.lower_instance(inst)?;
    if let Some((function, why)) = lw.faults.first().cloned() {
        return Err(LowerDiag {
            function,
            message: format!("{why}; the function can reach a fault, which is not supported"),
        });
    }
    Ok(Lowered {
        module: lw.module,
        root,
        stats: lw.stats,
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
        BodyOwner::Func(f) => func_name(db, f),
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
    faults: Vec<(String, String)>,
    stats: LowerStats,
}

/// How a local of the semantic body is represented.
#[derive(Clone, Debug)]
enum Slot<'db> {
    /// Unit, never, or otherwise without runtime representation.
    Erased,
    /// A GIR local.
    Local(usize),
    /// A GIR parameter passed by value.
    Param(usize),
    /// A `mut` or `ref` parameter, passed by reference.
    RefParam(usize),
    /// A local that stands for a place (a `PlaceBoundValue`).
    Alias(NSPlace<'db>),
    /// A borrow; its place is in `carriers`.
    Carrier,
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

const FAULT_OVERFLOW: u32 = 1;
const FAULT_DIV_ZERO: u32 = 2;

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
        let f = self.lower_body(inst, &name).map_err(|message| LowerDiag {
            function: name.clone(),
            message,
        })?;
        self.module.functions[id] = f;
        self.funcs.get_mut(&key).unwrap().1 = true;
        Ok(id)
    }

    fn lower_body(&mut self, inst: SemanticInstance<'db>, name: &str) -> LResult<Function> {
        let db = self.db;
        let key = inst.key(db);
        let owner = key.owner(db);
        let BodyOwner::Func(func) = owner else {
            return Err("only functions can be lowered".into());
        };
        if !owner_effect_bindings(db, owner).is_empty() {
            return Err("functions with effect arguments are not supported".into());
        }
        if let Err(diag) = check_semantic_borrows(db, inst) {
            return Err(format!("semantic borrow checking failed: {}", diag.message));
        }
        if let Err(diag) = check_semantic_noesc(db, inst) {
            return Err(format!("semantic noesc checking failed: {}", diag.message));
        }
        let body = normalize_semantic_body(db, inst)
            .map_err(|d| format!("semantic normalization failed: {:?}", d.kind))?;
        if body.blocks.is_empty() {
            return Err("function has no body".into());
        }
        let checked = owner.arithmetic_mode(db) == ArithmeticMode::Checked;
        let mut fl = FnLower {
            lw: self,
            func,
            name: name.to_string(),
            body,
            checked,
            slots: Vec::new(),
            locals: Vec::new(),
            params: Vec::new(),
            param_of_idx: HashMap::new(),
            carriers: HashMap::new(),
            const_of: HashMap::new(),
            temps: 0,
        };
        fl.run()
    }

    fn lower_ty(&mut self, ty: TyId<'db>) -> LResult<Ty> {
        let db = self.db;
        if let Some((_, inner)) = ty.as_capability(db) {
            return self.lower_ty(inner);
        }
        match ty.base_ty(db).data(db) {
            TyData::TyBase(TyBase::Prim(prim)) => match prim {
                PrimTy::Bool => Ok(Ty::Bool),
                PrimTy::U8 | PrimTy::U16 | PrimTy::U32 | PrimTy::Usize => Ok(Ty::U32),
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
                PrimTy::U32 | PrimTy::Usize => Num { kind: NumKind::U32, bits: 32 },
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

    fn const_expr(&mut self, id: SemConstId<'db>) -> LResult<Expr> {
        let db = self.db;
        match id.value(db) {
            SemConstValue::Scalar { ty, value } => match value {
                SemConstScalar::Bool(b) => Ok(Expr::ConstBool(b)),
                SemConstScalar::Int { value } => match self.num_of(ty)? {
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
                let Ty::Struct(sid) = self.lower_ty(ty)? else {
                    return Err("struct constant of a non-struct type".into());
                };
                let fields = fields
                    .iter()
                    .map(|f| self.const_expr(*f))
                    .collect::<LResult<Vec<_>>>()?;
                Ok(Expr::MakeStruct { id: sid, fields })
            }
            SemConstValue::Array { ty, elems } => {
                let Ty::Array { elem, .. } = self.lower_ty(ty)? else {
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

struct FnLower<'a, 'db> {
    lw: &'a mut Lowerer<'db>,
    func: Func<'db>,
    name: String,
    body: NormalizedSemanticBody<'db>,
    checked: bool,
    slots: Vec<Slot<'db>>,
    locals: Vec<LocalDecl>,
    params: Vec<Param>,
    param_of_idx: HashMap<usize, usize>,
    carriers: HashMap<usize, Place>,
    /// Compiler temporaries that are assigned one scalar constant and nothing else.
    const_of: HashMap<usize, Expr>,
    temps: usize,
}

impl<'a, 'db> FnLower<'a, 'db> {
    fn db(&self) -> &'db dyn SpannedHirAnalysisDb {
        self.lw.db
    }

    fn run(&mut self) -> LResult<Function> {
        self.classify_locals()?;
        self.find_carriers()?;
        self.find_const_temps()?;
        let mut blocks = Vec::new();
        let n = self.body.blocks.len();
        for bi in 0..n {
            blocks.push(self.lower_block(bi)?);
        }
        let ret = self.return_type()?;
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
            crate::simplify::simplify_function(&mut f);
        }
        Ok(f)
    }

    fn return_type(&mut self) -> LResult<Option<Ty>> {
        let mut ret: Option<Ty> = None;
        for b in &self.body.blocks {
            if let NSTerminatorKind::Return(Some(op)) = &b.terminator.kind {
                let lty = self.body.locals[op.local.index_usize()].ty;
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

    // ----- locals and parameters -----

    fn classify_locals(&mut self) -> LResult<()> {
        let db = self.db();
        let nparams = self.func.params(db).count();
        // Parameters, by position.
        let mut param_local: Vec<Option<usize>> = vec![None; nparams];
        for (i, l) in self.body.locals.iter().enumerate() {
            if let Some(hir::analysis::ty::ty_check::LocalBinding::Param { idx, .. }) = l.source
                && idx < nparams
            {
                param_local[idx] = Some(i);
            }
        }
        for idx in 0..nparams {
            let li = param_local[idx].ok_or_else(|| format!("parameter {idx} has no local"))?;
            let lty = self.body.locals[li].ty;
            if self.lw.is_erased_ty(lty) {
                return Err(format!("parameter {idx} has no runtime representation"));
            }
            let by_ref = lty.as_capability(db).is_some_and(|(k, _)| {
                matches!(
                    k,
                    hir::analysis::ty::ty_def::CapabilityKind::Mut
                        | hir::analysis::ty::ty_def::CapabilityKind::Ref
                )
            });
            let ty = self.lw.lower_ty(lty)?;
            let pname = self
                .func
                .params(db)
                .nth(idx)
                .and_then(|p| p.name(db))
                .map(|n| n.data(db).to_string())
                .unwrap_or_else(|| format!("p{idx}"));
            self.params.push(Param {
                name: pname,
                ty,
                by_ref,
            });
            self.param_of_idx.insert(idx, idx);
        }
        // Everything else.
        let mut slots = Vec::new();
        for (i, l) in self.body.locals.iter().enumerate() {
            let slot = if let Some(hir::analysis::ty::ty_check::LocalBinding::Param { idx, .. }) =
                l.source
                && idx < nparams
                && param_local[idx] == Some(i)
            {
                if self.params[idx].by_ref {
                    Slot::RefParam(idx)
                } else {
                    Slot::Param(idx)
                }
            } else if matches!(l.lowering, NormalizedBindingLowering::Erased)
                || self.lw.is_erased_ty(l.ty)
            {
                Slot::Erased
            } else if l.ty.as_capability(db).is_some_and(|(k, _)| {
                matches!(
                    k,
                    hir::analysis::ty::ty_def::CapabilityKind::Mut
                        | hir::analysis::ty::ty_def::CapabilityKind::Ref
                )
            }) {
                Slot::Carrier
            } else {
                match &l.lowering {
                    NormalizedBindingLowering::ValueLocal { place } => {
                        match place.root {
                            NSPlaceRoot::Root(r) => match self.body.borrow_roots.get(r.index_usize()) {
                                Some(NBorrowRoot::LocalSlot { local }) if local.index_usize() == i => {}
                                Some(NBorrowRoot::Provider { .. }) => {
                                    return Err(format!(
                                        "local {i} is backed by an effect provider, which is not supported"
                                    ));
                                }
                                other => {
                                    return Err(format!(
                                        "local {i} is backed by a place that is not its own: {other:?}"
                                    ));
                                }
                            },
                            NSPlaceRoot::CarrierDerefLocal(_) => {
                                return Err(format!("local {i} is backed by a dereferenced carrier"));
                            }
                        }
                        let ty = self.lw.lower_ty(l.ty)?;
                        self.locals.push(LocalDecl {
                            name: format!("v{i}"),
                            ty,
                        });
                        Slot::Local(self.locals.len() - 1)
                    }
                    NormalizedBindingLowering::CarrierLocal { provider: None, .. } => {
                        // A place carrier of a plain value: it holds the value.
                        let ty = self.lw.lower_ty(l.ty)?;
                        self.locals.push(LocalDecl {
                            name: format!("v{i}"),
                            ty,
                        });
                        Slot::Local(self.locals.len() - 1)
                    }
                    NormalizedBindingLowering::PlaceBoundValue { place, .. } => {
                        // The place is rebuilt each time it is read.
                        Slot::Alias(place.clone())
                    }
                    NormalizedBindingLowering::CarrierLocal { .. } => {
                        return Err(format!("local {i} is an effect provider carrier"));
                    }
                    NormalizedBindingLowering::Erased => Slot::Erased,
                }
            };
            slots.push(slot);
        }
        self.slots = slots;
        Ok(())
    }

    fn local_ty(&self, local: usize) -> TyId<'db> {
        self.body.locals[local].ty
    }

    fn value_ty(&self, local: usize) -> TyId<'db> {
        let ty = self.local_ty(local);
        ty.as_capability(self.db()).map(|(_, t)| t).unwrap_or(ty)
    }

    fn new_temp(&mut self, ty: Ty) -> usize {
        self.temps += 1;
        self.locals.push(LocalDecl {
            name: format!("t{}", self.temps),
            ty,
        });
        self.locals.len() - 1
    }

    /// The value of a local as an expression.
    fn value_of(&self, local: usize) -> LResult<Expr> {
        if let Some(c) = self.const_of.get(&local) {
            return Ok(c.clone());
        }
        match &self.slots[local] {
            Slot::Local(g) => Ok(Expr::Read(Place::local(*g))),
            Slot::Param(p) => Ok(Expr::Read(Place::param(*p))),
            Slot::Alias(p) => Ok(Expr::Read(self.place(p)?)),
            Slot::Erased => Err(format!("local {local} has no runtime value but is used as a value")),
            Slot::Carrier | Slot::RefParam(_) => Err(format!(
                "a borrow (local {local}) is used as a value, not as a direct call argument"
            )),
        }
    }

    fn place(&self, p: &NSPlace<'db>) -> LResult<Place> {
        let mut out = match &p.root {
            NSPlaceRoot::Root(r) => match self.body.borrow_roots.get(r.index_usize()) {
                Some(NBorrowRoot::Param { param_idx, .. }) => {
                    Place::param(*self.param_of_idx.get(&(*param_idx as usize)).ok_or("unknown parameter")?)
                }
                Some(NBorrowRoot::LocalSlot { local }) => match &self.slots[local.index_usize()] {
                    Slot::Local(g) => Place::local(*g),
                    Slot::Param(p) => Place::param(*p),
                    other => {
                        return Err(format!(
                            "place rooted at local {} which is {other:?}",
                            local.index_usize()
                        ));
                    }
                },
                Some(NBorrowRoot::Provider { .. }) => {
                    return Err("places in effect providers are not supported".into());
                }
                None => return Err("place with an unknown root".into()),
            },
            NSPlaceRoot::CarrierDerefLocal(l) => self.carrier_place(l.index_usize())?,
        };
        for step in p.path.iter() {
            match step {
                Projection::Field(i) => out.path.push(Step::Field(*i)),
                Projection::Index(IndexSource::Dynamic(l)) => {
                    out.path.push(Step::Index(Box::new(self.value_of(l.index_usize())?)));
                }
                Projection::Index(IndexSource::Constant(c)) => {
                    out.path.push(Step::Index(Box::new(Expr::ConstU32(*c as u32))));
                }
                other => {
                    return Err(format!("place projection {other:?} is not supported"));
                }
            }
        }
        Ok(out)
    }

    fn carrier_place(&self, local: usize) -> LResult<Place> {
        match &self.slots[local] {
            Slot::RefParam(p) | Slot::Param(p) => Ok(Place::param(*p)),
            Slot::Local(g) => Ok(Place::local(*g)),
            Slot::Carrier => self
                .carriers
                .get(&local)
                .cloned()
                .ok_or_else(|| format!("borrow in local {local} has no known place")),
            other => Err(format!("local {local} is not a borrow ({other:?})")),
        }
    }

    /// Record the place of every borrow carrier. A carrier is assigned by a
    /// `Borrow` or by a copy of another carrier.
    fn find_carriers(&mut self) -> LResult<()> {
        let mut assigned: HashSet<usize> = HashSet::new();
        for _ in 0..4 {
            for bi in 0..self.body.blocks.len() {
                for si in 0..self.body.blocks[bi].stmts.len() {
                    let NSStmtKind::Assign { dst, expr } = self.body.blocks[bi].stmts[si].kind.clone() else {
                        continue;
                    };
                    let d = dst.index_usize();
                    if !matches!(self.slots[d], Slot::Carrier) {
                        continue;
                    }
                    let place = match &expr {
                        NExpr::Borrow { place, .. } => self.place(place),
                        NExpr::Use(op) => self.carrier_place(op.local.index_usize()),
                        other => {
                            return Err(format!("borrow local {d} is assigned from {other:?}"));
                        }
                    };
                    if let Ok(place) = place {
                        if let Some(prev) = self.carriers.get(&d)
                            && *prev != place
                            && assigned.contains(&d)
                        {
                            return Err(format!("borrow local {d} is assigned two different places"));
                        }
                        self.carriers.insert(d, place);
                        assigned.insert(d);
                    }
                }
            }
        }
        Ok(())
    }

    // ----- blocks -----

    fn lower_block(&mut self, bi: usize) -> LResult<CfgBlock> {
        let mut out: Vec<Stmt> = Vec::new();
        let nstmts = self.body.blocks[bi].stmts.len();
        for si in 0..nstmts {
            let kind = self.body.blocks[bi].stmts[si].kind.clone();
            match kind {
                NSStmtKind::Assign { dst, expr } => self.lower_assign(dst.index_usize(), &expr, &mut out)?,
                NSStmtKind::Store { dst, src } => {
                    let place = self.place(&dst)?;
                    if matches!(self.slots[src.local.index_usize()], Slot::Erased) {
                        continue;
                    }
                    let value = self.value_of(src.local.index_usize())?;
                    out.push(Stmt::Assign { place, value });
                }
            }
        }
        let term = match self.body.blocks[bi].terminator.kind.clone() {
            NSTerminatorKind::Goto(t) => Term::Goto(t.index_usize()),
            NSTerminatorKind::Branch { cond, then_bb, else_bb } => Term::Branch {
                cond: self.value_of(cond.local.index_usize())?,
                then_bb: then_bb.index_usize(),
                else_bb: else_bb.index_usize(),
            },
            NSTerminatorKind::Return(None) => Term::Return(None),
            NSTerminatorKind::Return(Some(op)) => {
                if matches!(self.slots[op.local.index_usize()], Slot::Erased) {
                    Term::Return(None)
                } else {
                    Term::Return(Some(self.value_of(op.local.index_usize())?))
                }
            }
            NSTerminatorKind::MatchEnum { .. } => {
                return Err("enum matches are not supported".into());
            }
        };
        Ok(CfgBlock { stmts: out, term })
    }

    fn assign_local(&mut self, dst: usize, value: Expr, out: &mut Vec<Stmt>) -> LResult<()> {
        match &self.slots[dst] {
            Slot::Local(g) => out.push(Stmt::Assign {
                place: Place::local(*g),
                value,
            }),
            Slot::Alias(p) => {
                // The local names a place that already holds the value.
                let place = self.place(p)?;
                if value != Expr::Read(place) {
                    return Err(format!("local {dst} aliases a place but is assigned a computed value"));
                }
            }
            other => return Err(format!("cannot assign to local {dst} ({other:?})")),
        }
        Ok(())
    }

    fn lower_assign(&mut self, dst: usize, expr: &NExpr<'db>, out: &mut Vec<Stmt>) -> LResult<()> {
        let erased = matches!(self.slots[dst], Slot::Erased);
        match expr {
            NExpr::Call { callee, args, effect_args, .. } => {
                if !effect_args.is_empty() {
                    return Err("calls with effect arguments are not supported".into());
                }
                self.lower_call(dst, callee.key, args, out)
            }
            _ if erased => Ok(()),
            NExpr::Borrow { .. } => {
                if matches!(self.slots[dst], Slot::Carrier) {
                    Ok(())
                } else {
                    Err("a borrow that is not held by a carrier is not supported".into())
                }
            }
            NExpr::Use(op) if matches!(self.slots[dst], Slot::Carrier) => {
                let _ = op;
                Ok(())
            }
            NExpr::Use(op) => {
                let v = self.value_of(op.local.index_usize())?;
                self.assign_local(dst, v, out)
            }
            NExpr::ReadPlace { place, .. } => {
                let p = self.place(place)?;
                self.assign_local(dst, Expr::Read(p), out)
            }
            NExpr::Const(c) => {
                let id = match c {
                    SConst::Value(id) => *id,
                    SConst::Ref(cref) => eval_const_ref(self.db(), *cref)
                        .map_err(|e| format!("constant evaluation failed: {e:?}"))?,
                };
                let v = self.lw.const_expr(id)?;
                self.assign_local(dst, v, out)
            }
            NExpr::Unary { op, value } => {
                let prim = match op {
                    HUnOp::Minus => PrimOp::Neg,
                    HUnOp::Not => PrimOp::Not,
                    HUnOp::BitNot => PrimOp::BitNot,
                    other => return Err(format!("unary operator {other:?} is not supported")),
                };
                let num = self.lw.num_of(self.value_ty(value.local.index_usize()))?;
                let a = self.value_of(value.local.index_usize())?;
                let e = self.prim(prim, num, vec![a], out)?;
                self.assign_local(dst, e, out)
            }
            NExpr::Binary { op, lhs, rhs } => {
                let prim = match op {
                    HBinOp::Arith(a) => match a {
                        ArithBinOp::Add => PrimOp::Add,
                        ArithBinOp::Sub => PrimOp::Sub,
                        ArithBinOp::Mul => PrimOp::Mul,
                        ArithBinOp::Div => PrimOp::Div,
                        ArithBinOp::Rem => PrimOp::Rem,
                        ArithBinOp::BitAnd => PrimOp::And,
                        ArithBinOp::BitOr => PrimOp::Or,
                        ArithBinOp::BitXor => PrimOp::Xor,
                        ArithBinOp::LShift => PrimOp::Shl,
                        ArithBinOp::RShift => PrimOp::Shr,
                        other => return Err(format!("operator {other:?} is not supported")),
                    },
                    HBinOp::Comp(c) => match c {
                        CompBinOp::Eq => PrimOp::Eq,
                        CompBinOp::NotEq => PrimOp::Ne,
                        CompBinOp::Lt => PrimOp::Lt,
                        CompBinOp::LtEq => PrimOp::Le,
                        CompBinOp::Gt => PrimOp::Gt,
                        CompBinOp::GtEq => PrimOp::Ge,
                    },
                    HBinOp::Logical(LogicalBinOp::And) => PrimOp::And,
                    HBinOp::Logical(LogicalBinOp::Or) => PrimOp::Or,
                    other => return Err(format!("operator {other:?} is not supported")),
                };
                let num = self.lw.num_of(self.value_ty(lhs.local.index_usize()))?;
                let a = self.value_of(lhs.local.index_usize())?;
                let b = self.value_of(rhs.local.index_usize())?;
                let e = self.prim(prim, num, vec![a, b], out)?;
                self.assign_local(dst, e, out)
            }
            NExpr::Cast { value, to } => {
                let from = self.lw.num_of(self.value_ty(value.local.index_usize()))?;
                let to = self.lw.num_of(*to)?;
                let a = self.value_of(value.local.index_usize())?;
                let e = self.cast(from, to, a)?;
                self.assign_local(dst, e, out)
            }
            NExpr::ArrayRepeat { ty, value } => {
                let Ty::Array { elem, len } = self.lw.lower_ty(*ty)? else {
                    return Err("array repeat of a non-array type".into());
                };
                let v = self.value_of(value.local.index_usize())?;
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
                    vals.push(self.value_of(f.local.index_usize())?);
                }
                let e = match t {
                    Ty::Struct(id) => Expr::MakeStruct { id, fields: vals },
                    Ty::Array { elem, .. } => Expr::MakeArray { elem: *elem, items: vals },
                    other => return Err(format!("aggregate of type {other}")),
                };
                self.assign_local(dst, e, out)
            }
            NExpr::EnumMake { .. }
            | NExpr::GetEnumTag { .. }
            | NExpr::IsEnumVariant { .. }
            | NExpr::ExtractEnumField { .. } => Err("enums are not supported".into()),
            NExpr::CodeRegionRef { .. }
            | NExpr::CodeRegionOffset { .. }
            | NExpr::CodeRegionLen { .. } => Err("code regions are not supported".into()),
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
        let BodyOwner::Func(func) = callee.owner(db) else {
            return Err("call to something that is not a function".into());
        };
        if let Some((prim, aug)) = self.classify(func) {
            return self.lower_prim_call(dst, prim, aug, args, out);
        }
        if func.body(db).is_none() {
            let who = owner_name(db, callee.owner(db));
            return Err(format!(
                "call to `{who}`, which has no body here (an unresolved trait method or an unsupported extern)"
            ));
        }
        let inst = get_or_build_semantic_instance(db, callee);
        let id = self
            .lw
            .lower_instance(inst)
            .map_err(|d| format!("in callee `{}`: {}", d.function, d.message))?;
        let params = self.lw.module.functions[id].params.clone();
        // Erased arguments (unit) were not parameters; skip them.
        let live: Vec<&NOperand> = args
            .iter()
            .filter(|a| !matches!(self.slots[a.local.index_usize()], Slot::Erased))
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
                Arg::Ref(self.carrier_place(a.local.index_usize())?)
            } else {
                Arg::Value(self.value_of(a.local.index_usize())?)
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

    /// Classify a callee that is a primitive operation.
    /// Returns the operation and whether it is an augmented assignment.
    fn classify(&self, func: Func<'db>) -> Option<(PrimOp, bool)> {
        let db = self.db();
        let method = func.name(db).to_opt()?.data(db).clone();
        if func.is_extern(db) {
            return classify_extern(&method).map(|p| (p, false));
        }
        // Either the declaration of a core trait method, or an impl of it in core.
        let trait_ = match func.containing_trait(db) {
            Some(t) if func.body(db).is_none() => t,
            Some(_) => return None,
            None => match func.scope().parent_item(db) {
                Some(hir::hir_def::ItemKind::ImplTrait(it)) => it.trait_def(db)?,
                _ => return None,
            },
        };
        if func.top_mod(db).ingot(db).kind(db) != IngotKind::Core
            && trait_.top_mod(db).ingot(db).kind(db) != IngotKind::Core
        {
            return None;
        }
        if trait_.top_mod(db).ingot(db).kind(db) != IngotKind::Core {
            return None;
        }
        let tname = trait_.name(db).to_opt()?.data(db).clone();
        let t = tname.as_str();
        let m = method.as_str();
        Some(match (t, m) {
            ("Add", "add") => (PrimOp::Add, false),
            ("Sub", "sub") => (PrimOp::Sub, false),
            ("Mul", "mul") => (PrimOp::Mul, false),
            ("Div", "div") => (PrimOp::Div, false),
            ("Rem", "rem") => (PrimOp::Rem, false),
            ("BitAnd", "bitand") => (PrimOp::And, false),
            ("BitOr", "bitor") => (PrimOp::Or, false),
            ("BitXor", "bitxor") => (PrimOp::Xor, false),
            ("Shl", "shl") => (PrimOp::Shl, false),
            ("Shr", "shr") => (PrimOp::Shr, false),
            ("Eq", "eq") => (PrimOp::Eq, false),
            ("Eq", "ne") => (PrimOp::Ne, false),
            ("Ord", "lt") => (PrimOp::Lt, false),
            ("Ord", "le") => (PrimOp::Le, false),
            ("Ord", "gt") => (PrimOp::Gt, false),
            ("Ord", "ge") => (PrimOp::Ge, false),
            ("Neg", "neg") => (PrimOp::Neg, false),
            ("Not", "not") => (PrimOp::Not, false),
            ("BitNot", "bit_not") => (PrimOp::BitNot, false),
            ("WrappingAdd", "wrapping_add") => (PrimOp::WrapAdd, false),
            ("WrappingSub", "wrapping_sub") => (PrimOp::WrapSub, false),
            ("WrappingMul", "wrapping_mul") => (PrimOp::WrapMul, false),
            ("AddAssign", "add_assign") => (PrimOp::Add, true),
            ("SubAssign", "sub_assign") => (PrimOp::Sub, true),
            ("MulAssign", "mul_assign") => (PrimOp::Mul, true),
            ("DivAssign", "div_assign") => (PrimOp::Div, true),
            ("RemAssign", "rem_assign") => (PrimOp::Rem, true),
            ("ShlAssign", "shl_assign") => (PrimOp::Shl, true),
            ("ShrAssign", "shr_assign") => (PrimOp::Shr, true),
            ("BitAndAssign", "bitand_assign") => (PrimOp::And, true),
            ("BitOrAssign", "bitor_assign") => (PrimOp::Or, true),
            ("BitXorAssign", "bitxor_assign") => (PrimOp::Xor, true),
            _ => return None,
        })
    }

    fn lower_prim_call(
        &mut self,
        dst: usize,
        prim: PrimOp,
        aug: bool,
        args: &[NOperand],
        out: &mut Vec<Stmt>,
    ) -> LResult<()> {
        if args.len() != prim.arity() {
            return Err(format!("{prim:?} called with {} arguments", args.len()));
        }
        let first = args[0].local.index_usize();
        if aug {
            // `x += y`: the first argument is a borrow of the place.
            let place = self.carrier_place(first)?;
            let num = self.lw.num_of(self.value_ty(first))?;
            let cur = Expr::Read(place.clone());
            let rhs = self.value_of(args[1].local.index_usize())?;
            let e = self.prim(prim, num, vec![cur, rhs], out)?;
            out.push(Stmt::Assign { place, value: e });
            return Ok(());
        }
        let num = self.lw.num_of(self.value_ty(first))?;
        let mut vals = Vec::new();
        for a in args {
            vals.push(self.value_of(a.local.index_usize())?);
        }
        // A shift count may have another type; it is only used as a count.
        let e = self.prim(prim, num, vals, out)?;
        if matches!(self.slots[dst], Slot::Erased) {
            return Ok(());
        }
        self.assign_local(dst, e, out)
    }

    fn fault_if(&mut self, cond: Expr, code: u32, why: &str, out: &mut Vec<Stmt>) {
        self.lw.faults.push((self.name.clone(), why.to_string()));
        out.push(Stmt::If {
            cond,
            then: vec![Stmt::Fault(code)],
            els: vec![],
        });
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
                if checked {
                    self.fault_if(
                        Expr::bin(BinOp::Eq, a.clone(), Expr::ConstI32(i32::MIN)),
                        FAULT_OVERFLOW,
                        "checked negation",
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
                let why = format!("checked {op:?}");
                match (num.kind, op) {
                    (U32, PrimOp::Add) if num.bits == 32 => {
                        self.fault_if(Expr::bin(BinOp::Lt, tv.clone(), a), FAULT_OVERFLOW, &why, out)
                    }
                    (U32, PrimOp::Sub) => {
                        self.fault_if(Expr::bin(BinOp::Gt, b, a), FAULT_OVERFLOW, &why, out)
                    }
                    (U32, PrimOp::Add | PrimOp::Mul) if num.bits < 32 => self.fault_if(
                        Expr::bin(BinOp::Gt, tv.clone(), Expr::ConstU32(num.mask().unwrap())),
                        FAULT_OVERFLOW,
                        &why,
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
                        self.fault_if(bad, FAULT_OVERFLOW, &why, out)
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
                        self.fault_if(bad, FAULT_OVERFLOW, &why, out)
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
                        self.fault_if(bad, FAULT_OVERFLOW, &why, out)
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
                let b_zero = Expr::bin(BinOp::Eq, b.clone(), zero.clone());
                if checked {
                    self.fault_if(b_zero, FAULT_DIV_ZERO, "checked division by zero", out);
                    Expr::bin(g, a, b)
                } else {
                    // The unchecked result of a division by zero is zero.
                    let safe = Expr::select(b_zero.clone(), one, b);
                    Expr::select(b_zero, zero, Expr::bin(g, a, safe))
                }
            }
            PrimOp::Shl | PrimOp::Shr => {
                let b = b_or(b)?;
                if num.kind == Bool {
                    return Err("shift of a boolean".into());
                }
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
        // Only compiler temporaries (not source variables, not flags) qualify.
        let source: Vec<bool> = {
            let mut s = vec![false; nloc];
            for (i, slot) in self.slots.iter().enumerate() {
                if let Slot::Local(g) = slot
                    && self.body.locals[i].source.is_some()
                {
                    s[*g] = true;
                }
            }
            s
        };
        let candidate: Vec<bool> = (0..nloc)
            .map(|g| {
                !source[g]
                    && defs[g] == 1
                    && uses[g] == 1
                    && def_block[g].is_some()
                    && use_blocks[g].iter().all(|&b| Some(b) == def_block[g])
                    && self.local_is_temp(g)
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
                {
                    pending.push((t, value.clone()));
                    continue;
                }
                // flush pending definitions that this statement could invalidate
                let writes = stmt_writes(&s);
                let mut keep = Vec::new();
                for (t, e) in pending.drain(..) {
                    if writes.iter().any(|w| expr_reads_var(&e, *w)) || stmt_has_effects(&s) {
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

    /// True for a GIR local that holds a compiler temporary (named `v{n}` for
    /// an unnamed semantic local, or `t{n}`).
    fn local_is_temp(&self, g: usize) -> bool {
        let n = &self.locals[g].name;
        n.starts_with('t') || n.starts_with('v')
    }
}

fn classify_extern(name: &str) -> Option<PrimOp> {
    let rest = name.strip_prefix("__")?;
    let (op, ty) = rest.rsplit_once('_')?;
    if !matches!(ty, "u8" | "u16" | "u32" | "usize" | "i32" | "bool") {
        return None;
    }
    Some(match op {
        "add" => PrimOp::WrapAdd,
        "sub" => PrimOp::WrapSub,
        "mul" => PrimOp::WrapMul,
        "div" => PrimOp::Div,
        "rem" => PrimOp::Rem,
        "shl" => PrimOp::Shl,
        "shr" => PrimOp::Shr,
        "bitand" => PrimOp::And,
        "bitor" => PrimOp::Or,
        "bitxor" => PrimOp::Xor,
        "eq" => PrimOp::Eq,
        "ne" => PrimOp::Ne,
        "lt" => PrimOp::Lt,
        "le" => PrimOp::Le,
        "gt" => PrimOp::Gt,
        "ge" => PrimOp::Ge,
        "bitnot" => PrimOp::BitNot,
        "neg" => PrimOp::Neg,
        _ => return None,
    })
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

fn stmt_has_effects(s: &Stmt) -> bool {
    matches!(s, Stmt::Call { .. } | Stmt::Fault(_) | Stmt::If { .. })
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
        _ => {}
    }
}

/// Small helper trait: cranelift entity ids as `usize`.
trait IdxUsize {
    fn index_usize(self) -> usize;
}

impl IdxUsize for hir::analysis::semantic::SLocalId {
    fn index_usize(self) -> usize {
        self.as_u32() as usize
    }
}

impl IdxUsize for hir::analysis::semantic::SBlockId {
    fn index_usize(self) -> usize {
        self.as_u32() as usize
    }
}

impl IdxUsize for hir::analysis::semantic::NBorrowRootId {
    fn index_usize(self) -> usize {
        self.as_u32() as usize
    }
}

impl<'a, 'db> FnLower<'a, 'db> {
    /// A compiler temporary that is assigned a scalar constant once and is
    /// never written another way stands for that constant everywhere. The
    /// assignment itself becomes dead and is removed later.
    fn find_const_temps(&mut self) -> LResult<()> {
        let n = self.body.locals.len();
        let mut defs = vec![0usize; n];
        let mut consts: Vec<Option<SConst<'db>>> = vec![None; n];
        let root_local = |this: &Self, p: &NSPlace<'db>| -> Option<usize> {
            match &p.root {
                NSPlaceRoot::Root(r) => match this.body.borrow_roots.get(r.index_usize()) {
                    Some(NBorrowRoot::LocalSlot { local }) => Some(local.index_usize()),
                    _ => None,
                },
                NSPlaceRoot::CarrierDerefLocal(l) => Some(l.index_usize()),
            }
        };
        for b in &self.body.blocks {
            for s in &b.stmts {
                match &s.kind {
                    NSStmtKind::Assign { dst, expr } => {
                        let d = dst.index_usize();
                        defs[d] += 1;
                        if let NExpr::Const(c) = expr {
                            consts[d] = Some(c.clone());
                        }
                        if let NExpr::Borrow { place, .. } = expr
                            && let Some(l) = root_local(self, place)
                        {
                            defs[l] += 2;
                        }
                    }
                    NSStmtKind::Store { dst, .. } => {
                        if let Some(l) = root_local(self, dst) {
                            defs[l] += 2;
                        }
                    }
                }
            }
        }
        for i in 0..n {
            if defs[i] != 1 || self.body.locals[i].source.is_some() {
                continue;
            }
            let (Some(c), Slot::Local(_)) = (&consts[i], &self.slots[i]) else {
                continue;
            };
            let id = match c {
                SConst::Value(id) => *id,
                SConst::Ref(cref) => match eval_const_ref(self.db(), *cref) {
                    Ok(id) => id,
                    Err(_) => continue,
                },
            };
            if let Ok(e @ (Expr::ConstBool(_) | Expr::ConstU32(_) | Expr::ConstI32(_))) =
                self.lw.const_expr(id)
            {
                self.const_of.insert(i, e);
            }
        }
        Ok(())
    }
}
