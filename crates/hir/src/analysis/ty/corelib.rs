use common::ingot::IngotKind;
use num_traits::ToPrimitive;
use rustc_hash::FxHashSet;

use crate::{
    analysis::{
        HirAnalysisDb,
        name_resolution::{
            NameDomain, PathRes, method_selection::MethodCandidate, resolve_ident_to_bucket,
            resolve_path,
        },
        ty::{
            const_ty::demand_concrete_specialized_const_ty,
            trait_def::TraitInstId,
            trait_resolution::{
                GoalSatisfiability, PredicateListId, TraitSolveCx, goal_holds, is_goal_satisfiable,
            },
            ty_def::{BorrowKind, PrimTy, TyBase, TyData, TyId},
            visitor::{TyVisitable, TyVisitor, walk_ty},
        },
    },
    hir_def::{
        ArithBinOp, CallableDef, CompBinOp, Func, FuncParamMode, IdentId, PathId, Trait,
        scope_graph::ScopeId,
    },
    semantic::EffectRequirementKey,
};

/// Resolve a trait in the core library by an explicit trait path, excluding the "core" root segment.
pub fn resolve_core_trait<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    segments: &[&str],
) -> Option<Trait<'db>> {
    let (module_segments, [trait_name]) = segments.split_last_chunk::<1>()?;
    let root_scope = lib_root_scope(db, scope, "core")?;
    let mut module_path = PathId::from_ident(db, IdentId::make_ingot(db));

    for segment in module_segments {
        module_path = module_path.push_str(db, segment);
    }

    let assumptions = PredicateListId::empty_list(db);
    let Ok(PathRes::Mod(module_scope)) =
        resolve_path(db, module_path, root_scope, assumptions, false)
    else {
        return None;
    };

    let trait_name = IdentId::new(db, trait_name.to_string());
    let bucket = resolve_ident_to_bucket(db, PathId::from_ident(db, trait_name), module_scope);
    bucket.pick(NameDomain::TYPE).as_ref().ok()?.trait_()
}

#[salsa::interned]
#[derive(Debug)]
pub struct LibPath<'db> {
    pub string: String,
}

/// Resolve a type by a fully-qualified `core::...` or `std::...` path string.
///
/// This is a cached wrapper around `resolve_path` intended for backend consumers (e.g. MIR)
/// that need stable access to a small set of core/std helper types.
pub fn resolve_lib_type_path<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    path: &str,
) -> Option<TyId<'db>> {
    let path_id = LibPath::new(db, path.to_string());
    resolve_lib_path(db, scope, path_id)
}

/// The concrete value of `n`, a specialized `usize` const such as the `N` of
/// `__keccak256<N>`, whose signature fixes the type of its input.
pub fn concrete_usize<'db>(db: &'db dyn HirAnalysisDb, n: TyId<'db>) -> Option<usize> {
    let usize_ty = TyId::new(db, TyData::TyBase(TyBase::Prim(PrimTy::Usize)));
    demand_concrete_specialized_const_ty(db, n, usize_ty)?
        .integer_value(db)?
        .to_usize()
}

/// Resolve a function by a fully-qualified `core::...` or `std::...` path string.
///
/// Returns the `Func` HIR item for the resolved function.
pub fn resolve_lib_func_path<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    path: &str,
) -> Option<crate::hir_def::Func<'db>> {
    let path_id = LibPath::new(db, path.to_string());
    resolve_lib_func(db, scope, path_id)
}

/// Resolve a trait by a fully-qualified `core::...` or `std::...` path string.
pub fn resolve_lib_trait_path<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    path: &str,
) -> Option<Trait<'db>> {
    let path_id = LibPath::new(db, path.to_string());
    resolve_lib_trait(db, scope, path_id)
}

/// Returns `true` if `func` is the library function at the fully-qualified
/// `core::...` or `std::...` path.
///
/// Check the defining ingot before resolving the path. A local module named
/// `core` can otherwise make an ordinary extern resolve to itself.
pub fn lib_func_matches<'db>(db: &'db dyn HirAnalysisDb, func: Func<'db>, path: &str) -> bool {
    let func = func.trait_method_def(db).unwrap_or(func);
    let Some((root, _)) = path.split_once("::") else {
        return false;
    };
    is_lib_root(func.top_mod(db).ingot(db).kind(db), root)
        && resolve_lib_func_path(db, func.scope(), path) == Some(func)
}

/// Returns `true` if `trait_` is the library trait at the fully-qualified
/// `core::...` or `std::...` path.
///
/// Check the defining ingot before resolving the path. A local module named
/// `core` or `std` can otherwise make an ordinary trait resolve to itself.
pub fn lib_trait_matches<'db>(db: &'db dyn HirAnalysisDb, trait_: Trait<'db>, path: &str) -> bool {
    let Some((root, _)) = path.split_once("::") else {
        return false;
    };
    is_lib_root(trait_.top_mod(db).ingot(db).kind(db), root)
        && resolve_lib_trait_path(db, trait_.scope(), path) == Some(trait_)
}

#[derive(Clone, Copy)]
pub enum ContractMetadataKind {
    InitCodeOffset,
    InitCodeLen,
}

/// These declarations are implemented by the compiler only for concrete contract
/// types. An unresolved trait call still needs its implementation selected.
pub fn contract_metadata_kind<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
) -> Option<ContractMetadataKind> {
    let trait_ = func.containing_trait(db)?;
    if !lib_trait_matches(db, trait_, "std::evm::Contract") {
        return None;
    }
    match func.name(db).to_opt()?.data(db).as_str() {
        "init_code_offset" => Some(ContractMetadataKind::InitCodeOffset),
        "init_code_len" => Some(ContractMetadataKind::InitCodeLen),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MemoryAccessKind {
    Read,
    MutAccess,
    Write,
    Move,
}

impl MemoryAccessKind {
    pub fn borrow_kind(self) -> BorrowKind {
        match self {
            Self::Read => BorrowKind::Ref,
            Self::MutAccess | Self::Write | Self::Move => BorrowKind::Mut,
        }
    }
}

macro_rules! define_runtime_intrinsics {
    ($($variant:ident => ($ingot:ident, [$($segment:literal),+])),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
        pub enum RuntimeBuiltinFuncKind {
            $($variant),+
        }

        #[salsa::tracked(returns(copy))]
        pub fn runtime_builtin_func_kind<'db>(
            db: &'db dyn HirAnalysisDb,
            func: Func<'db>,
        ) -> Option<RuntimeBuiltinFuncKind> {
            let ingot = func.top_mod(db).ingot(db).kind(db);
            let path = runtime_builtin_func_path(db, func)?;
            let builtin = match (ingot, path.as_slice()) {
                $((IngotKind::$ingot, [$($segment),+]) => RuntimeBuiltinFuncKind::$variant),+,
                _ => return None,
            };
            let root = match ingot {
                IngotKind::Core => "core",
                IngotKind::Std => "std",
                _ => return None,
            };
            let mut stable_path = root.to_string();
            for segment in path {
                stable_path.push_str("::");
                stable_path.push_str(segment);
            }
            (resolve_lib_func_path(db, func.scope(), &stable_path) == Some(func))
                .then_some(builtin)
        }

    };
}

define_runtime_intrinsics! {
    Malloc => (Core, ["ptr", "alloc_raw"]),
    TryMalloc => (Core, ["ptr", "try_alloc_raw"]),
    Free => (Core, ["ptr", "dealloc_raw"]),
    Realloc => (Core, ["ptr", "realloc_raw"]),
    TryRealloc => (Core, ["ptr", "try_realloc_raw"]),
    Forget => (Core, ["mem", "forget"]),
    NeedsDrop => (Core, ["mem", "needs_drop"]),
    PtrOffsetBytes => (Core, ["ptr", "offset_bytes"]),
    PtrEq => (Core, ["ptr", "addr_eq"]),
    BytesPtr => (Core, ["ptr", "bytes_ptr"]),
    BytesMutPtr => (Core, ["ptr", "bytes_mut_ptr"]),
    Mload => (Std, ["evm", "ops", "mload"]),
    Mstore => (Std, ["evm", "ops", "mstore"]),
    Mstore8 => (Std, ["evm", "ops", "mstore8"]),
    Mcopy => (Core, ["ptr", "copy_mem"]),
    ZeroMem => (Core, ["ptr", "zero_mem"]),
    ReadPaddedWord => (Core, ["ptr", "read_padded_word"]),
    Msize => (Std, ["evm", "ops", "msize"]),
    Sload => (Std, ["evm", "ops", "sload"]),
    Sstore => (Std, ["evm", "ops", "sstore"]),
    SloadHashed => (Std, ["evm", "ops", "sload_hashed"]),
    SstoreHashed => (Std, ["evm", "ops", "sstore_hashed"]),
    CallDataLoad => (Std, ["evm", "ops", "calldataload"]),
    CallDataCopy => (Std, ["evm", "ops", "calldatacopy"]),
    CallDataSize => (Std, ["evm", "ops", "calldatasize"]),
    ReturnDataCopy => (Std, ["evm", "ops", "returndatacopy"]),
    ReturnDataSize => (Std, ["evm", "ops", "returndatasize"]),
    CodeCopy => (Std, ["evm", "ops", "codecopy"]),
    CodeSize => (Std, ["evm", "ops", "codesize"]),
    ExtCodeCopy => (Std, ["evm", "ops", "extcodecopy"]),
    ExtCodeSize => (Std, ["evm", "ops", "extcodesize"]),
    ExtCodeHash => (Std, ["evm", "ops", "extcodehash"]),
    Keccak256 => (Std, ["evm", "ops", "keccak256"]),
    AddMod => (Core, ["num", "addmod"]),
    MulMod => (Core, ["num", "mulmod"]),
    LeadingZeros => (Core, ["num", "leading_zeros"]),
    TrailingZeros => (Core, ["num", "trailing_zeros"]),
    ToBigEndian => (Core, ["num", "to_be"]),
    FromBigEndian => (Core, ["num", "from_be"]),
    ToLittleEndian => (Core, ["num", "to_le"]),
    FromLittleEndian => (Core, ["num", "from_le"]),
    SwapBytes => (Core, ["num", "swap_bytes"]),
    BlackBox => (Core, ["hint", "black_box"]),
    Sha256Compress => (Core, ["hash", "sha256_compress"]),
    Byte => (Std, ["evm", "ops", "byte"]),
    SignExtend => (Std, ["evm", "ops", "signextend"]),
    Address => (Std, ["evm", "ops", "address"]),
    Caller => (Std, ["evm", "ops", "caller"]),
    CallValue => (Std, ["evm", "ops", "callvalue"]),
    Origin => (Std, ["evm", "ops", "origin"]),
    GasPrice => (Std, ["evm", "ops", "gasprice"]),
    CoinBase => (Std, ["evm", "ops", "coinbase"]),
    Balance => (Std, ["evm", "ops", "balance"]),
    Timestamp => (Std, ["evm", "ops", "timestamp"]),
    Number => (Std, ["evm", "ops", "number"]),
    PrevRandao => (Std, ["evm", "ops", "prevrandao"]),
    GasLimit => (Std, ["evm", "ops", "gaslimit"]),
    ChainId => (Std, ["evm", "ops", "chainid"]),
    BaseFee => (Std, ["evm", "ops", "basefee"]),
    SelfBalance => (Std, ["evm", "ops", "selfbalance"]),
    BlockHash => (Std, ["evm", "ops", "blockhash"]),
    BlobHash => (Std, ["evm", "ops", "blobhash"]),
    BlobBaseFee => (Std, ["evm", "ops", "blobbasefee"]),
    Gas => (Std, ["evm", "ops", "gas"]),
    Call => (Std, ["evm", "ops", "call"]),
    StaticCall => (Std, ["evm", "ops", "staticcall"]),
    StaticCallPrecompile => (Std, ["evm", "ops", "staticcall_precompile"]),
    DelegateCall => (Std, ["evm", "ops", "delegatecall"]),
    Create => (Std, ["evm", "ops", "create"]),
    Create2 => (Std, ["evm", "ops", "create2"]),
    Log0 => (Std, ["evm", "ops", "log0"]),
    Log1 => (Std, ["evm", "ops", "log1"]),
    Log2 => (Std, ["evm", "ops", "log2"]),
    Log3 => (Std, ["evm", "ops", "log3"]),
    Log4 => (Std, ["evm", "ops", "log4"]),
    Revert => (Std, ["evm", "ops", "revert"]),
    RevertEmpty => (Std, ["evm", "ops", "revert_empty"]),
    ReturnData => (Std, ["evm", "ops", "return_data"]),
    SelfDestruct => (Std, ["evm", "ops", "selfdestruct"]),
    Stop => (Std, ["evm", "ops", "stop"]),
    Panic => (Core, ["panic"]),
    PanicWithValue => (Core, ["panic_with_value"]),
    PanicUnwrapErr => (Core, ["panic_unwrap_err"]),
    PanicCode => (Core, ["panic_code"]),
    Todo => (Core, ["todo"]),
    IntrinsicKeccak256 => (Core, ["intrinsic", "__keccak256"]),
    IntrinsicKeccakWords => (Core, ["intrinsic", "__keccak_words"]),
    Clear => (Core, ["intrinsic", "clear"]),
}

impl RuntimeBuiltinFuncKind {
    /// The Fe routine substituted for this builtin during runtime lowering.
    pub fn hash_routine_path(self, evm: bool) -> Option<&'static str> {
        match (self, evm) {
            (Self::Keccak256, false) => Some("core::hash::keccak_raw"),
            (Self::IntrinsicKeccak256, false) => Some("core::hash::keccak_packed"),
            (Self::IntrinsicKeccakWords, false) => Some("core::hash::keccak_words"),
            (Self::Sha256Compress, true) => Some("core::hash::sha256_compress_routine"),
            _ => None,
        }
    }

    /// Whether this is a panic with a payload value: `panic_with_value`, or
    /// `panic_unwrap_err`, which `Result::unwrap` panics with. Both revert
    /// with the payload's encoding and behave alike everywhere, except for
    /// the trap a native target reports for a payload without an encoding.
    pub fn is_panic_with_value(self) -> bool {
        matches!(self, Self::PanicWithValue | Self::PanicUnwrapErr)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum NumericExternIntrinsic {
    CheckedBinary(ArithBinOp),
    WrappingBinary(ArithBinOp),
    SaturatingBinary(OverflowArithmetic),
    OverflowingBinary(OverflowArithmetic),
    Comparison(CompBinOp),
    BoolBinary(ArithBinOp),
    CheckedNeg,
    BitNot,
    BoolNot,
}

#[derive(Clone, Copy)]
pub(crate) enum AttrTarget {
    Type,
    Field,
    Variant,
    Decl,
}

#[derive(Clone, Copy)]
pub(crate) enum ReflectIntrinsic {
    TypeEq,
    SizeOf,
    KindOf,
    Describe,
    FieldType,
    FieldCount,
    Field,
    FieldIndex,
    FieldName,
    FieldTy,
    VariantCount,
    Variant,
    VariantIndex,
    VariantName,
    IsUnitVariant,
    IsTupleVariant,
    IsRecordVariant,
    VariantFieldCount,
    VariantField,
    AttrCount(AttrTarget),
    Attr(AttrTarget),
    AttrName,
    AttrValueKind,
    AttrArgCount,
    Arity,
    Parameter,
    AppHead,
    AppArgCount,
    AppArg,
    AllFieldsVisible,
    TypeName,
    DeclOf,
    DeclEq,
    DeclName,
    DeclKind,
    DeclVisibility,
    DeclIsVisible,
    DeclPathLen,
    DeclPathSegment,
    DeclSite,
    DeclType,
    DeclOpenType,
    OwnerModule,
    DeclAsModule,
    ModuleDecl,
    ModuleEntryCount,
    ModuleEntryName,
    ModuleEntryKind,
    ModuleEntryDecl,
    ModuleEntryVisibility,
    ModuleEntrySite,
    VariantAllFieldsVisible,
    FieldIsNamed,
    ArrayElem,
    ArrayLen,
    IntBitWidth,
    IntIsSigned,
    IntIsPointerSized,
    TypeKind,
    KindTag,
    KindArity,
    KindParam,
    KindResult,
    KindConstTy,
    KindEq,
    DeclGenericParamCount,
    DeclGenericParamKind,
    DeclGenericParamName,
    DeclGenericParamTy,
    DeclGenericParamConstTy,
    DeclGenericParamConst,
    AppArgKind,
    AppTypeArg,
    AppConstArg,
    ConstArgEq,
    ConstArgStatus,
    ConstArgTy,
    ConstArgParamName,
    ConstArgAsBool,
    ConstArgFitsUsize,
    ConstArgAsUsize,
    ConstArgAsU256,
    AttrHasArgs,
    AttrHasValue,
    AttrPathLen,
    AttrPathSegment,
    AttrSite,
    AttrValue,
    AttrArgHasKey,
    AttrArgKeyLen,
    AttrArgKeySegment,
    AttrArgHasValue,
    AttrArgValue,
    AttrArgSite,
    AttrValKind,
    AttrValIdent,
    AttrValBool,
    AttrValFitsUsize,
    AttrValUsize,
    AttrValStrLen,
    AttrValStrByteAt,
    FunctionOf,
    DeclAsFunc,
    FuncDecl,
    FuncEq,
    FuncIsInstantiated,
    FuncSite,
    FuncHasBody,
    BodyOf,
    FuncGenericParamCount,
    FuncGenericParamKind,
    FuncGenericParamName,
    FuncGenericParamTy,
    FuncGenericParamConstTy,
    FuncGenericArgCount,
    FuncGenericArgKind,
    FuncGenericTypeArg,
    FuncGenericConstArg,
    FuncReturnTy,
    FuncHasReceiver,
    FuncReceiverTy,
    FuncParamCount,
    FuncParamIsReceiver,
    FuncParamHasName,
    FuncParamName,
    FuncParamHasLabel,
    FuncParamLabel,
    FuncParamIsLabelSuppressed,
    FuncParamIsSpread,
    FuncParamMode,
    FuncParamTy,
    FuncParamSite,
    FuncEffectiveParamsStatus,
    FuncEffectiveParamCount,
    FuncEffectiveParamDeclaredIndex,
    FuncEffectiveParamMode,
    FuncEffectiveParamTy,
    FuncEffectiveParamHasLabel,
    FuncEffectiveParamLabel,
    FuncDeclaredEffectCount,
    FuncDeclaredEffect,
    EffectDeclHasExplicitName,
    EffectDeclName,
    EffectDeclKeyKind,
    EffectDeclKeyTy,
    EffectDeclKeyTrait,
    EffectDeclRowName,
    EffectDeclMutability,
    EffectDeclSite,
    FuncResolvedEffectsStatus,
    FuncResolvedEffectCount,
    FuncResolvedEffect,
    EffectReqStatus,
    EffectReqName,
    EffectReqKeyKind,
    EffectReqKeyTy,
    EffectReqKeyTrait,
    EffectReqRowName,
    EffectReqMutability,
    EffectReqIsFromRow,
    EffectReqDeclaredIndex,
    EffectReqSite,
    FuncConstraintCount,
    FuncConstraint,
    DeclConstraintCount,
    DeclConstraint,
    PredicateKind,
    PredicateSubject,
    PredicateTrait,
    PredicateTraitArgCount,
    PredicateTraitArgKind,
    PredicateTraitTypeArg,
    PredicateTraitConstArg,
    PredicateMutability,
    PredicateBoundKind,
    PredicateSite,
    TraitSelfParam,
    TraitSuperCount,
    TraitSuper,
    TraitMethodCount,
    TraitMethod,
    TraitMethodHasDefault,
    TraitAssocTypeCount,
    TraitAssocTypeName,
    TraitAssocTypeKind,
    TraitAssocTypeHasDefault,
    TraitAssocTypeDefault,
    TraitAssocTypeSite,
    TraitAssocConstCount,
    TraitAssocConstName,
    TraitAssocConstTy,
    TraitAssocConstHasDefault,
    TraitAssocConstSite,
    TraitRowCount,
    TraitRowName,
    FuncHasTraitSelection,
    FuncTraitSelection,
    PredicateSelection,
    TraitSelectionStatus,
    TraitSelectionTrait,
    TraitSelectionSelfTy,
    TraitSelectionMethodOrigin,
    TraitSelectionMethod,
    TraitSelectionAssocTypeOrigin,
    TraitSelectionAssocType,
    TraitSelectionAssocConstOrigin,
}

#[derive(Clone, Copy)]
pub(crate) enum MetaExternIntrinsic {
    Ident,
    IdentOf,
    IdentEq,
    IdentLen,
    IdentByteAt,
    Fail,
    FailRange,
    StringLiteral,
    Empty,
    Append,
    Init,
    Construct,
    ConstructApplied,
    ConstructVariant,
    OpenRecvBinding,
    OpenLocalBinding,
    ScopedBindingExpr,
    CloseScopedBinding,
    OpenTypePat,
    OpenAppliedTypePat,
    OpenVariantPat,
    PatScopeField,
    ClosePatScope,
    CodeFragmentKind,
    TemplateOf,
    TemplateCodeCategory,
    TemplateSite,
    TemplateChunkCount,
    TemplateChunkLen,
    TemplateChunkByteAt,
    TemplateHoleCount,
    TemplateHole,
    TemplateHoleOrdinal,
    TemplateHoleIsSpread,
    TemplateHoleExpected,
    TemplateHoleValueKind,
    TemplateHoleSite,
    TemplateHoleAsIdent,
    TemplateHoleAsField,
    TemplateHoleAsType,
    TemplateHoleMatchesCode,
    TemplateHoleAsCode,
    TemplateHoleAsBool,
    TemplateHoleFitsUsize,
    TemplateHoleAsUsize,
    TemplateHoleStrLen,
    TemplateHoleStrByteAt,
    TemplateEmpty,
    TemplateText,
    TemplateTextRange,
    TemplateAsset,
    TemplateHoleNew,
    TemplateAppend,
    TemplateDataChunkCount,
    TemplateDataChunkLen,
    TemplateDataChunkByteAt,
    TemplateDataHoleCount,
    TemplateDataHoleAt,
    TemplateDataHoleSite,
}

#[derive(Clone, Copy)]
pub(crate) enum AssetIntrinsic {
    Open,
    Len,
    ByteAt,
    EqBytes,
    EqRange,
    CmpRange,
    FindByte,
    SkipAsciiWs,
    IdentFrom,
    StringLitFrom,
}

#[derive(Clone, Copy)]
pub(crate) enum CtfeExternIntrinsic {
    SizeOf,
    StorageSlots,
    Keccak256,
    KeccakWords,
    Bitcast,
    Numeric(NumericExternIntrinsic),
    AddMod,
    MulMod,
    LeadingZeros,
    TrailingZeros,
    Abort(AbortIntrinsic),
    Reflect(ReflectIntrinsic),
    Asset(AssetIntrinsic),
    Meta(MetaExternIntrinsic),
}

/// An aborting function: constant evaluation stops with an error at a call.
#[derive(Clone, Copy)]
pub(crate) enum AbortIntrinsic {
    Panic,
    PanicCode,
    PanicWithValue,
    Todo,
    RevertEmpty,
}

pub(crate) fn ctfe_extern_intrinsic_kind<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
) -> Option<CtfeExternIntrinsic> {
    if !func.is_extern(db) || func.body(db).is_some() {
        return None;
    }
    match runtime_builtin_func_kind(db, func) {
        Some(RuntimeBuiltinFuncKind::AddMod) => return Some(CtfeExternIntrinsic::AddMod),
        Some(RuntimeBuiltinFuncKind::MulMod) => return Some(CtfeExternIntrinsic::MulMod),
        Some(RuntimeBuiltinFuncKind::LeadingZeros) => {
            return Some(CtfeExternIntrinsic::LeadingZeros);
        }
        Some(RuntimeBuiltinFuncKind::TrailingZeros) => {
            return Some(CtfeExternIntrinsic::TrailingZeros);
        }
        Some(RuntimeBuiltinFuncKind::Panic) => {
            return Some(CtfeExternIntrinsic::Abort(AbortIntrinsic::Panic));
        }
        Some(RuntimeBuiltinFuncKind::PanicCode) => {
            return Some(CtfeExternIntrinsic::Abort(AbortIntrinsic::PanicCode));
        }
        Some(kind) if kind.is_panic_with_value() => {
            return Some(CtfeExternIntrinsic::Abort(AbortIntrinsic::PanicWithValue));
        }
        Some(RuntimeBuiltinFuncKind::Todo) => {
            return Some(CtfeExternIntrinsic::Abort(AbortIntrinsic::Todo));
        }
        Some(RuntimeBuiltinFuncKind::RevertEmpty) => {
            return Some(CtfeExternIntrinsic::Abort(AbortIntrinsic::RevertEmpty));
        }
        _ => {}
    }
    if lib_func_matches(db, func, "core::intrinsic::size_of") {
        Some(CtfeExternIntrinsic::SizeOf)
    } else if lib_func_matches(db, func, "core::intrinsic::storage_slots") {
        Some(CtfeExternIntrinsic::StorageSlots)
    } else if lib_func_matches(db, func, "core::intrinsic::__keccak256") {
        Some(CtfeExternIntrinsic::Keccak256)
    } else if lib_func_matches(db, func, "core::intrinsic::__keccak_words") {
        Some(CtfeExternIntrinsic::KeccakWords)
    } else if lib_func_matches(db, func, "core::num::__bitcast") {
        Some(CtfeExternIntrinsic::Bitcast)
    } else if lib_func_matches(db, func, "core::reflect::__reflect_type_eq") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::TypeEq))
    } else if lib_func_matches(db, func, "core::asset::__asset_open") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::Open))
    } else if lib_func_matches(db, func, "core::asset::__asset_len") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::Len))
    } else if lib_func_matches(db, func, "core::asset::__asset_byte_at") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::ByteAt))
    } else if lib_func_matches(db, func, "core::asset::__asset_eq_bytes") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::EqBytes))
    } else if lib_func_matches(db, func, "core::asset::__asset_eq_range") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::EqRange))
    } else if lib_func_matches(db, func, "core::asset::__asset_cmp_range") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::CmpRange))
    } else if lib_func_matches(db, func, "core::asset::__asset_find_byte") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::FindByte))
    } else if lib_func_matches(db, func, "core::asset::__asset_skip_ascii_ws") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::SkipAsciiWs))
    } else if lib_func_matches(db, func, "core::asset::__asset_ident_from") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::IdentFrom))
    } else if lib_func_matches(db, func, "core::asset::__asset_string_lit_from") {
        Some(CtfeExternIntrinsic::Asset(AssetIntrinsic::StringLitFrom))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_size_of") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::SizeOf))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_kind_of") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::KindOf))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_describe") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::Describe))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_field_type") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FieldType))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_field_count") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FieldCount))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_field") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::Field))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_field_index") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FieldIndex))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_field_name") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FieldName))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_field_ty") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FieldTy))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_variant_count") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::VariantCount))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_variant") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::Variant))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_variant_index") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::VariantIndex))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_variant_name") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::VariantName))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_is_unit_variant") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::IsUnitVariant,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_is_tuple_variant") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::IsTupleVariant,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_is_record_variant") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::IsRecordVariant,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_variant_field_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::VariantFieldCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_variant_field") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::VariantField))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_type_attr_count") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrCount(
            AttrTarget::Type,
        )))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_type_attr") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::Attr(
            AttrTarget::Type,
        )))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_field_attr_count") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrCount(
            AttrTarget::Field,
        )))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_field_attr") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::Attr(
            AttrTarget::Field,
        )))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_variant_attr_count") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrCount(
            AttrTarget::Variant,
        )))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_variant_attr") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::Attr(
            AttrTarget::Variant,
        )))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_name") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrName))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_value_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AttrValueKind,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_arg_count") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrArgCount))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_arity") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::Arity))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_parameter") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::Parameter))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_app_head") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AppHead))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_app_arg_count") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AppArgCount))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_app_arg") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AppArg))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_all_fields_visible") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AllFieldsVisible,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_type_name") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::TypeName))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_of") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclOf))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_eq") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclEq))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_name") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclName))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_kind") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclKind))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_visibility") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclVisibility,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_is_visible") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclIsVisible,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_path_len") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclPathLen))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_path_segment") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclPathSegment,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_site") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclSite))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_type") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclType))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_open_type") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclOpenType))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_attr_count") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrCount(
            AttrTarget::Decl,
        )))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_attr") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::Attr(
            AttrTarget::Decl,
        )))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_owner_module") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::OwnerModule))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_as_module") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclAsModule))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_module_decl") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::ModuleDecl))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_module_entry_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ModuleEntryCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_module_entry_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ModuleEntryName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_module_entry_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ModuleEntryKind,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_module_entry_decl") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ModuleEntryDecl,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_module_entry_visibility") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ModuleEntryVisibility,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_module_entry_site") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ModuleEntrySite,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_variant_all_fields_visible",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::VariantAllFieldsVisible,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_field_is_named") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FieldIsNamed))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_array_elem") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::ArrayElem))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_array_len") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::ArrayLen))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_int_bit_width") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::IntBitWidth))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_int_is_signed") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::IntIsSigned))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_int_is_pointer_sized") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::IntIsPointerSized,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_type_kind") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::TypeKind))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_kind_tag") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::KindTag))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_kind_arity") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::KindArity))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_kind_param") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::KindParam))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_kind_result") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::KindResult))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_kind_const_ty") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::KindConstTy))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_kind_eq") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::KindEq))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_decl_generic_param_count",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclGenericParamCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_generic_param_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclGenericParamKind,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_generic_param_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclGenericParamName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_generic_param_ty") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclGenericParamTy,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_decl_generic_param_const_ty",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclGenericParamConstTy,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_decl_generic_param_const",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclGenericParamConst,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_app_arg_kind") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AppArgKind))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_app_type_arg") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AppTypeArg))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_app_const_arg") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AppConstArg))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_const_arg_eq") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::ConstArgEq))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_const_arg_status") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ConstArgStatus,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_const_arg_ty") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::ConstArgTy))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_const_arg_param_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ConstArgParamName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_const_arg_as_bool") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ConstArgAsBool,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_const_arg_fits_usize") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ConstArgFitsUsize,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_const_arg_as_usize") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ConstArgAsUsize,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_const_arg_as_u256") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::ConstArgAsU256,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_has_args") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrHasArgs))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_has_value") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrHasValue))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_path_len") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrPathLen))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_path_segment") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AttrPathSegment,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_site") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrSite))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_value") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrValue))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_arg_has_key") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AttrArgHasKey,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_arg_key_len") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AttrArgKeyLen,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_arg_key_segment") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AttrArgKeySegment,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_arg_has_value") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AttrArgHasValue,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_arg_value") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrArgValue))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_arg_site") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrArgSite))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_val_kind") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrValKind))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_val_ident") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrValIdent))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_val_bool") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrValBool))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_val_fits_usize") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AttrValFitsUsize,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_val_usize") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::AttrValUsize))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_val_str_len") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AttrValStrLen,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_attr_val_str_byte_at") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::AttrValStrByteAt,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_function_of") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FunctionOf))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_as_func") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::DeclAsFunc))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_decl") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FuncDecl))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_eq") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FuncEq))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_is_instantiated") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncIsInstantiated,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_site") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FuncSite))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_has_body") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FuncHasBody))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_body_of") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::BodyOf))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_generic_param_count",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncGenericParamCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_generic_param_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncGenericParamKind,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_generic_param_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncGenericParamName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_generic_param_ty") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncGenericParamTy,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_generic_param_const_ty",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncGenericParamConstTy,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_generic_arg_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncGenericArgCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_generic_arg_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncGenericArgKind,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_generic_type_arg") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncGenericTypeArg,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_generic_const_arg") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncGenericConstArg,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_return_ty") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FuncReturnTy))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_has_receiver") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncHasReceiver,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_receiver_ty") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncReceiverTy,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_is_receiver") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamIsReceiver,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_has_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamHasName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_has_label") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamHasLabel,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_label") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamLabel,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_param_is_label_suppressed",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamIsLabelSuppressed,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_is_spread") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamIsSpread,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_mode") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamMode,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_ty") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::FuncParamTy))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_param_site") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncParamSite,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_effective_params_status",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncEffectiveParamsStatus,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_effective_param_count",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncEffectiveParamCount,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_effective_param_declared_index",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncEffectiveParamDeclaredIndex,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_effective_param_mode",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncEffectiveParamMode,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_effective_param_ty") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncEffectiveParamTy,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_effective_param_has_label",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncEffectiveParamHasLabel,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_effective_param_label",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncEffectiveParamLabel,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_declared_effect_count",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncDeclaredEffectCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_declared_effect") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncDeclaredEffect,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_effect_decl_has_explicit_name",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectDeclHasExplicitName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_decl_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectDeclName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_decl_key_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectDeclKeyKind,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_decl_key_ty") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectDeclKeyTy,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_decl_key_trait") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectDeclKeyTrait,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_decl_row_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectDeclRowName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_decl_mutability") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectDeclMutability,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_decl_site") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectDeclSite,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_resolved_effects_status",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncResolvedEffectsStatus,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_resolved_effect_count",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncResolvedEffectCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_resolved_effect") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncResolvedEffect,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_req_status") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqStatus,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_req_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_req_key_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqKeyKind,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_req_key_ty") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqKeyTy,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_req_key_trait") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqKeyTrait,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_req_row_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqRowName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_req_mutability") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqMutability,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_req_is_from_row") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqIsFromRow,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_effect_req_declared_index",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqDeclaredIndex,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_effect_req_site") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::EffectReqSite,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_constraint_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncConstraintCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_constraint") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncConstraint,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_constraint_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclConstraintCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_decl_constraint") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::DeclConstraint,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_predicate_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateKind,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_predicate_subject") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateSubject,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_predicate_trait") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateTrait,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_predicate_trait_arg_count",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateTraitArgCount,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_predicate_trait_arg_kind",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateTraitArgKind,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_predicate_trait_type_arg",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateTraitTypeArg,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_predicate_trait_const_arg",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateTraitConstArg,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_predicate_mutability") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateMutability,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_predicate_bound_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateBoundKind,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_predicate_site") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateSite,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_self_param") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSelfParam,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_super_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSuperCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_super") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::TraitSuper))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_method_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitMethodCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_method") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::TraitMethod))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_trait_method_has_default",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitMethodHasDefault,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_assoc_type_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocTypeCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_assoc_type_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocTypeName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_assoc_type_kind") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocTypeKind,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_trait_assoc_type_has_default",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocTypeHasDefault,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_trait_assoc_type_default",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocTypeDefault,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_assoc_type_site") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocTypeSite,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_assoc_const_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocConstCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_assoc_const_name") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocConstName,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_assoc_const_ty") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocConstTy,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_trait_assoc_const_has_default",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocConstHasDefault,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_assoc_const_site") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitAssocConstSite,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_row_count") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitRowCount,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_row_name") {
        Some(CtfeExternIntrinsic::Reflect(ReflectIntrinsic::TraitRowName))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_func_has_trait_selection",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncHasTraitSelection,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_func_trait_selection") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::FuncTraitSelection,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_predicate_selection") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::PredicateSelection,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_selection_status") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSelectionStatus,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_selection_trait") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSelectionTrait,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_selection_self_ty") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSelectionSelfTy,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_trait_selection_method_origin",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSelectionMethodOrigin,
        ))
    } else if lib_func_matches(db, func, "core::reflect::__reflect_trait_selection_method") {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSelectionMethod,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_trait_selection_assoc_type_origin",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSelectionAssocTypeOrigin,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_trait_selection_assoc_type",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSelectionAssocType,
        ))
    } else if lib_func_matches(
        db,
        func,
        "core::reflect::__reflect_trait_selection_assoc_const_origin",
    ) {
        Some(CtfeExternIntrinsic::Reflect(
            ReflectIntrinsic::TraitSelectionAssocConstOrigin,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_ident") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::Ident))
    } else if lib_func_matches(db, func, "core::meta::__meta_ident_of") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::IdentOf))
    } else if lib_func_matches(db, func, "core::meta::__meta_ident_eq") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::IdentEq))
    } else if lib_func_matches(db, func, "core::meta::__meta_ident_len") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::IdentLen))
    } else if lib_func_matches(db, func, "core::meta::__meta_ident_byte_at") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::IdentByteAt))
    } else if lib_func_matches(db, func, "core::meta::__meta_fail") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::Fail))
    } else if lib_func_matches(db, func, "core::meta::__meta_fail_range") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::FailRange))
    } else if lib_func_matches(db, func, "core::meta::__meta_string_literal") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::StringLiteral,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_empty") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::Empty))
    } else if lib_func_matches(db, func, "core::meta::__meta_append") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::Append))
    } else if lib_func_matches(db, func, "core::meta::__meta_init") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::Init))
    } else if lib_func_matches(db, func, "core::meta::__meta_construct") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::Construct))
    } else if lib_func_matches(db, func, "core::meta::__meta_construct_applied") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::ConstructApplied,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_construct_variant") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::ConstructVariant,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_open_recv_binding") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::OpenRecvBinding,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_open_local_binding") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::OpenLocalBinding,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_scoped_binding_expr") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::ScopedBindingExpr,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_close_scoped_binding") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::CloseScopedBinding,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_open_type_pat") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::OpenTypePat))
    } else if lib_func_matches(db, func, "core::meta::__meta_open_applied_type_pat") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::OpenAppliedTypePat,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_open_variant_pat") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::OpenVariantPat,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_pat_scope_field") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::PatScopeField,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_close_pat_scope") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::ClosePatScope,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_code_fragment_kind") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::CodeFragmentKind,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_of") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::TemplateOf))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_code_category") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateCodeCategory,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_site") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::TemplateSite))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_chunk_count") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateChunkCount,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_chunk_len") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateChunkLen,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_chunk_byte_at") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateChunkByteAt,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_count") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleCount,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::TemplateHole))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_ordinal") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleOrdinal,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_is_spread") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleIsSpread,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_expected") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleExpected,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_value_kind") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleValueKind,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_site") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleSite,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_as_ident") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleAsIdent,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_as_field") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleAsField,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_as_type") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleAsType,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_matches_code") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleMatchesCode,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_as_code") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleAsCode,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_as_bool") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleAsBool,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_fits_usize") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleFitsUsize,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_as_usize") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleAsUsize,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_str_len") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleStrLen,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_str_byte_at") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleStrByteAt,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_empty") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateEmpty,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_text") {
        Some(CtfeExternIntrinsic::Meta(MetaExternIntrinsic::TemplateText))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_text_range") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateTextRange,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_asset") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateAsset,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_hole_new") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateHoleNew,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_append") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateAppend,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_data_chunk_count") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateDataChunkCount,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_data_chunk_len") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateDataChunkLen,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_data_chunk_byte_at") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateDataChunkByteAt,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_data_hole_count") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateDataHoleCount,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_data_hole_at") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateDataHoleAt,
        ))
    } else if lib_func_matches(db, func, "core::meta::__meta_template_data_hole_site") {
        Some(CtfeExternIntrinsic::Meta(
            MetaExternIntrinsic::TemplateDataHoleSite,
        ))
    } else {
        core_numeric_const_intrinsic(db, func).map(CtfeExternIntrinsic::Numeric)
    }
}

/// An operation whose exact result can leave its type's range, which the
/// saturating intrinsics clamp and the overflowing ones wrap and report.
#[derive(Clone, Copy)]
pub(crate) enum OverflowArithmetic {
    Add,
    Sub,
    Mul,
}

pub(crate) fn numeric_extern_intrinsic(name: &str) -> Option<NumericExternIntrinsic> {
    Some(match name {
        "__checked_add" => NumericExternIntrinsic::CheckedBinary(ArithBinOp::Add),
        "__checked_sub" => NumericExternIntrinsic::CheckedBinary(ArithBinOp::Sub),
        "__checked_mul" => NumericExternIntrinsic::CheckedBinary(ArithBinOp::Mul),
        "__checked_div" => NumericExternIntrinsic::CheckedBinary(ArithBinOp::Div),
        "__checked_rem" => NumericExternIntrinsic::CheckedBinary(ArithBinOp::Rem),
        "__checked_pow" => NumericExternIntrinsic::CheckedBinary(ArithBinOp::Pow),
        "__checked_neg" => NumericExternIntrinsic::CheckedNeg,
        "__saturating_add" => NumericExternIntrinsic::SaturatingBinary(OverflowArithmetic::Add),
        "__saturating_sub" => NumericExternIntrinsic::SaturatingBinary(OverflowArithmetic::Sub),
        "__saturating_mul" => NumericExternIntrinsic::SaturatingBinary(OverflowArithmetic::Mul),
        "__overflowing_add" => NumericExternIntrinsic::OverflowingBinary(OverflowArithmetic::Add),
        "__overflowing_sub" => NumericExternIntrinsic::OverflowingBinary(OverflowArithmetic::Sub),
        "__overflowing_mul" => NumericExternIntrinsic::OverflowingBinary(OverflowArithmetic::Mul),
        "__not_bool" => NumericExternIntrinsic::BoolNot,
        "__bitand_bool" => NumericExternIntrinsic::BoolBinary(ArithBinOp::BitAnd),
        "__bitor_bool" => NumericExternIntrinsic::BoolBinary(ArithBinOp::BitOr),
        "__bitxor_bool" => NumericExternIntrinsic::BoolBinary(ArithBinOp::BitXor),
        "__eq_bool" => NumericExternIntrinsic::Comparison(CompBinOp::Eq),
        "__ne_bool" => NumericExternIntrinsic::Comparison(CompBinOp::NotEq),
        _ => {
            let suffix = |prefix| {
                name.strip_prefix(prefix)
                    .filter(|suffix| has_integer_numeric_suffix(suffix))
            };
            if suffix("__add_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::Add)
            } else if suffix("__sub_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::Sub)
            } else if suffix("__mul_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::Mul)
            } else if suffix("__div_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::Div)
            } else if suffix("__rem_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::Rem)
            } else if suffix("__pow_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::Pow)
            } else if suffix("__shl_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::LShift)
            } else if suffix("__shr_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::RShift)
            } else if suffix("__bitand_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::BitAnd)
            } else if suffix("__bitor_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::BitOr)
            } else if suffix("__bitxor_").is_some() {
                NumericExternIntrinsic::WrappingBinary(ArithBinOp::BitXor)
            } else if suffix("__eq_").is_some() {
                NumericExternIntrinsic::Comparison(CompBinOp::Eq)
            } else if suffix("__ne_").is_some() {
                NumericExternIntrinsic::Comparison(CompBinOp::NotEq)
            } else if suffix("__lt_").is_some() {
                NumericExternIntrinsic::Comparison(CompBinOp::Lt)
            } else if suffix("__le_").is_some() {
                NumericExternIntrinsic::Comparison(CompBinOp::LtEq)
            } else if suffix("__gt_").is_some() {
                NumericExternIntrinsic::Comparison(CompBinOp::Gt)
            } else if suffix("__ge_").is_some() {
                NumericExternIntrinsic::Comparison(CompBinOp::GtEq)
            } else if suffix("__bitnot_").is_some() {
                NumericExternIntrinsic::BitNot
            } else {
                return None;
            }
        }
    })
}

pub(crate) fn core_numeric_const_intrinsic<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
) -> Option<NumericExternIntrinsic> {
    if func.top_mod(db).ingot(db).kind(db) != IngotKind::Core || func.body(db).is_some() {
        return None;
    }
    let path = runtime_builtin_func_path(db, func)?;
    let [module @ ("num" | "num_intrinsics"), name] = path.as_slice() else {
        return None;
    };
    let kind = numeric_extern_intrinsic(name)?;
    lib_func_matches(db, func, &format!("core::{module}::{name}")).then_some(kind)
}

fn has_integer_numeric_suffix(suffix: &str) -> bool {
    matches!(
        suffix,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "u256"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "i256"
            | "isize"
    )
}

/// Sealed std capabilities whose methods start external executions, which can
/// reenter the contract and access any persistent or transient slot.
const REENTRANT_CAPABILITIES: [&str; 3] = [
    "std::evm::effects::Call",
    "std::evm::effects::Create",
    "std::evm::effects::Super",
];

/// The sealed std capability that addresses persistent slots directly.
const RAW_STORAGE_CAPABILITY: &str = "std::evm::effects::RawStorage";

/// Whether `trait_` is `target` or has it as a transitive super-trait.
fn trait_reaches<'db>(db: &'db dyn HirAnalysisDb, trait_: Trait<'db>, target: Trait<'db>) -> bool {
    trait_ == target
        || trait_
            .super_trait_bounds(db)
            .any(|bound| trait_reaches(db, bound.def(db), target))
}

/// The persistent and transient state an external execution started by `func`
/// can access. A call or creation can reenter the contract and write any slot;
/// a static call only reads; precompiles cannot call back. Methods of reentrant
/// std capabilities start such executions; shared receiver authority only
/// permits reads, while mutable or owned authority can write.
pub fn external_call_state_access<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
    mode: Option<BorrowKind>,
) -> Option<MemoryAccessKind> {
    match runtime_builtin_func_kind(db, func) {
        Some(
            RuntimeBuiltinFuncKind::Call
            | RuntimeBuiltinFuncKind::DelegateCall
            | RuntimeBuiltinFuncKind::Create
            | RuntimeBuiltinFuncKind::Create2,
        ) => return Some(MemoryAccessKind::Write),
        Some(RuntimeBuiltinFuncKind::StaticCall) => return Some(MemoryAccessKind::Read),
        Some(_) => return None,
        None => {}
    }
    let func = func.trait_method_def(db).unwrap_or(func);
    let containing_trait = func.containing_trait(db)?;
    if !REENTRANT_CAPABILITIES
        .iter()
        .any(|path| resolve_lib_trait_path(db, func.scope(), path) == Some(containing_trait))
    {
        return None;
    }
    Some(
        if CallableDef::Func(func).param_mode(db, 0, mode) == FuncParamMode::View {
            MemoryAccessKind::Read
        } else {
            MemoryAccessKind::Write
        },
    )
}

/// The persistent and transient state an effect keyed by `key` reaches in
/// every slot: a reentrant capability can start external executions and a raw
/// storage capability addresses slots directly. Immutable authority only
/// reads.
pub fn effect_key_state_access<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    assumptions: PredicateListId<'db>,
    key: EffectRequirementKey<'db>,
    is_mut: bool,
) -> Option<MemoryAccessKind> {
    let reaches = |path: &&str| {
        let Some(target) = resolve_lib_trait_path(db, scope, path) else {
            return false;
        };
        match key {
            EffectRequirementKey::Trait(inst) => trait_reaches(db, inst.def(db), target),
            EffectRequirementKey::Type(ty) => matches!(
                is_goal_satisfiable(
                    db,
                    TraitSolveCx::new(db, scope).with_assumptions(assumptions),
                    TraitInstId::new_simple(db, target, vec![ty]),
                ),
                GoalSatisfiability::Satisfied(_)
            ),
            // A row reaches what its components reach, once it expands.
            EffectRequirementKey::Row(_) | EffectRequirementKey::Other => false,
        }
    };
    REENTRANT_CAPABILITIES
        .iter()
        .chain([&RAW_STORAGE_CAPABILITY])
        .any(reaches)
        .then_some(if is_mut {
            MemoryAccessKind::Write
        } else {
            MemoryAccessKind::Read
        })
}

/// The seal of the std EVM capabilities, which only the zero-sized
/// `std::evm::Evm` implements.
const EVM_CAPABILITY_SEAL: &str = "std::evm::effects::EvmCapabilitySeal";

/// Whether every bound `assumptions` place on the type parameters of `ty`
/// is a sealed std EVM capability trait, which only `std::evm::Evm`
/// implements: a generic body then reaches no more through a value of `ty`
/// than those bounds give it, whatever `ty` is instantiated with. A bound of
/// any other trait could be implemented to reach more.
pub fn bounded_by_sealed_capabilities<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    assumptions: PredicateListId<'db>,
    ty: TyId<'db>,
) -> bool {
    struct Params<'db> {
        db: &'db dyn HirAnalysisDb,
        found: FxHashSet<TyId<'db>>,
    }
    impl<'db> TyVisitor<'db> for Params<'db> {
        fn db(&self) -> &'db dyn HirAnalysisDb {
            self.db
        }
        fn visit_ty(&mut self, ty: TyId<'db>) {
            if matches!(ty.data(self.db), TyData::TyParam(_)) {
                self.found.insert(ty);
            }
            walk_ty(self, ty)
        }
    }
    let params = |ty: TyId<'db>| {
        let mut params = Params {
            db,
            found: FxHashSet::default(),
        };
        ty.visit_with(&mut params);
        params.found
    };
    let Some(seal) = resolve_lib_trait_path(db, scope, EVM_CAPABILITY_SEAL) else {
        return false;
    };
    let own = params(ty);
    !own.is_empty()
        && assumptions.list(db).iter().all(|bound| {
            bound
                .args(db)
                .iter()
                .all(|arg| params(*arg).is_disjoint(&own))
                || trait_reaches(db, bound.def(db), seal)
        })
}

/// Whether `ty` implements the std EVM capability seal, so a place of it holds
/// nothing even when `ty` is a type parameter bounded by `Ctx` or `Log`.
pub fn is_sealed_evm_capability<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    assumptions: PredicateListId<'db>,
    ty: TyId<'db>,
) -> bool {
    resolve_lib_trait_path(db, scope, EVM_CAPABILITY_SEAL).is_some_and(|seal| {
        goal_holds(
            db,
            TraitSolveCx::new(db, scope).with_assumptions(assumptions),
            TraitInstId::new_simple(db, seal, vec![ty]),
        )
    })
}

fn runtime_builtin_func_path<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
) -> Option<Vec<&'db str>> {
    let mut segments = Vec::new();
    let mut scope = Some(func.scope());
    while let Some(current) = scope {
        let name = current.name(db)?;
        segments.push(name.data(db).as_str());
        scope = current.parent(db);
    }
    segments.reverse();
    if segments.first() == Some(&"lib") {
        segments.remove(0);
    }
    Some(segments)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreRangeTypes<'db> {
    pub range: TyId<'db>,
    pub known: TyId<'db>,
    pub unknown: TyId<'db>,
}

pub fn resolve_core_range_types<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
) -> Option<CoreRangeTypes<'db>> {
    let range = resolve_lib_type_path(db, scope, "core::range::Range")?;
    let known = resolve_lib_type_path(db, scope, "core::range::Known")?;
    let unknown = resolve_lib_type_path(db, scope, "core::range::Unknown")?;
    Some(CoreRangeTypes {
        range,
        known,
        unknown,
    })
}

#[salsa::tracked(returns(copy))]
fn resolve_lib_path<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    path: LibPath<'db>,
) -> Option<TyId<'db>> {
    let mut segments = path.string(db).split("::");
    let root_scope = lib_root_scope(db, scope, segments.next()?)?;
    let mut path = PathId::from_ident(db, IdentId::make_ingot(db));

    for segment in segments {
        path = path.push_str(db, segment);
    }

    let assumptions = PredicateListId::empty_list(db);
    match resolve_path(db, path, root_scope, assumptions, true).ok()? {
        PathRes::Ty(ty) | PathRes::TyAlias(_, ty, _) => Some(ty),
        _ => None,
    }
}

#[salsa::tracked(returns(copy))]
fn resolve_lib_func<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    path: LibPath<'db>,
) -> Option<Func<'db>> {
    let mut segments = path.string(db).split("::");
    let root_scope = lib_root_scope(db, scope, segments.next()?)?;
    let mut path = PathId::from_ident(db, IdentId::make_ingot(db));

    for segment in segments {
        path = path.push_str(db, segment);
    }

    let assumptions = PredicateListId::empty_list(db);
    match resolve_path(db, path, root_scope, assumptions, true).ok()? {
        PathRes::Func(ty) => {
            let TyData::TyBase(TyBase::Func(CallableDef::Func(func))) = ty.data(db) else {
                return None;
            };
            Some(*func)
        }
        PathRes::TraitMethod(_, func) => Some(func),
        PathRes::Method(_, MethodCandidate::InherentMethod(method)) => match method.def {
            CallableDef::Func(func) => Some(func),
            _ => None,
        },
        _ => None,
    }
}

#[salsa::tracked(returns(copy))]
fn resolve_lib_trait<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    path: LibPath<'db>,
) -> Option<Trait<'db>> {
    let mut segments = path.string(db).split("::");
    let root_scope = lib_root_scope(db, scope, segments.next()?)?;
    let mut path = PathId::from_ident(db, IdentId::make_ingot(db));

    for segment in segments {
        path = path.push_str(db, segment);
    }

    let assumptions = PredicateListId::empty_list(db);
    match resolve_path(db, path, root_scope, assumptions, true).ok()? {
        PathRes::Trait(trait_) => Some(trait_.def(db)),
        _ => None,
    }
}

fn is_lib_root(kind: IngotKind, root: &str) -> bool {
    matches!(
        (kind, root),
        (IngotKind::Core, "core") | (IngotKind::Std, "std")
    )
}

/// Resolves the canonical root module scope for built-in library `root`
/// (`"core"` or `"std"`) visible from `current`, immune to local lexical
/// modules or imports shadowing that name. Preserves the caller's stage
/// when `current` is inside that library and uses the package's resolved
/// dependency (including a dependency workspace's selected library)
/// otherwise.
pub(crate) fn lib_root_scope_for_view<'db>(
    db: &'db dyn HirAnalysisDb,
    current: crate::hir_def::IngotView<'db>,
    root: &str,
) -> Option<ScopeId<'db>> {
    if !matches!(root, "core" | "std") {
        return None;
    }
    let view = if is_lib_root(current.ingot(db).kind(db), root) {
        current
    } else {
        current
            .resolved_external_ingots_at(db)
            .iter()
            .find_map(|(alias, view)| (alias.data(db) == root).then_some(*view))?
    };
    Some(view.root_mod_at(db).scope())
}

/// Resolves the canonical root module scope for built-in library `root`
/// (`"core"` or `"std"`) visible from `scope`, immune to local lexical
/// modules or imports shadowing that name.
pub(crate) fn lib_root_scope<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    root: &str,
) -> Option<ScopeId<'db>> {
    lib_root_scope_for_view(db, scope.ingot_view(db), root)
}

/// Resolves `std::abi::Sol` from the package's selected `std` library root
/// scope, immune to local `mod std` or import shadowing.
pub fn resolve_sol_abi_ty<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    assumptions: PredicateListId<'db>,
) -> Option<TyId<'db>> {
    let std_scope = lib_root_scope(db, scope, "std")?;
    let sol_path = PathId::from_ident(db, IdentId::make_ingot(db))
        .push_str(db, "abi")
        .push_str(db, "Sol");
    match resolve_path(db, sol_path, std_scope, assumptions, false).ok()? {
        PathRes::Ty(ty) | PathRes::TyAlias(_, ty, _) => Some(ty),
        _ => None,
    }
}

/// A reflected type or an applied owner can accept a constructor as opaque
/// Type. Keep the constructor itself in the constant payload.
pub(crate) fn reflected_type_input<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
    index: usize,
) -> bool {
    if func.scope().ingot(db).kind(db) != common::ingot::IngotKind::Core {
        return false;
    }
    // The free functions and their Reflect methods use the same operand
    // positions once the method receiver has been removed.
    let func = func.trait_method_def(db).unwrap_or(func);
    let owner = func.containing_trait(db);
    let Some(index) = index.checked_sub(usize::from(owner.is_some())) else {
        return false;
    };
    if index > 1 {
        return false;
    }
    let Some(name) = func.name(db).to_opt() else {
        return false;
    };
    let name = name.data(db).as_str();
    let module = match name {
        "type_eq" => "reflect",
        "kind_of"
        | "size_of"
        | "describe"
        | "field_type"
        | "field_count"
        | "field"
        | "variant_count"
        | "variant"
        | "type_attr_count"
        | "type_attr"
        | "arity"
        | "parameter"
        | "app_head"
        | "app_arg_count"
        | "app_arg"
        | "decompose_app"
        | "all_fields_visible"
        | "type_name"
        | "decl_of"
        | "type_module"
        | "type_kind"
        | "app_arg_kind"
        | "app_type_arg"
        | "app_const_arg"
        | "array_elem"
        | "array_len"
        | "int_bit_width"
        | "int_is_signed"
        | "int_is_pointer_sized"
            if index == 0 =>
        {
            "reflect"
        }
        "construct_applied" | "with_applied_type_pat" if index == 0 => "meta",
        _ => return false,
    };
    if let Some(owner) = owner {
        return module == "reflect"
            && resolve_lib_trait_path(db, func.scope(), "core::reflect::Reflect") == Some(owner);
    }
    lib_func_matches(db, func, &format!("core::{module}::{name}"))
}
