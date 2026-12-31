use common::{
    compilation::Target,
    stdlib::{BuiltinLibrary, is_authorized_builtin_library},
};

use crate::{
    analysis::{HirAnalysisDb, ty::ty_def::TyId},
    hir_def::{
        Attr, Func, GenericParamOwner, ItemKind, NormalAttr, TARGET_OP_ATTR, Visibility,
        WhereClauseOwner,
    },
    span::{DynLazySpan, HirOrigin},
};

/// Shapes expressible at the raw operation boundary. A pointer to bytes
/// remains distinct from a word even on a target with word-sized addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operand {
    Word,
    StorageSlot,
    Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Output {
    Word,
    Unit,
    Never,
}

impl Operand {
    fn ty(self, db: &dyn HirAnalysisDb) -> TyId<'_> {
        match self {
            Self::Word | Self::StorageSlot => TyId::u256(db),
            Self::Bytes => TyId::ptr_to(db, TyId::u8(db)),
        }
    }
}

impl Output {
    fn ty(self, db: &dyn HirAnalysisDb) -> TyId<'_> {
        match self {
            Self::Word => TyId::u256(db),
            Self::Unit => TyId::unit(db),
            Self::Never => TyId::never(db),
        }
    }
}

// Each operation has one shipped Fe declaration. The build reads those
// declarations once. Lowering must handle every variant, and replacement
// sources must still match the shipped operation, regardless of spelling.
macro_rules! operation_signatures {
    ($($variant:ident [$($input:ident),*] ($id:literal, $name:literal, $label:literal, $expected:literal, $marker:expr, $behavior:ident, $target:expr, $vis:ident,
        $is_const:literal, $is_unsafe:literal, $output:ident);)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
        pub enum TargetOperation {
            $($variant,)*
        }

        impl TargetOperation {
            fn from_id(id: &str) -> Option<Self> {
                match id {
                    $($id => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }

            fn signature(self) -> Signature {
                match self {
                    $(Self::$variant => Signature {
                        marker: $marker,
                        behavior: Behavior::$behavior,
                        required_target: $target,
                        visibility: Visibility::$vis,
                        is_const: $is_const,
                        is_unsafe: $is_unsafe,
                        inputs: &[$(Operand::$input),*],
                        output: Output::$output,
                        expected: $expected,
                        invalid: concat!("invalid signature for ", $label),
                        unavailable: concat!($label, " is unavailable for this compilation target"),
                    },)*
                }
            }
        }
    };
}

// The same parameter list constructs the operation, visits its operands
// and checks their classes. Named fields preserve the distinction between
// equal-typed operands when lowering to a backend.
macro_rules! target_operations {
    (
        instructions { $($inst:ident($($arg:ident: $kind:ident),*) $info:tt;)* }
        exits { $($exit:ident($($param:ident: $ty:ident),*) $spec:tt;)* }
    ) => {
        operation_signatures! {
            $($inst [$($kind),*] $info;)*
            $($exit [$($ty),*] $spec;)*
        }

        #[derive(Clone, Debug, PartialEq, Eq, Hash, salsa::SalsaValue)]
        pub enum TargetInstruction<T> {
            $($inst { $($arg: T,)* },)*
        }

        pub enum TargetExit<T> {
            $($exit { $($param: T,)* },)*
        }

        pub enum BoundOperation<T> {
            Instruction(TargetInstruction<T>),
            Exit(TargetExit<T>),
        }

        impl TargetOperation {
            pub fn bind<T: Copy>(self, values: &[T]) -> Option<BoundOperation<T>> {
                Some(match self {
                    $(Self::$inst => {
                        let &[$($arg),*] = values else { return None };
                        BoundOperation::Instruction(TargetInstruction::$inst { $($arg,)* })
                    },)*
                    $(Self::$exit => {
                        let &[$($param),*] = values else { return None };
                        BoundOperation::Exit(TargetExit::$exit { $($param,)* })
                    },)*
                })
            }
        }

        impl<T> TargetInstruction<T> {
            pub fn operation(&self) -> TargetOperation {
                match self {
                    $(Self::$inst { .. } => TargetOperation::$inst,)*
                }
            }

            pub fn try_map<U, E>(&self, mut map: impl FnMut(&T) -> Result<U, E>) -> Result<TargetInstruction<U>, E> {
                Ok(match self {
                    $(Self::$inst { $($arg,)* } => TargetInstruction::$inst { $($arg: map($arg)?,)* },)*
                })
            }

            pub fn values(&self) -> Vec<&T> {
                match self {
                    $(Self::$inst { $($arg,)* } => vec![$($arg),*],)*
                }
            }

            pub fn values_mut(&mut self) -> Vec<&mut T> {
                match self {
                    $(Self::$inst { $($arg,)* } => vec![$($arg),*],)*
                }
            }
        }
    };
}

include!(concat!(env!("OUT_DIR"), "/target_operations.rs"));

enum Behavior {
    Direct,
    WriteMemory,
    ReenterRead,
    ReenterWrite,
    Commit,
    Abort,
}

struct Signature {
    marker: Option<&'static str>,
    behavior: Behavior,
    required_target: Option<Target>,
    visibility: Visibility,
    is_const: bool,
    is_unsafe: bool,
    inputs: &'static [Operand],
    output: Output,
    expected: &'static str,
    invalid: &'static str,
    unavailable: &'static str,
}

impl TargetOperation {
    pub fn is_available(self, target: Target) -> bool {
        self.signature()
            .required_target
            .is_none_or(|required| required == target)
    }

    pub(super) fn state_access(self) -> Option<super::corelib::MemoryAccessKind> {
        use super::corelib::MemoryAccessKind;
        match self.signature().behavior {
            Behavior::ReenterRead => Some(MemoryAccessKind::Read),
            Behavior::ReenterWrite => Some(MemoryAccessKind::Write),
            Behavior::Direct | Behavior::WriteMemory | Behavior::Commit | Behavior::Abort => None,
        }
    }

    pub fn operands(self) -> &'static [Operand] {
        self.signature().inputs
    }

    pub fn returns_word(self) -> bool {
        self.signature().output == Output::Word
    }

    pub fn has_effect(self) -> bool {
        let sig = self.signature();
        sig.output != Output::Word || !matches!(sig.behavior, Behavior::Direct)
    }

    pub fn is_successful_halt(self) -> bool {
        matches!(self.signature().behavior, Behavior::Commit)
    }

    pub fn is_nonreturning(self) -> bool {
        self.signature().output == Output::Never
    }

    fn accepts_signature<'db>(self, db: &'db dyn HirAnalysisDb, func: Func<'db>) -> bool {
        let sig = self.signature();
        !func.is_projection(db)
            && func.vis(db) == sig.visibility
            && func.is_const(db) == sig.is_const
            && func.is_unsafe(db) == sig.is_unsafe
            && func.return_ty(db) == sig.output.ty(db)
            && func
                .params(db)
                .map(|p| p.ty(db))
                .eq(sig.inputs.iter().map(|t| t.ty(db)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum TargetOperationIssue {
    InvalidAttribute,
    DuplicateAttribute,
    UnknownOperation,
    UnauthorizedLibrary,
    GeneratedDeclaration,
    InvalidSignature(TargetOperation),
    Unavailable(TargetOperation),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum TargetOperationSite<'db> {
    Span(DynLazySpan<'db>),
    Attribute { func: Func<'db>, index: usize },
}

impl TargetOperationIssue {
    pub(crate) fn description(self) -> (&'static str, &'static str) {
        match self {
            Self::InvalidAttribute => (
                "invalid target operation attribute",
                "write one operation name and its declared effect, if any",
            ),
            Self::DuplicateAttribute => (
                "duplicate target operation attribute",
                "only one operation may be bound to this function",
            ),
            Self::UnknownOperation => ("unknown target operation", "unknown operation identifier"),
            Self::UnauthorizedLibrary => (
                "target operation declarations require the authorized standard library",
                "this declaration is outside the authorized standard library",
            ),
            Self::GeneratedDeclaration => (
                "a target operation declaration must be handwritten",
                "the provider generated this declaration",
            ),
            Self::InvalidSignature(operation) => {
                let signature = operation.signature();
                (signature.invalid, signature.expected)
            }
            Self::Unavailable(operation) => (
                operation.signature().unavailable,
                "this call requires a different compilation target",
            ),
        }
    }
}

// Match the reserved root before checking its shape, so malformed
// declarations receive a diagnostic at the binding.
pub(super) fn operation_bindings<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
) -> impl Iterator<Item = &'db NormalAttr<'db>> {
    ItemKind::Func(func)
        .attrs(db)
        .into_iter()
        .flat_map(move |attrs| attrs.data(db))
        .filter_map(move |attr| {
            let Attr::Normal(attr) = attr else {
                return None;
            };
            let name = attr.path.to_opt()?.root_ident(db)?;
            (name.data(db) == TARGET_OP_ATTR).then_some(attr)
        })
}

pub(crate) fn declaration_diagnostic<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
) -> Option<super::diagnostics::TyLowerDiag<'db>> {
    use TargetOperationIssue::{DuplicateAttribute, InvalidAttribute, UnknownOperation};
    // Non-extern functions have already received a placement diagnostic.
    if !func.is_extern(db) {
        return None;
    }
    let issue = target_operation(db, func)?.err()?;
    let attr = if matches!(
        issue,
        InvalidAttribute | DuplicateAttribute | UnknownOperation
    ) {
        let position = usize::from(issue == DuplicateAttribute);
        let binding = operation_bindings(db, func).nth(position)?;
        // Attribute lowering already reported the invalid unsafe wrapper.
        if binding.is_unsafe {
            return None;
        }
        binding.source_idx
    } else {
        None
    };
    let site = match attr {
        Some(index) => TargetOperationSite::Attribute { func, index },
        None => TargetOperationSite::Span(func.span().name().into()),
    };
    Some(super::diagnostics::TyLowerDiag::InvalidTargetOperation { site, issue })
}

/// Looks up the binding by its checked attribute. Function and module names
/// have no effect on operation identity or authority.
#[salsa::tracked(returns(copy))]
pub fn target_operation<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
) -> Option<Result<TargetOperation, TargetOperationIssue>> {
    let mut bindings = operation_bindings(db, func);
    let binding = bindings.next()?;
    let path = binding.path.to_opt()?;
    let [arg, rest @ ..] = binding.args.as_slice() else {
        return Some(Err(TargetOperationIssue::InvalidAttribute));
    };
    if binding.is_unsafe
        || path.as_ident(db).is_none()
        || path.generic_args(db).is_given(db)
        || binding.has_value
        || !binding.has_args
        || binding.args.iter().any(|arg| {
            arg.has_value
                || arg
                    .key
                    .to_opt()
                    .is_none_or(|path| path.generic_args(db).is_given(db))
        })
    {
        return Some(Err(TargetOperationIssue::InvalidAttribute));
    }
    let Some(id) = arg.key_str(db) else {
        return Some(Err(TargetOperationIssue::InvalidAttribute));
    };
    let Some(operation) = TargetOperation::from_id(id) else {
        return Some(Err(TargetOperationIssue::UnknownOperation));
    };

    let marker = match rest {
        [] => None,
        [effect] if effect.key_str(db).is_some() => effect.key_str(db),
        _ => return Some(Err(TargetOperationIssue::InvalidAttribute)),
    };
    if marker != operation.signature().marker {
        return Some(Err(TargetOperationIssue::InvalidAttribute));
    }

    if bindings.next().is_some() {
        return Some(Err(TargetOperationIssue::DuplicateAttribute));
    }

    let ingot = func.top_mod(db).ingot(db);
    if !is_authorized_builtin_library(db, ingot, BuiltinLibrary::Std) {
        return Some(Err(TargetOperationIssue::UnauthorizedLibrary));
    }
    if !matches!(func.origin(db), HirOrigin::Raw(_)) {
        return Some(Err(TargetOperationIssue::GeneratedDeclaration));
    }
    if !func.is_extern(db)
        || func.body(db).is_some()
        || func.is_variadic(db)
        || GenericParamOwner::Func(func)
            .params_list(db)
            .has_declared_params(db)
        || WhereClauseOwner::Func(func)
            .clause(db)
            .predicates(db)
            .next()
            .is_some()
        || !func.declared_effects(db).data(db).is_empty()
        || !operation.accepts_signature(db, func)
    {
        return Some(Err(TargetOperationIssue::InvalidSignature(operation)));
    }
    Some(Ok(operation))
}
