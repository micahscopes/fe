//! Staged generation plans read by `Stage::ClosedInterface` and `Stage::Prepared`.
//!
//! No semantic context or proof authority lives here: source identity uses file
//! URLs and authored syntax ranges, and `Stage::InterfaceInput` reads no plans
//! for the ingot being prepared.

use std::sync::Arc;

use parser::TextRange;
use rustc_hash::FxHashMap;
use salsa::{Durability, Setter};
use url::Url;

use crate::{
    InputDb, file::File, ingot::Stage, persistent_list::PersistentList, stdlib::is_embedded_builtin,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrozenScalar {
    Bool(bool),
    Int {
        negative: bool,
        bytes: Vec<u8>,
        primitive: String,
    },
}

/// The kind of one type fragment, as the writer or the compiler found it. No
/// variant is a default: a kind is carried or it is obtained where it is known.
/// Which kinds are admitted is decided in one place (`fragment_kind_admitted`
/// in `fe-hir`), not by this representation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrozenTyKind {
    /// `*`.
    Star,
    /// A constructor: `param -> result`.
    Arrow(Box<FrozenTyKind>, Box<FrozenTyKind>),
    /// The kind of the destination's own `Self` or of one of its associated
    /// types, or of a written type with a list splice in an argument list
    /// (`Pair<${..ts}>`), whose arity is that of the list it is given. It is
    /// known only where the fragment is spliced, so the destination decides it.
    Destination,
    /// A kind this representation does not model yet (for example a
    /// constructor over a constant, or an invalid type).
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrozenCodeKind {
    Item,
    Expr,
    Pat,
    Arm,
    Where,
    Init,
    /// One type fragment (`Code<Ty>`). Its kind is carried in the fragment.
    Ty,
    /// An ordered list of type fragments (`Code<TyList>`), each with its own kind.
    TyList,
    /// Complete named parameters, excluding the receiver.
    Params,
    /// Complete named field declarations.
    Fields,
    /// Complete record pattern fields.
    PatFields,
    /// Complete enum variant declarations.
    Variants,
    MsgVariants,
    RecvArms,
    Uses,
    /// Ordered block statements, without a trailing block value.
    Stmts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrozenDeclKind {
    Struct,
    Enum,
    Trait,
    Module,
}

/// A declaration rebound by its authored syntax or its publication in a
/// completed module request.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrozenDeclRef {
    Authored {
        file: Url,
        range: TextRange,
    },
    Completed {
        request_file: Url,
        request_site: RequestSite,
        path: Vec<FrozenDeclPathSegment>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrozenDeclPathSegment {
    pub kind: FrozenDeclKind,
    pub name: String,
    pub disambiguator: usize,
}

/// A frozen type handle retaining declaration, field, or header-parameter
/// provenance so it can be rebound into staged HIR without crossing databases.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrozenTy {
    /// A struct or enum, either over its own declaration parameters
    /// (`args: None`) or applied to arguments (`args: Some(...)`).
    Declared {
        kind: FrozenDeclKind,
        decl: FrozenDeclRef,
        args: Option<Vec<FrozenGenericArg>>,
    },
    /// A field's declared type on a struct or enum variant over the
    /// owner's own declaration parameters, retaining its declaration scope.
    AuthoredField {
        owner_kind: FrozenDeclKind,
        decl: FrozenDeclRef,
        variant_index: Option<usize>,
        field_index: usize,
    },
    /// A builtin primitive type (such as `u8` or `String`), optionally applied.
    Primitive {
        name: String,
        args: Vec<FrozenGenericArg>,
    },
    /// A tuple type, including empty `()` and singleton `(T,)`.
    Tuple(Vec<FrozenTy>),
    Array {
        elem: Box<FrozenTy>,
        len: FrozenConst,
    },
    Ptr(Box<FrozenTy>),
    Never,
    /// A type parameter of the requesting derive header, by parameter index.
    HeaderParam(usize),
    /// A symbolic associated type projection `<SelfTy as Trait<Args..>>::Name`.
    AssocTy {
        self_ty: Box<FrozenTy>,
        trait_decl: FrozenDeclRef,
        trait_args: Vec<FrozenGenericArg>,
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrozenGenericArg {
    Type(FrozenTy),
    Const(FrozenConst),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrozenConst {
    Value(FrozenScalar),
    /// A const parameter of the requesting derive header, by parameter index.
    HeaderParam(usize),
}

/// A distinct enum variant identity retaining its enum declaration provenance.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrozenVariantRef {
    pub decl: FrozenDeclRef,
    pub args: Option<Vec<FrozenGenericArg>>,
    pub variant_index: usize,
}

/// The owner of a reflected field identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrozenFieldOwner {
    Struct {
        decl: FrozenDeclRef,
        args: Option<Vec<FrozenGenericArg>>,
    },
    Variant(FrozenVariantRef),
    Tuple(Vec<FrozenTy>),
}

/// A distinct field identity belonging to a struct, tuple, or enum variant.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrozenFieldRef {
    pub owner: FrozenFieldOwner,
    pub index: usize,
}

/// A checked name and the source of the operation that produced it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrozenIdent {
    pub spelling: String,
    pub operation: Option<FrozenDeclRef>,
    /// The half-open input byte interval, when constructed from bytes.
    pub interval: Option<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrozenHoleValue {
    Scalar(FrozenScalar),
    Type(FrozenTy),
    Field(FrozenFieldRef),
    Ident(FrozenIdent),
    Code(FrozenCode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum ScopedBindingKind {
    Receiver,
    Local,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FrozenCode {
    /// Decoded UTF-8 data for an ordinary string literal (`Code<Expr>`).
    StringLiteral(String),
    /// A locally closed binder. Its installation gets its own identity.
    BindScoped {
        binder: ScopedBindingKind,
        body: Box<FrozenCode>,
    },
    /// A reference counted outward from the nearest enclosing `BindScoped`.
    ScopedBinding {
        binder: ScopedBindingKind,
        depth: usize,
        label: FrozenIdent,
        declaration: bool,
    },
    Template {
        kind: FrozenCodeKind,
        quote_file: Url,
        quote_range: TextRange,
        producer_module: Option<TextRange>,
        producer_block: Option<TextRange>,
        holes: Vec<FrozenHoleValue>,
        /// For `Ty` and `TyList` quotations: the kind of each element written
        /// as a type or an unmarked splice, in order. A spread element contributes
        /// the kinds carried by the list it splices.
        elem_kinds: Vec<FrozenTyKind>,
        /// For `Ty` and `TyList` quotations written in a generic function: each
        /// type parameter of that function that the written types name, with the
        /// type argument the function was instantiated with. A path that is
        /// exactly such a name stands for the argument where the fragment is
        /// lowered; every other name resolves where the quotation was written.
        captures: Vec<(String, FrozenTy)>,
    },
    Empty {
        kind: FrozenCodeKind,
    },
    /// Ordered list of field initializer expressions (`Code<Init>`), one
    /// `Code<Expr>` per occurrence.
    InitList(PersistentList<FrozenCode>),
    /// Concatenation of list fragments of one kind (`Item`, `Arm`, `Where` or
    /// `TyList`), built by `append`. `parts` holds one template per occurrence,
    /// in order; none is itself a concatenation or empty. Repeated occurrences
    /// of one fragment share their storage: iterate with `parts.iter()` to
    /// visit each occurrence, and use `parts.len()` for the count.
    Concat {
        kind: FrozenCodeKind,
        parts: PersistentList<FrozenCode>,
    },
    /// Hygienic value constructor for a struct or tuple (`Code<Expr>`).
    ConstructType {
        ty: FrozenTy,
        inits: Vec<FrozenCode>,
    },
    /// Hygienic value constructor for an enum variant (`Code<Expr>`).
    ConstructVariant {
        variant: FrozenVariantRef,
        inits: Vec<FrozenCode>,
    },
    /// Hygienic destructuring pattern for a struct or tuple (`Code<Pat>`).
    TypePat {
        ty: FrozenTy,
        slot: usize,
    },
    /// Hygienic destructuring pattern for an enum variant (`Code<Pat>`).
    VariantPat {
        variant: FrozenVariantRef,
        slot: usize,
    },
    /// Hygienic reference to a binder introduced by `TypePat` or `VariantPat` (`Code<Expr>`).
    FieldBinding {
        field: FrozenFieldRef,
        slot: usize,
    },
}

impl FrozenCode {
    pub fn kind(&self) -> FrozenCodeKind {
        match self {
            Self::Template { kind, .. } | Self::Empty { kind } | Self::Concat { kind, .. } => *kind,
            Self::BindScoped { body, .. } => body.kind(),
            Self::ScopedBinding {
                declaration: true, ..
            } => FrozenCodeKind::Pat,
            Self::ScopedBinding {
                declaration: false, ..
            } => FrozenCodeKind::Expr,
            Self::InitList(_) => FrozenCodeKind::Init,
            Self::StringLiteral(_)
            | Self::ConstructType { .. }
            | Self::ConstructVariant { .. }
            | Self::FieldBinding { .. } => FrozenCodeKind::Expr,
            Self::TypePat { .. } | Self::VariantPat { .. } => FrozenCodeKind::Pat,
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty { .. })
            || matches!(self, Self::InitList(items) if items.is_empty())
    }
}

/// The authored occurrence that a generation request comes from, within one
/// file. It is the identity of the request; the file is held beside it by the
/// caller (`Url` plus site), so the two together name one request.
///
/// A site contains only authored syntax ranges and a slot number, never an item
/// identifier of any lowered view, so it means the same thing in every stage.
/// Two sites with the same written range are different requests when their
/// variants or slots differ: a derive header, a module request and the five
/// headers that a `#[abi]` attribute abbreviates can all start from one range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum RequestSite {
    /// An authored `impl Trait for Type with (Provider)` header.
    Header(TextRange),
    /// An authored `mod name with (Provider)` module request.
    Module(TextRange),
    /// One header of the fixed expansion of an authored short form such as
    /// `#[abi]`. `attr` is the range of the attribute the user wrote and `slot`
    /// indexes the expansion's ordered table of headers (zero for the first).
    ShortForm { attr: TextRange, slot: u8 },
}

impl RequestSite {
    /// The range written in the source for this request, for display only.
    ///
    /// This is a projection that forgets the variant and the slot. Never use it
    /// to find, compare or deduplicate requests: `Header(r)`, `Module(r)` and
    /// every `ShortForm { attr: r, .. }` share one range and are distinct sites.
    pub fn display_range(self) -> TextRange {
        match self {
            Self::Header(range) | Self::Module(range) => range,
            Self::ShortForm { attr, .. } => attr,
        }
    }

    /// Sort by written position, then by request kind and slot.
    pub fn source_order(self) -> (u32, u32, u8, u8) {
        let (range, kind, slot) = match self {
            Self::Header(range) => (range, 0, 0),
            Self::Module(range) => (range, 1, 0),
            Self::ShortForm { attr, slot } => (attr, 2, slot),
        };
        (range.start().into(), range.end().into(), kind, slot)
    }
}

/// A frozen result keyed by the authored request's file and site.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrozenGenerationRequest {
    pub target_file: Url,
    pub site: RequestSite,
    output: FrozenGenerationOutput,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FrozenGenerationOutput {
    Module(Arc<FrozenCode>),
    Derive(Arc<FrozenDeriveMembers>),
}

/// A derive's interface is available before its members have bodies.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FrozenDeriveMembers {
    pub interface: FrozenCode,
    pub body: Option<FrozenCode>,
}

impl FrozenGenerationRequest {
    pub fn module(target_file: Url, site: RequestSite, items: FrozenCode) -> Self {
        Self {
            target_file,
            site,
            output: FrozenGenerationOutput::Module(Arc::new(items)),
        }
    }

    pub fn with_interface(target_file: Url, site: RequestSite, interface: FrozenCode) -> Self {
        Self {
            target_file,
            site,
            output: FrozenGenerationOutput::Derive(Arc::new(FrozenDeriveMembers {
                interface,
                body: None,
            })),
        }
    }

    pub fn complete(
        target_file: Url,
        site: RequestSite,
        interface: FrozenCode,
        body: FrozenCode,
    ) -> Self {
        Self {
            target_file,
            site,
            output: FrozenGenerationOutput::Derive(Arc::new(FrozenDeriveMembers {
                interface,
                body: Some(body),
            })),
        }
    }

    fn interface_only(&self) -> Self {
        match &self.output {
            FrozenGenerationOutput::Module(_) => self.clone(),
            FrozenGenerationOutput::Derive(members) => Self::with_interface(
                self.target_file.clone(),
                self.site,
                members.interface.clone(),
            ),
        }
    }

    pub fn derive_members(&self) -> Option<&FrozenDeriveMembers> {
        match &self.output {
            FrozenGenerationOutput::Derive(members) => Some(members),
            FrozenGenerationOutput::Module(_) => None,
        }
    }

    pub fn module_items(&self) -> Option<&FrozenCode> {
        match &self.output {
            FrozenGenerationOutput::Module(items) => Some(items),
            FrozenGenerationOutput::Derive(_) => None,
        }
    }
}

/// The generation plans of the database, separated into high-durability builtin
/// plans and ordinary workspace plans.
#[salsa::input]
#[derive(Debug)]
pub struct GenerationInputs {
    #[returns(ref)]
    pub builtin_requests: Vec<FrozenGenerationRequest>,
    #[returns(ref)]
    pub requests: Vec<FrozenGenerationRequest>,
}

impl GenerationInputs {
    /// Inputs without plans.
    pub fn empty(db: &dyn InputDb) -> Self {
        GenerationInputs::builder(vec![], vec![])
            .builtin_requests_durability(Durability::HIGH)
            .new(db)
    }

    /// Replaces all plans by target file kind. Builtin plans are updated only
    /// when they change so high-durability queries stay valid.
    pub fn set_requests_by_target(
        self,
        db: &mut dyn InputDb,
        requests: &[FrozenGenerationRequest],
    ) {
        let (builtin, other): (Vec<_>, Vec<_>) = requests
            .iter()
            .cloned()
            .partition(|plan| is_embedded_builtin(&plan.target_file));
        if *self.builtin_requests(db) != builtin {
            self.set_builtin_requests(db)
                .with_durability(Durability::HIGH)
                .to(builtin);
        }
        if *self.requests(db) != other {
            self.set_requests(db).to(other);
        }
    }

    /// Replaces only plans targeting files in `files`, keeping plans for all
    /// other files untouched.
    pub fn replace_files(
        self,
        db: &mut dyn InputDb,
        files: &[Url],
        new_plans: &[FrozenGenerationRequest],
    ) {
        let mut combined: Vec<FrozenGenerationRequest> = self
            .builtin_requests(db)
            .iter()
            .chain(self.requests(db).iter())
            .filter(|plan| !files.contains(&plan.target_file))
            .cloned()
            .collect();
        combined.extend(new_plans.iter().cloned());
        self.set_requests_by_target(db, &combined);
    }

    /// Removes all plans targeting files in `files`.
    pub fn clear_files(self, db: &mut dyn InputDb, files: &[Url]) {
        self.replace_files(db, files, &[]);
    }

    /// Whether there are no plans.
    pub fn is_empty(self, db: &dyn InputDb) -> bool {
        self.builtin_requests(db).is_empty() && self.requests(db).is_empty()
    }

    /// Total number of request plans.
    pub fn request_count(self, db: &dyn InputDb) -> usize {
        self.builtin_requests(db).len() + self.requests(db).len()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileGeneration {
    pub members: FxHashMap<RequestSite, FrozenGenerationRequest>,
}

fn collect_by_file(
    requests: &[FrozenGenerationRequest],
    interface_only: bool,
) -> FxHashMap<Url, FileGeneration> {
    let mut files = FxHashMap::<Url, FileGeneration>::default();
    for plan in requests {
        let projected = if interface_only {
            plan.interface_only()
        } else {
            plan.clone()
        };
        let output = files.entry(projected.target_file.clone()).or_default();
        output.members.entry(projected.site).or_insert(projected);
    }
    files
}

#[salsa::tracked(returns(ref))]
fn generation_by_file(
    db: &dyn InputDb,
    inputs: GenerationInputs,
) -> FxHashMap<Url, FileGeneration> {
    collect_by_file(inputs.requests(db), false)
}

#[salsa::tracked(returns(ref))]
fn builtin_generation_by_file(
    db: &dyn InputDb,
    inputs: GenerationInputs,
) -> FxHashMap<Url, FileGeneration> {
    collect_by_file(inputs.builtin_requests(db), false)
}

#[salsa::tracked(returns(ref))]
fn interface_generation_by_file(
    db: &dyn InputDb,
    inputs: GenerationInputs,
) -> FxHashMap<Url, FileGeneration> {
    collect_by_file(inputs.requests(db), true)
}

#[salsa::tracked(returns(ref))]
fn builtin_interface_generation_by_file(
    db: &dyn InputDb,
    inputs: GenerationInputs,
) -> FxHashMap<Url, FileGeneration> {
    collect_by_file(inputs.builtin_requests(db), true)
}

#[salsa::tracked(returns(ref))]
pub(crate) fn file_generation(db: &dyn InputDb, file: File) -> Option<FileGeneration> {
    let url = file.url(db)?;
    let inputs = db.generation_inputs();
    let by_file = if is_embedded_builtin(&url) {
        builtin_generation_by_file(db, inputs)
    } else {
        generation_by_file(db, inputs)
    };
    by_file.get(&url).cloned()
}

#[salsa::tracked(returns(ref))]
pub(crate) fn file_interface_generation(db: &dyn InputDb, file: File) -> Option<FileGeneration> {
    let url = file.url(db)?;
    let inputs = db.generation_inputs();
    let by_file = if is_embedded_builtin(&url) {
        builtin_interface_generation_by_file(db, inputs)
    } else {
        interface_generation_by_file(db, inputs)
    };
    by_file.get(&url).cloned()
}

/// The single point where generation plans enter module analysis for `stage`:
/// - `InterfaceInput`: reads none (providers see authored code plus prepared dependencies).
/// - `ClosedInterface`: reads Stage-1 interface plans only (backdated independently of bodies).
/// - `Diagnostics`: reads only the successfully closed plans retained by the driver.
/// - `Prepared`: reads complete interface + body plans.
pub fn plans_for(db: &dyn InputDb, file: File, stage: Stage) -> Option<&FileGeneration> {
    match stage {
        Stage::InterfaceInput => None,
        Stage::ClosedInterface => file_interface_generation(db, file).as_ref(),
        Stage::Diagnostics { .. } | Stage::Prepared => file_generation(db, file).as_ref(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::define_input_db;

    define_input_db!(TestDatabase);

    #[test]
    fn plans_for_isolates_stages_and_backdates_unchanged_files() {
        let mut db = TestDatabase::default();
        let first_url = Url::parse("file:///a.fe").unwrap();
        let second_url = Url::parse("file:///b.fe").unwrap();
        let first = db
            .workspace()
            .touch(&mut db, first_url.clone(), Some(String::new()));
        let second = db
            .workspace()
            .touch(&mut db, second_url.clone(), Some(String::new()));
        let range = TextRange::new(0.into(), 10.into());

        let iface_only = FrozenGenerationRequest::with_interface(
            first_url.clone(),
            RequestSite::Header(range),
            FrozenCode::Empty {
                kind: FrozenCodeKind::Item,
            },
        );
        let full = FrozenGenerationRequest::complete(
            second_url.clone(),
            RequestSite::Header(range),
            FrozenCode::Empty {
                kind: FrozenCodeKind::Item,
            },
            FrozenCode::Empty {
                kind: FrozenCodeKind::Item,
            },
        );

        let inputs = db.generation_inputs();
        inputs.set_requests_by_target(&mut db, &[iface_only.clone(), full.clone()]);

        // InterfaceInput sees nothing for either file.
        assert!(plans_for(&db, first, Stage::InterfaceInput).is_none());
        assert!(plans_for(&db, second, Stage::InterfaceInput).is_none());

        // ClosedInterface sees interface-only projections with has_body == false.
        let closed_second = plans_for(&db, second, Stage::ClosedInterface).unwrap();
        assert!(
            closed_second.members[&RequestSite::Header(range)]
                .derive_members()
                .is_some()
        );
        assert!(
            !closed_second.members[&RequestSite::Header(range)]
                .derive_members()
                .unwrap()
                .body
                .is_some()
        );

        // Prepared sees the full plan.
        let prepared_second = plans_for(&db, second, Stage::Prepared).unwrap();
        assert!(
            prepared_second.members[&RequestSite::Header(range)]
                .derive_members()
                .unwrap()
                .body
                .is_some()
        );

        // Clearing second leaves first intact.
        inputs.clear_files(&mut db, &[second_url]);
        assert!(plans_for(&db, second, Stage::Prepared).is_none());
        assert_eq!(
            plans_for(&db, first, Stage::Prepared).unwrap().members[&RequestSite::Header(range)],
            iface_only
        );
    }

    #[test]
    fn staged_plans_preserve_overlapping_request_sites() {
        let mut db = TestDatabase::default();
        let url = Url::parse("file:///overlapping.fe").unwrap();
        let file = db
            .workspace()
            .touch(&mut db, url.clone(), Some(String::new()));
        let range = TextRange::new(0.into(), 10.into());
        let header = RequestSite::Header(range);
        let module = RequestSite::Module(range);
        let first = RequestSite::ShortForm {
            attr: range,
            slot: 0,
        };
        let second = RequestSite::ShortForm {
            attr: range,
            slot: 1,
        };
        let code = |offset: u32| FrozenCode::Template {
            kind: FrozenCodeKind::Item,
            quote_file: url.clone(),
            quote_range: TextRange::new(offset.into(), (offset + 1).into()),
            producer_module: None,
            producer_block: None,
            holes: Vec::new(),
            elem_kinds: Vec::new(),
            captures: Vec::new(),
        };
        let plans = [
            FrozenGenerationRequest::complete(url.clone(), header, code(11), code(12)),
            FrozenGenerationRequest::module(url.clone(), module, code(13)),
            FrozenGenerationRequest::complete(url.clone(), first, code(14), code(15)),
            FrozenGenerationRequest::complete(url.clone(), second, code(16), code(17)),
        ];
        let inputs = db.generation_inputs();
        inputs.set_requests_by_target(&mut db, &plans);

        assert!(plans_for(&db, file, Stage::InterfaceInput).is_none());
        let closed = plans_for(&db, file, Stage::ClosedInterface).unwrap();
        let prepared = plans_for(&db, file, Stage::Prepared).unwrap();
        assert_eq!(closed.members.len(), plans.len());
        assert_eq!(prepared.members.len(), plans.len());
        for plan in &plans {
            assert_eq!(closed.members[&plan.site], plan.interface_only());
            assert_eq!(&prepared.members[&plan.site], plan);
        }

        inputs.replace_files(
            &mut db,
            std::slice::from_ref(&url),
            &[plans[3].clone(), plans[1].clone(), plans[0].clone()],
        );
        for stage in [Stage::ClosedInterface, Stage::Prepared] {
            let current = plans_for(&db, file, stage).unwrap();
            assert_eq!(current.members.len(), 3);
            assert!(!current.members.contains_key(&first));
            assert_eq!(
                current.members[&second].derive_members().unwrap().interface,
                code(16),
            );
        }
    }

    #[test]
    fn sites_over_one_range_are_distinct_but_display_the_same_range() {
        let range = TextRange::new(4.into(), 19.into());
        let header = RequestSite::Header(range);
        let module = RequestSite::Module(range);
        let slots: Vec<_> = (0..5)
            .map(|slot| RequestSite::ShortForm { attr: range, slot })
            .collect();

        let mut all = vec![header, module];
        all.extend(slots);
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                assert_eq!(a == b, i == j, "{a:?} against {b:?}");
            }
            assert_eq!(a.display_range(), range);
        }

        let distinct: std::collections::HashSet<_> = all.iter().copied().collect();
        assert_eq!(distinct.len(), 7);
    }

    #[test]
    fn sites_with_different_ranges_or_slots_are_unequal() {
        let first = TextRange::new(0.into(), 5.into());
        let second = TextRange::new(0.into(), 6.into());
        assert_ne!(RequestSite::Header(first), RequestSite::Header(second));
        assert_ne!(RequestSite::Module(first), RequestSite::Module(second));
        assert_ne!(
            RequestSite::ShortForm {
                attr: first,
                slot: 0
            },
            RequestSite::ShortForm {
                attr: second,
                slot: 0
            },
        );
        assert_eq!(
            RequestSite::ShortForm {
                attr: first,
                slot: 3
            },
            RequestSite::ShortForm {
                attr: first,
                slot: 3
            },
        );
        assert_eq!(
            RequestSite::ShortForm {
                attr: second,
                slot: 2
            }
            .display_range(),
            second
        );
    }

    #[test]
    fn a_map_keyed_by_site_keeps_one_entry_per_site() {
        let range = TextRange::new(7.into(), 30.into());
        let mut by_site = FxHashMap::<RequestSite, u32>::default();
        by_site.insert(RequestSite::Header(range), 100);
        by_site.insert(RequestSite::Module(range), 200);
        for slot in 0..5u8 {
            by_site.insert(RequestSite::ShortForm { attr: range, slot }, slot.into());
        }

        assert_eq!(by_site.len(), 7);
        assert_eq!(by_site[&RequestSite::Header(range)], 100);
        assert_eq!(by_site[&RequestSite::Module(range)], 200);
        for slot in 0..5u8 {
            assert_eq!(
                by_site[&RequestSite::ShortForm { attr: range, slot }],
                u32::from(slot)
            );
        }
    }
}
