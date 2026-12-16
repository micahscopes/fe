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
//! * A read-only projection of private function storage or of an admitted
//!   grant, with an inert slide, returns a snapshot at the yield. The caller
//!   holds that data in a local place for the grant.
//! * Operators on primitives are built-in operations that carry their
//!   overflow behaviour. Core numeric externs and primitive IntDowncast truncation
//!   are recognized by resolved declaration. Other numeric methods lower as calls.
//! * What can fault becomes a test and `Stmt::Fault(code)` (`FaultKind` has the codes): an
//!   operation with `Overflow::Checked`, a division or remainder by zero (in both overflow
//!   modes), a signed `MIN / -1` in checked mode, a `CheckIndex` statement, an access of a
//!   stage buffer at or past its length, and a `Fail` terminator. Tests decided from literals
//!   are folded during lowering. How a fault propagates is the printer's business: GIR has
//!   the abort of the invocation.

use std::collections::{BTreeMap, HashMap, HashSet};

use common::diagnostics::Span;
use common::ingot::IngotKind;
use hir::analysis::{
    diagnostics::SpannedHirAnalysisDb,
    semantic::{
        BinaryOp as SBinaryOp, CarrierBase, DropStep, EvalOutcome, ExecutableBlock, FailReason,
        NBlock, NDataPath, NDataProjection, NDropTarget, NExpr, NIndex, NOperand, NPlace,
        NPlaceBase, NRootId, NRootKind, NStatementKind, NSuccessor, NTerminatorKind,
        NValueDefinition, NValueId, NormalizedBody, Overflow, RuntimeNormalizedArtifacts, SConst,
        SemConstId, SemConstScalar, SemConstValue, SemOrigin, SemanticInstance,
        SemanticInstanceKey, UnaryOp as SUnaryOp, VariantIndex,
        capability::semantics::contains_capability, check_semantic_accesses,
        diagnostics::span_for_origin_from_body, eval_const_ref, normalize_runtime_semantic_body,
        root_semantic_instance_key, runtime_drop_elaboration, typed_body_template,
    },
    ty::{
        adt_def::AdtRef,
        corelib::{
            NumericExternIntrinsic, RuntimeBuiltinFuncKind, concrete_usize,
            core_numeric_const_intrinsic, resolve_core_trait, resolve_std_trait,
            runtime_builtin_func_kind,
        },
        drop_glue::{adt_drop_impl, implements_drop},
        provider::AddressSpace,
        shape::Shape,
        ty_check::{BodyOwner, EffectParamSite, LocalBinding},
        ty_def::{BorrowKind, CapabilityKind, ClosureDef, ClosureTy, PrimTy, TyBase, TyData, TyId},
    },
};
use hir::hir_def::attr::ArithmeticMode;
use hir::hir_def::{ArithBinOp, CompBinOp, Func};
use hir::semantic::EffectEnvView;
use hir::span::LazySpan;
use num_traits::ToPrimitive;

use crate::gir::*;
use crate::structure::{Cfg, CfgBlock, Term, structure};

const UNSUPPORTED_PROJECTION_SHAPE: &str =
    "only a single read-only projection of represented data is supported";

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
    stage_access(db, func).map(|(manifest, _)| manifest)
}

// Wire access is deliberately coarser than source authority. A WGSL
// read_write binding can represent a write-only Fe effect.
#[derive(Default)]
struct StageRights {
    invocation: bool,
    readable: HashSet<u32>,
}

impl StageRights {
    fn invocation(&self) -> LResult<()> {
        self.invocation
            .then_some(())
            .ok_or_else(|| "stage does not declare Invocation".into())
    }

    fn read(&self, slot: u32) -> LResult<()> {
        self.readable
            .contains(&slot)
            .then_some(())
            .ok_or_else(|| format!("slot {slot} is not declared readable"))
    }
}

fn stage_access<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
) -> Result<(Option<Manifest>, StageRights), LowerDiag> {
    let mut rights = StageRights::default();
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
            rights.invocation |= Some(def) == invocation;
            is_stage |= rights.invocation;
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
        if !is_write {
            rights.readable.insert(slot);
        }
        match by_slot.get_mut(&slot) {
            None => {
                by_slot.insert(
                    slot,
                    Binding {
                        slot,
                        elem,
                        access: if is_write {
                            Access::ReadWrite
                        } else {
                            Access::Read
                        },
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
    let manifest = is_stage.then(|| Manifest {
        buffers: by_slot.into_values().collect(),
        status: false,
    });
    Ok((manifest, rights))
}

/// Lower an ordinary function or an effect-based compute stage.
pub fn lower_function_with<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    options: Options,
) -> Result<Lowered, LowerDiag> {
    lower_root(db, func, options, false)
}

/// Compile a register map with the same read-only authority as a table lane.
/// Supply the lesser of the enabled invocation and X-axis limits.
pub fn lower_register_grid<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    grid: crate::exchange::RegisterGrid,
    max_threads: u32,
) -> Result<String, LowerDiag> {
    let lowered = lower_root(db, func, Options::default(), true)?;
    crate::wgsl::register_grid(&lowered.module, lowered.root, grid, max_threads).map_err(|error| {
        LowerDiag {
            function: func_name(db, func),
            message: error.to_string(),
        }
    })
}

/// Compile a lane with one immutable parameter table. The table is a
/// source-level ability, never an implicit permission on a pure entry.
pub fn lower_table_exchange<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    depth: u32,
) -> Result<String, LowerDiag> {
    lower_striped_exchange(db, func, depth, 1, 64)
}

/// Interleave 1, 2, 4 or 8 logical tiles in a physical workgroup.
/// Supply the lesser of the enabled X-axis and workgroup invocation
/// limits. Dispatch 2^(depth-7) / tiles workgroups along X. Scratch
/// stays below the WebGPU baseline even at eight tiles.
pub fn lower_striped_exchange<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    depth: u32,
    tiles: u32,
    max_threads: u32,
) -> Result<String, LowerDiag> {
    lower_table_layout(
        db,
        func,
        depth,
        tiles,
        max_threads,
        crate::exchange::TableHeader::Inline,
    )
}

/// Bind the digit position at group 0 binding 3. Only the generated
/// wrapper reads it. The Fe lane retains exactly its table read right.
pub fn lower_split_exchange<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    depth: u32,
    tiles: u32,
    max_threads: u32,
) -> Result<String, LowerDiag> {
    lower_table_layout(
        db,
        func,
        depth,
        tiles,
        max_threads,
        crate::exchange::TableHeader::Separate,
    )
}

/// Specialize a split-header exchange to one input digit. Keep checking
/// its dispatch header so a stale schedule cannot publish a permutation.
pub fn lower_split_exchange_at<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    depth: u32,
    tiles: u32,
    max_threads: u32,
    start: u32,
) -> Result<String, LowerDiag> {
    lower_table_layout(
        db,
        func,
        depth,
        tiles,
        max_threads,
        crate::exchange::TableHeader::At(start),
    )
}

fn lower_table_layout<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    depth: u32,
    tiles: u32,
    max_threads: u32,
    header: crate::exchange::TableHeader,
) -> Result<String, LowerDiag> {
    lower_table_with(
        db,
        func,
        depth,
        tiles,
        max_threads,
        header,
        crate::wgsl::emit_exchange,
    )
}

/// Lower and authorize the lane once, then let the selected consumer
/// choose its artifact type. Consumers never receive unchecked Fe effects.
pub fn lower_table_with<'db, T, E: std::fmt::Display>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    depth: u32,
    tiles: u32,
    max_threads: u32,
    header: crate::exchange::TableHeader,
    emit: impl FnOnce(crate::exchange::CheckedExchange<'_>) -> Result<T, E>,
) -> Result<T, LowerDiag> {
    if tiles > max_threads / 64 {
        return Err(LowerDiag {
            function: func_name(db, func),
            message: "exchange exceeds enabled workgroup limits".into(),
        });
    }
    let lowered = lower_root(db, func, Options::default(), true)?;
    let checked = crate::exchange::check(
        &lowered.module,
        lowered.root,
        7,
        Some(depth),
        Some(header),
        tiles,
    )
    .map_err(|message| LowerDiag {
        function: func_name(db, func),
        message,
    })?;
    emit(checked).map_err(|error| LowerDiag {
        function: func_name(db, func),
        message: error.to_string(),
    })
}

fn lower_root<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    options: Options,
    table_lane: bool,
) -> Result<Lowered, LowerDiag> {
    let fname = func_name(db, func);
    let (manifest, rights) = stage_access(db, func)?;
    if table_lane
        && (rights.invocation
            || !matches!(
                manifest.as_ref().map(|m| m.buffers.as_slice()),
                Some([Binding {
                    slot: 2,
                    elem: Ty::U32,
                    access: Access::Read
                }])
            ))
    {
        return Err(LowerDiag {
            function: fname,
            message: "exchange requires only ReadBuffer<2, u32>".into(),
        });
    }
    if !table_lane && manifest.is_some() && func.params(db).count() != 0 {
        return Err(LowerDiag {
            function: fname,
            message: "a compute stage takes no arguments: its inputs are the abilities in `uses`"
                .into(),
        });
    }
    let key =
        root_semantic_instance_key(db, BodyOwner::Func(func, None)).map_err(|e| LowerDiag {
            function: fname.clone(),
            message: format!("no root semantic instance: {e:?}"),
        })?;
    let inst = SemanticInstance::new(db, key);
    if inst.return_shape(db).is_some() {
        return Err(LowerDiag {
            function: fname,
            message: "a projection can only be lowered as a callee".into(),
        });
    }
    let mut lw = Lowerer::new(db, options, manifest.clone());
    lw.rights = rights;
    let root = lw.lower_instance(inst)?;
    // Whether a fault is reachable from the root decides whether the shader has a status binding.
    // The collective wrapper owns the entry. Never register the lane as a stage.
    let mut manifest = if table_lane { None } else { manifest };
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

/// Lower a function as a scalar test kernel with host input and output buffers.
pub fn lower_scalar_kernel_with<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    func: Func<'db>,
    options: Options,
) -> Result<Lowered, LowerDiag> {
    let mut lowered = lower_function_with(db, func, options)?;
    let kernel = &lowered.module.functions[lowered.root];
    let fail = |message: &str| LowerDiag {
        function: func_name(db, func),
        message: func.span().name().resolve(db).map_or_else(
            || message.to_string(),
            |span| format!("{}: {message}", source_location(db, &span)),
        ),
    };
    if kernel
        .ret
        .as_ref()
        .is_some_and(|ty| lowered.module.contains_enum(ty))
        || kernel
            .params
            .iter()
            .any(|p| lowered.module.contains_enum(&p.ty))
    {
        return Err(fail("enum values cannot be used in compute entry buffers"));
    }
    if lowered.manifest.is_some() {
        return Err(fail(
            "a scalar test kernel uses the input and output buffers of its wrapper",
        ));
    }
    if kernel.ret.is_none() {
        return Err(fail("a scalar test kernel must return a represented value"));
    }
    if kernel.params.iter().any(|p| p.by_ref) {
        return Err(fail("a scalar test kernel takes its parameters by value"));
    }
    lowered.module.entry = Some(ComputeEntry {
        kernel: lowered.root,
    });
    Ok(lowered)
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
        BodyOwner::Closure { .. } => "closure".into(),
        other => format!("{other:?}"),
    }
}

fn closure_name<'db>(db: &'db dyn SpannedHirAnalysisDb, def: ClosureDef<'db>) -> String {
    let parent = def
        .body
        .containing_func(db)
        .map_or_else(|| "<unknown>".into(), |func| func_name(db, func));
    let name = format!("{parent}::closure");
    let Some(span) = def.expr.span(def.body).resolve(db) else {
        return name;
    };
    format!("{name} at {}", source_location(db, &span))
}

fn source_location(db: &dyn SpannedHirAnalysisDb, span: &Span) -> String {
    let text = span.file.text(db);
    let start = usize::from(span.range.start());
    let before = &text[..start];
    let line = before.bytes().filter(|&byte| byte == b'\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap().chars().count() + 1;
    let path = span.file.path(db);
    let url = span.file.url(db);
    let path = path
        .as_ref()
        .map(|path| path.as_str())
        .or_else(|| {
            url.as_ref()
                .and_then(|url| url.path_segments()?.next_back())
        })
        .unwrap_or("<source>");
    format!("{path}:{line}:{column}")
}

fn closure_capture_error<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    closure: ClosureTy<'db>,
    index: usize,
    reason: String,
) -> String {
    let def = closure.def(db);
    let name = BodyOwner::closure_parent(db, def).and_then(|parent| {
        let template = typed_body_template(db, parent);
        let body = &template.body;
        let capture = body.closure_info(def.expr)?.captures.get(index)?;
        body.references_by_binding(capture.binding)
            .into_iter()
            .find_map(|expr| {
                let span = body
                    .expr_binding_def_span_in_body(db, def.body, expr)?
                    .resolve(db)?;
                let start = usize::from(span.range.start());
                let end = usize::from(span.range.end());
                let name = span.file.text(db).get(start..end)?;
                (!name.is_empty()).then_some(name)
            })
    });
    let capture = name.map_or_else(
        || format!("capture {index}"),
        |name| format!("capture `{name}` (index {index})"),
    );
    format!("{} {capture}: {reason}", closure_name(db, def))
}

type LResult<T> = Result<T, String>;

struct Lowerer<'db> {
    db: &'db dyn SpannedHirAnalysisDb,
    options: Options,
    module: Module,
    structs: HashMap<TyId<'db>, StructId>,
    enums: HashMap<StructId, EnumLayout<'db>>,
    laying_out: HashSet<TyId<'db>>,
    funcs: HashMap<SemanticInstanceKey<'db>, (FuncId, bool)>,
    stats: LowerStats,
    rights: StageRights,
    /// The buffers of the stage being lowered; none when the root is not a stage.
    manifest: Option<Manifest>,
    /// The functions that write a buffer, directly or through a callee.
    buf_writers: HashSet<FuncId>,
    /// The functions that contain a loop, directly or through a callee.
    looping: HashSet<FuncId>,
}

struct EnumLayout<'db> {
    variants: Vec<Option<VariantLayout<'db>>>,
}

struct VariantLayout<'db> {
    first: usize,
    fields: Vec<TyId<'db>>,
}

fn variant_is_possible<'db>(
    db: &'db dyn SpannedHirAnalysisDb,
    inst: SemanticInstance<'db>,
    ty: TyId<'db>,
    index: usize,
) -> bool {
    !ty.is_enum_variant_uninhabited_in(
        db,
        index,
        Some(inst.key(db).owner(db).scope()),
        inst.assumptions(db),
    )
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
    /// Caller-local storage holding the data of a read-only grant.
    Grant(usize),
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
    fn new(
        db: &'db dyn SpannedHirAnalysisDb,
        options: Options,
        manifest: Option<Manifest>,
    ) -> Self {
        Self {
            db,
            options,
            module: Module::default(),
            structs: HashMap::new(),
            enums: HashMap::new(),
            laying_out: HashSet::new(),
            funcs: HashMap::new(),
            stats: LowerStats::default(),
            manifest,
            rights: StageRights::default(),
            buf_writers: HashSet::new(),
            looping: HashSet::new(),
        }
    }

    fn lower_instance(&mut self, inst: SemanticInstance<'db>) -> Result<FuncId, LowerDiag> {
        let db = self.db;
        let key = inst.key(db);
        let owner = key.owner(db);
        let name = owner_name(db, owner);
        let diagnostic_name = || match owner {
            BodyOwner::Closure { def, .. } => closure_name(db, def),
            _ => name.clone(),
        };
        if let Some(&(id, done)) = self.funcs.get(&key) {
            if done {
                return Ok(id);
            }
            return Err(LowerDiag {
                function: diagnostic_name(),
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
            function: diagnostic_name(),
            message,
        })?;
        // Callees are finalized first because lowering rejects recursion.
        if self.options.forward_temps && stmts_may_loop(&f.body, &self.looping) {
            self.looping.insert(id);
        }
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
        let func = match owner {
            BodyOwner::Func(func, _) => Some(func),
            BodyOwner::Closure { ty, .. } => {
                if let Some(index) = ty
                    .params(db)
                    .iter()
                    .position(|shape| matches!(shape, Shape::Tuple(_)) && shape.has_access())
                {
                    return Err(format!(
                        "closure parameter {} is a product of accesses, which is not supported",
                        index + 1
                    ));
                }
                None
            }
            _ => {
                return Err(
                    "only functions and statically resolved closures can be lowered".into(),
                );
            }
        };
        if let Err(diag) = check_semantic_accesses(db, inst) {
            return Err(format!("semantic access checking failed: {diag}"));
        }
        let artifacts = normalize_runtime_semantic_body(db, inst).map_err(|failure| {
            format!(
                "semantic normalization failed: {:?}",
                failure.diagnostic().map(|d| &d.kind)
            )
        })?;
        self.lower_normalized_body(func, name, artifacts)
    }

    fn lower_normalized_body(
        &mut self,
        func: Option<Func<'db>>,
        name: &str,
        artifacts: RuntimeNormalizedArtifacts<'db>,
    ) -> LResult<(Function, bool)> {
        let db = self.db;
        let body = artifacts.body;
        let inst = body.owner;
        let key = inst.key(db);
        let owner = key.owner(db);
        if body.blocks.is_empty() {
            return Err("function has no body".into());
        }
        let flow = artifacts.executable;
        if matches!(flow.0[bidx(body.entry)], ExecutableBlock::Unreachable) {
            return Err("function has no inhabited GPU entry representation".into());
        }
        // The semantic query supplies raw successor positions. Also refine a
        // Boolean branch directly testing an enum variant (including `?`).
        let mut reachable = vec![None; body.blocks.len()];
        let mut work = vec![body.entry];
        while let Some(block) = work.pop() {
            let bi = bidx(block);
            if reachable[bi].is_some() {
                continue;
            }
            let data = &body.blocks[bi];
            let mut edges = match flow.0.get(bi) {
                // Runtime normalization may append an unreachable sink.
                None | Some(ExecutableBlock::Unreachable) => continue,
                Some(ExecutableBlock::Continues(edges)) => edges.to_vec(),
                _ => Vec::new(),
            };
            if let NTerminatorKind::Branch { cond, .. } = &data.terminator.kind
                && let [yes, no] = edges.as_mut_slice()
                && let Some((_, NExpr::IsEnumVariant { value, variant })) =
                    body.defining_expr(cond.value)
            {
                let operand_ty = body.values[vidx(value.value)].ty;
                let ty = operand_ty
                    .as_capability(db)
                    .map_or(operand_ty, |(_, ty)| ty);
                if let Some(en) = ty.as_enum(db) {
                    let index = usize::from(variant.0);
                    *yes &= variant_is_possible(db, inst, ty, index);
                    *no &= (0..en.len_variants(db))
                        .any(|i| i != index && variant_is_possible(db, inst, ty, i));
                }
            }
            work.extend(
                data.terminator
                    .kind
                    .successors()
                    .into_iter()
                    .zip(&edges)
                    .filter_map(|(target, &feasible)| feasible.then_some(target.block)),
            );
            reachable[bi] = Some(edges);
        }
        self.check_drops(&body, &flow.0, &reachable)?;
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
        let projection = match inst.return_shape(db) {
            None => None,
            Some(Shape::Access(BorrowKind::Ref, ty))
                if !self.is_erased_ty(*ty)
                    && ty.has_value_reading(db)
                    && !contains_capability(db, owner.scope(), inst.assumptions(db), *ty) =>
            {
                Some(self.lower_ty(inst, *ty)?)
            }
            Some(_) => {
                return Err(UNSUPPORTED_PROJECTION_SHAPE.into());
            }
        };
        let checked = owner.scope().arithmetic_mode(db) == ArithmeticMode::Checked;
        let nvalues = body.values.len();
        let nroots = body.roots.len();
        let mut fl = FnLower {
            lw: self,
            func,
            name: name.to_string(),
            body,
            flow: &flow.0,
            reachable,
            projection,
            checked,
            slots: vec![Slot::Erased; nvalues],
            root_slots: vec![RootSlot::Erased; nroots],
            locals: Vec::new(),
            params: Vec::new(),
            param_of_entry: HashMap::new(),
            writes: false,
            const_of: HashMap::new(),
            temp_roots: HashMap::new(),
            keep: HashSet::new(),
            temps: 0,
        };
        let mut closure_roots = HashMap::new();
        if func.is_none() {
            // ParamPlace names a source parameter index. In a closure, the
            // receiver and the first explicit parameter both have index zero.
            // Use the source local's position in the actual entry instead.
            let raw = inst.body(db);
            for (i, root) in fl.body.roots.iter().enumerate() {
                if matches!(root.kind, NRootKind::ParamPlace { .. })
                    && let Some(local) = artifacts
                        .layout_plan
                        .root_source(NRootId::from_u32(i as u32))
                    && let Some(param) = raw.entry_locals.iter().position(|input| *input == local)
                {
                    closure_roots.insert(i, param);
                }
            }
        }
        let f = fl.run(&closure_roots)?;
        Ok((f, fl.writes))
    }

    /// Use runtime drop elaboration before erasing values or skipping projection continuations.
    fn check_drops(
        &self,
        body: &NormalizedBody<'db>,
        flow: &[ExecutableBlock],
        reachable: &[Option<Vec<bool>>],
    ) -> LResult<()> {
        let db = self.db;
        let inst = body.owner;
        let owner = inst.key(db).owner(db);
        let mut drops = body
            .blocks
            .iter()
            .enumerate()
            .filter(|(bi, _)| reachable[*bi].is_some())
            .flat_map(|(bi, block)| &block.statements[..statement_count(block, &flow[bi])])
            .filter_map(|stmt| match &stmt.kind {
                NStatementKind::Drop { target } => Some((stmt, target)),
                _ => None,
            })
            .peekable();
        if drops.peek().is_none() {
            return Ok(());
        }
        let elaboration = runtime_drop_elaboration(db, inst)
            .as_ref()
            .ok_or("runtime drop elaboration is unavailable")?;
        let in_destructor = matches!(owner, BodyOwner::Func(func, _) if implements_drop(db, func));
        for (stmt, target) in drops {
            let (ty, origin, receiver) = match target {
                NDropTarget::Value(id) => {
                    let value = &body.values[vidx(*id)];
                    (
                        value.ty,
                        value.origin,
                        matches!(value.definition, NValueDefinition::EntryParam { param: 0 }),
                    )
                }
                NDropTarget::Place(place) => match place.base {
                    NPlaceBase::Root(id) => {
                        let root = &body.roots[id.as_u32() as usize];
                        (
                            place.ty,
                            root.origin,
                            place.path.is_empty()
                                && matches!(root.kind, NRootKind::ParamPlace { param: 0 }),
                        )
                    }
                    _ => (place.ty, place.origin, false),
                },
            };
            for part in elaboration.parts(stmt.id) {
                let mut part_ty = inst.normalized_ty(db, ty);
                let mut possible = true;
                for step in &part.path {
                    part_ty = match *step {
                        DropStep::Field(field) => {
                            inst.normalized_field_types(db, part_ty)[usize::from(field)]
                        }
                        DropStep::Variant { variant, field } => {
                            if !variant_is_possible(db, inst, part_ty, usize::from(variant)) {
                                possible = false;
                                break;
                            }
                            inst.normalized_enum_variant_field_tys(
                                db,
                                part_ty,
                                VariantIndex(variant),
                            )[usize::from(field)]
                        }
                        DropStep::Index(_) => inst.normalized_ty(db, part_ty.generic_args(db)[0]),
                    };
                }
                if !possible {
                    continue;
                }
                // The destructor's final drop of its own receiver only destroys its fields.
                let field_wise =
                    in_destructor && receiver && part.path.is_empty() && part.flags.is_empty();
                let drop_impl = Self::drop_reaches_impl(db, inst, part_ty, field_wise);
                let mut message = match drop_impl {
                    Ok(false) => continue,
                    Ok(true) => format!(
                        "destroying `{}` requires unsupported drop glue",
                        part_ty.pretty_print(db)
                    ),
                    Err(component) => format!(
                        "cannot determine drop glue for `{}`: unsupported or unresolved type `{}` after normalization",
                        part_ty.pretty_print(db),
                        component.pretty_print(db)
                    ),
                };
                let hir_body = owner.body(db);
                let span = span_for_origin_from_body(db, hir_body, stmt.origin)
                    .or_else(|| span_for_origin_from_body(db, hir_body, origin))
                    .or_else(|| match owner {
                        BodyOwner::Closure { def, .. } => def.expr.span(def.body).resolve(db),
                        _ => span_for_origin_from_body(db, hir_body, SemOrigin::Body(owner)),
                    });
                if let Some(span) = span {
                    message.push_str(&format!(" at {}", source_location(db, &span)));
                }
                if drop_impl == Ok(true)
                    && !self.is_erased_ty(part_ty)
                    && let Some(index) =
                        inst.normalized_field_types(db, part_ty)
                            .iter()
                            .position(|&field| {
                                self.is_erased_ty(field)
                                    && Self::drop_reaches_impl(db, inst, field, false) == Ok(true)
                            })
                {
                    let reason = format!("erased product field {index} has unsupported drop glue");
                    let detail = match part_ty.as_closure(db) {
                        Some(closure) => closure_capture_error(db, closure, index, reason),
                        None => reason,
                    };
                    message.push_str(&format!(" ({detail})"));
                }
                return Err(message);
            }
        }
        Ok(())
    }

    /// Follow the owned components of an elaborated drop to a concrete implementation.
    /// Erasure requires knowing how to examine each normalized component.
    fn drop_reaches_impl(
        db: &'db dyn SpannedHirAnalysisDb,
        inst: SemanticInstance<'db>,
        ty: TyId<'db>,
        field_wise: bool,
    ) -> Result<bool, TyId<'db>> {
        let scope = Some(inst.key(db).owner(db).scope());
        let assumptions = inst.assumptions(db);
        let mut pending = vec![(ty, field_wise)];
        let mut visited = HashSet::new();
        while let Some((ty, field_wise)) = pending.pop() {
            let ty = inst.normalized_ty(db, ty);
            if !visited.insert((ty, field_wise))
                || ty.is_view(db)
                || ty.pinned_part(db).is_some()
                || ty.is_uninhabited_in(db, scope, assumptions)
            {
                continue;
            }
            match ty.base_ty(db).data(db) {
                TyData::TyBase(TyBase::Adt(adt)) => {
                    let adt_ref = adt.adt_ref(db);
                    if !field_wise && adt_drop_impl(db, adt_ref).is_some() {
                        return Ok(true);
                    }
                    if matches!(adt_ref, AdtRef::Enum(_)) {
                        for variant in 0..adt.fields(db).len() as u16 {
                            if variant_is_possible(db, inst, ty, usize::from(variant)) {
                                pending.extend(
                                    inst.normalized_enum_variant_field_tys(
                                        db,
                                        ty,
                                        VariantIndex(variant),
                                    )
                                    .iter()
                                    .map(|&field| (field, false)),
                                );
                            }
                        }
                        continue;
                    }
                }
                TyData::TyBase(TyBase::Prim(PrimTy::Array)) => {
                    let len = ty.array_len(db).ok_or(ty)?;
                    if len != 0 {
                        pending.push((ty.generic_args(db)[0], false));
                    }
                    continue;
                }
                TyData::TyBase(TyBase::Closure(_) | TyBase::Prim(PrimTy::Tuple(_))) => {}
                TyData::TyBase(TyBase::Prim(prim)) if prim.is_integral() => continue,
                TyData::TyBase(
                    TyBase::Contract(_)
                    | TyBase::Func(_)
                    | TyBase::Prim(
                        PrimTy::Bool
                        | PrimTy::String
                        | PrimTy::Ptr(_)
                        | PrimTy::View
                        | PrimTy::BorrowMut
                        | PrimTy::BorrowRef,
                    ),
                ) => continue,
                _ => return Err(ty),
            }
            pending.extend(
                inst.normalized_field_types(db, ty)
                    .iter()
                    .map(|&field| (field, false)),
            );
        }
        Ok(false)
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

    fn lower_ty(&mut self, inst: SemanticInstance<'db>, ty: TyId<'db>) -> LResult<Ty> {
        let db = self.db;
        let ty = inst.normalized_ty(db, ty);
        if let Some((_, inner)) = ty.as_capability(db) {
            return self.lower_ty(inst, inner);
        }
        if self.laying_out.contains(&ty) {
            return Err(format!(
                "recursive GPU layout for `{}`",
                ty.pretty_print(db)
            ));
        }
        match ty.base_ty(db).data(db) {
            TyData::TyBase(TyBase::Prim(prim)) => match prim {
                PrimTy::Bool => Ok(Ty::Bool),
                PrimTy::U8 | PrimTy::U16 | PrimTy::U32 => Ok(Ty::U32),
                PrimTy::Usize => self.usize_ty(),
                PrimTy::I32 => Ok(Ty::I32),
                PrimTy::Array => {
                    let (_, args) = ty.decompose_ty_app(db);
                    let len = ty.array_len(db).ok_or_else(|| {
                        format!(
                            "array type `{}` has no constant length",
                            ty.pretty_print(db)
                        )
                    })?;
                    let elem =
                        self.lower_ty(inst, *args.first().ok_or("array without element type")?)?;
                    Ok(Ty::array(elem, len as u32))
                }
                PrimTy::Tuple(_) => self.lower_struct_ty(inst, ty),
                other => Err(format!(
                    "type `{}` ({other:?}) is not supported",
                    ty.pretty_print(db)
                )),
            },
            TyData::TyBase(TyBase::Adt(_)) if ty.as_enum(db).is_some() => {
                Ok(Ty::Struct(self.lower_enum_ty(inst, ty)?))
            }
            TyData::TyBase(TyBase::Adt(_)) if ty.is_struct(db) => self.lower_struct_ty(inst, ty),
            TyData::TyBase(TyBase::Closure(_)) => self.lower_struct_ty(inst, ty),
            _ => Err(format!("type `{}` is not supported", ty.pretty_print(db))),
        }
    }

    fn lower_struct_ty(&mut self, inst: SemanticInstance<'db>, ty: TyId<'db>) -> LResult<Ty> {
        if let Some(&id) = self.structs.get(&ty) {
            return Ok(Ty::Struct(id));
        }
        let db = self.db;
        let field_tys = inst.normalized_field_types(db, ty);
        let closure = ty.as_closure(db);
        let name = if closure.is_some() {
            format!("ClosureEnv{}", self.structs.len())
        } else if ty.is_tuple(db) {
            format!("Tuple{}", self.structs.len())
        } else {
            ty.pretty_print(db).to_string()
        };
        self.laying_out.insert(ty);
        let id = self.module.add_struct(&name, vec![]);
        self.structs.insert(ty, id);
        let mut fields = Vec::new();
        for (i, &f) in field_tys.iter().enumerate() {
            let field = if self.is_erased_ty(f) {
                // Preserve the normalized field indices of a represented product.
                Ty::U32
            } else if let Some(closure) = closure {
                let field = if f.as_capability(db).is_some() {
                    Err("an access in a closure environment is not supported".into())
                } else {
                    self.lower_ty(inst, f)
                };
                field.map_err(|why| closure_capture_error(db, closure, i, why))?
            } else {
                self.lower_ty(inst, f)?
            };
            fields.push((format!("f{i}"), field));
        }
        self.laying_out.remove(&ty);
        self.module.structs[id].fields = fields;
        Ok(Ty::Struct(id))
    }

    fn lower_enum_ty(&mut self, inst: SemanticInstance<'db>, ty: TyId<'db>) -> LResult<StructId> {
        let db = self.db;
        let ty = inst.normalized_ty(db, ty);
        let en = ty.as_enum(db).ok_or("expected an enum type")?;
        if self.laying_out.contains(&ty) {
            return Err(format!(
                "recursive GPU layout for `{}`",
                ty.pretty_print(db)
            ));
        }
        let mut first = 1;
        let variants: Vec<_> = (0..en.len_variants(db))
            .map(|i| {
                variant_is_possible(db, inst, ty, i).then(|| {
                    let fields: Vec<_> = inst
                        .normalized_enum_variant_field_tys(db, ty, VariantIndex(i as u16))
                        .iter()
                        .copied()
                        .collect();
                    let layout = VariantLayout { first, fields };
                    first += layout.fields.len();
                    layout
                })
            })
            .collect();
        if variants.iter().all(Option::is_none) {
            return Err(format!(
                "enum `{}` has no inhabited GPU representation",
                ty.pretty_print(db)
            ));
        }
        if let Some(&id) = self.structs.get(&ty) {
            if self.enums[&id]
                .variants
                .iter()
                .map(|v| v.as_ref().map(|v| &v.fields))
                .ne(variants.iter().map(|v| v.as_ref().map(|v| &v.fields)))
            {
                return Err(format!(
                    "inconsistent normalized layout for enum `{}`",
                    ty.pretty_print(db)
                ));
            }
            return Ok(id);
        }

        self.laying_out.insert(ty);
        let mut fields = vec![("tag".to_string(), Ty::U32)];
        for (variant, layout) in variants.iter().enumerate() {
            if let Some(layout) = layout {
                for (field, &ty) in layout.fields.iter().enumerate() {
                    self.check_enum_payload(inst, ty)?;
                    let gir = if self.is_erased_ty(ty) {
                        Ty::U32
                    } else {
                        self.lower_ty(inst, ty)?
                    };
                    fields.push((format!("v{variant}_f{field}"), gir));
                }
            }
        }
        self.laying_out.remove(&ty);
        let id = self.module.add_struct(ty.pretty_print(db), fields);
        self.module.enum_structs.insert(id);
        self.structs.insert(ty, id);
        self.enums.insert(id, EnumLayout { variants });
        Ok(id)
    }

    fn check_enum_payload(&self, inst: SemanticInstance<'db>, ty: TyId<'db>) -> LResult<()> {
        let db = self.db;
        let mut work = vec![ty];
        let mut visited = HashSet::new();
        while let Some(ty) = work.pop() {
            if !visited.insert(ty) {
                continue;
            }
            if ty.as_capability(db).is_some() {
                return Err(format!(
                    "enum payload contains unsupported access `{}`",
                    ty.pretty_print(db)
                ));
            }
            if ty.is_array(db) {
                if ty.array_len(db) != Some(0) {
                    work.push(inst.normalized_ty(db, ty.generic_args(db)[0]));
                }
            } else {
                // Nested enums check their own inhabited payloads when interned.
                work.extend(inst.normalized_field_types(db, ty));
            }
        }
        Ok(())
    }

    fn enum_fields(&self, id: StructId, variant: VariantIndex) -> LResult<(usize, Vec<TyId<'db>>)> {
        self.enums[&id]
            .variants
            .get(usize::from(variant.0))
            .and_then(Option::as_ref)
            .map(|layout| (layout.first, layout.fields.clone()))
            .ok_or_else(|| format!("invalid or uninhabited enum variant {}", variant.0))
    }

    fn make_enum(
        &self,
        id: StructId,
        variant: VariantIndex,
        first: usize,
        active: Vec<Expr>,
    ) -> Expr {
        let mut fields: Vec<_> = self.module.structs[id]
            .fields
            .iter()
            .map(|(_, ty)| self.zero_expr(ty))
            .collect();
        fields[0] = Expr::ConstU32(u32::from(variant.0));
        fields.splice(first..first + active.len(), active);
        Expr::MakeStruct { id, fields }
    }

    fn num_of(&self, ty: TyId<'db>) -> LResult<Num> {
        let db = self.db;
        let ty = ty.as_capability(db).map(|(_, t)| t).unwrap_or(ty);
        match ty.base_ty(db).data(db) {
            TyData::TyBase(TyBase::Prim(p)) => Ok(match p {
                PrimTy::Bool => Num {
                    kind: NumKind::Bool,
                    bits: 1,
                },
                PrimTy::U8 => Num {
                    kind: NumKind::U32,
                    bits: 8,
                },
                PrimTy::U16 => Num {
                    kind: NumKind::U32,
                    bits: 16,
                },
                PrimTy::U32 => Num {
                    kind: NumKind::U32,
                    bits: 32,
                },
                PrimTy::Usize => {
                    self.usize_ty()?;
                    Num {
                        kind: NumKind::U32,
                        bits: 32,
                    }
                }
                PrimTy::I32 => Num {
                    kind: NumKind::I32,
                    bits: 32,
                },
                other => {
                    return Err(format!("numeric type {other:?} is not supported"));
                }
            }),
            _ => Err(format!(
                "`{}` is not a primitive numeric type",
                ty.pretty_print(db)
            )),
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

    fn const_expr(&mut self, inst: SemanticInstance<'db>, id: SemConstId<'db>) -> LResult<Expr> {
        let db = self.db;
        match id.value(db) {
            SemConstValue::Scalar { ty, value } => match value {
                SemConstScalar::Bool(b) => Ok(Expr::ConstBool(*b)),
                SemConstScalar::Int { value } => match self.num_of(*ty)? {
                    Num {
                        kind: NumKind::I32, ..
                    } => value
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
                let Ty::Struct(sid) = self.lower_ty(inst, *ty)? else {
                    return Err("struct constant of a non-struct type".into());
                };
                let field_tys = inst.normalized_field_types(db, *ty);
                if fields.len() != field_tys.len() {
                    return Err("constant field count does not match its product type".into());
                }
                let fields = fields
                    .iter()
                    .zip(field_tys.iter().copied())
                    .enumerate()
                    .map(|(i, (field, ty))| {
                        if self.is_erased_ty(ty) {
                            Ok(self.zero_expr(&self.module.structs[sid].fields[i].1))
                        } else {
                            self.const_expr(inst, *field)
                        }
                    })
                    .collect::<LResult<Vec<_>>>()?;
                Ok(Expr::MakeStruct { id: sid, fields })
            }
            SemConstValue::Array { ty, elems } => {
                let Ty::Array { elem, .. } = self.lower_ty(inst, *ty)? else {
                    return Err("array constant of a non-array type".into());
                };
                let items = elems
                    .iter()
                    .map(|f| self.const_expr(inst, *f))
                    .collect::<LResult<Vec<_>>>()?;
                Ok(Expr::MakeArray { elem: *elem, items })
            }
            SemConstValue::Enum {
                ty,
                variant,
                fields,
            } => {
                let sid = self.lower_enum_ty(inst, *ty)?;
                let (first, field_tys) = self.enum_fields(sid, *variant)?;
                if fields.len() != field_tys.len() {
                    return Err("constant field count does not match its variant".into());
                }
                let active = fields
                    .iter()
                    .zip(field_tys)
                    .map(|(field, ty)| {
                        if self.is_erased_ty(ty) {
                            Ok(Expr::ConstU32(0))
                        } else {
                            self.const_expr(inst, *field)
                        }
                    })
                    .collect::<LResult<Vec<_>>>()?;
                Ok(self.make_enum(sid, *variant, first, active))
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

fn statement_count(block: &NBlock<'_>, flow: &ExecutableBlock) -> usize {
    match flow {
        ExecutableBlock::Continues(_) => block.statements.len(),
        ExecutableBlock::Unreachable | ExecutableBlock::TrapsAfter(None) => 0,
        ExecutableBlock::Diverges(anchor) | ExecutableBlock::TrapsAfter(Some(anchor)) => block
            .statements
            .iter()
            .position(|stmt| stmt.source == Some(*anchor))
            .map_or(0, |i| i + 1),
    }
}

struct FnLower<'a, 'db> {
    lw: &'a mut Lowerer<'db>,
    func: Option<Func<'db>>,
    name: String,
    body: NormalizedBody<'db>,
    flow: &'db [ExecutableBlock],
    reachable: Vec<Option<Vec<bool>>>,
    /// A projection helper returns a copy of the data it grants at a yield.
    projection: Option<Ty>,
    checked: bool,
    /// One per value of the body.
    slots: Vec<Slot<'db>>,
    /// One per root of the body.
    root_slots: Vec<RootSlot>,
    locals: Vec<LocalDecl>,
    params: Vec<Param>,
    /// The function parameter an entry input of the body stands for.
    param_of_entry: HashMap<u32, usize>,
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

/// Conservative upper bound for a u32 operand in the current straight-line
/// prefix. A constant mask clears bits and a logical shift discards them.
/// Only follow whole-local copies. Never cross a call (including a by-ref
/// write), projection, branch, fault or loop. Unknown is the full range.
fn unsigned_ceiling<'a>(mut e: &'a Expr, prefix: &'a [Stmt]) -> u32 {
    for stmt in prefix.iter().rev().take(64).map(Some).chain([None]) {
        let local = match e {
            Expr::ConstU32(n) => return *n,
            Expr::Binary(BinOp::And, a, b) => {
                return match (&**a, &**b) {
                    (Expr::ConstU32(mask), _) | (_, Expr::ConstU32(mask)) => *mask,
                    _ => u32::MAX,
                };
            }
            Expr::Binary(BinOp::Shr, _, count) => {
                return match &**count {
                    Expr::ConstU32(c) if *c < 32 => u32::MAX >> c,
                    _ => u32::MAX,
                };
            }
            Expr::Read(Place {
                var: Var::Local(i),
                path,
            }) if path.is_empty() => *i,
            _ => break,
        };
        let Some(Stmt::Assign { place, value }) = stmt else {
            break;
        };
        if !place.path.is_empty() {
            break;
        }
        let mut call = false;
        visit_expr(value, &mut |x| call |= matches!(x, Expr::Call { .. }));
        if call {
            break;
        }
        if place.var == Var::Local(local) {
            e = value;
        }
    }
    u32::MAX
}

impl<'a, 'db> FnLower<'a, 'db> {
    fn db(&self) -> &'db dyn SpannedHirAnalysisDb {
        self.lw.db
    }

    fn run(&mut self, closure_roots: &HashMap<usize, usize>) -> LResult<Function> {
        self.classify_values(closure_roots)?;
        self.find_const_values()?;
        let ret = match &self.projection {
            Some(ty) => Some(ty.clone()),
            None => self.return_type()?,
        };
        let n = self.body.blocks.len();
        let mut reachable = vec![false; n];
        let mut work = vec![self.body.entry];
        while let Some(block) = work.pop() {
            let bi = bidx(block);
            if std::mem::replace(&mut reachable[bi], true) {
                continue;
            }
            let term = &self.body.blocks[bi].terminator.kind;
            if !matches!(term, NTerminatorKind::Yield { .. })
                && let Some(edges) = &self.reachable[bi]
            {
                work.extend(
                    term.successors()
                        .into_iter()
                        .zip(edges)
                        .filter_map(|(succ, &feasible)| feasible.then_some(succ.block)),
                );
            }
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
        let mut cfg = Cfg {
            blocks,
            entry: bidx(self.body.entry),
        };
        if self.lw.options.forward_temps {
            self.forward_temps(&mut cfg);
        }
        let (stmts, stats) =
            structure(&self.name, &cfg, &mut self.locals).map_err(|e| e.to_string())?;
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
        for (bi, b) in self.body.blocks.iter().enumerate() {
            if self.reachable[bi].is_none()
                || !matches!(self.flow[bi], ExecutableBlock::Continues(_))
            {
                continue;
            }
            if let NTerminatorKind::Return(Some(op)) = &b.terminator.kind {
                let lty = self.body.values[vidx(op.value)].ty;
                if self.lw.is_erased_ty(lty) {
                    continue;
                }
                let t = self.lw.lower_ty(self.body.owner, lty)?;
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

    fn classify_values(&mut self, closure_roots: &HashMap<usize, usize>) -> LResult<()> {
        let db = self.db();
        let nparams = self.func.map_or_else(
            || {
                self.body
                    .owner
                    .key(db)
                    .typed_body(db)
                    .input_bindings()
                    .len()
            },
            |func| func.params(db).count(),
        );
        // The entry input and the parameter place of each parameter, by position.
        let mut entry_value: Vec<Option<usize>> = vec![None; nparams];
        let mut place_root: Vec<Option<usize>> = vec![None; nparams];
        for (i, v) in self.body.values.iter().enumerate() {
            if let NValueDefinition::EntryParam { param } = v.definition
                && let Some(LocalBinding::Param { idx, .. }) = v.source
                && let idx = if self.func.is_some() {
                    idx
                } else {
                    param as usize
                }
                && idx < nparams
            {
                entry_value[idx] = Some(i);
                self.param_of_entry.insert(param, idx);
            }
        }
        let mut root_params = HashMap::new();
        for (i, r) in self.body.roots.iter().enumerate() {
            if let NRootKind::ParamPlace { param } = r.kind {
                let param = if self.func.is_some() {
                    Some(param as usize)
                } else {
                    closure_roots.get(&i).copied()
                };
                if let Some(param) = param.filter(|&param| param < nparams) {
                    root_params.insert(i, param);
                    place_root[param] = Some(i);
                }
            }
        }
        let mut gir_param: Vec<Option<usize>> = vec![None; nparams];
        for idx in 0..nparams {
            let lty = match (entry_value[idx], place_root[idx]) {
                (Some(i), _) => self.body.values[i].ty,
                (None, Some(i)) => self.body.roots[i].ty,
                (None, None) if self.func.is_none() && idx == 0 => {
                    return Err("closure environment has no local".into());
                }
                (None, None) if self.func.is_none() => {
                    // The synthetic environment occupies entry index zero.
                    return Err(format!("closure parameter {idx} is not a plain parameter"));
                }
                (None, None) => return Err(format!("parameter {idx} has no local")),
            };
            // A parameter without a representation (an effect provider such as the gpu root)
            // is dropped from the signature, and callers drop the matching argument.
            if self.lw.is_erased_value_ty(lty) {
                continue;
            }
            let by_ref = entry_value[idx].is_some() && self.is_access_ty(lty);
            let ty = self.lw.lower_ty(self.body.owner, lty)?;
            let pname = self
                .func
                .and_then(|f| f.params(db).nth(idx))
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
        // Values stored whole in a root, which the root then holds.
        let mut stored_to_root: HashSet<usize> = HashSet::new();
        let mut used_roots = HashSet::new();
        for (bi, b) in self.body.blocks.iter().enumerate() {
            if self.reachable[bi].is_none() {
                continue;
            }
            let mut use_place = |place: &NPlace<'db>| {
                let root = match place.base {
                    NPlaceBase::Root(root) => Some(root),
                    NPlaceBase::CapabilityTarget { carrier } => self
                        .body
                        .carrier_target(db, carrier)
                        .and_then(|target| match target.base {
                            CarrierBase::Root(root) => Some(root),
                            _ => None,
                        }),
                    NPlaceBase::Deref { .. } => None,
                };
                if let Some(root) = root {
                    used_roots.insert(root.as_u32() as usize);
                }
            };
            for s in &b.statements[..statement_count(b, &self.flow[bi])] {
                match &s.kind {
                    NStatementKind::Store { destination, value } => {
                        use_place(destination);
                        if matches!(destination.base, NPlaceBase::Root(_))
                            && destination.path.is_empty()
                        {
                            stored_to_root.insert(vidx(value.value));
                        }
                    }
                    NStatementKind::Define { expr, .. } => {
                        expr.for_each_place_operand(&mut use_place)
                    }
                    _ => {}
                }
            }
        }
        // Normalization may fold a field projection and retain the original
        // constant definition. A temporary root can still use that definition
        // even when no expression or terminator names it directly.
        let rooted: HashSet<_> = self
            .body
            .roots
            .iter()
            .filter_map(|root| match &root.kind {
                NRootKind::Temporary { value } => Some(vidx(*value)),
                _ => None,
            })
            .collect();
        // Values.
        for i in 0..self.body.values.len() {
            let ty = self.body.values[i].ty;
            let definition = self.body.values[i].definition;
            let live = match definition {
                NValueDefinition::EntryParam { .. } => true,
                NValueDefinition::BlockParam { block, .. } => self.reachable[bidx(block)].is_some(),
                NValueDefinition::Statement { block, statement } => {
                    let bi = bidx(block);
                    self.reachable[bi].is_some()
                        && (statement as usize)
                            < statement_count(&self.body.blocks[bi], &self.flow[bi])
                }
            };
            if !live {
                continue;
            }
            // The value an immutable binding is assigned is a named variable,
            // unless the binding is stored in a root of its own, which is then
            // the variable. A value that only carries the identity of a binding
            // it reads (a load or a copy of a parameter) or of a `var` is a
            // temporary.
            let defined_by_source_stmt = match definition {
                NValueDefinition::Statement { block, statement } => self.body.blocks[bidx(block)]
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
            // Only an evaluated, unused aggregate reference can disappear.
            // Preserve runtime data, checks, drops and every use via a place.
            let id = NValueId::from_u32(i as u32);
            if !rooted.contains(&i)
                && let Some((_, NExpr::Const(c @ SConst::Ref(_)))) = self.body.defining_expr(id)
                && !self.body.value_is_used_with(id, |expr| {
                    let mut used = false;
                    expr.for_each_value_operand(|op| used |= op.value == id);
                    used
                })
                && matches!(self.const_id(c)?.value(db), SemConstValue::Struct { .. })
            {
                self.slots[i] = Slot::Erased;
                continue;
            }
            let slot = match definition {
                _ if self.lw.is_erased_value_ty(ty) => Slot::Erased,
                NValueDefinition::EntryParam { param } => match self.param_of_entry.get(&param) {
                    Some(&idx) if self.params[idx].by_ref => Slot::RefParam,
                    Some(&idx) => Slot::Param(idx),
                    None => {
                        return Err(format!("entry input {param} is not a plain parameter"));
                    }
                },
                _ if self.is_access_ty(ty) => {
                    let id = NValueId::from_u32(i as u32);
                    if let Some(target) = self.body.carrier_target(db, id)
                        && let CarrierBase::Root(root) = target.base
                    {
                        used_roots.insert(root.as_u32() as usize);
                    }
                    if let Some((_, NExpr::Call { .. })) = self.body.defining_expr(id)
                        && matches!(ty.as_capability(db), Some((CapabilityKind::Ref, _)))
                    {
                        let lty = self.lw.lower_ty(self.body.owner, ty)?;
                        let g = self.new_local(format!("v{i}"), lty);
                        // The ramp runs at the call, even if a read of the grant is later.
                        self.keep.insert(g);
                        Slot::Grant(g)
                    } else {
                        Slot::Carrier
                    }
                }
                _ => {
                    let id = NValueId::from_u32(i as u32);
                    let view = match self.body.defining_expr(id) {
                        Some((_, NExpr::MakeView { place, .. })) => Some(place.clone()),
                        // Product and sum grants have no single access slot.
                        // Name the callee before trying to lower the carrier type.
                        Some((_, NExpr::Call { callee, .. }))
                            if SemanticInstance::new(db, callee.key).is_projection(db) =>
                        {
                            let who = owner_name(db, callee.key.owner(db));
                            return Err(format!(
                                "in callee `{who}`: {UNSUPPORTED_PROJECTION_SHAPE}"
                            ));
                        }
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
                            let lty = self.lw.lower_ty(self.body.owner, ty)?;
                            let is_param =
                                matches!(definition, NValueDefinition::BlockParam { .. });
                            let g = self
                                .new_local(format!("{}{i}", if is_param { "p" } else { "v" }), lty);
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
            if !used_roots.contains(&i) && !root_params.contains_key(&i) {
                continue;
            }
            let kind = self.body.roots[i].kind.clone();
            let ty = self.body.roots[i].ty;
            let slot = match kind {
                NRootKind::ParamPlace { .. } => match root_params.get(&i).map(|&p| gir_param[p]) {
                    Some(Some(g)) => RootSlot::Param(g),
                    Some(None) => RootSlot::Erased,
                    None => RootSlot::Unsupported(
                        "a parameter place of an input that is not a parameter",
                    ),
                },
                NRootKind::Provider { .. } => {
                    RootSlot::Unsupported("places in effect providers are not supported")
                }
                NRootKind::CapabilityRepresentation { .. } => {
                    RootSlot::Unsupported("capability representation roots are not supported")
                }
                _ if self.lw.is_erased_ty(ty) => RootSlot::Erased,
                NRootKind::LocalSlot { binding } => {
                    let lty = self.lw.lower_ty(self.body.owner, ty)?;
                    let g = self.new_local(format!("r{i}"), lty);
                    if binding.is_some() {
                        self.keep.insert(g);
                    }
                    RootSlot::Local(g)
                }
                NRootKind::Temporary { value } => {
                    let lty = self.lw.lower_ty(self.body.owner, ty)?;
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

    /// Fault if an index into a fixed-length array is at or beyond its length.
    fn check_index(&mut self, index: NIndex, array: TyId<'db>, out: &mut Vec<Stmt>) -> LResult<()> {
        let db = self.db();
        let array = array.as_capability(db).map(|(_, t)| t).unwrap_or(array);
        let len = array
            .array_len(db)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| {
                format!(
                    "index into `{}`, which has no length that fits 32 bits",
                    array.pretty_print(db)
                )
            })?;
        let index = match index {
            NIndex::Const(c) => Expr::ConstU32(u32::try_from(c).unwrap_or(u32::MAX)),
            NIndex::Value(v) => {
                let e = self.value_of(vidx(v), out)?;
                // An index is read as an unsigned word.
                match self.lw.num_of(self.value_ty(vidx(v))) {
                    Ok(Num {
                        kind: NumKind::I32, ..
                    }) => Expr::Cast {
                        to: Ty::U32,
                        value: Box::new(e),
                    },
                    _ => e,
                }
            }
        };
        self.fault_if(
            Expr::bin(BinOp::Ge, index, Expr::ConstU32(len)),
            FaultKind::IndexOutOfBounds,
            out,
        );
        Ok(())
    }

    fn new_temp(&mut self, ty: Ty) -> usize {
        self.temps += 1;
        let name = format!("t{}", self.temps);
        self.new_local(name, ty)
    }

    /// The value of a body value as an expression.
    fn value_of(&mut self, v: usize, out: &mut Vec<Stmt>) -> LResult<Expr> {
        if let Some(c) = self.const_of.get(&v) {
            return Ok(c.clone());
        }
        match self.slots[v].clone() {
            Slot::Local(g) => Ok(Expr::Read(Place::local(g))),
            Slot::Param(p) => Ok(Expr::Read(Place::param(p))),
            Slot::Alias(p) => Ok(Expr::Read(self.place(&p, out)?)),
            Slot::Erased => Err(format!(
                "value {v} has no runtime value but is used as a value"
            )),
            Slot::Carrier | Slot::RefParam | Slot::Grant(_) => Err(format!(
                "an access (value {v}) is used as a value, not as a direct call argument"
            )),
        }
    }

    fn value_place(&mut self, v: usize, out: &mut Vec<Stmt>) -> LResult<Place> {
        match self.slots[v].clone() {
            Slot::Local(g) => Ok(Place::local(g)),
            Slot::Param(p) => Ok(Place::param(p)),
            Slot::Alias(p) => self.place(&p, out),
            Slot::Carrier | Slot::RefParam | Slot::Grant(_) => self.carrier_place(v, out),
            Slot::Erased => Err(format!("projection of erased value {v}")),
        }
    }

    fn place_type(&self, place: &Place) -> LResult<&Ty> {
        let mut ty = match place.var {
            Var::Local(i) => &self.locals[i].ty,
            Var::Param(i) => &self.params[i].ty,
        };
        for step in &place.path {
            ty = match (step, ty) {
                (Step::Field(i), Ty::Struct(id)) => {
                    &self.lw.module.structs[*id]
                        .fields
                        .get(*i)
                        .ok_or("field index outside its GPU layout")?
                        .1
                }
                (Step::Index(_), Ty::Array { elem, .. }) => elem,
                _ => return Err("invalid projection prefix for enum payload".into()),
            };
        }
        Ok(ty)
    }

    fn materialize(&mut self, ty: Ty, value: Expr, out: &mut Vec<Stmt>) -> Expr {
        let local = self.new_temp(ty);
        self.keep.insert(local);
        let place = Place::local(local);
        out.push(Stmt::Assign {
            place: place.clone(),
            value,
        });
        Expr::Read(place)
    }

    fn enum_tag(&mut self, value: NOperand, id: StructId, out: &mut Vec<Stmt>) -> LResult<Expr> {
        let place = self.value_place(vidx(value.value), out)?;
        if *self.place_type(&place)? != Ty::Struct(id) {
            return Err("enum selector has a different type from its case table".into());
        }
        let tag = self.materialize(Ty::U32, Expr::Read(place.field(0)), out);
        let invalid = self.lw.enums[&id]
            .variants
            .iter()
            .enumerate()
            .filter(|(_, variant)| variant.is_some())
            .map(|(i, _)| Expr::bin(BinOp::Ne, tag.clone(), Expr::ConstU32(i as u32)))
            .reduce(|a, b| Expr::bin(BinOp::LAnd, a, b))
            .ok_or("enum selector has no inhabited tag")?;
        self.fault_if(invalid, FaultKind::AssertFailed, out);
        Ok(tag)
    }

    fn data_steps(
        &mut self,
        path: &NDataPath,
        place: &mut Place,
        out: &mut Vec<Stmt>,
    ) -> LResult<()> {
        for (i, step) in path.iter().enumerate() {
            match step {
                NDataProjection::Field(i) => {
                    if matches!(self.place_type(place)?, Ty::Struct(id) if self.lw.enums.contains_key(id))
                    {
                        return Err("plain field projection cannot access enum storage".into());
                    }
                    place.path.push(Step::Field(usize::from(i.0)));
                }
                NDataProjection::Index(NIndex::Value(v)) => {
                    let index = self.value_of(vidx(*v), out)?;
                    let index = if has_variant_step(&path.as_slice()[i + 1..]) {
                        self.materialize(Ty::U32, index, out)
                    } else {
                        index
                    };
                    place.path.push(Step::Index(Box::new(index)));
                }
                NDataProjection::Index(NIndex::Const(c)) => {
                    place
                        .path
                        .push(Step::Index(Box::new(Expr::ConstU32(*c as u32))));
                }
                NDataProjection::VariantField { variant, field } => {
                    let Ty::Struct(id) = *self.place_type(place)? else {
                        return Err("enum payload projection from a non-enum place".into());
                    };
                    let layout = self
                        .lw
                        .enums
                        .get(&id)
                        .and_then(|layout| layout.variants.get(usize::from(variant.0)))
                        .and_then(Option::as_ref)
                        .filter(|layout| usize::from(field.0) < layout.fields.len())
                        .ok_or("invalid or uninhabited enum payload projection")?;
                    let slot = layout.first + usize::from(field.0);
                    self.fault_if(
                        Expr::bin(
                            BinOp::Ne,
                            Expr::Read(place.clone().field(0)),
                            Expr::ConstU32(u32::from(variant.0)),
                        ),
                        FaultKind::AssertFailed,
                        out,
                    );
                    place.path.push(Step::Field(slot));
                }
                other => return Err(format!("place projection {other:?} is not supported")),
            }
        }
        Ok(())
    }

    fn place_has_variant_step(&self, place: &NPlace<'db>) -> bool {
        has_variant_step(place.path.as_slice())
            || matches!(place.base, NPlaceBase::CapabilityTarget { carrier }
                if self.body.carrier_target(self.db(), carrier)
                    .is_some_and(|target| has_variant_step(target.path.as_slice())))
    }

    fn root_place(&self, root: NRootId) -> LResult<Place> {
        match &self.root_slots[root.as_u32() as usize] {
            RootSlot::Local(g) => Ok(Place::local(*g)),
            RootSlot::Param(p) => Ok(Place::param(*p)),
            RootSlot::Erased => Err("a place in storage without a runtime representation".into()),
            RootSlot::Unsupported(why) => Err((*why).to_string()),
        }
    }

    fn place(&mut self, p: &NPlace<'db>, stmts: &mut Vec<Stmt>) -> LResult<Place> {
        let mut out = match p.base {
            NPlaceBase::Root(r) => self.root_place(r)?,
            NPlaceBase::CapabilityTarget { carrier } => self.carrier_place(vidx(carrier), stmts)?,
            NPlaceBase::Deref { .. } => {
                return Err("places behind raw pointers are not supported".into());
            }
        };
        self.data_steps(&p.path, &mut out, stmts)?;
        Ok(out)
    }

    /// The place an access (a borrow, a view or an access parameter) reaches.
    fn carrier_place(&mut self, v: usize, stmts: &mut Vec<Stmt>) -> LResult<Place> {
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
            CarrierBase::Grant { session, component } => match &self.slots[vidx(session)] {
                Slot::Grant(g) if component.is_empty() => Place::local(*g),
                _ => return Err("places granted by this projection call are not supported".into()),
            },
            CarrierBase::Raw { .. } => {
                return Err("places behind raw pointers are not supported".into());
            }
        };
        self.data_steps(&target.path, &mut out, stmts)?;
        Ok(out)
    }

    fn projection_yield(
        &mut self,
        value: NValueId,
        resume: &NSuccessor,
        out: &mut Vec<Stmt>,
    ) -> LResult<Expr> {
        if self.projection.is_none() {
            return Err("yield outside a supported projection".into());
        }
        let target = self
            .body
            .carrier_target(self.db(), value)
            .ok_or("the projected access has no statically known place")?;
        // Semantic access checking reserves caller places for the session. In
        // private function storage no other invocation can write the grant.
        let private = match target.base {
            CarrierBase::Root(root) => {
                let i = root.as_u32() as usize;
                self.body.roots[i].address_space == AddressSpace::Memory
                    && match self.root_slots[i] {
                        RootSlot::Local(_) => true,
                        RootSlot::Param(p) => !self.params[p].by_ref,
                        _ => false,
                    }
            }
            CarrierBase::Param { param } => {
                // An implicit view uses an existing by-value GIR parameter;
                // an explicit borrow uses a function-storage reference.
                self.body.owner.param_space(self.db(), param) == AddressSpace::Memory
                    && self.param_of_entry.contains_key(&param)
            }
            CarrierBase::Grant { session, component } => {
                component.is_empty() && matches!(self.slots[vidx(session)], Slot::Grant(_))
            }
            CarrierBase::Raw { .. } => false,
        };
        if !private {
            return Err(
                "a read-only projection must grant private function storage or an admitted read-only grant"
                    .into(),
            );
        }

        // A GIR return can replace the suspension only when resuming has no effects.
        let mut seen = HashSet::new();
        let mut block = resume.block;
        loop {
            let data = &self.body.blocks[bidx(block)];
            if !seen.insert(block)
                || data.statements.iter().any(|stmt| match &stmt.kind {
                    // A grant slot comes from a ramp call. Lowering that call
                    // also validates its slide before this function is accepted.
                    NStatementKind::End { access } => {
                        matches!(
                            self.body.defining_expr(*access),
                            Some((_, NExpr::Call { .. }))
                        ) && !matches!(self.slots[vidx(*access)], Slot::Grant(_))
                    }
                    NStatementKind::Drop { .. } => false,
                    _ => true,
                })
            {
                return Err("a projection with an executable slide is not supported".into());
            }
            match &data.terminator.kind {
                NTerminatorKind::Goto(next) => block = next.block,
                NTerminatorKind::Return(None) => break,
                _ => return Err("a projection with an executable slide is not supported".into()),
            }
        }
        Ok(Expr::Read(self.carrier_place(vidx(value), out)?))
    }

    fn const_id(&self, c: &SConst<'db>) -> LResult<SemConstId<'db>> {
        match c {
            SConst::Value(v) => Ok(v.value()),
            SConst::Ref(cref) => match eval_const_ref(self.db(), *cref).outcome {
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
        for (bi, b) in self.body.blocks.iter().enumerate() {
            if self.reachable[bi].is_none() {
                continue;
            }
            for s in &b.statements[..statement_count(b, &self.flow[bi])] {
                if let NStatementKind::Define {
                    result,
                    expr: NExpr::Const(c),
                } = &s.kind
                {
                    let i = vidx(*result);
                    if self.body.values[i].source.is_none()
                        && matches!(self.slots[i], Slot::Local(_))
                    {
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
                self.lw.const_expr(self.body.owner, id)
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
        match self.flow[bi] {
            ExecutableBlock::Unreachable => {
                return Err("function has no inhabited GPU entry representation".into());
            }
            ExecutableBlock::TrapsAfter(_) => {
                return Err("reachable uninhabited operation has no GPU representation".into());
            }
            _ => {}
        }
        let mut out: Vec<Stmt> = Vec::new();
        if bi == bidx(self.body.entry) {
            for i in 0..self.body.values.len() {
                if matches!(
                    self.body.values[i].definition,
                    NValueDefinition::EntryParam { .. }
                ) {
                    self.init_temp_roots(i, &mut out)?;
                }
            }
        }
        for param in self.body.blocks[bi].params.clone() {
            self.init_temp_roots(vidx(param), &mut out)?;
        }
        let nstmts = statement_count(&self.body.blocks[bi], &self.flow[bi]);
        for si in 0..nstmts {
            let kind = self.body.blocks[bi].statements[si].kind.clone();
            match kind {
                NStatementKind::Define { result, expr } => {
                    self.lower_define(vidx(result), &expr, &mut out)?
                }
                NStatementKind::Store { destination, value } => {
                    let erased = matches!(self.slots[vidx(value.value)], Slot::Erased);
                    if !erased || self.place_has_variant_step(&destination) {
                        let place = self.place(&destination, &mut out)?;
                        if !erased {
                            let value = self.value_of(vidx(value.value), &mut out)?;
                            out.push(Stmt::Assign { place, value });
                        }
                    }
                }
                // The bounds check of an index: the shader language would clamp the access.
                NStatementKind::CheckIndex { index, array } => {
                    self.check_index(index, array, &mut out)?
                }
                // Drop glue was checked before lowering any blocks.
                NStatementKind::End { .. } | NStatementKind::Drop { .. } => {}
            }
        }
        let edges = self.reachable[bi].clone().unwrap_or_default();
        let term = match self.body.blocks[bi].terminator.kind.clone() {
            NTerminatorKind::Goto(target) => {
                if edges == [true] {
                    out.extend(self.edge_assigns(&target)?);
                    Term::Goto(bidx(target.block))
                } else {
                    return Err("goto has no inhabited GPU successor".into());
                }
            }
            NTerminatorKind::Branch {
                cond,
                then_target,
                else_target,
            } => match edges.as_slice() {
                [true, true] => Term::Branch {
                    cond: self.value_of(vidx(cond.value), &mut out)?,
                    then_bb: self.branch_target(&then_target, nblocks, extra)?,
                    else_bb: self.branch_target(&else_target, nblocks, extra)?,
                },
                [true, false] => Term::Goto(self.branch_target(&then_target, nblocks, extra)?),
                [false, true] => Term::Goto(self.branch_target(&else_target, nblocks, extra)?),
                _ => return Err("branch has no inhabited GPU successor".into()),
            },
            NTerminatorKind::Return(None) => Term::Return(None),
            NTerminatorKind::Return(Some(op)) => {
                if matches!(self.slots[vidx(op.value)], Slot::Erased) {
                    Term::Return(None)
                } else {
                    Term::Return(Some(self.value_of(vidx(op.value), &mut out)?))
                }
            }
            NTerminatorKind::MatchEnum {
                value,
                enum_ty,
                cases,
                default,
            } => {
                let id = self.lw.lower_enum_ty(self.body.owner, enum_ty)?;
                let count = self.lw.enums[&id].variants.len();
                let mut keys = HashSet::new();
                for (variant, _) in &cases {
                    if usize::from(variant.0) >= count || !keys.insert(*variant) {
                        return Err("invalid or duplicate key in enum dispatch".into());
                    }
                }
                let tag = self.enum_tag(value, id, &mut out)?;
                let fallback = match default {
                    Some(succ) if edges.get(cases.len()) == Some(&true) => {
                        self.branch_target(&succ, nblocks, extra)?
                    }
                    _ => {
                        let bb = nblocks + extra.len();
                        extra.push(CfgBlock {
                            stmts: vec![Stmt::Fault(FaultKind::AssertFailed.code())],
                            term: Term::Return(ret.as_ref().map(|ty| self.lw.zero_expr(ty))),
                        });
                        bb
                    }
                };
                let mut cases_bb = Vec::new();
                for ((variant, succ), feasible) in cases.into_iter().zip(edges) {
                    // A present but infeasible case is forbidden even with a wildcard.
                    let bb = if feasible {
                        self.branch_target(&succ, nblocks, extra)?
                    } else if self.lw.enums[&id].variants[usize::from(variant.0)].is_some() {
                        return Err("inhabited match key has an uninhabited successor".into());
                    } else {
                        continue;
                    };
                    cases_bb.push((Expr::ConstU32(u32::from(variant.0)), bb));
                }
                keyed_dispatch(tag, cases_bb, fallback, nblocks, extra)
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
                out.push(Stmt::Fault(FaultKind::Unreachable.code()));
                Term::Return(ret.as_ref().map(|ty| self.lw.zero_expr(ty)))
            }
            NTerminatorKind::Yield { value, resume } => Term::Return(Some(self.projection_yield(
                value.value,
                &resume,
                &mut out,
            )?)),
        };
        Ok(CfgBlock { stmts: out, term })
    }

    /// The assignments that pass a jump's arguments to the parameters of its
    /// target block. Arguments that read a parameter being assigned are staged
    /// through temporaries, so the assignments act as one parallel copy.
    fn edge_assigns(&mut self, succ: &NSuccessor) -> LResult<Vec<Stmt>> {
        let params = self.body.blocks[bidx(succ.block)].params.clone();
        let mut out = Vec::new();
        let mut pairs: Vec<(usize, Expr)> = Vec::new();
        for (p, a) in params.iter().zip(succ.args.iter()) {
            match self.slots[vidx(*p)] {
                Slot::Erased => {}
                Slot::Local(g) => {
                    let e = self.value_of(vidx(a.value), &mut out)?;
                    if e != Expr::Read(Place::local(g)) {
                        pairs.push((g, e));
                    }
                }
                _ => {
                    return Err(
                        "a block parameter that is an access or a place is not supported".into(),
                    );
                }
            }
        }
        let overlaps = pairs.len() > 1
            && pairs
                .iter()
                .any(|(_, e)| pairs.iter().any(|(g, _)| expr_reads_var(e, Var::Local(*g))));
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
            Slot::Local(g) | Slot::Grant(g) => {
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
        self.init_temp_roots(dst, out)
    }

    fn init_temp_roots(&mut self, value: usize, out: &mut Vec<Stmt>) -> LResult<()> {
        // Temporary storage initialized from this value.
        if let Some(roots) = self.temp_roots.get(&value).cloned() {
            for r in roots {
                if let RootSlot::Local(g) = self.root_slots[r] {
                    let value = self.value_of(value, out)?;
                    out.push(Stmt::Assign {
                        place: Place::local(g),
                        value,
                    });
                }
            }
        }
        Ok(())
    }

    fn lower_unary(
        &mut self,
        op: SUnaryOp,
        value: &NOperand,
        out: &mut Vec<Stmt>,
    ) -> LResult<Expr> {
        let (prim, overflow) = match op {
            SUnaryOp::Neg(o) => (PrimOp::Neg, Some(o)),
            SUnaryOp::Not => (PrimOp::Not, None),
            SUnaryOp::BitNot => (PrimOp::BitNot, None),
        };
        let v = vidx(value.value);
        let num = self.lw.num_of(self.value_ty(v))?;
        let a = self.value_of(v, out)?;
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
            other @ SBinaryOp::Pow(_) => {
                return Err(format!("operator {other:?} is not supported"));
            }
        };
        let l = vidx(lhs.value);
        let num = self.lw.num_of(self.value_ty(l))?;
        let a = self.value_of(l, out)?;
        let b = self.value_of(vidx(rhs.value), out)?;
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
            NExpr::Borrow { place, .. } => {
                if self.place_has_variant_step(place) {
                    self.place(place, out)?;
                }
                if erased || matches!(self.slots[dst], Slot::Carrier) {
                    Ok(())
                } else {
                    Err("a borrow that is not held by an access value is not supported".into())
                }
            }
            NExpr::MakeView { place, .. } => {
                if self.place_has_variant_step(place) {
                    self.place(place, out)?;
                }
                if erased || matches!(self.slots[dst], Slot::Alias(_)) {
                    Ok(())
                } else {
                    Err("a view that is not an alias of its place is not supported".into())
                }
            }
            NExpr::Forward { .. }
                if erased || matches!(self.slots[dst], Slot::Param(_) | Slot::Carrier) =>
            {
                Ok(())
            }
            NExpr::Forward { src } => {
                let v = self.value_of(vidx(src.value), out)?;
                self.assign_local(dst, v, out)
            }
            NExpr::ProjectValue { value, path } => {
                let represented = !erased && !matches!(self.slots[dst], Slot::Carrier);
                if represented || has_variant_step(path.0.as_slice()) {
                    let mut place = self.value_place(vidx(value.value), out)?;
                    self.data_steps(&path.0, &mut place, out)?;
                    if represented {
                        self.assign_local(dst, Expr::Read(place), out)?;
                    }
                }
                Ok(())
            }
            NExpr::Load { place, .. } => {
                if matches!(self.slots[dst], Slot::Carrier) {
                    return Err("an access loaded from a place is not supported".into());
                }
                if !erased || self.place_has_variant_step(place) {
                    let p = self.place(place, out)?;
                    if !erased {
                        self.assign_local(dst, Expr::Read(p), out)?;
                    }
                }
                Ok(())
            }
            _ if erased => Ok(()),
            NExpr::Const(c) => {
                let id = self.const_id(c)?;
                let v = self.lw.const_expr(self.body.owner, id)?;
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
                let a = self.value_of(v, out)?;
                let e = self.cast(from, to, a)?;
                self.assign_local(dst, e, out)
            }
            NExpr::ArrayRepeat { ty, value } => {
                let Ty::Array { elem, len } = self.lw.lower_ty(self.body.owner, *ty)? else {
                    return Err("array repeat of a non-array type".into());
                };
                let v = self.value_of(vidx(value.value), out)?;
                self.assign_local(
                    dst,
                    Expr::ArrayRepeat {
                        elem: *elem,
                        len,
                        value: Box::new(v),
                    },
                    out,
                )
            }
            NExpr::AggregateMake { ty, fields } => {
                let e = match self.lw.lower_ty(self.body.owner, *ty)? {
                    Ty::Struct(id) => {
                        let field_tys = self.body.owner.normalized_field_types(self.db(), *ty);
                        if fields.len() != field_tys.len() {
                            return Err("operand count does not match its product type".into());
                        }
                        let mut values = Vec::with_capacity(fields.len());
                        for (i, (field, ty)) in
                            fields.iter().zip(field_tys.iter().copied()).enumerate()
                        {
                            let v = vidx(field.value);
                            let erased = self.lw.is_erased_ty(ty);
                            if erased != matches!(self.slots[v], Slot::Erased) {
                                return Err(format!(
                                    "operand for product field {i} disagrees with its field representation"
                                ));
                            }
                            values.push(if erased {
                                self.lw.zero_expr(&self.lw.module.structs[id].fields[i].1)
                            } else {
                                self.value_of(v, out)?
                            });
                        }
                        Expr::MakeStruct { id, fields: values }
                    }
                    Ty::Array { elem, .. } => Expr::MakeArray {
                        elem: *elem,
                        items: fields
                            .iter()
                            .map(|field| self.value_of(vidx(field.value), out))
                            .collect::<LResult<Vec<_>>>()?,
                    },
                    other => return Err(format!("aggregate of type {other}")),
                };
                self.assign_local(dst, e, out)
            }
            NExpr::EnumMake {
                enum_ty,
                variant,
                fields,
            } => {
                let id = self.lw.lower_enum_ty(self.body.owner, *enum_ty)?;
                let (first, field_tys) = self.lw.enum_fields(id, *variant)?;
                if fields.len() != field_tys.len() {
                    return Err("operand count does not match its enum variant".into());
                }
                let mut active = Vec::with_capacity(fields.len());
                for (operand, ty) in fields.iter().zip(field_tys) {
                    let v = vidx(operand.value);
                    let erased = self.lw.is_erased_ty(ty);
                    if erased != matches!(self.slots[v], Slot::Erased) {
                        return Err("operand disagrees with its enum field representation".into());
                    }
                    active.push(if erased {
                        Expr::ConstU32(0)
                    } else {
                        self.value_of(v, out)?
                    });
                }
                self.assign_local(dst, self.lw.make_enum(id, *variant, first, active), out)
            }
            NExpr::GetEnumTag { value } | NExpr::IsEnumVariant { value, .. } => {
                let id = self
                    .lw
                    .lower_enum_ty(self.body.owner, self.value_ty(vidx(value.value)))?;
                let tag = self.enum_tag(*value, id, out)?;
                let observed = if let NExpr::IsEnumVariant { variant, .. } = expr {
                    if usize::from(variant.0) >= self.lw.enums[&id].variants.len() {
                        return Err("invalid key in enum variant test".into());
                    }
                    Expr::bin(BinOp::Eq, tag, Expr::ConstU32(u32::from(variant.0)))
                } else {
                    tag
                };
                self.assign_local(dst, observed, out)
            }
            NExpr::CodeRegionRef { .. }
            | NExpr::CodeRegionOffset { .. }
            | NExpr::CodeRegionLen { .. } => Err("code regions are not supported".into()),
            NExpr::StructuralRepack { .. } => {
                Err("structural repacking of parameters is not supported".into())
            }
            NExpr::PointerCast { .. } => Err("raw pointers are not supported".into()),
            NExpr::ItemQuote { .. } => Err("compile-time quotations are not supported".into()),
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
        match callee.owner(db) {
            BodyOwner::Func(func, _) => {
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
                // Core's IntWord implementation stages the low bits through u256.
                // For primitive shader integers these are exactly the bits of a
                // scalar cast. Custom IntWord conversions must run their own code.
                if let [arg] = args
                    && is_core_truncate(db, func)
                    && let [src, target] = callee.subst(db).generic_args(db)
                    && src.as_capability(db).is_none()
                    && target.as_capability(db).is_none()
                    && let Ok(from) = self.lw.num_of(*src)
                    && let Ok(to) = self.lw.num_of(*target)
                    && from.kind != NumKind::Bool
                    && to.kind != NumKind::Bool
                {
                    let value = self.value_of(vidx(arg.value), out)?;
                    let truncated = self.cast(from, to, value)?;
                    return self.assign_local(dst, truncated, out);
                }
                if func.body(db).is_none() {
                    let who = owner_name(db, callee.owner(db));
                    return Err(format!(
                        "call to `{who}`, which has no body here (an unresolved trait method or an unsupported extern)"
                    ));
                }
            }
            BodyOwner::Closure { .. } => {}
            _ => return Err("call has no statically lowerable function or closure body".into()),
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
                Arg::Ref(self.carrier_place(vidx(a.value), out)?)
            } else {
                Arg::Value(self.value_of(vidx(a.value), out)?)
            });
        }
        let ret_unit = self.lw.module.functions[id].ret.is_none();
        if matches!(self.slots[dst], Slot::Erased) || ret_unit {
            out.push(Stmt::Call {
                func: id,
                args: gargs,
            });
            Ok(())
        } else {
            if let Slot::Local(local) = self.slots[dst]
                && self.lw.module.contains_enum(&self.locals[local].ty)
            {
                self.keep.insert(local);
            }
            self.assign_local(
                dst,
                Expr::Call {
                    func: id,
                    args: gargs,
                },
                out,
            )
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
            RuntimeBuiltinFuncKind::GpuStore => 3,
            _ => return Err("unsupported GPU adapter".into()),
        };
        if args.len() != arity {
            return Err(format!("{kind:?} called with {} arguments", args.len()));
        }
        match kind {
            RuntimeBuiltinFuncKind::GpuGlobalX => {
                self.lw.rights.invocation()?;
                self.assign_local(dst, Expr::GlobalX, out)
            }
            RuntimeBuiltinFuncKind::GpuLen => {
                let slot = self.slot_arg(&args[0])?;
                self.declared_binding(slot, None, false)?;
                self.assign_local(dst, Expr::BufLen { slot }, out)
            }
            RuntimeBuiltinFuncKind::GpuLoad => {
                let slot = self.slot_arg(&args[0])?;
                let elem = self.adapter_elem(callee)?;
                self.declared_binding(slot, Some(&elem), false)?;
                let index = self.value_of(vidx(args[1].value), out)?;
                self.buffer_bounds(slot, &index, out);
                self.assign_local(
                    dst,
                    Expr::BufLoad {
                        slot,
                        elem,
                        index: Box::new(index),
                    },
                    out,
                )
            }
            RuntimeBuiltinFuncKind::GpuStore => {
                let slot = self.slot_arg(&args[0])?;
                let elem = self.adapter_elem(callee)?;
                self.declared_binding(slot, Some(&elem), true)?;
                let index = self.value_of(vidx(args[1].value), out)?;
                let value = self.value_of(vidx(args[2].value), out)?;
                self.buffer_bounds(slot, &index, out);
                self.writes = true;
                out.push(Stmt::BufStore {
                    slot,
                    elem,
                    index,
                    value,
                });
                Ok(())
            }
            _ => Err("unsupported GPU adapter".into()),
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
        match self.const_of.get(&vidx(a.value)) {
            Some(Expr::ConstU32(n)) => Ok(*n),
            _ => Err(
                "the slot of a buffer operation is not a constant after instance resolution".into(),
            ),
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
            return Err(format!(
                "slot {slot} is not among the buffers the stage declares"
            ));
        };
        if let Some(e) = elem
            && *e != b.elem
        {
            return Err(format!(
                "slot {slot} holds `{}` but the operation uses `{e}`",
                b.elem
            ));
        }
        if !write {
            self.lw.rights.read(slot)?;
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
            vals.push(self.value_of(vidx(a.value), out)?);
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
        match literal_predicate(&cond) {
            Some(false) => {}
            Some(true) => out.push(Stmt::Fault(kind.code())),
            None => out.push(Stmt::If {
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
            (Bool, U32) => Expr::Cast {
                to: Ty::U32,
                value: Box::new(a),
            },
            (Bool, I32) => Expr::Cast {
                to: Ty::I32,
                value: Box::new(a),
            },
            (U32, U32) => {
                if to.bits < from.bits {
                    self.wrap(to, a)
                } else {
                    a
                }
            }
            (I32, I32) => a,
            (U32, I32) => Expr::Cast {
                to: Ty::I32,
                value: Box::new(a),
            },
            (I32, U32) => self.wrap(
                to,
                Expr::Cast {
                    to: Ty::U32,
                    value: Box::new(a),
                },
            ),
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
        let zero = if num.kind == I32 {
            Expr::ConstI32(0)
        } else {
            Expr::ConstU32(0)
        };
        let one = if num.kind == I32 {
            Expr::ConstI32(1)
        } else {
            Expr::ConstU32(1)
        };
        // Full-width integer identities cannot overflow. Remove only the
        // literal, retaining the other operand exactly once, including any
        // call or fault. Narrow results still need their representation mask.
        if num.bits == 32
            && word(num.kind)
            && let Some(rhs) = b.as_ref()
        {
            match op {
                PrimOp::Add | PrimOp::WrapAdd if a == zero => return Ok(rhs.clone()),
                PrimOp::Add | PrimOp::WrapAdd | PrimOp::Sub | PrimOp::WrapSub if *rhs == zero => {
                    return Ok(a);
                }
                PrimOp::Mul | PrimOp::WrapMul if a == one => return Ok(rhs.clone()),
                PrimOp::Mul | PrimOp::WrapMul if *rhs == one => return Ok(a),
                _ => {}
            }
        }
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
                // Keep both operands and their evaluation order. Only the
                // impossible overflow edge disappears, never an earlier fault.
                if num.kind == U32
                    && num.bits == 32
                    && matches!(op, PrimOp::Mul)
                    && unsigned_ceiling(&a, out)
                        .checked_mul(unsigned_ceiling(&b, out))
                        .is_some()
                {
                    return Ok(Expr::bin(g, a, b));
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
                let g = if op == PrimOp::Div {
                    BinOp::DivNonZero
                } else {
                    BinOp::RemNonZero
                };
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
                    b if num.kind == I32 => Expr::Cast {
                        to: Ty::U32,
                        value: Box::new(b),
                    },
                    b => b,
                };
                let g = if op == PrimOp::Shl {
                    BinOp::Shl
                } else {
                    BinOp::Shr
                };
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
                if op == PrimOp::Shl {
                    self.wrap(num, r)
                } else {
                    r
                }
            }
        })
    }

    // ----- forwarding of single-use temporaries -----

    /// Fold a temporary that is assigned once and read once, in the same
    /// block, into the expression that reads it. Reads of other locals are
    /// not moved past a write to them.
    fn forward_temps(&mut self, cfg: &mut Cfg) {
        let writers = &self.lw.buf_writers;
        // A loop can delay reporting an earlier fault forever. It must also stay
        // ahead of later faults that would be observable only if it returns.
        let mut call_barriers = writers.clone();
        call_barriers.extend(&self.lw.looping);
        let faulting = self.lw.module.may_fault();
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
                // Inspect the consumer before substitution, including a definition that
                // might itself be forwarded. At most one faulting expression stays pending.
                flush_faulting_temp(&mut pending, &mut out, &faulting, |temp| {
                    let mut blocked = match &s {
                        Stmt::Assign { place, .. } => {
                            matches!(place.var, Var::Param(p) if self.params[p].by_ref)
                        }
                        Stmt::Call { func, args } => {
                            faulting[*func]
                                || call_barriers.contains(func)
                                || args.iter().any(|a| matches!(a, Arg::Ref(_)))
                        }
                        Stmt::BufStore { .. } => true,
                        _ => false,
                    };
                    s.each_expr(&mut |e| {
                        blocked = blocked
                            || contains_faulting_call(e, &faulting)
                            || expr_calls_any(e, &call_barriers)
                            || has_ref_call(e)
                            || expr_repeats_var(e, Var::Local(temp));
                    });
                    blocked
                });
                subst_stmt(&mut s, &mut pending);
                if let Stmt::Assign { place, value } = &s
                    && place.path.is_empty()
                    && let Var::Local(t) = place.var
                    && candidate[t]
                    && !has_ref_call(value)
                    && !expr_calls_any(value, &call_barriers)
                {
                    pending.push((t, value.clone()));
                    continue;
                }
                // flush pending definitions that this statement could invalidate
                let writes = stmt_writes(&s);
                let mut keep = Vec::new();
                for (t, e) in pending.drain(..) {
                    if writes.iter().any(|w| expr_reads_var(&e, *w))
                        || stmt_has_effects(&s, writers)
                        // Even a primitive fault check must run after an earlier faulting call.
                        || (matches!(s, Stmt::If { .. }) && contains_faulting_call(&e, &faulting))
                    {
                        out.push(Stmt::Assign {
                            place: Place::local(t),
                            value: e,
                        });
                    } else {
                        keep.push((t, e));
                    }
                }
                pending = keep;
                out.push(s);
            }
            match &mut b.term {
                // WGSL checks a condition's fault before branching. In a return, the
                // caller checks the flag before continuing.
                Term::Branch { cond: e, .. } | Term::Return(Some(e)) => {
                    flush_faulting_temp(&mut pending, &mut out, &faulting, |temp| {
                        expr_repeats_var(e, Var::Local(temp))
                    });
                    subst_expr(e, &mut pending);
                }
                _ => {}
            }
            for (t, e) in pending.drain(..) {
                out.push(Stmt::Assign {
                    place: Place::local(t),
                    value: e,
                });
            }
            b.stmts = out;
        }
    }
}

fn has_variant_step(path: &[NDataProjection]) -> bool {
    path.iter()
        .any(|step| matches!(step, NDataProjection::VariantField { .. }))
}

/// An already materialized selector, distinct typed keys, and an explicit default.
fn keyed_dispatch(
    selector: Expr,
    mut cases: Vec<(Expr, usize)>,
    default: usize,
    nblocks: usize,
    extra: &mut Vec<CfgBlock>,
) -> Term {
    let Some((first, first_bb)) = cases.first().cloned() else {
        return Term::Goto(default);
    };
    let mut next = default;
    for (key, then_bb) in cases.drain(1..).rev() {
        let else_bb = next;
        next = nblocks + extra.len();
        extra.push(CfgBlock {
            stmts: Vec::new(),
            term: Term::Branch {
                cond: Expr::bin(BinOp::Eq, selector.clone(), key),
                then_bb,
                else_bb,
            },
        });
    }
    Term::Branch {
        cond: Expr::bin(BinOp::Eq, selector, first),
        then_bb: first_bb,
        else_bb: next,
    }
}

/// Evaluate a Boolean literal or a predicate over typed literals.
fn literal_predicate(e: &Expr) -> Option<bool> {
    use BinOp::*;
    match e {
        Expr::ConstBool(value) => Some(*value),
        Expr::Unary(UnOp::Not, value) => Some(!literal_predicate(value)?),
        Expr::Binary(op @ (LAnd | LOr), a, b) => {
            // Both operands are evaluated by GIR.
            let a = literal_predicate(a)?;
            let b = literal_predicate(b)?;
            Some(if *op == LAnd { a && b } else { a || b })
        }
        Expr::Binary(op, a, b) => {
            let ord = match (&**a, &**b) {
                (Expr::ConstU32(a), Expr::ConstU32(b)) => a.cmp(b),
                (Expr::ConstI32(a), Expr::ConstI32(b)) => a.cmp(b),
                (Expr::ConstBool(a), Expr::ConstBool(b)) if matches!(op, Eq | Ne) => a.cmp(b),
                _ => return None,
            };
            Some(match op {
                Eq => ord.is_eq(),
                Ne => ord.is_ne(),
                Lt => ord.is_lt(),
                Le => ord.is_le(),
                Gt => ord.is_gt(),
                Ge => ord.is_ge(),
                _ => return None,
            })
        }
        _ => None,
    }
}

/// Resolve the trait separately because IntDowncast takes a type parameter.
/// Require the actual core implementation, not a user's implementation of
/// the same trait. The caller checks both substituted IntWord types.
fn is_core_truncate<'db>(db: &'db dyn SpannedHirAnalysisDb, func: Func<'db>) -> bool {
    if func.top_mod(db).ingot(db).kind(db) != IngotKind::Core {
        return false;
    }
    let Some(method) = func.trait_method_def(db) else {
        return false;
    };
    let Some(trait_def) = resolve_core_trait(db, func.scope(), &["num", "IntDowncast"]) else {
        return false;
    };
    method.containing_trait(db) == Some(trait_def)
        && method
            .name(db)
            .to_opt()
            .is_some_and(|n| n.data(db) == "downcast_truncate")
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
    Some((
        match intrinsic {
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
        },
        overflow,
    ))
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
/// pending expression may read the buffer. An unconditional fault also flushes every pending
/// expression because execution stops there.
fn stmt_has_effects(s: &Stmt, writers: &HashSet<FuncId>) -> bool {
    match s {
        // A test that only faults changes nothing but the condition it reads.
        Stmt::If { then, els, .. }
            if els.is_empty() && matches!(then.as_slice(), [Stmt::Fault(_)]) =>
        {
            false
        }
        Stmt::Call { .. } | Stmt::Fault(_) | Stmt::If { .. } | Stmt::BufStore { .. } => true,
        Stmt::Assign { value, .. } => expr_calls_any(value, writers),
        _ => false,
    }
}

/// A loop may never return. Calls to already lowered functions inherit that possibility.
fn stmts_may_loop(body: &[Stmt], looping: &HashSet<FuncId>) -> bool {
    body.iter().any(|s| {
        let mut may_loop = match s {
            Stmt::Loop { .. } => true,
            Stmt::Call { func, .. } => looping.contains(func),
            Stmt::If { then, els, .. } => {
                stmts_may_loop(then, looping) || stmts_may_loop(els, looping)
            }
            Stmt::Block { body } => stmts_may_loop(body, looping),
            _ => false,
        };
        s.each_expr(&mut |e| may_loop = may_loop || expr_calls_any(e, looping));
        may_loop
    })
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

/// Whether evaluating the expression can set the invocation's fault flag.
fn contains_faulting_call(e: &Expr, faulting: &[bool]) -> bool {
    let mut found = false;
    walk_expr(e, &mut |x| {
        if let Expr::Call { func, .. } = x
            && faulting[*func]
        {
            found = true;
        }
    });
    found
}

/// The printer expands array repeats, so a single GIR use here need not be a single WGSL use.
fn expr_repeats_var(e: &Expr, var: Var) -> bool {
    let mut found = false;
    walk_expr(e, &mut |x| {
        if let Expr::ArrayRepeat { len, value, .. } = x
            && *len != 1
            && expr_reads_var(value, var)
        {
            found = true;
        }
    });
    found
}

fn flush_faulting_temp(
    pending: &mut Vec<(usize, Expr)>,
    out: &mut Vec<Stmt>,
    faulting: &[bool],
    blocks: impl Fn(usize) -> bool,
) {
    if let Some(i) = pending
        .iter()
        .position(|(t, e)| contains_faulting_call(e, faulting) && blocks(*t))
    {
        let (t, e) = pending.remove(i);
        out.push(Stmt::Assign {
            place: Place::local(t),
            value: e,
        });
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use common::InputDb;
    use common::compilation::Target;
    use driver::DriverDataBase;
    use hir::analysis::semantic::{FieldIndex, NStructuralPath, ReadMode, verify_normalized_body};
    use salsa::Setter;
    use url::Url;

    #[test]
    fn stage_rights_do_not_follow_wire_access() {
        // Start with valid programs, then remove just one logical right at
        // the lowering boundary while retaining the original wire manifest.
        for (expr, missing) in [
            ("at.global_x()", "Invocation"),
            ("src.load(0)", "readable"),
            ("if src.len() == 0 { 0 } else { 1 }", "readable"),
        ] {
            let mut db = DriverDataBase::default();
            db.compilation_settings()
                .set_target(&mut db)
                .to(Target::Gpu);
            let url = Url::parse("file:///stage_rights.fe").unwrap();
            let source = format!(
                r#"
use std::gpu::{{Invocation, ReadBuffer, WriteBuffer}}
pub fn check_right() uses (at: Invocation, src: ReadBuffer<7, u32>, dst: mut WriteBuffer<7, u32>) {{
    dst.store(0, {expr})
}}
"#
            );
            db.workspace().touch(&mut db, url.clone(), Some(source));
            let file = db.workspace().get(&db, &url).unwrap();
            let top = db.top_mod(file);
            let diags = db.run_on_top_mod(top);
            assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
            let func = top.all_funcs(&db)[0];
            let ok = lower_function(&db, func).unwrap();
            assert_eq!(ok.manifest.unwrap().buffers[0].access, Access::ReadWrite);
            let (manifest, mut rights) = stage_access(&db, func).unwrap();
            if missing == "Invocation" {
                rights.invocation = false;
            } else {
                assert!(rights.readable.remove(&7));
            }
            let key = root_semantic_instance_key(&db, BodyOwner::Func(func, None)).unwrap();
            let mut lw = Lowerer::new(&db, Options::default(), manifest);
            lw.rights = rights;
            let err = lw
                .lower_instance(SemanticInstance::new(&db, key))
                .unwrap_err();
            assert!(err.to_string().contains(missing), "{expr}: {err}");
        }
    }

    #[test]
    fn normalized_get_enum_tag() {
        use crate::interp::{EvalError, run};

        let mut db = DriverDataBase::default();
        db.compilation_settings()
            .set_target(&mut db)
            .to(Target::Gpu);
        let url = Url::parse("file:///normalized_get_enum_tag.fe").unwrap();
        db.workspace().touch(
            &mut db,
            url.clone(),
            Some("enum Gap { A(!), B(u32), C }\nfn tag(_ input: own Gap) -> u8 { 0 }".into()),
        );
        let file = db.workspace().get(&db, &url).unwrap();
        let func = db.top_mod(file).all_funcs(&db)[0];
        let key = root_semantic_instance_key(&db, BodyOwner::Func(func, None)).unwrap();
        let inst = SemanticInstance::new(&db, key);
        let mut artifacts = normalize_runtime_semantic_body(&db, inst).unwrap();
        let body = &mut artifacts.body;
        let input = body
            .values
            .iter()
            .position(|value| matches!(value.definition, NValueDefinition::EntryParam { param: 0 }))
            .unwrap();
        let input = NOperand {
            value: NValueId::from_u32(input as u32),
            origin: None,
            mode: ReadMode::Read,
        };
        let result = body
            .blocks
            .iter()
            .find_map(|block| block.terminator.kind.returned())
            .unwrap()
            .value;
        let result_data = &body.values[vidx(result)];
        assert_eq!(
            result_data.ty,
            TyId::new(&db, TyData::TyBase(TyBase::Prim(PrimTy::U8)))
        );
        let NValueDefinition::Statement { block, statement } = result_data.definition else {
            panic!("expected a statement-defined tag result");
        };
        let definition = &mut body.blocks[bidx(block)].statements[statement as usize];
        definition.kind = NStatementKind::Define {
            result,
            expr: NExpr::GetEnumTag { value: input },
        };
        verify_normalized_body(&db, body).unwrap();

        for options in [
            Options::default(),
            Options {
                forward_temps: false,
                simplify: false,
            },
        ] {
            let mut lowerer = Lowerer::new(&db, options, None);
            let (function, _) = lowerer
                .lower_normalized_body(Some(func), "tag", artifacts.clone())
                .unwrap();
            assert_eq!(function.ret, Some(Ty::U32));
            let root = lowerer.module.add_function(function);
            let read_tag = |tag| {
                let input = Val::Struct(vec![Val::U32(tag), Val::U32(0)]);
                run(&lowerer.module, root, vec![input])
            };
            assert_eq!(read_tag(2).unwrap().ret, Some(Val::U32(2)));
            assert_eq!(read_tag(1).unwrap().ret, Some(Val::U32(1)));
            for tag in [0, u32::MAX] {
                assert_eq!(
                    read_tag(tag).unwrap_err(),
                    EvalError::Fault(FaultKind::AssertFailed.code()),
                );
            }
        }

        // A malformed projection must not read the physical tag as field zero.
        artifacts.body.blocks[bidx(block)].statements[statement as usize].kind =
            NStatementKind::Define {
                result,
                expr: NExpr::ProjectValue {
                    value: input,
                    path: NStructuralPath(NDataPath::new(vec![NDataProjection::Field(
                        FieldIndex(0),
                    )])),
                },
            };
        let mut lowerer = Lowerer::new(&db, Options::default(), None);
        let Err(diag) = lowerer.lower_normalized_body(Some(func), "tag", artifacts) else {
            panic!("plain field accessed enum storage");
        };
        assert_eq!(diag, "plain field projection cannot access enum storage");
    }

    #[test]
    fn drop_glue_refuses_const_argument_as_owned_component() {
        let mut db = DriverDataBase::default();
        db.compilation_settings()
            .set_target(&mut db)
            .to(Target::Gpu);
        let url = Url::parse("file:///drop_glue_const_argument.fe").unwrap();
        db.workspace()
            .touch(&mut db, url.clone(), Some("pub fn root() {}".into()));
        let file = db.workspace().get(&db, &url).unwrap();
        let top = db.top_mod(file);
        let func = top.all_funcs(&db)[0];
        let key = root_semantic_instance_key(&db, BodyOwner::Func(func, None)).unwrap();
        let inst = SemanticInstance::new(&db, key);

        let string = TyId::string_with_len(&db, 4);
        let capacity = string.generic_args(&db)[0];
        assert_eq!(
            Lowerer::drop_reaches_impl(&db, inst, string, false),
            Ok(false)
        );
        assert_eq!(
            Lowerer::drop_reaches_impl(&db, inst, capacity, false),
            Err(capacity)
        );
    }

    /// Runtime admission refuses every body that holds a quotation, so no Fe program reaches
    /// the lowering of `NExpr::ItemQuote`. The arm is exercised directly: it refuses with an
    /// ordinary error and emits nothing.
    #[test]
    fn a_quotation_is_refused_by_the_expression_lowering() {
        let mut db = DriverDataBase::default();
        db.compilation_settings()
            .set_target(&mut db)
            .to(Target::Gpu);
        let url = Url::parse("file:///quotation_refusal.fe").unwrap();
        db.workspace().touch(
            &mut db,
            url.clone(),
            Some("pub fn one() -> u32 {\n    1\n}\n".into()),
        );
        let file = db.workspace().get(&db, &url).unwrap();
        let func = db.top_mod(file).all_funcs(&db)[0];
        let expression = func.body(&db).unwrap().exprs(&db).keys().next().unwrap();

        let key = root_semantic_instance_key(&db, BodyOwner::Func(func, None)).unwrap();
        let body = normalize_runtime_semantic_body(&db, SemanticInstance::new(&db, key))
            .unwrap()
            .body;
        let nvalues = body.values.len();
        let nroots = body.roots.len();
        let mut lowerer = Lowerer::new(&db, Options::default(), None);
        let mut fl = FnLower {
            lw: &mut lowerer,
            func: Some(func),
            name: "one".into(),
            body,
            flow: &[],
            reachable: Vec::new(),
            projection: None,
            checked: true,
            // A value with a representation, so that the lowering does not skip it as erased.
            slots: vec![Slot::Local(0); nvalues.max(1)],
            root_slots: vec![RootSlot::Erased; nroots],
            locals: Vec::new(),
            params: Vec::new(),
            param_of_entry: HashMap::new(),
            writes: false,
            const_of: HashMap::new(),
            temp_roots: HashMap::new(),
            keep: HashSet::new(),
            temps: 0,
        };

        let quote = NExpr::ItemQuote {
            expression,
            holes: Box::default(),
        };
        let mut out = Vec::new();
        let err = fl
            .lower_expr(0, &quote, &mut out)
            .expect_err("a quotation is refused");
        assert_eq!(err, "compile-time quotations are not supported");
        assert!(out.is_empty());
    }
}
