//! Canonical runtime MIR, before constructing the Sonatina module.
//! Tables use semantic names. Vectors within a body retain their MIR order.
use super::{DriverDataBase, LowerError};
use hir::{
    analysis::{
        semantic::FieldIndex,
        ty::ty_check::EffectParamSite,
        ty::{
            AddressSpace, ProviderKind, ProviderSemantics, RootProviderRegistration,
            RootProviderScope, RootProviderSiteKind,
            ty_def::{BorrowKind, TyId},
        },
    },
    hir_def::{ArithBinOp, BinOp, CompBinOp, LogicalBinOp, UnOp},
    projection::IndexSource,
    semantic::{ProviderBinding, ProviderSource},
};
use mir::{
    RuntimeInstance,
    runtime::{
        ir::*,
        runtime_instance_stable_key,
        stable_key::{item_identity, type_identity},
    },
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

type Encoded = Result<Value, LowerError>;
fn invalid(reason: &str) -> LowerError {
    LowerError::Unsupported(format!("fe-mir/1: {reason}"))
}

struct Context<'db> {
    db: &'db DriverDataBase,
    functions: HashMap<RuntimeInstance<'db>, &'db str>,
    regions: HashMap<RuntimeCodeRegion<'db>, &'db str>,
    locals: usize,
    blocks: usize,
    bindings: usize,
}
trait Encode<'db> {
    fn encode(&self, c: &Context<'db>) -> Encoded;
}

// Exhaustive destructuring makes new fields and variants a schema decision.
// Named fields keep operand roles distinct even for equal-typed arguments.
macro_rules! wire_key {
    ($field:ident) => {
        stringify!($field)
    };
    ($field:ident => $key:literal) => {
        $key
    };
}

macro_rules! variants {
    ($ty:ty; $($name:ident $(($arg:ident))? $({$($field:ident $(=> $key:literal)?),*})?),* $(,)?) => {
        impl<'db> Encode<'db> for $ty {
            fn encode(&self, _ctx: &Context<'db>) -> Encoded {
                match self {
                    $(Self::$name $(($arg))? $({$($field),*})? => Ok(json!({
                        "tag": stringify!($name),
                        $("value": $arg.encode(_ctx)?,)?
                        $($(wire_key!($field $(=> $key)?): $field.encode(_ctx)?,)*)?
                    }))),*
                }
            }
        }
    };
}

macro_rules! fields {
    ($ty:ty; $($field:ident),+) => {
        impl<'db> Encode<'db> for $ty {
            fn encode(&self, c: &Context<'db>) -> Encoded {
                let Self { $($field),+ } = self;
                Ok(json!({ $(stringify!($field): $field.encode(c)?),+ }))
            }
        }
    };
}

macro_rules! primitive {
    ($($t:ty),+) => {$(
        impl<'db> Encode<'db> for $t {
            fn encode(&self, _: &Context<'db>) -> Encoded {
                Ok(json!(self))
            }
        }
    )+};
}
primitive!(u8, u16, u32, u64, bool, String);

impl<'db, T: Encode<'db>> Encode<'db> for [T] {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        self.iter()
            .map(|v| v.encode(c))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array)
    }
}
impl<'db, T: Encode<'db>> Encode<'db> for Option<T> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        self.as_ref().map_or(Ok(Value::Null), |v| v.encode(c))
    }
}
impl<'db, A: Encode<'db>, B: Encode<'db>> Encode<'db> for (A, B) {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        Ok(json!([self.0.encode(c)?, self.1.encode(c)?]))
    }
}

variants!(AddressSpace;
    Memory,
    Storage,
    Transient,
    Calldata,
    Code,
);
variants!(ProviderKind;
    RootObject,
    Place,
);
variants!(RootProviderSiteKind;
    Func,
    Const,
    Contract,
    ContractInit,
    ContractRecvArm,
);
variants!(ArithBinOp;
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    LShift,
    RShift,
    BitAnd,
    BitOr,
    BitXor,
    Range,
);
variants!(CompBinOp;
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
);
variants!(LogicalBinOp;
    And,
    Or,
);
variants!(UnOp;
    Plus,
    Minus,
    Not,
    BitNot,
    Mut,
    MaybeMut,
    Ref,
    Deref,
);
variants!(BinOp;
    Arith(inner),
    Comp(inner),
    Logical(inner),
    Index,
);
variants!(RuntimeClass<'db>;
    Scalar(inner),
    AggregateValue {layout},
    Ref {pointee, kind, view},
    RawAddr {space, pointee},
);
variants!(RefKind<'db>;
    Native,
    Const,
    Object,
    Provider {provider_ty, space},
);
variants!(RefView<'db>;
    Whole,
    EnumVariant(inner),
    Lane(inner),
);
variants!(RuntimeCarrier<'db>;
    Erased,
    Value(inner),
);
variants!(ScalarRepr;
    Bool,
    Int {bits, signed},
    FixedBytes {len},
    Address {bits},
);
variants!(ScalarRole<'db>;
    Plain,
    EnumTag {enum_layout},
    Pointer,
);
variants!(LayoutKey<'db>;
    Struct(inner),
    Array(inner),
    Enum(inner),
);
variants!(ConstNode<'db>;
    Scalar(inner),
    Aggregate {layout, fields},
);
variants!(ConstScalar;
    Bool(inner),
    Int {bits, signed, words},
    FixedBytes(inner),
    Address {bits, bytes},
);
variants!(RuntimeLocalRoot<'db>;
    None,
    Slot(inner),
    Ref(inner),
    Ptr {space, class},
);
variants!(RuntimeLinkage;
    Private,
    Internal,
    External,
);
variants!(RuntimeInlineHint;
    Auto,
    Hint,
    Always,
    Never,
);
variants!(RuntimeSectionName;
    Init,
    Runtime,
    Main,
    Test(inner),
    TestSuite,
    Export(inner),
);
variants!(RuntimeSectionRef;
    Local {object, section},
    External {object, section},
);
variants!(PlaceRoot<'db>;
    Slot(inner),
    Ref(inner),
    Provider(inner),
    Ptr {addr, space, class},
);
variants!(PlaceElem<'db>;
    Field(inner),
    Index(inner),
    VariantField {variant, field},
    Deref,
);
variants!(OverflowBinOp;
    Add,
    Sub,
    Mul,
);
variants!(IntrinsicArithBinOp;
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
);
variants!(RuntimeBuiltin<'db>;
    Mload {addr},
    Mstore {addr, value},
    Mstore8 {addr, value},
    Mcopy {dst, src, len},
    ZeroMem {dst, len},
    ReadPaddedWord {ptr, len},
    StoreConstBytes {dst, bytes},
    Msize,
    Sload {slot},
    Sstore {slot, value},
    ZeroState {space, slot, len},
    CallValue,
    ReturnDataSize,
    ReturnDataCopy {dst, offset, len},
    CallDataSize,
    CallDataLoad {offset},
    CallDataCopy {dst, offset, len},
    CodeSize,
    CodeCopy {dst, offset, len},
    ExtCodeSize {addr},
    ExtCodeCopy {addr, dst, offset, len},
    ExtCodeHash {addr},
    Keccak256 {offset, len},
    KeccakWords {words},
    Sha256Compress {state, block},
    AddMod {lhs, rhs, modulus},
    MulMod {lhs, rhs, modulus},
    LeadingZeros {value},
    TrailingZeros {value},
    SwapBytes {value},
    BlackBox {value},
    Byte {pos, value},
    SignExtend {byte, value},
    IntrinsicArith {op, checked, lhs, rhs, class},
    Saturating {op, lhs, rhs, class},
    Overflowing {op, lhs, rhs, class, layout},
    Address,
    Caller,
    Origin,
    GasPrice,
    CoinBase,
    Balance {addr},
    Timestamp,
    Number,
    PrevRandao,
    GasLimit,
    ChainId,
    BaseFee,
    SelfBalance,
    BlockHash {block},
    BlobHash {index},
    BlobBaseFee,
    Gas,
    CurrentCodeRegionLen,
    CodeRegionOffset {region},
    CodeRegionLen {region},
    Malloc {size},
    TryMalloc {size},
    Free {ptr},
    Realloc {ptr, used, size},
    TryRealloc {ptr, used, size},
    PtrOffsetBytes {ptr, offset},
    BytesPtr {value, mutable},
    Call {gas, addr, value, args_offset, args_len, ret_offset, ret_len},
    StaticCall {gas, addr, args_offset, args_len, ret_offset, ret_len},
    DelegateCall {gas, addr, args_offset, args_len, ret_offset, ret_len},
    Create {value, offset, len},
    Create2 {value, offset, len, salt},
    Log0 {offset, len},
    Log1 {offset, len, topic0},
    Log2 {offset, len, topic0, topic1},
    Log3 {offset, len, topic0, topic1, topic2},
    Log4 {offset, len, topic0, topic1, topic2, topic3},
    CallDataSelector,
    MakeContractFieldRef {slot, class, kind},
);
variants!(RExpr<'db>;
    Use(inner),
    ConstScalar(inner),
    Placeholder {class},
    Builtin(inner),
    Unary {op, value},
    Binary {op, lhs, rhs},
    Cast {value, to},
    ConstRef {region, layout},
    AllocObject {layout},
    MaterializeToObject {src},
    MaterializePlaceToObject {place},
    NativeRef {value},
    ProviderRefFromRaw {raw, provider_ty, space},
    ObjectFromRaw {raw},
    WordToRawAddr {value, space},
    ProviderRefToRaw {value},
    RetagRef {value},
    AddrOf {place},
    Load {place},
    AggregateExtract {value, index},
    AggregateMake {layout, fields},
    ZeroAggregate {layout},
    Call {callee, args},
    EnumMake {layout, variant, fields},
    EnumTagOfValue {value},
    EnumIsVariant {value, variant},
    EnumExtract {value, variant, field},
    EnumGetTag {place},
    EnumAssertVariantRef {root, variant},
);
variants!(RStmt<'db>;
    Assign {dst, expr},
    AssertIndexInBounds {index, len},
    EnumAssertVariant {value, variant},
    Store {dst, src},
    CopyInto {dst, src},
    EnumSetTag {root, variant},
    EnumWriteVariant {root, variant, fields},
    End {session},
    HoldLane {copy, flush},
    ReleaseLane {copy},
);
variants!(TrapKind;
    Panic,
    Todo,
    UnwrapErr,
    IndexOutOfBounds,
    Unreachable,
);
variants!(RTerminator<'db>;
    Goto(inner),
    Branch {cond, then_bb, else_bb},
    SwitchScalar {discr, cases, default},
    MatchEnumTag {tag => "discriminant", enum_layout, cases, default},
    TerminalCall {callee, args},
    ReturnData {offset, len},
    ReturnCode {offset, len},
    Revert {offset, len},
    RevertEmpty,
    Panic {code},
    SelfDestruct {beneficiary},
    Trap(inner),
    Return(inner),
    Yield {value, resume},
    Stop,
);
fields!(StorageLaneView; byte_offset, byte_width, shared);
fields!(ScalarClass<'db>; repr, role);
fields!(StructLayout<'db>; fields, pinned, lane_bytes);
fields!(ArrayLayout<'db>; elem, len);
fields!(EnumLayoutKey<'db>; variants);
fields!(EnumVariantLayout<'db>; fields);
fields!(VariantId<'db>; enum_layout, index);
fields!(ConstRegion<'db>; layout, value);
fields!(RLocal<'db>; semantic_ty, carrier, root);
fields!(RuntimeProviderBinding<'db>; provider, value, provider_class, place_class);
fields!(RuntimeInterfaceSignature<'db>; params, ret);
fields!(RuntimeParam<'db>; local, class);
fields!(RBlock<'db>; stmts, terminator, unroll_hint);
fields!(RuntimeSection<'db>; name, entry, embeds);
fields!(RuntimeEmbed; source, as_symbol);
fields!(RuntimePlace<'db>; root, path);
fields!(ProviderSemantics<'db>; provider_ty, kind, address_space, target_ty);
fields!(RootProviderRegistration<'db>; idx, site_kind, provider_ty);

macro_rules! index {
    ($ty:ty,$bound:ident) => {
        impl<'db> Encode<'db> for $ty {
            fn encode(&self, c: &Context<'db>) -> Encoded {
                let id = self.as_u32();
                if id as usize >= c.$bound {
                    return Err(invalid(concat!("out of range ", stringify!($ty))));
                }
                Ok(json!(id))
            }
        }
    };
}
index!(RBlockId, blocks);
index!(RLocalId, locals);
index!(RuntimeProviderBindingId, bindings);

impl<'db> Encode<'db> for FieldIndex {
    fn encode(&self, _: &Context<'db>) -> Encoded {
        Ok(json!(self.0))
    }
}
impl<'db> Encode<'db> for IndexSource<RLocalId> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        match self {
            Self::Constant(i) => Ok(json!({"constant":i})),
            Self::Dynamic(i) => Ok(json!({"dynamic":i.encode(c)?})),
            Self::Any => Err(invalid("analysis-only index")),
        }
    }
}
impl<'db> Encode<'db> for ContractFieldSlot {
    fn encode(&self, _: &Context<'db>) -> Encoded {
        Ok(json!(self.to_string()))
    }
}
impl<'db> Encode<'db> for LayoutId<'db> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        // Layout::Enum derives a tag referencing the parent. Its key is acyclic.
        self.key(c.db).encode(c)
    }
}
impl<'db> Encode<'db> for RawPointeeId<'db> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        self.target(c.db).encode(c)
    }
}
impl<'db> Encode<'db> for ConstRegionId<'db> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        self.data(c.db).encode(c)
    }
}
impl<'db> Encode<'db> for TyId<'db> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        Ok(json!(type_identity(c.db, *self)))
    }
}
impl<'db> Encode<'db> for RuntimeInstance<'db> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        c.functions
            .get(self)
            .map(|name| json!(name))
            .ok_or_else(|| invalid("unresolved callee"))
    }
}
impl<'db> Encode<'db> for RuntimeFunction<'db> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        self.instance(c.db).encode(c)
    }
}
impl<'db> Encode<'db> for RuntimeCodeRegion<'db> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        c.regions
            .get(self)
            .map(|name| json!(name))
            .ok_or_else(|| invalid("unresolved code region"))
    }
}
variants!(BorrowKind; Mut,Ref);
fields!(ProviderBinding<'db>; provider_idx,provider_ty,is_mut,source,semantics);
impl<'db> Encode<'db> for ProviderSource<'db> {
    fn encode(&self, c: &Context<'db>) -> Encoded {
        let db = c.db;
        Ok(match self {
            Self::ContractField { field } => json!([
                "field",
                item_identity(db, field.contract.into()),
                field.index
            ]),
            Self::RootProvider {
                scope,
                registration,
            } => {
                let owner = match scope {
                    RootProviderScope::Func(f) => item_identity(db, (*f).into()),
                    RootProviderScope::Const(k) => item_identity(db, (*k).into()),
                    RootProviderScope::Contract(k) => item_identity(db, (*k).into()),
                };
                json!(["root", owner, registration.encode(c)?])
            }
            Self::UsesParam {
                site,
                requirement_idx,
            } => {
                let owner = match site {
                    EffectParamSite::Func(f, mode) => {
                        json!(["func", item_identity(db, (*f).into()), mode.encode(c)?])
                    }
                    EffectParamSite::Const(k) => json!(["const", item_identity(db, (*k).into())]),
                    EffectParamSite::Contract(k) => {
                        json!(["contract", item_identity(db, (*k).into())])
                    }
                    EffectParamSite::ContractInit { contract } => {
                        json!(["init", item_identity(db, (*contract).into())])
                    }
                    EffectParamSite::ContractRecvArm {
                        contract,
                        recv_idx,
                        arm_idx,
                    } => json!([
                        "recv",
                        item_identity(db, (*contract).into()),
                        recv_idx,
                        arm_idx
                    ]),
                    EffectParamSite::Closure(_) => return Err(invalid("closure effect site")),
                };
                json!(["uses", owner, requirement_idx])
            }
        })
    }
}

fn sorted(mut values: Vec<Value>) -> Result<Vec<Value>, LowerError> {
    values.sort_by_cached_key(Value::to_string);
    if values.windows(2).any(|w| w[0] == w[1]) {
        return Err(invalid("duplicate table entry"));
    }
    Ok(values)
}

pub(super) fn snapshot<'db>(
    db: &'db DriverDataBase,
    p: RuntimePackage<'db>,
) -> Result<Vec<u8>, LowerError> {
    let mut c = Context {
        db,
        functions: HashMap::new(),
        regions: HashMap::new(),
        locals: 0,
        blocks: 0,
        bindings: 0,
    };
    let mut functions = BTreeMap::new();
    for &f in p.functions(db) {
        if c.functions.insert(f.instance(db), f.symbol(db)).is_some() {
            return Err(invalid("duplicate instance"));
        }
    }
    for &r in p.code_regions(db) {
        if c.regions.insert(r.region(db), r.symbol(db)).is_some() {
            return Err(invalid("duplicate code region"));
        }
    }
    for &f in p.functions(db) {
        let instance = f.instance(db);
        let body = instance.body(db);
        c.locals = body.locals.len();
        c.blocks = body.blocks.len();
        c.bindings = body.provider_bindings.len();
        let constants = sorted(
            f.referenced_const_regions(db)
                .iter()
                .map(|r| r.encode(&c))
                .collect::<Result<_, _>>()?,
        )?;
        let function = json!({
            "identity": runtime_instance_stable_key(db, instance),
            "unwinds": body.key.unwinds(db),
            "params": body.key.params(db).encode(&c)?,
            "linkage": f.linkage(db).encode(&c)?,
            "inline": f.inline_hint(db).encode(&c)?,
            "cold": f.cold(db),
            "constants": constants,
            "signature": body.signature.encode(&c)?,
            "providers": body.provider_bindings.encode(&c)?,
            "locals": body.locals.encode(&c)?,
            "blocks": body.blocks.encode(&c)?
        });
        if functions.insert(f.symbol(db), function).is_some() {
            return Err(invalid("duplicate function symbol"));
        }
    }
    let mut sections_by_name = HashSet::new();
    for &object in p.objects(db) {
        for section in object.sections(db) {
            if !sections_by_name.insert((object.name(db), &section.name)) {
                return Err(invalid("duplicate section name"));
            }
        }
    }
    let check_section = |source: &RuntimeSectionRef| {
        if let RuntimeSectionRef::Local { object, section } = source
            && !sections_by_name.contains(&(object, section))
        {
            return Err(invalid("unresolved local section"));
        }
        Ok(())
    };
    let mut objects = BTreeMap::new();
    for &obj in p.objects(db) {
        let sections = sorted(
            obj.sections(db)
                .iter()
                .map(|s| {
                    for embed in &s.embeds {
                        check_section(&embed.source)?;
                    }
                    s.encode(&c)
                })
                .collect::<Result<_, _>>()?,
        )?;
        if objects.insert(obj.name(db), sections).is_some() {
            return Err(invalid("duplicate object name"));
        }
    }
    for &root in p.root_objects(db).iter().chain(p.primary_object(db).iter()) {
        if !objects.contains_key(root.name(db)) {
            return Err(invalid("unresolved root object"));
        }
    }
    let mut regions = BTreeMap::new();
    for &r in p.code_regions(db) {
        check_section(r.source(db))?;
        let key = match r.region(db).key(db) {
            RuntimeCodeRegionKey::ContractInit { contract } => {
                json!(["init", item_identity(db, contract.into())])
            }
            RuntimeCodeRegionKey::ContractRuntime { contract } => {
                json!(["runtime", item_identity(db, contract.into())])
            }
            RuntimeCodeRegionKey::ManualContractRoot { func } => {
                json!(["manual", item_identity(db, func.into())])
            }
        };
        let region =
            json!({"key":key,"source":r.source(db).encode(&c)?,"root":r.root(db).encode(&c)?});
        if regions.insert(r.symbol(db), region).is_some() {
            return Err(invalid("duplicate region symbol"));
        }
    }
    let constants = sorted(
        p.const_regions(db)
            .iter()
            .map(|r| r.encode(&c))
            .collect::<Result<_, _>>()?,
    )?;
    let roots = sorted(
        p.root_objects(db)
            .iter()
            .map(|o| json!(o.name(db)))
            .collect(),
    )?;
    let mut payload = json!({
        "recipe": "fe-mir/1",
        "roots": roots,
        "primary": p.primary_object(db).map(|o| o.name(db)),
        "objects": objects,
        "code_regions": regions,
        "constants": constants,
        "functions": functions
    });
    payload.sort_all_objects();
    serde_json::to_vec(&payload).map_err(|e| LowerError::Internal(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_operand_keeps_the_constructor_tag() {
        let db = DriverDataBase::default();
        let ctx = Context {
            db: &db,
            functions: HashMap::new(),
            regions: HashMap::new(),
            locals: 2,
            blocks: 2,
            bindings: 0,
        };
        let layout = LayoutId::new(
            &db,
            LayoutKey::Enum(EnumLayoutKey {
                variants: Box::new([EnumVariantLayout {
                    fields: Box::new([]),
                }]),
            }),
        );
        let operand = RLocalId::from_u32(1);
        let target = RBlockId::from_u32(1);
        let term = |tag, default| RTerminator::MatchEnumTag {
            tag,
            enum_layout: layout,
            cases: Box::new([(
                VariantId {
                    enum_layout: layout,
                    index: 0,
                },
                target,
            )]),
            default,
        };
        for default in [None, Some(target)] {
            let v = term(operand, default).encode(&ctx).unwrap();
            assert_eq!(v["tag"], "MatchEnumTag");
            assert_eq!(v["discriminant"], 1);
            assert_eq!(v["default"], json!(default.map(|b| b.as_u32())));
            assert_eq!(v["cases"][0][0]["enum_layout"], v["enum_layout"]);
            assert_eq!(v["cases"][0][1], 1);
            assert_eq!(v.as_object().unwrap().len(), 5);
        }
        assert!(term(RLocalId::from_u32(2), None).encode(&ctx).is_err());
        let switch = RTerminator::SwitchScalar {
            discr: operand,
            cases: Box::new([]),
            default: target,
        };
        assert_eq!(
            switch.encode(&ctx).unwrap(),
            json!({"tag":"SwitchScalar","discr":1,"cases":[],"default":1})
        );
    }

    #[test]
    fn rejects_ambiguous_tables_and_invalid_body_references() {
        let db = DriverDataBase::default();
        let context = Context {
            db: &db,
            functions: HashMap::new(),
            regions: HashMap::new(),
            locals: 1,
            blocks: 1,
            bindings: 0,
        };
        assert_eq!(RLocalId::from_u32(0).encode(&context).unwrap(), json!(0));
        assert!(RLocalId::from_u32(1).encode(&context).is_err());
        assert!(RBlockId::from_u32(1).encode(&context).is_err());
        assert!(IndexSource::<RLocalId>::Any.encode(&context).is_err());
        assert!(sorted(vec![json!("A"), json!("B"), json!("A")]).is_err());
    }
}
