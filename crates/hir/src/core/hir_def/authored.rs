//! References from generated code to authored declarations.
//!
//! Generated code is lowered into the module that receives it, while naming
//! declarations written elsewhere (such as reflected subjects and producer
//! scopes). Lowering a module never reads another module's lowered HIR: an
//! [`AuthoredScope`] identifies a declaration by its stage-aware module and
//! authored syntax range, and ordinary resolution binds it in that module's
//! scope graph.

use common::ingot::Ingot;
use parser::TextRange;

use super::{TopLevelMod, scope_graph::ScopeId};
use crate::HirDb;

#[salsa::interned]
#[derive(Debug)]
pub struct AuthoredScope<'db> {
    #[returns(copy)]
    pub top_mod: TopLevelMod<'db>,
    #[returns(copy)]
    pub locator: AuthoredLocator,
}

/// One copy of a quotation in the destination HIR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub struct QuotedPathOrigin<'db> {
    pub(crate) producer: AuthoredScope<'db>,
    pub(crate) range: TextRange,
    pub(crate) frame_id: usize,
}

/// Where an authored scope was written in its module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthoredLocator {
    /// The struct, enum, or trait declared by the item node at this range.
    Item(TextRange),
    /// The generic parameter at `index` of the implementation header written
    /// at `item`.
    GenericParam { item: TextRange, index: u16 },
    /// The scope a quotation was written in: its innermost enclosing block of
    /// an authored body, else its innermost enclosing `mod`, else the module.
    Producer {
        module: Option<TextRange>,
        block: Option<TextRange>,
    },
}

impl<'db> AuthoredScope<'db> {
    pub fn item(db: &'db dyn HirDb, top_mod: TopLevelMod<'db>, range: TextRange) -> Self {
        Self::new(db, top_mod, AuthoredLocator::Item(range))
    }

    pub fn producer(
        db: &'db dyn HirDb,
        top_mod: TopLevelMod<'db>,
        module: Option<TextRange>,
        block: Option<TextRange>,
    ) -> Self {
        Self::new(db, top_mod, AuthoredLocator::Producer { module, block })
    }

    /// The scope this reference names. Resolved lazily during analysis so
    /// lowering never waits for the module named.
    pub fn resolve(self, db: &'db dyn HirDb) -> ScopeId<'db> {
        crate::core::lower::resolve_authored_scope(db, self)
    }

    pub fn ingot(self, db: &'db dyn HirDb) -> Ingot<'db> {
        self.top_mod(db).ingot(db)
    }
}
