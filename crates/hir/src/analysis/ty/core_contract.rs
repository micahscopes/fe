//! Checked internal compiler/core contract registry for reflection, meta,
//! derive, generate, and asset items.
//!
//! Validation is intentionally fail-closed: any mismatch in any registered
//! core item, marker, enum, descriptor layout, intrinsic signature, hook
//! signature, or capability seal returns a deterministic
//! `core library contract mismatch: ...` diagnostic before evaluation.

use common::ingot::IngotKind;
use num_traits::ToPrimitive;
use rustc_hash::FxHashSet;

use crate::{
    analysis::{
        HirAnalysisDb,
        name_resolution::{
            NameDomain, NameResKind, PathRes, resolve_ident_to_bucket, resolve_path,
        },
        semantic::{VariantIndex, consts::fixed_string_capacity_bytes},
        ty::{
            adt_def::{AdtDef, AdtRef},
            const_check::{CalleeAdmission, EvalProfile},
            const_ty::{ConstTyData, ConstTyId},
            effects::{ResolvedEffectKey, resolve_effect_key},
            provider::{
                CONST_ROOT_SPEC, RegisteredItemSpec, authorized_builtin_ingot_in_scope,
                builtin_ingot_root_scope, resolve_registered_item_ty,
            },
            trait_resolution::{PredicateListId, constraint::collect_func_decl_constraints},
            ty_def::{Kind, PrimTy, TyBase, TyData, TyId},
            ty_lower::collect_generic_params,
        },
    },
    core::meta::CodeKind,
    hir_def::{
        CallableDef, Const, Enum, FieldParent, Func, GenericParamOwner, IdentId, ItemKind, PathId,
        Struct, TopLevelMod, Trait, VariantKind, scope_graph::ScopeId,
    },
};

const fn core_spec(
    module_path: &'static [&'static str],
    item_name: &'static str,
) -> RegisteredItemSpec {
    RegisteredItemSpec {
        ingot: IngotKind::Core,
        module_path,
        item_name,
    }
}

pub(crate) const REFLECT_TRAIT_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "Reflect");
pub(crate) const BODIES_TRAIT_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "Bodies");
pub(crate) const CTFE_CAPABILITY_SEAL_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "CtfeCapabilitySeal");
pub(crate) const COMPILE_TIME_SPEC: RegisteredItemSpec = CONST_ROOT_SPEC;
pub(crate) const FIELD_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "Field");
pub(crate) const VARIANT_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "Variant");
pub(crate) const ATTR_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "Attr");
pub(crate) const DECL_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "Decl");
pub(crate) const MODULE_VIEW_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "ModuleView");
pub(crate) const KIND_VIEW_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "KindView");
pub(crate) const CONST_ARG_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "ConstArg");
pub(crate) const ATTR_VAL_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "AttrVal");
pub(crate) const FUNC_ITEM_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "FuncItem");
pub(crate) const PREDICATE_REF_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "PredicateRef");
pub(crate) const EFFECT_DECL_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "EffectDecl");
pub(crate) const EFFECT_REQ_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "EffectReq");
pub(crate) const TRAIT_SELECTION_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "TraitSelection");
pub(crate) const BODY_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "Body");
pub(crate) const PARAM_MODE_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "ParamMode");
pub(crate) const EFFECTIVE_PARAMS_STATUS_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "EffectiveParamsStatus");
pub(crate) const EFFECT_KEY_KIND_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "EffectKeyKind");
pub(crate) const EFFECT_MUTABILITY_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "EffectMutability");
pub(crate) const EFFECT_STATUS_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "EffectStatus");
pub(crate) const PREDICATE_KIND_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "PredicateKind");
pub(crate) const TRAIT_SELECTION_STATUS_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "TraitSelectionStatus");
pub(crate) const IMPL_MEMBER_ORIGIN_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "ImplMemberOrigin");
pub(crate) const TYPE_KIND_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "TypeKind");
pub(crate) const ATTR_VALUE_KIND_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "AttrValueKind");
pub(crate) const DECL_KIND_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "DeclKind");
pub(crate) const DECL_VISIBILITY_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "DeclVisibility");
pub(crate) const MODULE_ENTRY_KIND_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "ModuleEntryKind");
pub(crate) const KIND_TAG_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "KindTag");
pub(crate) const GENERIC_PARAM_KIND_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "GenericParamKind");
pub(crate) const CONST_ARG_STATUS_SPEC: RegisteredItemSpec =
    core_spec(&["reflect"], "ConstArgStatus");
pub(crate) const TYPE_DESC_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "TypeDesc");
pub(crate) const FIELD_DESC_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "FieldDesc");
pub(crate) const VARIANT_DESC_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "VariantDesc");
pub(crate) const MAX_NAME_LEN_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "MAX_NAME_LEN");
pub(crate) const MAX_FIELDS_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "MAX_FIELDS");
pub(crate) const MAX_VARIANTS_SPEC: RegisteredItemSpec = core_spec(&["reflect"], "MAX_VARIANTS");

pub(crate) const IDENT_SPEC: RegisteredItemSpec = core_spec(&["meta"], "Ident");
pub(crate) const CODE_SPEC: RegisteredItemSpec = core_spec(&["meta"], "Code");
pub(crate) const PARAM_BINDING_SPEC: RegisteredItemSpec = core_spec(&["meta"], "ParamBinding");
pub(crate) const PAT_SCOPE_SPEC: RegisteredItemSpec = core_spec(&["meta"], "PatScope");
pub(crate) const BIND_MODE_SPEC: RegisteredItemSpec = core_spec(&["meta"], "BindMode");
pub(crate) const DIAG_SITE_SPEC: RegisteredItemSpec = core_spec(&["meta"], "DiagSite");
pub(crate) const SOURCE_SITE_SPEC: RegisteredItemSpec = core_spec(&["meta"], "SourceSite");
pub(crate) const TEMPLATE_VIEW_SPEC: RegisteredItemSpec = core_spec(&["meta"], "TemplateView");
pub(crate) const TEMPLATE_HOLE_SPEC: RegisteredItemSpec = core_spec(&["meta"], "TemplateHole");
pub(crate) const TEMPLATE_SPEC: RegisteredItemSpec = core_spec(&["meta"], "Template");
pub(crate) const CODE_CATEGORY_SPEC: RegisteredItemSpec = core_spec(&["meta"], "CodeCategory");
pub(crate) const CODE_FRAGMENT_KIND_SPEC: RegisteredItemSpec =
    core_spec(&["meta"], "CodeFragmentKind");
pub(crate) const FE_HOLE_EXPECT_SPEC: RegisteredItemSpec = core_spec(&["meta"], "FeHoleExpect");
pub(crate) const FE_HOLE_VALUE_KIND_SPEC: RegisteredItemSpec =
    core_spec(&["meta"], "FeHoleValueKind");
pub(crate) const TEMPLATE_INSPECT_SPEC: RegisteredItemSpec =
    core_spec(&["meta"], "TemplateInspect");
pub(crate) const SEED_TRAIT_SPEC: RegisteredItemSpec = core_spec(&["meta"], "Seed");
pub(crate) const PARAM_RESULT_TRAIT_SPEC: RegisteredItemSpec = core_spec(&["meta"], "ParamResult");
pub(crate) const PAT_RESULT_TRAIT_SPEC: RegisteredItemSpec = core_spec(&["meta"], "PatResult");
pub(crate) const GENERATE_TRAIT_SPEC: RegisteredItemSpec = core_spec(&["meta"], "Generate");

pub(crate) const DERIVE_TRAIT_SPEC: RegisteredItemSpec = core_spec(&["derive"], "Derive");

pub(crate) const ASSET_SPEC: RegisteredItemSpec = core_spec(&["asset"], "Asset");
pub(crate) const ASSETS_TRAIT_SPEC: RegisteredItemSpec = core_spec(&["asset"], "Assets");

pub(crate) const REQUIRED_CORE_TRAIT_SPECS: &[RegisteredItemSpec] = &[
    REFLECT_TRAIT_SPEC,
    BODIES_TRAIT_SPEC,
    CTFE_CAPABILITY_SEAL_SPEC,
    SEED_TRAIT_SPEC,
    PARAM_RESULT_TRAIT_SPEC,
    PAT_RESULT_TRAIT_SPEC,
    GENERATE_TRAIT_SPEC,
    DERIVE_TRAIT_SPEC,
    ASSETS_TRAIT_SPEC,
];

pub(crate) const REQUIRED_CORE_TYPE_SPECS: &[RegisteredItemSpec] = &[
    COMPILE_TIME_SPEC,
    FIELD_SPEC,
    VARIANT_SPEC,
    ATTR_SPEC,
    DECL_SPEC,
    MODULE_VIEW_SPEC,
    KIND_VIEW_SPEC,
    CONST_ARG_SPEC,
    ATTR_VAL_SPEC,
    FUNC_ITEM_SPEC,
    PREDICATE_REF_SPEC,
    EFFECT_DECL_SPEC,
    EFFECT_REQ_SPEC,
    TRAIT_SELECTION_SPEC,
    BODY_SPEC,
    TYPE_DESC_SPEC,
    FIELD_DESC_SPEC,
    VARIANT_DESC_SPEC,
    IDENT_SPEC,
    CODE_SPEC,
    SOURCE_SITE_SPEC,
    TEMPLATE_VIEW_SPEC,
    TEMPLATE_HOLE_SPEC,
    TEMPLATE_SPEC,
    PARAM_BINDING_SPEC,
    PAT_SCOPE_SPEC,
    ASSET_SPEC,
];

pub(crate) const REQUIRED_CORE_CONST_SPECS: &[RegisteredItemSpec] =
    &[MAX_NAME_LEN_SPEC, MAX_FIELDS_SPEC, MAX_VARIANTS_SPEC];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CodeCategorySpec {
    pub kind: CodeKind,
    pub item: RegisteredItemSpec,
}

pub(crate) const CODE_CATEGORY_SPECS: &[CodeCategorySpec] = &[
    CodeCategorySpec {
        kind: CodeKind::Item,
        item: core_spec(&["meta"], "Item"),
    },
    CodeCategorySpec {
        kind: CodeKind::Expr,
        item: core_spec(&["meta"], "Expr"),
    },
    CodeCategorySpec {
        kind: CodeKind::Pat,
        item: core_spec(&["meta"], "Pat"),
    },
    CodeCategorySpec {
        kind: CodeKind::Arm,
        item: core_spec(&["meta"], "Arm"),
    },
    CodeCategorySpec {
        kind: CodeKind::Where,
        item: core_spec(&["meta"], "Where"),
    },
    CodeCategorySpec {
        kind: CodeKind::Init,
        item: core_spec(&["meta"], "Init"),
    },
    CodeCategorySpec {
        kind: CodeKind::Ty,
        item: core_spec(&["meta"], "Ty"),
    },
    CodeCategorySpec {
        kind: CodeKind::TyList,
        item: core_spec(&["meta"], "TyList"),
    },
    CodeCategorySpec {
        kind: CodeKind::Params,
        item: core_spec(&["meta"], "Params"),
    },
    CodeCategorySpec {
        kind: CodeKind::Fields,
        item: core_spec(&["meta"], "Fields"),
    },
    CodeCategorySpec {
        kind: CodeKind::PatFields,
        item: core_spec(&["meta"], "PatFields"),
    },
    CodeCategorySpec {
        kind: CodeKind::Variants,
        item: core_spec(&["meta"], "Variants"),
    },
    CodeCategorySpec {
        kind: CodeKind::MsgVariants,
        item: core_spec(&["meta"], "MsgVariants"),
    },
    CodeCategorySpec {
        kind: CodeKind::RecvArms,
        item: core_spec(&["meta"], "RecvArms"),
    },
    CodeCategorySpec {
        kind: CodeKind::Uses,
        item: core_spec(&["meta"], "Uses"),
    },
    CodeCategorySpec {
        kind: CodeKind::Stmts,
        item: core_spec(&["meta"], "Stmts"),
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoreVariantPayload {
    Unit,
    Type,
    Item(RegisteredItemSpec),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CoreVariantSpec {
    pub name: &'static str,
    pub payload: CoreVariantPayload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CoreEnumSpec {
    pub item: RegisteredItemSpec,
    pub variants: &'static [CoreVariantSpec],
}

pub(crate) const TYPE_KIND_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: TYPE_KIND_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Unit",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Bool",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Int",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "String",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Tuple",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Array",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Struct",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Enum",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Contract",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Func",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Never",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Other",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const ATTR_VALUE_KIND_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: ATTR_VALUE_KIND_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "None",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Ident",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Int",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Bool",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Str",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Opaque",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const BIND_MODE_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: BIND_MODE_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Ref",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Own",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const DIAG_SITE_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: DIAG_SITE_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Call",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Type",
            payload: CoreVariantPayload::Type,
        },
        CoreVariantSpec {
            name: "Field",
            payload: CoreVariantPayload::Item(FIELD_SPEC),
        },
        CoreVariantSpec {
            name: "Variant",
            payload: CoreVariantPayload::Item(VARIANT_SPEC),
        },
        CoreVariantSpec {
            name: "Attr",
            payload: CoreVariantPayload::Item(ATTR_SPEC),
        },
        CoreVariantSpec {
            name: "Site",
            payload: CoreVariantPayload::Item(SOURCE_SITE_SPEC),
        },
    ],
};

pub(crate) const CODE_CATEGORY_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: CODE_CATEGORY_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Item",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Expr",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Pat",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Arm",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Where",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Init",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Ty",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "TyList",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Params",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Fields",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "PatFields",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Variants",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "MsgVariants",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "RecvArms",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Uses",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Stmts",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const CODE_FRAGMENT_KIND_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: CODE_FRAGMENT_KIND_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Empty",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Append",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "InitElem",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Quote",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "StringLiteral",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Construct",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "ConstructVariant",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "ScopedBinding",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "PatScope",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "PatScopeField",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "ClosedScope",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const FE_HOLE_EXPECT_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: FE_HOLE_EXPECT_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Ident",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Expr",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "StmtOrExpr",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Item",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Type",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "TypeHead",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Pat",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Arm",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "FieldAccess",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Spread",
            payload: CoreVariantPayload::Item(CODE_CATEGORY_SPEC),
        },
    ],
};

pub(crate) const FE_HOLE_VALUE_KIND_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: FE_HOLE_VALUE_KIND_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Ident",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Field",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Type",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Code",
            payload: CoreVariantPayload::Item(CODE_CATEGORY_SPEC),
        },
        CoreVariantSpec {
            name: "Bool",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Int",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Str",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Other",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const TEMPLATE_INSPECT_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: TEMPLATE_INSPECT_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Authored",
            payload: CoreVariantPayload::Item(TEMPLATE_VIEW_SPEC),
        },
        CoreVariantSpec {
            name: "NoAuthoredTemplate",
            payload: CoreVariantPayload::Item(CODE_FRAGMENT_KIND_SPEC),
        },
    ],
};

pub(crate) const DECL_KIND_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: DECL_KIND_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Mod",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Struct",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Enum",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Contract",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "TypeAlias",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Func",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Trait",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Const",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const DECL_VISIBILITY_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: DECL_VISIBILITY_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Public",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "PubIngot",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "PubSuper",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Private",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const MODULE_ENTRY_KIND_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: MODULE_ENTRY_KIND_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Definition",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Alias",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "ReExport",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const KIND_TAG_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: KIND_TAG_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Star",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Arrow",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "ConstArrow",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Const",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Other",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const GENERIC_PARAM_KIND_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: GENERIC_PARAM_KIND_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Type",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Const",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const CONST_ARG_STATUS_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: CONST_ARG_STATUS_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Value",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Param",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Symbolic",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const PARAM_MODE_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: PARAM_MODE_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "View",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Mut",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Own",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "MaybeMut",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const EFFECTIVE_PARAMS_STATUS_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: EFFECTIVE_PARAMS_STATUS_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Exact",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "AbstractSpread",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Unavailable",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const EFFECT_KEY_KIND_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: EFFECT_KEY_KIND_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Type",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Trait",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Row",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Unresolved",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const EFFECT_MUTABILITY_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: EFFECT_MUTABILITY_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Read",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Mut",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "MaybeMut",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const EFFECT_STATUS_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: EFFECT_STATUS_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Resolved",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Abstract",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Blocked",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Pending",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Missing",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const PREDICATE_KIND_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: PREDICATE_KIND_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "TraitBound",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "KindBound",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Opaque",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const TRAIT_SELECTION_STATUS_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: TRAIT_SELECTION_STATUS_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Selected",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Assumed",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Unavailable",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Pending",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Denied",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const IMPL_MEMBER_ORIGIN_ENUM_SPEC: CoreEnumSpec = CoreEnumSpec {
    item: IMPL_MEMBER_ORIGIN_SPEC,
    variants: &[
        CoreVariantSpec {
            name: "Override",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "InheritedDefault",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Assumed",
            payload: CoreVariantPayload::Unit,
        },
        CoreVariantSpec {
            name: "Unavailable",
            payload: CoreVariantPayload::Unit,
        },
    ],
};

pub(crate) const CORE_ENUM_SPECS: &[CoreEnumSpec] = &[
    TYPE_KIND_ENUM_SPEC,
    ATTR_VALUE_KIND_ENUM_SPEC,
    DECL_KIND_ENUM_SPEC,
    DECL_VISIBILITY_ENUM_SPEC,
    MODULE_ENTRY_KIND_ENUM_SPEC,
    KIND_TAG_ENUM_SPEC,
    GENERIC_PARAM_KIND_ENUM_SPEC,
    CONST_ARG_STATUS_ENUM_SPEC,
    PARAM_MODE_ENUM_SPEC,
    EFFECTIVE_PARAMS_STATUS_ENUM_SPEC,
    EFFECT_KEY_KIND_ENUM_SPEC,
    EFFECT_MUTABILITY_ENUM_SPEC,
    EFFECT_STATUS_ENUM_SPEC,
    PREDICATE_KIND_ENUM_SPEC,
    TRAIT_SELECTION_STATUS_ENUM_SPEC,
    IMPL_MEMBER_ORIGIN_ENUM_SPEC,
    BIND_MODE_ENUM_SPEC,
    DIAG_SITE_ENUM_SPEC,
    CODE_CATEGORY_ENUM_SPEC,
    CODE_FRAGMENT_KIND_ENUM_SPEC,
    FE_HOLE_EXPECT_ENUM_SPEC,
    FE_HOLE_VALUE_KIND_ENUM_SPEC,
    TEMPLATE_INSPECT_ENUM_SPEC,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DescriptorFieldTy {
    NameString,
    Usize,
    Bool,
    Item(RegisteredItemSpec),
    FieldDescArray,
    VariantDescArray,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DescriptorFieldSpec {
    pub name: &'static str,
    pub ty: DescriptorFieldTy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CoreDescriptorSpec {
    pub item: RegisteredItemSpec,
    pub fields: &'static [DescriptorFieldSpec],
}

pub(crate) const FIELD_DESC_SPEC_LAYOUT: CoreDescriptorSpec = CoreDescriptorSpec {
    item: FIELD_DESC_SPEC,
    fields: &[
        DescriptorFieldSpec {
            name: "name",
            ty: DescriptorFieldTy::NameString,
        },
        DescriptorFieldSpec {
            name: "index",
            ty: DescriptorFieldTy::Usize,
        },
        DescriptorFieldSpec {
            name: "size",
            ty: DescriptorFieldTy::Usize,
        },
        DescriptorFieldSpec {
            name: "kind",
            ty: DescriptorFieldTy::Item(TYPE_KIND_SPEC),
        },
        DescriptorFieldSpec {
            name: "is_public",
            ty: DescriptorFieldTy::Bool,
        },
    ],
};

pub(crate) const VARIANT_DESC_SPEC_LAYOUT: CoreDescriptorSpec = CoreDescriptorSpec {
    item: VARIANT_DESC_SPEC,
    fields: &[
        DescriptorFieldSpec {
            name: "name",
            ty: DescriptorFieldTy::NameString,
        },
        DescriptorFieldSpec {
            name: "index",
            ty: DescriptorFieldTy::Usize,
        },
        DescriptorFieldSpec {
            name: "field_count",
            ty: DescriptorFieldTy::Usize,
        },
    ],
};

pub(crate) const TYPE_DESC_SPEC_LAYOUT: CoreDescriptorSpec = CoreDescriptorSpec {
    item: TYPE_DESC_SPEC,
    fields: &[
        DescriptorFieldSpec {
            name: "name",
            ty: DescriptorFieldTy::NameString,
        },
        DescriptorFieldSpec {
            name: "kind",
            ty: DescriptorFieldTy::Item(TYPE_KIND_SPEC),
        },
        DescriptorFieldSpec {
            name: "size",
            ty: DescriptorFieldTy::Usize,
        },
        DescriptorFieldSpec {
            name: "field_count",
            ty: DescriptorFieldTy::Usize,
        },
        DescriptorFieldSpec {
            name: "fields",
            ty: DescriptorFieldTy::FieldDescArray,
        },
        DescriptorFieldSpec {
            name: "variant_count",
            ty: DescriptorFieldTy::Usize,
        },
        DescriptorFieldSpec {
            name: "variants",
            ty: DescriptorFieldTy::VariantDescArray,
        },
    ],
};

pub(crate) const CORE_DESCRIPTOR_SPECS: &[CoreDescriptorSpec] = &[
    FIELD_DESC_SPEC_LAYOUT,
    VARIANT_DESC_SPEC_LAYOUT,
    TYPE_DESC_SPEC_LAYOUT,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContractGenericParam {
    ConstUsize,
    Type,
    TypeBounded(RegisteredItemSpec),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContractTy {
    Bool,
    U8,
    I8,
    U256,
    Usize,
    Never,
    Type,
    Item(RegisteredItemSpec),
    Code(CodeKind),
    CodeParam(usize),
    TypeParam(usize),
    TemplateParam(usize),
    ByteArrayParam(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CoreIntrinsicSpec {
    item: RegisteredItemSpec,
    generics: &'static [ContractGenericParam],
    params: &'static [ContractTy],
    ret: ContractTy,
    admit_profile: EvalProfile,
}

const fn reflect_intrinsic(
    name: &'static str,
    params: &'static [ContractTy],
    ret: ContractTy,
) -> CoreIntrinsicSpec {
    CoreIntrinsicSpec {
        item: core_spec(&["reflect"], name),
        generics: &[],
        params,
        ret,
        admit_profile: EvalProfile::Reflect,
    }
}

const fn meta_intrinsic(
    name: &'static str,
    generics: &'static [ContractGenericParam],
    params: &'static [ContractTy],
    ret: ContractTy,
) -> CoreIntrinsicSpec {
    // Admission for meta intrinsics is `PureType`; `construct*` and `open*pat`
    // enforce `Reflect` at dispatch time inside `CtfeMachine`.
    CoreIntrinsicSpec {
        item: core_spec(&["meta"], name),
        generics,
        params,
        ret,
        admit_profile: EvalProfile::PureType,
    }
}

const fn asset_intrinsic(
    name: &'static str,
    generics: &'static [ContractGenericParam],
    params: &'static [ContractTy],
    ret: ContractTy,
    admit_profile: EvalProfile,
) -> CoreIntrinsicSpec {
    CoreIntrinsicSpec {
        item: core_spec(&["asset"], name),
        generics,
        params,
        ret,
        admit_profile,
    }
}

const CT_TYPE: ContractTy = ContractTy::Type;
const CT_BOOL: ContractTy = ContractTy::Bool;
const CT_U8: ContractTy = ContractTy::U8;
const CT_I8: ContractTy = ContractTy::I8;
const CT_U256: ContractTy = ContractTy::U256;
const CT_USIZE: ContractTy = ContractTy::Usize;
const CT_NEVER: ContractTy = ContractTy::Never;
const CT_FIELD: ContractTy = ContractTy::Item(FIELD_SPEC);
const CT_VARIANT: ContractTy = ContractTy::Item(VARIANT_SPEC);
const CT_ATTR: ContractTy = ContractTy::Item(ATTR_SPEC);
const CT_DECL: ContractTy = ContractTy::Item(DECL_SPEC);
const CT_MODULE_VIEW: ContractTy = ContractTy::Item(MODULE_VIEW_SPEC);
const CT_KIND_VIEW: ContractTy = ContractTy::Item(KIND_VIEW_SPEC);
const CT_CONST_ARG: ContractTy = ContractTy::Item(CONST_ARG_SPEC);
const CT_ATTR_VAL: ContractTy = ContractTy::Item(ATTR_VAL_SPEC);
const CT_FUNC_ITEM: ContractTy = ContractTy::Item(FUNC_ITEM_SPEC);
const CT_PREDICATE_REF: ContractTy = ContractTy::Item(PREDICATE_REF_SPEC);
const CT_EFFECT_DECL: ContractTy = ContractTy::Item(EFFECT_DECL_SPEC);
const CT_EFFECT_REQ: ContractTy = ContractTy::Item(EFFECT_REQ_SPEC);
const CT_TRAIT_SELECTION: ContractTy = ContractTy::Item(TRAIT_SELECTION_SPEC);
const CT_BODY: ContractTy = ContractTy::Item(BODY_SPEC);
const CT_PARAM_MODE: ContractTy = ContractTy::Item(PARAM_MODE_SPEC);
const CT_EFFECTIVE_PARAMS_STATUS: ContractTy = ContractTy::Item(EFFECTIVE_PARAMS_STATUS_SPEC);
const CT_EFFECT_KEY_KIND: ContractTy = ContractTy::Item(EFFECT_KEY_KIND_SPEC);
const CT_EFFECT_MUTABILITY: ContractTy = ContractTy::Item(EFFECT_MUTABILITY_SPEC);
const CT_EFFECT_STATUS: ContractTy = ContractTy::Item(EFFECT_STATUS_SPEC);
const CT_PREDICATE_KIND: ContractTy = ContractTy::Item(PREDICATE_KIND_SPEC);
const CT_TRAIT_SELECTION_STATUS: ContractTy = ContractTy::Item(TRAIT_SELECTION_STATUS_SPEC);
const CT_IMPL_MEMBER_ORIGIN: ContractTy = ContractTy::Item(IMPL_MEMBER_ORIGIN_SPEC);
const CT_IDENT: ContractTy = ContractTy::Item(IDENT_SPEC);
const CT_ASSET: ContractTy = ContractTy::Item(ASSET_SPEC);
const CT_TYPE_KIND: ContractTy = ContractTy::Item(TYPE_KIND_SPEC);
const CT_ATTR_VALUE_KIND: ContractTy = ContractTy::Item(ATTR_VALUE_KIND_SPEC);
const CT_DECL_KIND: ContractTy = ContractTy::Item(DECL_KIND_SPEC);
const CT_DECL_VISIBILITY: ContractTy = ContractTy::Item(DECL_VISIBILITY_SPEC);
const CT_MODULE_ENTRY_KIND: ContractTy = ContractTy::Item(MODULE_ENTRY_KIND_SPEC);
const CT_KIND_TAG: ContractTy = ContractTy::Item(KIND_TAG_SPEC);
const CT_GENERIC_PARAM_KIND: ContractTy = ContractTy::Item(GENERIC_PARAM_KIND_SPEC);
const CT_CONST_ARG_STATUS: ContractTy = ContractTy::Item(CONST_ARG_STATUS_SPEC);
const CT_TYPE_DESC: ContractTy = ContractTy::Item(TYPE_DESC_SPEC);
const CT_BIND_MODE: ContractTy = ContractTy::Item(BIND_MODE_SPEC);
const CT_DIAG_SITE: ContractTy = ContractTy::Item(DIAG_SITE_SPEC);
const CT_SOURCE_SITE: ContractTy = ContractTy::Item(SOURCE_SITE_SPEC);
const CT_TEMPLATE_VIEW: ContractTy = ContractTy::Item(TEMPLATE_VIEW_SPEC);
const CT_TEMPLATE_HOLE: ContractTy = ContractTy::Item(TEMPLATE_HOLE_SPEC);
const CT_CODE_CATEGORY: ContractTy = ContractTy::Item(CODE_CATEGORY_SPEC);
const CT_CODE_FRAGMENT_KIND: ContractTy = ContractTy::Item(CODE_FRAGMENT_KIND_SPEC);
const CT_FE_HOLE_EXPECT: ContractTy = ContractTy::Item(FE_HOLE_EXPECT_SPEC);
const CT_FE_HOLE_VALUE_KIND: ContractTy = ContractTy::Item(FE_HOLE_VALUE_KIND_SPEC);
const CT_TEMPLATE_INSPECT: ContractTy = ContractTy::Item(TEMPLATE_INSPECT_SPEC);
const CT_CODE_EXPR: ContractTy = ContractTy::Code(CodeKind::Expr);
const CT_CODE_PAT: ContractTy = ContractTy::Code(CodeKind::Pat);
const CT_CODE_INIT: ContractTy = ContractTy::Code(CodeKind::Init);
const CT_CODE_TY: ContractTy = ContractTy::Code(CodeKind::Ty);

const GEN_CONST_USIZE: &[ContractGenericParam] = &[ContractGenericParam::ConstUsize];
const GEN_TYPE: &[ContractGenericParam] = &[ContractGenericParam::Type];
const GEN_TYPE_CONST_USIZE: &[ContractGenericParam] =
    &[ContractGenericParam::Type, ContractGenericParam::ConstUsize];
const GEN_SEED: &[ContractGenericParam] = &[ContractGenericParam::TypeBounded(SEED_TRAIT_SPEC)];

const CORE_INTRINSIC_SPECS: &[CoreIntrinsicSpec] = &[
    reflect_intrinsic("__reflect_type_eq", &[CT_TYPE, CT_TYPE], CT_BOOL),
    reflect_intrinsic("__reflect_size_of", &[CT_TYPE], CT_USIZE),
    reflect_intrinsic("__reflect_kind_of", &[CT_TYPE], CT_TYPE_KIND),
    reflect_intrinsic("__reflect_describe", &[CT_TYPE], CT_TYPE_DESC),
    reflect_intrinsic("__reflect_field_type", &[CT_TYPE, CT_USIZE], CT_TYPE),
    reflect_intrinsic("__reflect_field_count", &[CT_TYPE], CT_USIZE),
    reflect_intrinsic("__reflect_field", &[CT_TYPE, CT_USIZE], CT_FIELD),
    reflect_intrinsic("__reflect_field_index", &[CT_FIELD], CT_USIZE),
    reflect_intrinsic("__reflect_field_name", &[CT_FIELD], CT_IDENT),
    reflect_intrinsic("__reflect_field_ty", &[CT_FIELD], CT_TYPE),
    reflect_intrinsic("__reflect_variant_count", &[CT_TYPE], CT_USIZE),
    reflect_intrinsic("__reflect_variant", &[CT_TYPE, CT_USIZE], CT_VARIANT),
    reflect_intrinsic("__reflect_variant_index", &[CT_VARIANT], CT_USIZE),
    reflect_intrinsic("__reflect_variant_name", &[CT_VARIANT], CT_IDENT),
    reflect_intrinsic("__reflect_is_unit_variant", &[CT_VARIANT], CT_BOOL),
    reflect_intrinsic("__reflect_is_tuple_variant", &[CT_VARIANT], CT_BOOL),
    reflect_intrinsic("__reflect_is_record_variant", &[CT_VARIANT], CT_BOOL),
    reflect_intrinsic("__reflect_variant_field_count", &[CT_VARIANT], CT_USIZE),
    reflect_intrinsic("__reflect_variant_field", &[CT_VARIANT, CT_USIZE], CT_FIELD),
    reflect_intrinsic("__reflect_type_attr_count", &[CT_TYPE], CT_USIZE),
    reflect_intrinsic("__reflect_type_attr", &[CT_TYPE, CT_USIZE], CT_ATTR),
    reflect_intrinsic("__reflect_field_attr_count", &[CT_FIELD], CT_USIZE),
    reflect_intrinsic("__reflect_field_attr", &[CT_FIELD, CT_USIZE], CT_ATTR),
    reflect_intrinsic("__reflect_variant_attr_count", &[CT_VARIANT], CT_USIZE),
    reflect_intrinsic("__reflect_variant_attr", &[CT_VARIANT, CT_USIZE], CT_ATTR),
    reflect_intrinsic("__reflect_attr_name", &[CT_ATTR], CT_IDENT),
    reflect_intrinsic("__reflect_attr_value_kind", &[CT_ATTR], CT_ATTR_VALUE_KIND),
    reflect_intrinsic("__reflect_attr_arg_count", &[CT_ATTR], CT_USIZE),
    reflect_intrinsic("__reflect_arity", &[CT_TYPE], CT_USIZE),
    reflect_intrinsic("__reflect_parameter", &[CT_TYPE, CT_USIZE], CT_TYPE),
    reflect_intrinsic("__reflect_app_head", &[CT_TYPE], CT_TYPE),
    reflect_intrinsic("__reflect_app_arg_count", &[CT_TYPE], CT_USIZE),
    reflect_intrinsic("__reflect_app_arg", &[CT_TYPE, CT_USIZE], CT_TYPE),
    reflect_intrinsic("__reflect_all_fields_visible", &[CT_TYPE], CT_BOOL),
    reflect_intrinsic("__reflect_type_name", &[CT_TYPE], CT_IDENT),
    reflect_intrinsic("__reflect_decl_of", &[CT_TYPE], CT_DECL),
    reflect_intrinsic("__reflect_decl_eq", &[CT_DECL, CT_DECL], CT_BOOL),
    reflect_intrinsic("__reflect_decl_name", &[CT_DECL], CT_IDENT),
    reflect_intrinsic("__reflect_decl_kind", &[CT_DECL], CT_DECL_KIND),
    reflect_intrinsic("__reflect_decl_visibility", &[CT_DECL], CT_DECL_VISIBILITY),
    reflect_intrinsic("__reflect_decl_is_visible", &[CT_DECL], CT_BOOL),
    reflect_intrinsic("__reflect_decl_path_len", &[CT_DECL], CT_USIZE),
    reflect_intrinsic(
        "__reflect_decl_path_segment",
        &[CT_DECL, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic("__reflect_decl_site", &[CT_DECL], CT_SOURCE_SITE),
    reflect_intrinsic("__reflect_decl_type", &[CT_DECL], CT_TYPE),
    reflect_intrinsic("__reflect_decl_open_type", &[CT_DECL], CT_TYPE),
    reflect_intrinsic("__reflect_decl_attr_count", &[CT_DECL], CT_USIZE),
    reflect_intrinsic("__reflect_decl_attr", &[CT_DECL, CT_USIZE], CT_ATTR),
    reflect_intrinsic("__reflect_owner_module", &[CT_DECL], CT_MODULE_VIEW),
    reflect_intrinsic("__reflect_decl_as_module", &[CT_DECL], CT_MODULE_VIEW),
    reflect_intrinsic("__reflect_module_decl", &[CT_MODULE_VIEW], CT_DECL),
    reflect_intrinsic("__reflect_module_entry_count", &[CT_MODULE_VIEW], CT_USIZE),
    reflect_intrinsic(
        "__reflect_module_entry_name",
        &[CT_MODULE_VIEW, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_module_entry_kind",
        &[CT_MODULE_VIEW, CT_USIZE],
        CT_MODULE_ENTRY_KIND,
    ),
    reflect_intrinsic(
        "__reflect_module_entry_decl",
        &[CT_MODULE_VIEW, CT_USIZE],
        CT_DECL,
    ),
    reflect_intrinsic(
        "__reflect_module_entry_visibility",
        &[CT_MODULE_VIEW, CT_USIZE],
        CT_DECL_VISIBILITY,
    ),
    reflect_intrinsic(
        "__reflect_module_entry_site",
        &[CT_MODULE_VIEW, CT_USIZE],
        CT_SOURCE_SITE,
    ),
    reflect_intrinsic(
        "__reflect_variant_all_fields_visible",
        &[CT_VARIANT],
        CT_BOOL,
    ),
    reflect_intrinsic("__reflect_field_is_named", &[CT_FIELD], CT_BOOL),
    reflect_intrinsic("__reflect_array_elem", &[CT_TYPE], CT_TYPE),
    reflect_intrinsic("__reflect_array_len", &[CT_TYPE], CT_USIZE),
    reflect_intrinsic("__reflect_int_bit_width", &[CT_TYPE], CT_USIZE),
    reflect_intrinsic("__reflect_int_is_signed", &[CT_TYPE], CT_BOOL),
    reflect_intrinsic("__reflect_int_is_pointer_sized", &[CT_TYPE], CT_BOOL),
    reflect_intrinsic("__reflect_type_kind", &[CT_TYPE], CT_KIND_VIEW),
    reflect_intrinsic("__reflect_kind_tag", &[CT_KIND_VIEW], CT_KIND_TAG),
    reflect_intrinsic("__reflect_kind_arity", &[CT_KIND_VIEW], CT_USIZE),
    reflect_intrinsic("__reflect_kind_param", &[CT_KIND_VIEW], CT_KIND_VIEW),
    reflect_intrinsic("__reflect_kind_result", &[CT_KIND_VIEW], CT_KIND_VIEW),
    reflect_intrinsic("__reflect_kind_const_ty", &[CT_KIND_VIEW], CT_TYPE),
    reflect_intrinsic("__reflect_kind_eq", &[CT_KIND_VIEW, CT_KIND_VIEW], CT_BOOL),
    reflect_intrinsic("__reflect_decl_generic_param_count", &[CT_DECL], CT_USIZE),
    reflect_intrinsic(
        "__reflect_decl_generic_param_kind",
        &[CT_DECL, CT_USIZE],
        CT_GENERIC_PARAM_KIND,
    ),
    reflect_intrinsic(
        "__reflect_decl_generic_param_name",
        &[CT_DECL, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_decl_generic_param_ty",
        &[CT_DECL, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_decl_generic_param_const_ty",
        &[CT_DECL, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_decl_generic_param_const",
        &[CT_DECL, CT_USIZE],
        CT_CONST_ARG,
    ),
    reflect_intrinsic(
        "__reflect_app_arg_kind",
        &[CT_TYPE, CT_USIZE],
        CT_GENERIC_PARAM_KIND,
    ),
    reflect_intrinsic("__reflect_app_type_arg", &[CT_TYPE, CT_USIZE], CT_TYPE),
    reflect_intrinsic(
        "__reflect_app_const_arg",
        &[CT_TYPE, CT_USIZE],
        CT_CONST_ARG,
    ),
    reflect_intrinsic(
        "__reflect_const_arg_eq",
        &[CT_CONST_ARG, CT_CONST_ARG],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_const_arg_status",
        &[CT_CONST_ARG],
        CT_CONST_ARG_STATUS,
    ),
    reflect_intrinsic("__reflect_const_arg_ty", &[CT_CONST_ARG], CT_TYPE),
    reflect_intrinsic("__reflect_const_arg_param_name", &[CT_CONST_ARG], CT_IDENT),
    reflect_intrinsic("__reflect_const_arg_as_bool", &[CT_CONST_ARG], CT_BOOL),
    reflect_intrinsic("__reflect_const_arg_fits_usize", &[CT_CONST_ARG], CT_BOOL),
    reflect_intrinsic("__reflect_const_arg_as_usize", &[CT_CONST_ARG], CT_USIZE),
    reflect_intrinsic("__reflect_const_arg_as_u256", &[CT_CONST_ARG], CT_U256),
    reflect_intrinsic("__reflect_attr_has_args", &[CT_ATTR], CT_BOOL),
    reflect_intrinsic("__reflect_attr_has_value", &[CT_ATTR], CT_BOOL),
    reflect_intrinsic("__reflect_attr_path_len", &[CT_ATTR], CT_USIZE),
    reflect_intrinsic(
        "__reflect_attr_path_segment",
        &[CT_ATTR, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic("__reflect_attr_site", &[CT_ATTR], CT_SOURCE_SITE),
    reflect_intrinsic("__reflect_attr_value", &[CT_ATTR], CT_ATTR_VAL),
    reflect_intrinsic("__reflect_attr_arg_has_key", &[CT_ATTR, CT_USIZE], CT_BOOL),
    reflect_intrinsic("__reflect_attr_arg_key_len", &[CT_ATTR, CT_USIZE], CT_USIZE),
    reflect_intrinsic(
        "__reflect_attr_arg_key_segment",
        &[CT_ATTR, CT_USIZE, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_attr_arg_has_value",
        &[CT_ATTR, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_attr_arg_value",
        &[CT_ATTR, CT_USIZE],
        CT_ATTR_VAL,
    ),
    reflect_intrinsic(
        "__reflect_attr_arg_site",
        &[CT_ATTR, CT_USIZE],
        CT_SOURCE_SITE,
    ),
    reflect_intrinsic(
        "__reflect_attr_val_kind",
        &[CT_ATTR_VAL],
        CT_ATTR_VALUE_KIND,
    ),
    reflect_intrinsic("__reflect_attr_val_ident", &[CT_ATTR_VAL], CT_IDENT),
    reflect_intrinsic("__reflect_attr_val_bool", &[CT_ATTR_VAL], CT_BOOL),
    reflect_intrinsic("__reflect_attr_val_fits_usize", &[CT_ATTR_VAL], CT_BOOL),
    reflect_intrinsic("__reflect_attr_val_usize", &[CT_ATTR_VAL], CT_USIZE),
    reflect_intrinsic("__reflect_attr_val_str_len", &[CT_ATTR_VAL], CT_USIZE),
    reflect_intrinsic(
        "__reflect_attr_val_str_byte_at",
        &[CT_ATTR_VAL, CT_USIZE],
        CT_U8,
    ),
    CoreIntrinsicSpec {
        item: core_spec(&["reflect"], "__reflect_function_of"),
        generics: GEN_TYPE,
        params: &[ContractTy::TypeParam(0)],
        ret: CT_FUNC_ITEM,
        admit_profile: EvalProfile::Reflect,
    },
    reflect_intrinsic("__reflect_decl_as_func", &[CT_DECL], CT_FUNC_ITEM),
    reflect_intrinsic("__reflect_func_decl", &[CT_FUNC_ITEM], CT_DECL),
    reflect_intrinsic("__reflect_func_eq", &[CT_FUNC_ITEM, CT_FUNC_ITEM], CT_BOOL),
    reflect_intrinsic("__reflect_func_is_instantiated", &[CT_FUNC_ITEM], CT_BOOL),
    reflect_intrinsic("__reflect_func_site", &[CT_FUNC_ITEM], CT_SOURCE_SITE),
    reflect_intrinsic("__reflect_func_has_body", &[CT_FUNC_ITEM], CT_BOOL),
    CoreIntrinsicSpec {
        item: core_spec(&["reflect"], "__reflect_body_of"),
        generics: &[],
        params: &[CT_FUNC_ITEM],
        ret: CT_BODY,
        admit_profile: EvalProfile::Bodies,
    },
    reflect_intrinsic(
        "__reflect_func_generic_param_count",
        &[CT_FUNC_ITEM],
        CT_USIZE,
    ),
    reflect_intrinsic(
        "__reflect_func_generic_param_kind",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_GENERIC_PARAM_KIND,
    ),
    reflect_intrinsic(
        "__reflect_func_generic_param_name",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_func_generic_param_ty",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_func_generic_param_const_ty",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_func_generic_arg_count",
        &[CT_FUNC_ITEM],
        CT_USIZE,
    ),
    reflect_intrinsic(
        "__reflect_func_generic_arg_kind",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_GENERIC_PARAM_KIND,
    ),
    reflect_intrinsic(
        "__reflect_func_generic_type_arg",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_func_generic_const_arg",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_CONST_ARG,
    ),
    reflect_intrinsic("__reflect_func_return_ty", &[CT_FUNC_ITEM], CT_TYPE),
    reflect_intrinsic("__reflect_func_has_receiver", &[CT_FUNC_ITEM], CT_BOOL),
    reflect_intrinsic("__reflect_func_receiver_ty", &[CT_FUNC_ITEM], CT_TYPE),
    reflect_intrinsic("__reflect_func_param_count", &[CT_FUNC_ITEM], CT_USIZE),
    reflect_intrinsic(
        "__reflect_func_param_is_receiver",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_func_param_has_name",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_func_param_name",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_func_param_has_label",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_func_param_label",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_func_param_is_label_suppressed",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_func_param_is_spread",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_func_param_mode",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_PARAM_MODE,
    ),
    reflect_intrinsic(
        "__reflect_func_param_ty",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_func_param_site",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_SOURCE_SITE,
    ),
    reflect_intrinsic(
        "__reflect_func_effective_params_status",
        &[CT_FUNC_ITEM],
        CT_EFFECTIVE_PARAMS_STATUS,
    ),
    reflect_intrinsic(
        "__reflect_func_effective_param_count",
        &[CT_FUNC_ITEM],
        CT_USIZE,
    ),
    reflect_intrinsic(
        "__reflect_func_effective_param_declared_index",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_USIZE,
    ),
    reflect_intrinsic(
        "__reflect_func_effective_param_mode",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_PARAM_MODE,
    ),
    reflect_intrinsic(
        "__reflect_func_effective_param_ty",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_func_effective_param_has_label",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_func_effective_param_label",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_func_declared_effect_count",
        &[CT_FUNC_ITEM],
        CT_USIZE,
    ),
    reflect_intrinsic(
        "__reflect_func_declared_effect",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_EFFECT_DECL,
    ),
    reflect_intrinsic(
        "__reflect_effect_decl_has_explicit_name",
        &[CT_EFFECT_DECL],
        CT_BOOL,
    ),
    reflect_intrinsic("__reflect_effect_decl_name", &[CT_EFFECT_DECL], CT_IDENT),
    reflect_intrinsic(
        "__reflect_effect_decl_key_kind",
        &[CT_EFFECT_DECL],
        CT_EFFECT_KEY_KIND,
    ),
    reflect_intrinsic("__reflect_effect_decl_key_ty", &[CT_EFFECT_DECL], CT_TYPE),
    reflect_intrinsic(
        "__reflect_effect_decl_key_trait",
        &[CT_EFFECT_DECL],
        CT_DECL,
    ),
    reflect_intrinsic(
        "__reflect_effect_decl_row_name",
        &[CT_EFFECT_DECL],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_effect_decl_mutability",
        &[CT_EFFECT_DECL],
        CT_EFFECT_MUTABILITY,
    ),
    reflect_intrinsic(
        "__reflect_effect_decl_site",
        &[CT_EFFECT_DECL],
        CT_SOURCE_SITE,
    ),
    reflect_intrinsic(
        "__reflect_func_resolved_effects_status",
        &[CT_FUNC_ITEM],
        CT_EFFECT_STATUS,
    ),
    reflect_intrinsic(
        "__reflect_func_resolved_effect_count",
        &[CT_FUNC_ITEM],
        CT_USIZE,
    ),
    reflect_intrinsic(
        "__reflect_func_resolved_effect",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_EFFECT_REQ,
    ),
    reflect_intrinsic(
        "__reflect_effect_req_status",
        &[CT_EFFECT_REQ],
        CT_EFFECT_STATUS,
    ),
    reflect_intrinsic("__reflect_effect_req_name", &[CT_EFFECT_REQ], CT_IDENT),
    reflect_intrinsic(
        "__reflect_effect_req_key_kind",
        &[CT_EFFECT_REQ],
        CT_EFFECT_KEY_KIND,
    ),
    reflect_intrinsic("__reflect_effect_req_key_ty", &[CT_EFFECT_REQ], CT_TYPE),
    reflect_intrinsic("__reflect_effect_req_key_trait", &[CT_EFFECT_REQ], CT_DECL),
    reflect_intrinsic("__reflect_effect_req_row_name", &[CT_EFFECT_REQ], CT_IDENT),
    reflect_intrinsic(
        "__reflect_effect_req_mutability",
        &[CT_EFFECT_REQ],
        CT_EFFECT_MUTABILITY,
    ),
    reflect_intrinsic(
        "__reflect_effect_req_is_from_row",
        &[CT_EFFECT_REQ],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_effect_req_declared_index",
        &[CT_EFFECT_REQ],
        CT_USIZE,
    ),
    reflect_intrinsic(
        "__reflect_effect_req_site",
        &[CT_EFFECT_REQ],
        CT_SOURCE_SITE,
    ),
    reflect_intrinsic("__reflect_func_constraint_count", &[CT_FUNC_ITEM], CT_USIZE),
    reflect_intrinsic(
        "__reflect_func_constraint",
        &[CT_FUNC_ITEM, CT_USIZE],
        CT_PREDICATE_REF,
    ),
    reflect_intrinsic("__reflect_decl_constraint_count", &[CT_DECL], CT_USIZE),
    reflect_intrinsic(
        "__reflect_decl_constraint",
        &[CT_DECL, CT_USIZE],
        CT_PREDICATE_REF,
    ),
    reflect_intrinsic(
        "__reflect_predicate_kind",
        &[CT_PREDICATE_REF],
        CT_PREDICATE_KIND,
    ),
    reflect_intrinsic("__reflect_predicate_subject", &[CT_PREDICATE_REF], CT_TYPE),
    reflect_intrinsic("__reflect_predicate_trait", &[CT_PREDICATE_REF], CT_DECL),
    reflect_intrinsic(
        "__reflect_predicate_trait_arg_count",
        &[CT_PREDICATE_REF],
        CT_USIZE,
    ),
    reflect_intrinsic(
        "__reflect_predicate_trait_arg_kind",
        &[CT_PREDICATE_REF, CT_USIZE],
        CT_GENERIC_PARAM_KIND,
    ),
    reflect_intrinsic(
        "__reflect_predicate_trait_type_arg",
        &[CT_PREDICATE_REF, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_predicate_trait_const_arg",
        &[CT_PREDICATE_REF, CT_USIZE],
        CT_CONST_ARG,
    ),
    reflect_intrinsic(
        "__reflect_predicate_mutability",
        &[CT_PREDICATE_REF],
        CT_EFFECT_MUTABILITY,
    ),
    reflect_intrinsic(
        "__reflect_predicate_bound_kind",
        &[CT_PREDICATE_REF],
        CT_KIND_VIEW,
    ),
    reflect_intrinsic(
        "__reflect_predicate_site",
        &[CT_PREDICATE_REF],
        CT_SOURCE_SITE,
    ),
    reflect_intrinsic("__reflect_trait_self_param", &[CT_DECL], CT_TYPE),
    reflect_intrinsic("__reflect_trait_super_count", &[CT_DECL], CT_USIZE),
    reflect_intrinsic(
        "__reflect_trait_super",
        &[CT_DECL, CT_USIZE],
        CT_PREDICATE_REF,
    ),
    reflect_intrinsic("__reflect_trait_method_count", &[CT_DECL], CT_USIZE),
    reflect_intrinsic("__reflect_trait_method", &[CT_DECL, CT_USIZE], CT_FUNC_ITEM),
    reflect_intrinsic(
        "__reflect_trait_method_has_default",
        &[CT_DECL, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic("__reflect_trait_assoc_type_count", &[CT_DECL], CT_USIZE),
    reflect_intrinsic(
        "__reflect_trait_assoc_type_name",
        &[CT_DECL, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_trait_assoc_type_kind",
        &[CT_DECL, CT_USIZE],
        CT_KIND_VIEW,
    ),
    reflect_intrinsic(
        "__reflect_trait_assoc_type_has_default",
        &[CT_DECL, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_trait_assoc_type_default",
        &[CT_DECL, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_trait_assoc_type_site",
        &[CT_DECL, CT_USIZE],
        CT_SOURCE_SITE,
    ),
    reflect_intrinsic("__reflect_trait_assoc_const_count", &[CT_DECL], CT_USIZE),
    reflect_intrinsic(
        "__reflect_trait_assoc_const_name",
        &[CT_DECL, CT_USIZE],
        CT_IDENT,
    ),
    reflect_intrinsic(
        "__reflect_trait_assoc_const_ty",
        &[CT_DECL, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_trait_assoc_const_has_default",
        &[CT_DECL, CT_USIZE],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_trait_assoc_const_site",
        &[CT_DECL, CT_USIZE],
        CT_SOURCE_SITE,
    ),
    reflect_intrinsic("__reflect_trait_row_count", &[CT_DECL], CT_USIZE),
    reflect_intrinsic("__reflect_trait_row_name", &[CT_DECL, CT_USIZE], CT_IDENT),
    reflect_intrinsic(
        "__reflect_func_has_trait_selection",
        &[CT_FUNC_ITEM],
        CT_BOOL,
    ),
    reflect_intrinsic(
        "__reflect_func_trait_selection",
        &[CT_FUNC_ITEM],
        CT_TRAIT_SELECTION,
    ),
    reflect_intrinsic(
        "__reflect_predicate_selection",
        &[CT_PREDICATE_REF],
        CT_TRAIT_SELECTION,
    ),
    reflect_intrinsic(
        "__reflect_trait_selection_status",
        &[CT_TRAIT_SELECTION],
        CT_TRAIT_SELECTION_STATUS,
    ),
    reflect_intrinsic(
        "__reflect_trait_selection_trait",
        &[CT_TRAIT_SELECTION],
        CT_DECL,
    ),
    reflect_intrinsic(
        "__reflect_trait_selection_self_ty",
        &[CT_TRAIT_SELECTION],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_trait_selection_method_origin",
        &[CT_TRAIT_SELECTION, CT_USIZE],
        CT_IMPL_MEMBER_ORIGIN,
    ),
    reflect_intrinsic(
        "__reflect_trait_selection_method",
        &[CT_TRAIT_SELECTION, CT_USIZE],
        CT_FUNC_ITEM,
    ),
    reflect_intrinsic(
        "__reflect_trait_selection_assoc_type_origin",
        &[CT_TRAIT_SELECTION, CT_USIZE],
        CT_IMPL_MEMBER_ORIGIN,
    ),
    reflect_intrinsic(
        "__reflect_trait_selection_assoc_type",
        &[CT_TRAIT_SELECTION, CT_USIZE],
        CT_TYPE,
    ),
    reflect_intrinsic(
        "__reflect_trait_selection_assoc_const_origin",
        &[CT_TRAIT_SELECTION, CT_USIZE],
        CT_IMPL_MEMBER_ORIGIN,
    ),
    meta_intrinsic(
        "__meta_ident",
        GEN_CONST_USIZE,
        &[ContractTy::ByteArrayParam(0), CT_USIZE, CT_USIZE],
        CT_IDENT,
    ),
    meta_intrinsic(
        "__meta_ident_of",
        GEN_CONST_USIZE,
        &[ContractTy::ByteArrayParam(0)],
        CT_IDENT,
    ),
    meta_intrinsic("__meta_ident_eq", &[], &[CT_IDENT, CT_IDENT], CT_BOOL),
    meta_intrinsic("__meta_ident_len", &[], &[CT_IDENT], CT_USIZE),
    meta_intrinsic("__meta_ident_byte_at", &[], &[CT_IDENT, CT_USIZE], CT_U8),
    meta_intrinsic(
        "__meta_fail",
        GEN_CONST_USIZE,
        &[CT_DIAG_SITE, ContractTy::ByteArrayParam(0)],
        CT_NEVER,
    ),
    meta_intrinsic(
        "__meta_fail_range",
        GEN_CONST_USIZE,
        &[
            CT_DIAG_SITE,
            ContractTy::ByteArrayParam(0),
            CT_USIZE,
            CT_USIZE,
        ],
        CT_NEVER,
    ),
    meta_intrinsic(
        "__meta_string_literal",
        GEN_CONST_USIZE,
        &[ContractTy::ByteArrayParam(0), CT_USIZE, CT_USIZE],
        CT_CODE_EXPR,
    ),
    meta_intrinsic("__meta_empty", GEN_SEED, &[], ContractTy::CodeParam(0)),
    meta_intrinsic(
        "__meta_append",
        GEN_SEED,
        &[ContractTy::CodeParam(0), ContractTy::CodeParam(0)],
        ContractTy::CodeParam(0),
    ),
    meta_intrinsic("__meta_init", &[], &[CT_CODE_EXPR], CT_CODE_INIT),
    meta_intrinsic(
        "__meta_construct",
        &[],
        &[CT_TYPE, CT_CODE_INIT],
        CT_CODE_EXPR,
    ),
    meta_intrinsic(
        "__meta_construct_applied",
        &[],
        &[CT_TYPE, CT_CODE_TY, CT_CODE_INIT],
        CT_CODE_EXPR,
    ),
    meta_intrinsic(
        "__meta_construct_variant",
        &[],
        &[CT_VARIANT, CT_CODE_INIT],
        CT_CODE_EXPR,
    ),
    meta_intrinsic("__meta_open_recv_binding", &[], &[CT_IDENT], CT_CODE_PAT),
    meta_intrinsic("__meta_open_local_binding", &[], &[CT_IDENT], CT_CODE_PAT),
    meta_intrinsic(
        "__meta_scoped_binding_expr",
        &[],
        &[CT_CODE_PAT],
        CT_CODE_EXPR,
    ),
    meta_intrinsic(
        "__meta_close_scoped_binding",
        GEN_TYPE,
        &[CT_CODE_PAT, ContractTy::CodeParam(0)],
        ContractTy::CodeParam(0),
    ),
    meta_intrinsic(
        "__meta_open_type_pat",
        &[],
        &[CT_TYPE, CT_BIND_MODE],
        CT_CODE_PAT,
    ),
    meta_intrinsic(
        "__meta_open_applied_type_pat",
        &[],
        &[CT_TYPE, CT_CODE_TY, CT_BIND_MODE],
        CT_CODE_PAT,
    ),
    meta_intrinsic(
        "__meta_open_variant_pat",
        &[],
        &[CT_VARIANT, CT_BIND_MODE],
        CT_CODE_PAT,
    ),
    meta_intrinsic(
        "__meta_pat_scope_field",
        &[],
        &[CT_CODE_PAT, CT_FIELD],
        CT_CODE_EXPR,
    ),
    meta_intrinsic(
        "__meta_close_pat_scope",
        GEN_TYPE,
        &[CT_CODE_PAT, ContractTy::CodeParam(0)],
        ContractTy::CodeParam(0),
    ),
    meta_intrinsic(
        "__meta_code_fragment_kind",
        GEN_TYPE,
        &[ContractTy::CodeParam(0)],
        CT_CODE_FRAGMENT_KIND,
    ),
    meta_intrinsic(
        "__meta_template_of",
        GEN_TYPE,
        &[ContractTy::CodeParam(0)],
        CT_TEMPLATE_INSPECT,
    ),
    meta_intrinsic(
        "__meta_template_code_category",
        &[],
        &[CT_TEMPLATE_VIEW],
        CT_CODE_CATEGORY,
    ),
    meta_intrinsic(
        "__meta_template_site",
        &[],
        &[CT_TEMPLATE_VIEW],
        CT_SOURCE_SITE,
    ),
    meta_intrinsic(
        "__meta_template_chunk_count",
        &[],
        &[CT_TEMPLATE_VIEW],
        CT_USIZE,
    ),
    meta_intrinsic(
        "__meta_template_chunk_len",
        &[],
        &[CT_TEMPLATE_VIEW, CT_USIZE],
        CT_USIZE,
    ),
    meta_intrinsic(
        "__meta_template_chunk_byte_at",
        &[],
        &[CT_TEMPLATE_VIEW, CT_USIZE, CT_USIZE],
        CT_U8,
    ),
    meta_intrinsic(
        "__meta_template_hole_count",
        &[],
        &[CT_TEMPLATE_VIEW],
        CT_USIZE,
    ),
    meta_intrinsic(
        "__meta_template_hole",
        &[],
        &[CT_TEMPLATE_VIEW, CT_USIZE],
        CT_TEMPLATE_HOLE,
    ),
    meta_intrinsic(
        "__meta_template_hole_ordinal",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_USIZE,
    ),
    meta_intrinsic(
        "__meta_template_hole_is_spread",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_BOOL,
    ),
    meta_intrinsic(
        "__meta_template_hole_expected",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_FE_HOLE_EXPECT,
    ),
    meta_intrinsic(
        "__meta_template_hole_value_kind",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_FE_HOLE_VALUE_KIND,
    ),
    meta_intrinsic(
        "__meta_template_hole_site",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_SOURCE_SITE,
    ),
    meta_intrinsic(
        "__meta_template_hole_as_ident",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_IDENT,
    ),
    meta_intrinsic(
        "__meta_template_hole_as_field",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_FIELD,
    ),
    meta_intrinsic(
        "__meta_template_hole_as_type",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_TYPE,
    ),
    meta_intrinsic(
        "__meta_template_hole_matches_code",
        GEN_TYPE,
        &[CT_TEMPLATE_HOLE],
        CT_BOOL,
    ),
    meta_intrinsic(
        "__meta_template_hole_as_code",
        GEN_TYPE,
        &[CT_TEMPLATE_HOLE],
        ContractTy::CodeParam(0),
    ),
    meta_intrinsic(
        "__meta_template_hole_as_bool",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_BOOL,
    ),
    meta_intrinsic(
        "__meta_template_hole_fits_usize",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_BOOL,
    ),
    meta_intrinsic(
        "__meta_template_hole_as_usize",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_USIZE,
    ),
    meta_intrinsic(
        "__meta_template_hole_str_len",
        &[],
        &[CT_TEMPLATE_HOLE],
        CT_USIZE,
    ),
    meta_intrinsic(
        "__meta_template_hole_str_byte_at",
        &[],
        &[CT_TEMPLATE_HOLE, CT_USIZE],
        CT_U8,
    ),
    meta_intrinsic(
        "__meta_template_empty",
        GEN_TYPE,
        &[],
        ContractTy::TemplateParam(0),
    ),
    meta_intrinsic(
        "__meta_template_text",
        GEN_TYPE_CONST_USIZE,
        &[ContractTy::ByteArrayParam(1)],
        ContractTy::TemplateParam(0),
    ),
    meta_intrinsic(
        "__meta_template_text_range",
        GEN_TYPE_CONST_USIZE,
        &[ContractTy::ByteArrayParam(1), CT_USIZE, CT_USIZE],
        ContractTy::TemplateParam(0),
    ),
    meta_intrinsic(
        "__meta_template_asset",
        GEN_TYPE,
        &[CT_ASSET],
        ContractTy::TemplateParam(0),
    ),
    meta_intrinsic(
        "__meta_template_hole_new",
        GEN_TYPE,
        &[ContractTy::TypeParam(0)],
        ContractTy::TemplateParam(0),
    ),
    meta_intrinsic(
        "__meta_template_append",
        GEN_TYPE,
        &[ContractTy::TemplateParam(0), ContractTy::TemplateParam(0)],
        ContractTy::TemplateParam(0),
    ),
    meta_intrinsic(
        "__meta_template_data_chunk_count",
        GEN_TYPE,
        &[ContractTy::TemplateParam(0)],
        CT_USIZE,
    ),
    meta_intrinsic(
        "__meta_template_data_chunk_len",
        GEN_TYPE,
        &[ContractTy::TemplateParam(0), CT_USIZE],
        CT_USIZE,
    ),
    meta_intrinsic(
        "__meta_template_data_chunk_byte_at",
        GEN_TYPE,
        &[ContractTy::TemplateParam(0), CT_USIZE, CT_USIZE],
        CT_U8,
    ),
    meta_intrinsic(
        "__meta_template_data_hole_count",
        GEN_TYPE,
        &[ContractTy::TemplateParam(0)],
        CT_USIZE,
    ),
    meta_intrinsic(
        "__meta_template_data_hole_at",
        GEN_TYPE,
        &[ContractTy::TemplateParam(0), CT_USIZE],
        ContractTy::TypeParam(0),
    ),
    meta_intrinsic(
        "__meta_template_data_hole_site",
        GEN_TYPE,
        &[ContractTy::TemplateParam(0), CT_USIZE],
        CT_SOURCE_SITE,
    ),
    asset_intrinsic(
        "__asset_open",
        GEN_CONST_USIZE,
        &[ContractTy::ByteArrayParam(0)],
        CT_ASSET,
        EvalProfile::Assets,
    ),
    asset_intrinsic(
        "__asset_len",
        &[],
        &[CT_ASSET],
        CT_USIZE,
        EvalProfile::PureType,
    ),
    asset_intrinsic(
        "__asset_byte_at",
        &[],
        &[CT_ASSET, CT_USIZE],
        CT_U8,
        EvalProfile::PureType,
    ),
    asset_intrinsic(
        "__asset_eq_bytes",
        GEN_CONST_USIZE,
        &[CT_ASSET, CT_USIZE, CT_USIZE, ContractTy::ByteArrayParam(0)],
        CT_BOOL,
        EvalProfile::PureType,
    ),
    asset_intrinsic(
        "__asset_eq_range",
        &[],
        &[CT_ASSET, CT_USIZE, CT_USIZE, CT_ASSET, CT_USIZE, CT_USIZE],
        CT_BOOL,
        EvalProfile::PureType,
    ),
    asset_intrinsic(
        "__asset_cmp_range",
        &[],
        &[CT_ASSET, CT_USIZE, CT_USIZE, CT_ASSET, CT_USIZE, CT_USIZE],
        CT_I8,
        EvalProfile::PureType,
    ),
    asset_intrinsic(
        "__asset_find_byte",
        &[],
        &[CT_ASSET, CT_USIZE, CT_USIZE, CT_U8],
        CT_USIZE,
        EvalProfile::PureType,
    ),
    asset_intrinsic(
        "__asset_skip_ascii_ws",
        &[],
        &[CT_ASSET, CT_USIZE, CT_USIZE],
        CT_USIZE,
        EvalProfile::PureType,
    ),
    asset_intrinsic(
        "__asset_ident_from",
        &[],
        &[CT_ASSET, CT_USIZE, CT_USIZE],
        CT_IDENT,
        EvalProfile::PureType,
    ),
    asset_intrinsic(
        "__asset_string_lit_from",
        &[],
        &[CT_ASSET, CT_USIZE, CT_USIZE],
        CT_CODE_EXPR,
        EvalProfile::PureType,
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoreHookEffect {
    Trait(RegisteredItemSpec),
    TraitAssocEffect {
        trait_spec: RegisteredItemSpec,
        name: &'static str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CoreHookSpec {
    trait_spec: RegisteredItemSpec,
    method_name: &'static str,
    params: &'static [ContractTy],
    ret: ContractTy,
    effects: &'static [CoreHookEffect],
}

const CORE_HOOK_SPECS: &[CoreHookSpec] = &[
    CoreHookSpec {
        trait_spec: DERIVE_TRAIT_SPEC,
        method_name: "requires",
        params: &[CT_TYPE],
        ret: ContractTy::Code(CodeKind::Where),
        effects: &[CoreHookEffect::Trait(REFLECT_TRAIT_SPEC)],
    },
    CoreHookSpec {
        trait_spec: DERIVE_TRAIT_SPEC,
        method_name: "interface",
        params: &[CT_TYPE],
        ret: ContractTy::Code(CodeKind::Item),
        effects: &[CoreHookEffect::Trait(REFLECT_TRAIT_SPEC)],
    },
    CoreHookSpec {
        trait_spec: DERIVE_TRAIT_SPEC,
        method_name: "derive",
        params: &[CT_TYPE],
        ret: ContractTy::Code(CodeKind::Item),
        effects: &[CoreHookEffect::Trait(REFLECT_TRAIT_SPEC)],
    },
    CoreHookSpec {
        trait_spec: GENERATE_TRAIT_SPEC,
        method_name: "generate",
        params: &[],
        ret: ContractTy::Code(CodeKind::Item),
        effects: &[
            CoreHookEffect::Trait(REFLECT_TRAIT_SPEC),
            CoreHookEffect::TraitAssocEffect {
                trait_spec: GENERATE_TRAIT_SPEC,
                name: "E",
            },
        ],
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ValidatedEnumContract<'db> {
    pub enum_def: Enum<'db>,
    pub ty: TyId<'db>,
    variants: Vec<(&'static str, VariantIndex)>,
}

impl<'db> ValidatedEnumContract<'db> {
    pub(crate) fn variant_index(&self, name: &'static str) -> Option<VariantIndex> {
        self.variants
            .iter()
            .find_map(|&(variant_name, index)| (variant_name == name).then_some(index))
    }

    pub(crate) fn variant_name(&self, index: VariantIndex) -> Option<&'static str> {
        self.variants
            .iter()
            .find_map(|&(variant_name, variant_index)| {
                (variant_index == index).then_some(variant_name)
            })
    }
}

fn format_spec_path(spec: RegisteredItemSpec) -> String {
    let root = match spec.ingot {
        IngotKind::Core => "core",
        IngotKind::Std => "std",
        _ => "ingot",
    };
    let mut path = String::from(root);
    for segment in spec.module_path {
        path.push_str("::");
        path.push_str(segment);
    }
    path.push_str("::");
    path.push_str(spec.item_name);
    path
}

fn mismatch(message: impl Into<String>) -> String {
    format!("core library contract mismatch: {}", message.into())
}

pub(crate) fn code_kind_for_marker_name(name: &str) -> Option<CodeKind> {
    CODE_CATEGORY_SPECS
        .iter()
        .find_map(|spec| (spec.item.item_name == name).then_some(spec.kind))
}

pub(crate) const fn marker_name_for_code_kind(kind: CodeKind) -> &'static str {
    let mut i = 0;
    while i < CODE_CATEGORY_SPECS.len() {
        let spec = CODE_CATEGORY_SPECS[i];
        if spec.kind as u8 == kind as u8 {
            return spec.item.item_name;
        }
        i += 1;
    }
    panic!("all CodeKind variants are present in CODE_CATEGORY_SPECS")
}

pub(crate) fn resolve_canonical_marker_struct<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    kind: CodeKind,
) -> Option<Struct<'db>> {
    let root_scope = builtin_ingot_root_scope(db, scope, IngotKind::Core)?;
    let spec = CODE_CATEGORY_SPECS.iter().find(|s| s.kind == kind)?;
    match resolve_canonical_item_scope(db, root_scope, spec.item, NameDomain::TYPE)? {
        ItemKind::Struct(s) => Some(s),
        _ => None,
    }
}

pub(crate) fn resolve_canonical_struct<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    spec: RegisteredItemSpec,
) -> Option<Struct<'db>> {
    let root_scope = builtin_ingot_root_scope(db, scope, IngotKind::Core)?;
    match resolve_canonical_item_scope(db, root_scope, spec, NameDomain::TYPE)? {
        ItemKind::Struct(s) => Some(s),
        _ => None,
    }
}

fn resolve_canonical_item_scope<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    spec: RegisteredItemSpec,
    domain: NameDomain,
) -> Option<ItemKind<'db>> {
    let mut module_path = PathId::from_ident(db, IdentId::make_ingot(db));
    for segment in spec.module_path {
        module_path = module_path.push_str(db, segment);
    }
    let Ok(PathRes::Mod(module_scope)) = resolve_path(
        db,
        module_path,
        root_scope,
        PredicateListId::empty_list(db),
        false,
    ) else {
        return None;
    };
    let name = IdentId::new(db, spec.item_name.to_string());
    let bucket = resolve_ident_to_bucket(db, PathId::from_ident(db, name), module_scope);
    match bucket.pick(domain).as_ref().ok()?.kind {
        NameResKind::Scope(ScopeId::Item(item))
            if item.scope().parent(db) == Some(module_scope)
                && item.name(db).is_some_and(|n| n.data(db) == spec.item_name) =>
        {
            Some(item)
        }
        _ => None,
    }
}

fn resolve_canonical_func<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    spec: RegisteredItemSpec,
) -> Option<Func<'db>> {
    match resolve_canonical_item_scope(db, root_scope, spec, NameDomain::VALUE)? {
        ItemKind::Func(func) => Some(func),
        _ => None,
    }
}

pub(crate) fn verify_authorized_core_intrinsic<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
) -> Result<(), String> {
    let func_name = func
        .name(db)
        .to_opt()
        .ok_or_else(|| mismatch("anonymous intrinsic declaration"))?;
    let declaring_ingot = func.top_mod(db).ingot(db);
    if declaring_ingot.kind(db) != IngotKind::Core
        || !common::stdlib::is_authorized_builtin_library(
            db,
            declaring_ingot,
            common::stdlib::BuiltinLibrary::Core,
        )
    {
        return Err(mismatch(format!(
            "intrinsic `{}` is not declared in an authorized `core` ingot",
            func_name.data(db)
        )));
    }
    if authorized_builtin_ingot_in_scope(db, func.scope(), common::stdlib::BuiltinLibrary::Core)
        != Some(declaring_ingot)
    {
        return Err(mismatch(format!(
            "intrinsic `{}` declaring ingot does not match the authorized `core` ingot in scope",
            func_name.data(db)
        )));
    }
    let root_scope = func.scope().ingot_view(db).root_mod_at(db).scope();
    validate_core_reflect_meta_contract(db, root_scope)?;
    let Some(spec) = CORE_INTRINSIC_SPECS
        .iter()
        .find(|spec| spec.item.item_name == func_name.data(db).as_str())
    else {
        return Err(mismatch(format!(
            "intrinsic `{}` is not registered in the core contract",
            func_name.data(db)
        )));
    };
    if resolve_canonical_func(db, root_scope, spec.item) != Some(func) {
        return Err(mismatch(format!(
            "intrinsic `{}` does not match canonical declaration `{}`",
            func_name.data(db),
            format_spec_path(spec.item)
        )));
    }
    Ok(())
}

fn resolve_canonical_trait<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    spec: RegisteredItemSpec,
) -> Option<Trait<'db>> {
    match resolve_canonical_item_scope(db, root_scope, spec, NameDomain::TYPE)? {
        ItemKind::Trait(trait_def) => Some(trait_def),
        _ => None,
    }
}

fn resolve_canonical_const<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    spec: RegisteredItemSpec,
) -> Option<Const<'db>> {
    match resolve_canonical_item_scope(db, root_scope, spec, NameDomain::VALUE)? {
        ItemKind::Const(const_def) => Some(const_def),
        _ => None,
    }
}

fn eval_canonical_const_usize<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    spec: RegisteredItemSpec,
) -> Result<usize, String> {
    let path = format_spec_path(spec);
    let const_def = resolve_canonical_const(db, root_scope, spec)
        .ok_or_else(|| mismatch(format!("missing const `{path}`")))?;
    let body = const_def
        .body(db)
        .to_opt()
        .ok_or_else(|| mismatch(format!("const `{path}` has no body")))?;
    let const_ty = ConstTyId::from_body(db, body, Some(const_def.ty(db)), Some(const_def));
    let evaluated = const_ty.evaluate(db, Some(TyId::usize(db)));
    evaluated
        .integer_value(db)
        .and_then(|n| n.to_usize())
        .ok_or_else(|| mismatch(format!("const `{path}` is not a non-negative `usize`")))
}

pub(crate) fn resolve_and_validate_enum<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    spec: &CoreEnumSpec,
) -> Result<ValidatedEnumContract<'db>, String> {
    let path = format_spec_path(spec.item);
    let root_scope = builtin_ingot_root_scope(db, scope, IngotKind::Core)
        .ok_or_else(|| mismatch("missing canonical core ingot"))?;
    let Some(ItemKind::Enum(enum_def)) =
        resolve_canonical_item_scope(db, root_scope, spec.item, NameDomain::TYPE)
    else {
        return Err(mismatch(format!("missing enum `{path}`")));
    };
    let adt_def = AdtRef::Enum(enum_def).as_adt(db);
    let ty = TyId::adt(db, adt_def);
    let mut variants = Vec::with_capacity(spec.variants.len());
    for (idx, view) in enum_def.variants(db).enumerate() {
        let Some(name_id) = view.name(db) else {
            return Err(mismatch(format!(
                "`{path}` has an unnamed variant at index {idx}"
            )));
        };
        let name = name_id.data(db).as_str();
        let Some(variant_spec) = spec.variants.iter().find(|v| v.name == name) else {
            return Err(mismatch(format!(
                "`{path}` has unexpected variant `{name}`"
            )));
        };
        if variants.iter().any(|&(seen, _)| seen == variant_spec.name) {
            return Err(mismatch(format!("`{path}` has duplicate variant `{name}`")));
        }
        validate_variant_payload(
            db,
            root_scope,
            &path,
            adt_def,
            idx,
            view.kind(db),
            variant_spec,
        )?;
        variants.push((variant_spec.name, VariantIndex(idx as u16)));
    }
    for variant_spec in spec.variants {
        if !variants.iter().any(|&(seen, _)| seen == variant_spec.name) {
            return Err(mismatch(format!(
                "`{path}` is missing variant `{}`",
                variant_spec.name
            )));
        }
    }
    Ok(ValidatedEnumContract {
        enum_def,
        ty,
        variants,
    })
}

fn validate_variant_payload<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    enum_path: &str,
    adt_def: AdtDef<'db>,
    idx: usize,
    kind: VariantKind<'db>,
    spec: &CoreVariantSpec,
) -> Result<(), String> {
    let field_tys: Vec<TyId<'db>> = adt_def
        .fields(db)
        .get(idx)
        .map(|list| list.iter_types(db).map(|b| *b.skip_binder()).collect())
        .unwrap_or_default();
    match (spec.payload, kind) {
        (CoreVariantPayload::Unit, VariantKind::Unit) if field_tys.is_empty() => Ok(()),
        (CoreVariantPayload::Unit, _) => Err(mismatch(format!(
            "`{enum_path}::{}` payload mismatch: expected unit variant",
            spec.name
        ))),
        (CoreVariantPayload::Type, VariantKind::Tuple(_)) if field_tys.len() == 1 => {
            if field_tys[0] == TyId::type_ty(db) {
                Ok(())
            } else {
                Err(mismatch(format!(
                    "`{enum_path}::{}` payload mismatch: expected `Type`",
                    spec.name
                )))
            }
        }
        (CoreVariantPayload::Item(expected_spec), VariantKind::Tuple(_))
            if field_tys.len() == 1 =>
        {
            let expected_ty = resolve_registered_item_ty(db, root_scope, expected_spec)
                .ok_or_else(|| {
                    mismatch(format!(
                        "missing type `{}`",
                        format_spec_path(expected_spec)
                    ))
                })?;
            if field_tys[0] == expected_ty {
                Ok(())
            } else {
                Err(mismatch(format!(
                    "`{enum_path}::{}` payload mismatch: expected `{}`",
                    spec.name,
                    format_spec_path(expected_spec)
                )))
            }
        }
        (CoreVariantPayload::Type, _) => Err(mismatch(format!(
            "`{enum_path}::{}` payload mismatch: expected single `Type` tuple payload",
            spec.name
        ))),
        (CoreVariantPayload::Item(expected_spec), _) => Err(mismatch(format!(
            "`{enum_path}::{}` payload mismatch: expected single `{}` tuple payload",
            spec.name,
            format_spec_path(expected_spec)
        ))),
    }
}

pub(crate) fn decode_core_enum_variant_name<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    spec: &CoreEnumSpec,
    ty: TyId<'db>,
    variant: VariantIndex,
    field_count: usize,
) -> Result<&'static str, String> {
    let contract = resolve_and_validate_enum(db, scope, spec)?;
    let path = format_spec_path(spec.item);
    let Some(actual_enum) = ty.as_enum(db) else {
        return Err(mismatch(format!("expected canonical `{path}` enum value")));
    };
    if actual_enum != contract.enum_def {
        return Err(mismatch(format!(
            "expected canonical `{path}`, found a different enum definition"
        )));
    }
    let Some(variant_name) = contract.variant_name(variant) else {
        return Err(mismatch(format!(
            "`{path}` variant index {} is out of contract bounds",
            variant.0
        )));
    };
    let expected_fields = match spec
        .variants
        .iter()
        .find(|v| v.name == variant_name)
        .expect("validated variant name")
        .payload
    {
        CoreVariantPayload::Unit => 0,
        CoreVariantPayload::Type | CoreVariantPayload::Item(_) => 1,
    };
    if field_count != expected_fields {
        return Err(mismatch(format!(
            "`{path}::{variant_name}` payload arity mismatch: expected {expected_fields}, found {field_count}"
        )));
    }
    Ok(variant_name)
}

pub(crate) fn validate_core_reflect_meta_contract<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
) -> Result<(), String> {
    let root_scope = builtin_ingot_root_scope(db, scope, IngotKind::Core)
        .ok_or_else(|| mismatch("missing canonical core ingot"))?;
    validate_core_reflect_meta_contract_cached(db, root_scope.top_mod(db)).clone()
}

#[salsa::tracked]
fn validate_core_reflect_meta_contract_cached<'db>(
    db: &'db dyn HirAnalysisDb,
    core_root: TopLevelMod<'db>,
) -> Result<(), String> {
    let root_scope = core_root.scope();

    for &spec in REQUIRED_CORE_TRAIT_SPECS {
        if resolve_canonical_trait(db, root_scope, spec).is_none() {
            return Err(mismatch(format!(
                "missing trait `{}`",
                format_spec_path(spec)
            )));
        }
    }
    for &spec in REQUIRED_CORE_TYPE_SPECS {
        if resolve_registered_item_ty(db, root_scope, spec).is_none() {
            return Err(mismatch(format!(
                "missing type `{}`",
                format_spec_path(spec)
            )));
        }
    }
    let max_name_len = eval_canonical_const_usize(db, root_scope, MAX_NAME_LEN_SPEC)?;
    let max_fields = eval_canonical_const_usize(db, root_scope, MAX_FIELDS_SPEC)?;
    let max_variants = eval_canonical_const_usize(db, root_scope, MAX_VARIANTS_SPEC)?;
    for &spec in REQUIRED_CORE_CONST_SPECS {
        if resolve_canonical_const(db, root_scope, spec).is_none() {
            return Err(mismatch(format!(
                "missing const `{}`",
                format_spec_path(spec)
            )));
        }
    }
    validate_code_category_markers(db, root_scope)?;
    for enum_spec in CORE_ENUM_SPECS {
        resolve_and_validate_enum(db, root_scope, enum_spec)?;
    }
    for desc in CORE_DESCRIPTOR_SPECS {
        validate_descriptor_struct(db, root_scope, desc, max_name_len, max_fields, max_variants)?;
    }
    validate_capability_traits(db, root_scope)?;
    for intrinsic in CORE_INTRINSIC_SPECS {
        validate_core_intrinsic(db, root_scope, intrinsic)?;
    }
    for hook in CORE_HOOK_SPECS {
        validate_core_hook(db, root_scope, hook)?;
    }
    Ok(())
}

fn validate_code_category_markers<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
) -> Result<(), String> {
    let mut seen = FxHashSet::default();
    for category in CODE_CATEGORY_SPECS {
        let path = format_spec_path(category.item);
        let Some(ItemKind::Struct(marker_struct)) =
            resolve_canonical_item_scope(db, root_scope, category.item, NameDomain::TYPE)
        else {
            return Err(mismatch(format!(
                "code category marker `{path}` must be a nominal struct declaration"
            )));
        };
        if !collect_generic_params(db, marker_struct.into())
            .params(db)
            .is_empty()
        {
            return Err(mismatch(format!(
                "code category marker `{path}` must not declare generic parameters"
            )));
        }
        if FieldParent::Struct(marker_struct)
            .fields(db)
            .next()
            .is_some()
        {
            return Err(mismatch(format!(
                "code category marker `{path}` must not declare fields"
            )));
        }
        if !seen.insert(marker_struct) {
            return Err(mismatch(format!(
                "code category marker `{path}` must be distinct from other markers"
            )));
        }
    }
    Ok(())
}

fn validate_descriptor_struct<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    spec: &CoreDescriptorSpec,
    max_name_len: usize,
    max_fields: usize,
    max_variants: usize,
) -> Result<(), String> {
    let path = format_spec_path(spec.item);
    let Some(ItemKind::Struct(desc_struct)) =
        resolve_canonical_item_scope(db, root_scope, spec.item, NameDomain::TYPE)
    else {
        return Err(mismatch(format!(
            "descriptor `{path}` must be a nominal struct"
        )));
    };
    if !collect_generic_params(db, desc_struct.into())
        .params(db)
        .is_empty()
    {
        return Err(mismatch(format!(
            "descriptor `{path}` must not declare generic parameters"
        )));
    }
    let adt_def = AdtRef::Struct(desc_struct).as_adt(db);
    let Some(field_list) = adt_def.fields(db).first() else {
        return Err(mismatch(format!("descriptor `{path}` has no field layout")));
    };
    let field_tys: Vec<TyId<'db>> = field_list
        .iter_types(db)
        .map(|b| *b.skip_binder())
        .collect();
    let field_views: Vec<_> = FieldParent::Struct(desc_struct).fields(db).collect();
    if field_views.len() != spec.fields.len() || field_tys.len() != spec.fields.len() {
        return Err(mismatch(format!(
            "descriptor `{path}` field count mismatch: expected {}, found {}",
            spec.fields.len(),
            field_views.len()
        )));
    }
    for (idx, ((field_spec, view), &actual_ty)) in spec
        .fields
        .iter()
        .zip(field_views.iter())
        .zip(field_tys.iter())
        .enumerate()
    {
        let actual_name = view
            .name(db)
            .map(|n| n.data(db).as_str())
            .ok_or_else(|| mismatch(format!("descriptor `{path}` field {idx} has no name")))?;
        if actual_name != field_spec.name {
            return Err(mismatch(format!(
                "descriptor `{path}` field {idx} name mismatch: expected `{}`, found `{actual_name}`",
                field_spec.name
            )));
        }
        let matches = match field_spec.ty {
            DescriptorFieldTy::NameString => {
                fixed_string_capacity_bytes(db, actual_ty) == Some(max_name_len)
            }
            DescriptorFieldTy::Usize => actual_ty == TyId::usize(db),
            DescriptorFieldTy::Bool => actual_ty == TyId::bool(db),
            DescriptorFieldTy::Item(item_spec) => {
                resolve_registered_item_ty(db, root_scope, item_spec) == Some(actual_ty)
            }
            DescriptorFieldTy::FieldDescArray => {
                let expected_elem = resolve_registered_item_ty(db, root_scope, FIELD_DESC_SPEC);
                let (_, args) = actual_ty.decompose_ty_app(db);
                actual_ty.is_array(db)
                    && actual_ty.array_len(db) == Some(max_fields)
                    && args.first().copied() == expected_elem
            }
            DescriptorFieldTy::VariantDescArray => {
                let expected_elem = resolve_registered_item_ty(db, root_scope, VARIANT_DESC_SPEC);
                let (_, args) = actual_ty.decompose_ty_app(db);
                actual_ty.is_array(db)
                    && actual_ty.array_len(db) == Some(max_variants)
                    && args.first().copied() == expected_elem
            }
        };
        if !matches {
            return Err(mismatch(format!(
                "descriptor `{path}.{}` type mismatch",
                field_spec.name
            )));
        }
    }
    Ok(())
}

fn validate_capability_traits<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
) -> Result<(), String> {
    let seal =
        resolve_canonical_trait(db, root_scope, CTFE_CAPABILITY_SEAL_SPEC).ok_or_else(|| {
            mismatch(format!(
                "missing trait `{}`",
                format_spec_path(CTFE_CAPABILITY_SEAL_SPEC)
            ))
        })?;
    for trait_spec in [REFLECT_TRAIT_SPEC, ASSETS_TRAIT_SPEC] {
        let path = format_spec_path(trait_spec);
        let trait_def = resolve_canonical_trait(db, root_scope, trait_spec)
            .ok_or_else(|| mismatch(format!("missing trait `{path}`")))?;
        if !trait_def
            .super_trait_bounds(db)
            .any(|bound| bound.def(db) == seal)
        {
            return Err(mismatch(format!(
                "capability trait `{path}` must require `{}`",
                format_spec_path(CTFE_CAPABILITY_SEAL_SPEC)
            )));
        }
    }
    let assets_trait = resolve_canonical_trait(db, root_scope, ASSETS_TRAIT_SPEC)
        .ok_or_else(|| mismatch("missing trait `core::asset::Assets`"))?;
    let open = assets_trait
        .methods(db)
        .find(|m| m.name(db).to_opt().is_some_and(|n| n.data(db) == "open"))
        .ok_or_else(|| mismatch("missing method `core::asset::Assets::open`"))?;
    if open.has_effects(db) {
        return Err(mismatch(
            "method `core::asset::Assets::open` must not declare effects",
        ));
    }
    let declared_generics = GenericParamOwner::Func(open).params_list(db);
    if !declared_generics.kind_params(db).is_empty() || declared_generics.data(db).len() != 1 {
        return Err(mismatch(format!(
            "method `core::asset::Assets::open` generic parameter count mismatch: expected 1, found {}",
            declared_generics.data(db).len() + declared_generics.kind_params(db).len()
        )));
    }
    let method_generics: Vec<TyId<'db>> = collect_generic_params(db, open.into())
        .params(db)
        .iter()
        .copied()
        .filter(|p| match p.data(db) {
            TyData::TyParam(tp) => tp.is_normal() && tp.owner == open.scope(),
            TyData::ConstTy(ct) => {
                matches!(ct.data(db), ConstTyData::TyParam(tp, _) if tp.is_normal() && tp.owner == open.scope())
            }
            _ => false,
        })
        .collect();
    if method_generics.len() != 1 {
        return Err(mismatch(format!(
            "method `core::asset::Assets::open` generic parameter count mismatch: expected 1, found {}",
            method_generics.len()
        )));
    }
    let n_param = method_generics[0];
    let is_const_usize = matches!(
        n_param.data(db),
        TyData::ConstTy(ct)
            if matches!(ct.data(db), ConstTyData::TyParam(_, ty) if *ty == TyId::usize(db))
    );
    if !is_const_usize {
        return Err(mismatch(
            "method `core::asset::Assets::open` must declare `const N: usize`",
        ));
    }
    let method_bounds =
        collect_func_decl_constraints(db, CallableDef::Func(open), false).instantiate_identity();
    if !method_bounds.list(db).is_empty() {
        return Err(mismatch(
            "method `core::asset::Assets::open` must not declare extra generic bounds",
        ));
    }
    let arg_tys = open.arg_tys(db);
    if arg_tys.len() != 2 {
        return Err(mismatch(format!(
            "method `core::asset::Assets::open` parameter count mismatch: expected 2, found {}",
            arg_tys.len()
        )));
    }
    if !open.is_method(db) || *arg_tys[0].skip_binder() != assets_trait.self_param(db) {
        return Err(mismatch(
            "method `core::asset::Assets::open` receiver parameter must be `self`",
        ));
    }
    let expected_arr = TyId::app(db, TyId::array(db, TyId::u8(db)), n_param);
    if *arg_tys[1].skip_binder() != expected_arr {
        return Err(mismatch(
            "method `core::asset::Assets::open` path parameter must be `[u8; N]`",
        ));
    }
    let expected_ret = resolve_registered_item_ty(db, root_scope, ASSET_SPEC)
        .ok_or_else(|| mismatch("missing type `core::asset::Asset`"))?;
    if open.return_ty(db) != expected_ret {
        return Err(mismatch(
            "method `core::asset::Assets::open` must return `core::asset::Asset`",
        ));
    }
    Ok(())
}

fn validate_contract_ty<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    expected: ContractTy,
    actual: TyId<'db>,
    generics: &[TyId<'db>],
) -> Result<(), String> {
    let expected_ty = match expected {
        ContractTy::Bool => TyId::bool(db),
        ContractTy::U8 => TyId::u8(db),
        ContractTy::I8 => TyId::new(db, TyData::TyBase(TyBase::Prim(PrimTy::I8))),
        ContractTy::U256 => TyId::u256(db),
        ContractTy::Usize => TyId::usize(db),
        ContractTy::Never => TyId::never(db),
        ContractTy::Type => TyId::type_ty(db),
        ContractTy::Item(spec) => resolve_registered_item_ty(db, root_scope, spec)
            .ok_or_else(|| mismatch(format!("missing type `{}`", format_spec_path(spec))))?,
        ContractTy::Code(kind) => {
            let code_base = resolve_registered_item_ty(db, root_scope, CODE_SPEC)
                .ok_or_else(|| mismatch("missing type `core::meta::Code`"))?;
            let marker_spec = CODE_CATEGORY_SPECS
                .iter()
                .find(|s| s.kind == kind)
                .expect("CodeKind in CODE_CATEGORY_SPECS")
                .item;
            let marker_ty =
                resolve_registered_item_ty(db, root_scope, marker_spec).ok_or_else(|| {
                    mismatch(format!(
                        "missing code category marker `{}`",
                        format_spec_path(marker_spec)
                    ))
                })?;
            TyId::app(db, code_base, marker_ty)
        }
        ContractTy::CodeParam(idx) => {
            let code_base = resolve_registered_item_ty(db, root_scope, CODE_SPEC)
                .ok_or_else(|| mismatch("missing type `core::meta::Code`"))?;
            let param = *generics
                .get(idx)
                .ok_or_else(|| mismatch("missing expected generic parameter"))?;
            TyId::app(db, code_base, param)
        }
        ContractTy::TypeParam(idx) => *generics
            .get(idx)
            .ok_or_else(|| mismatch("missing expected generic parameter"))?,
        ContractTy::TemplateParam(idx) => {
            let tmpl_base = resolve_registered_item_ty(db, root_scope, TEMPLATE_SPEC)
                .ok_or_else(|| mismatch("missing type `core::meta::Template`"))?;
            let param = *generics
                .get(idx)
                .ok_or_else(|| mismatch("missing expected generic parameter"))?;
            TyId::app(db, tmpl_base, param)
        }
        ContractTy::ByteArrayParam(idx) => {
            let param = *generics
                .get(idx)
                .ok_or_else(|| mismatch("missing expected const generic parameter"))?;
            TyId::app(db, TyId::array(db, TyId::u8(db)), param)
        }
    };
    if actual != expected_ty {
        return Err(format!(
            "expected `{}`, found `{}`",
            expected_ty.pretty_print(db),
            actual.pretty_print(db)
        ));
    }
    Ok(())
}

fn validate_core_intrinsic<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    spec: &CoreIntrinsicSpec,
) -> Result<(), String> {
    let path = format_spec_path(spec.item);
    let Some(ItemKind::Func(func)) =
        resolve_canonical_item_scope(db, root_scope, spec.item, NameDomain::VALUE)
    else {
        return Err(mismatch(format!("missing intrinsic `{path}`")));
    };
    if !func.is_extern(db) || func.body(db).is_some() {
        return Err(mismatch(format!(
            "intrinsic `{path}` must be bodyless `extern`"
        )));
    }
    if !func.is_const(db) {
        return Err(mismatch(format!("intrinsic `{path}` must be `const fn`")));
    }
    if func.has_effects(db) {
        return Err(mismatch(format!(
            "intrinsic `{path}` must not declare effects"
        )));
    }

    let generic_params: Vec<TyId<'db>> = collect_generic_params(db, func.into())
        .params(db)
        .iter()
        .copied()
        .filter(|p| match p.data(db) {
            TyData::TyParam(tp) => tp.is_normal(),
            TyData::ConstTy(ct) => {
                matches!(ct.data(db), ConstTyData::TyParam(tp, _) if tp.is_normal())
            }
            _ => false,
        })
        .collect();
    if generic_params.len() != spec.generics.len() {
        return Err(mismatch(format!(
            "intrinsic `{path}` generic parameter count mismatch: expected {}, found {}",
            spec.generics.len(),
            generic_params.len()
        )));
    }
    let bounds =
        collect_func_decl_constraints(db, CallableDef::Func(func), false).instantiate_identity();
    let mut expected_bounds: Vec<(TyId<'db>, Trait<'db>)> = Vec::new();
    for (idx, (&gen_spec, &param_ty)) in spec.generics.iter().zip(generic_params.iter()).enumerate()
    {
        match gen_spec {
            ContractGenericParam::ConstUsize => {
                let is_const_usize = matches!(
                    param_ty.data(db),
                    TyData::ConstTy(ct)
                        if matches!(ct.data(db), ConstTyData::TyParam(_, ty) if *ty == TyId::usize(db))
                );
                if !is_const_usize {
                    return Err(mismatch(format!(
                        "intrinsic `{path}` generic parameter {idx} must be `const usize`"
                    )));
                }
            }
            ContractGenericParam::Type => {
                if !matches!(param_ty.kind(db), Kind::Star) {
                    return Err(mismatch(format!(
                        "intrinsic `{path}` generic parameter {idx} must be a star-kind type parameter"
                    )));
                }
            }
            ContractGenericParam::TypeBounded(trait_spec) => {
                if !matches!(param_ty.kind(db), Kind::Star) {
                    return Err(mismatch(format!(
                        "intrinsic `{path}` generic parameter {idx} must be a star-kind type parameter"
                    )));
                }
                let expected_trait = resolve_canonical_trait(db, root_scope, trait_spec)
                    .ok_or_else(|| {
                        mismatch(format!("missing trait `{}`", format_spec_path(trait_spec)))
                    })?;
                let bounded = bounds
                    .list(db)
                    .iter()
                    .any(|b| b.def(db) == expected_trait && b.self_ty(db) == param_ty);
                if !bounded {
                    return Err(mismatch(format!(
                        "intrinsic `{path}` generic parameter {idx} must be bounded by `{}`",
                        format_spec_path(trait_spec)
                    )));
                }
                expected_bounds.push((param_ty, expected_trait));
            }
        }
    }
    for &pred in bounds.list(db) {
        if !expected_bounds
            .iter()
            .any(|&(p, t)| pred.def(db) == t && pred.self_ty(db) == p)
        {
            return Err(mismatch(format!(
                "intrinsic `{path}` has unexpected generic bound `{}`",
                pred.pretty_print(db, true)
            )));
        }
    }

    let arg_tys = func.arg_tys(db);
    if arg_tys.len() != spec.params.len() {
        return Err(mismatch(format!(
            "intrinsic `{path}` parameter count mismatch: expected {}, found {}",
            spec.params.len(),
            arg_tys.len()
        )));
    }
    for (idx, (&expected_param, actual_param)) in spec.params.iter().zip(arg_tys.iter()).enumerate()
    {
        validate_contract_ty(
            db,
            root_scope,
            expected_param,
            *actual_param.skip_binder(),
            &generic_params,
        )
        .map_err(|detail| mismatch(format!("intrinsic `{path}` parameter {idx}: {detail}")))?;
    }
    validate_contract_ty(
        db,
        root_scope,
        spec.ret,
        func.return_ty(db),
        &generic_params,
    )
    .map_err(|detail| mismatch(format!("intrinsic `{path}` return type: {detail}")))?;

    let actual_admission = EvalProfile::PureType.admit_func(db, func, None);
    let expected_admission = match spec.admit_profile {
        EvalProfile::PureType => CalleeAdmission::Executable,
        required => CalleeAdmission::CapabilityDenied { required },
    };
    if actual_admission != expected_admission {
        return Err(mismatch(format!(
            "intrinsic `{path}` admission policy mismatch: expected {expected_admission:?}, found {actual_admission:?}"
        )));
    }
    Ok(())
}

fn validate_core_hook<'db>(
    db: &'db dyn HirAnalysisDb,
    root_scope: ScopeId<'db>,
    spec: &CoreHookSpec,
) -> Result<(), String> {
    let trait_path = format_spec_path(spec.trait_spec);
    let trait_def: Trait<'db> = resolve_canonical_trait(db, root_scope, spec.trait_spec)
        .ok_or_else(|| mismatch(format!("missing trait `{trait_path}`")))?;
    let method = trait_def
        .methods(db)
        .find(|m| {
            m.name(db)
                .to_opt()
                .is_some_and(|n| n.data(db) == spec.method_name)
        })
        .ok_or_else(|| mismatch(format!("missing hook `{trait_path}::{}`", spec.method_name)))?;
    let declared_generics = GenericParamOwner::Func(method).params_list(db);
    if declared_generics.has_declared_params(db) {
        return Err(mismatch(format!(
            "hook `{trait_path}::{}` must not declare method-level generic parameters (found {})",
            spec.method_name,
            declared_generics.data(db).len() + declared_generics.kind_params(db).len()
        )));
    }
    let method_bounds =
        collect_func_decl_constraints(db, CallableDef::Func(method), false).instantiate_identity();
    if !method_bounds.list(db).is_empty() {
        return Err(mismatch(format!(
            "hook `{trait_path}::{}` must not declare extra generic bounds",
            spec.method_name
        )));
    }
    let arg_tys = method.arg_tys(db);
    if arg_tys.len() != spec.params.len() {
        return Err(mismatch(format!(
            "hook `{trait_path}::{}` parameter count mismatch: expected {}, found {}",
            spec.method_name,
            spec.params.len(),
            arg_tys.len()
        )));
    }
    for (idx, (&expected_param, actual_param)) in spec.params.iter().zip(arg_tys.iter()).enumerate()
    {
        validate_contract_ty(
            db,
            root_scope,
            expected_param,
            *actual_param.skip_binder(),
            &[],
        )
        .map_err(|detail| {
            mismatch(format!(
                "hook `{trait_path}::{}` parameter {idx}: {detail}",
                spec.method_name
            ))
        })?;
    }
    validate_contract_ty(db, root_scope, spec.ret, method.return_ty(db), &[]).map_err(
        |detail| {
            mismatch(format!(
                "hook `{trait_path}::{}` return type: {detail}",
                spec.method_name
            ))
        },
    )?;

    let actual_effects = method.effects(db).data(db);
    if actual_effects.len() != spec.effects.len() {
        return Err(mismatch(format!(
            "hook `{trait_path}::{}` effect count mismatch: expected {}, found {}",
            spec.method_name,
            spec.effects.len(),
            actual_effects.len()
        )));
    }
    for (idx, (expected_eff, actual_eff)) in
        spec.effects.iter().zip(actual_effects.iter()).enumerate()
    {
        let Some(key_ty) = actual_eff.key_ty.to_opt() else {
            return Err(mismatch(format!(
                "hook `{trait_path}::{}` effect {idx} is missing a key type",
                spec.method_name
            )));
        };
        let resolved =
            resolve_effect_key(db, key_ty, method.scope(), PredicateListId::empty_list(db));
        match (*expected_eff, resolved) {
            (CoreHookEffect::Trait(expected_trait_spec), ResolvedEffectKey::Trait(inst)) => {
                let expected_trait = resolve_canonical_trait(db, root_scope, expected_trait_spec)
                    .ok_or_else(|| {
                    mismatch(format!(
                        "missing capability trait `{}`",
                        format_spec_path(expected_trait_spec)
                    ))
                })?;
                if inst.def != expected_trait {
                    return Err(mismatch(format!(
                        "hook `{trait_path}::{}` effect {idx} must be `{}`",
                        spec.method_name,
                        format_spec_path(expected_trait_spec)
                    )));
                }
            }
            (
                CoreHookEffect::TraitAssocEffect {
                    trait_spec: expected_trait_spec,
                    name,
                },
                ResolvedEffectKey::Row(row_key),
            ) => {
                let expected_trait = resolve_canonical_trait(db, root_scope, expected_trait_spec)
                    .ok_or_else(|| {
                    mismatch(format!(
                        "missing trait `{}`",
                        format_spec_path(expected_trait_spec)
                    ))
                })?;
                if row_key.inst.def(db) != expected_trait
                    || row_key.name(db).map(|n| n.data(db).as_str()) != Some(name)
                {
                    return Err(mismatch(format!(
                        "hook `{trait_path}::{}` effect {idx} must be associated effect `{}::{name}`",
                        spec.method_name,
                        format_spec_path(expected_trait_spec)
                    )));
                }
            }
            (CoreHookEffect::Trait(expected_trait_spec), _) => {
                return Err(mismatch(format!(
                    "hook `{trait_path}::{}` effect {idx} must be `{}`",
                    spec.method_name,
                    format_spec_path(expected_trait_spec)
                )));
            }
            (
                CoreHookEffect::TraitAssocEffect {
                    trait_spec: expected_trait_spec,
                    name,
                },
                _,
            ) => {
                return Err(mismatch(format!(
                    "hook `{trait_path}::{}` effect {idx} must be associated effect `{}::{name}`",
                    spec.method_name,
                    format_spec_path(expected_trait_spec)
                )));
            }
        }
    }
    Ok(())
}
