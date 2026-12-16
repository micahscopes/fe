//! Target-independent contract for cooperative exchange backends.
//! The lane provides values and source ports. The backend owns scratch,
//! synchronization, status publication and the outer storage bindings.
use crate::gir::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableHeader {
    Inline,
    Separate,
    At(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExchangeEntry {
    pub root: FuncId,
    pub rounds: u32,
    pub depth: Option<u32>,
    pub tiles: u32,
    pub table: Option<TableHeader>,
}

/// The module and its validated entry travel together. Consumers may
/// inspect the description but cannot replace the lane after checking.
pub struct CheckedExchange<'m> {
    module: &'m Module,
    entry: ExchangeEntry,
}

impl<'m> CheckedExchange<'m> {
    pub fn module(&self) -> &'m Module {
        self.module
    }
    pub fn entry(&self) -> ExchangeEntry {
        self.entry
    }
}

// Check every helper as well as the root. Only an explicitly authorized
// immutable parameter table may be shared with a lane.
fn exceeds_exchange_rights(body: &[Stmt], table: bool) -> bool {
    body.iter().any(|stmt| {
        match stmt {
            Stmt::BufStore { .. } => return true,
            Stmt::If { then, els, .. }
                if exceeds_exchange_rights(then, table) || exceeds_exchange_rights(els, table) =>
            {
                return true;
            }
            Stmt::Loop { body } | Stmt::Block { body } => {
                return exceeds_exchange_rights(body, table);
            }
            _ => {}
        }
        let mut found = false;
        stmt.each_expr(&mut |expr| {
            visit_expr(expr, &mut |e| {
                found |= match e {
                    Expr::BufLoad {
                        slot: 2,
                        elem: Ty::U32,
                        ..
                    }
                    | Expr::BufLen { slot: 2 } => !table,
                    Expr::GlobalX | Expr::BufLoad { .. } | Expr::BufLen { .. } => true,
                    _ => false,
                };
            })
        });
        found
    })
}

pub(crate) fn check(
    m: &Module,
    root: FuncId,
    rounds: u32,
    depth: Option<u32>,
    table: Option<TableHeader>,
    tiles: u32,
) -> Result<CheckedExchange<'_>, String> {
    if depth.is_some_and(|d| !(7..=22).contains(&d)) {
        return Err("digit exchange exceeds dispatch limits".into());
    }
    if let Some(TableHeader::At(start)) = table
        && depth.is_none_or(|d| start > d - 7)
    {
        return Err("digit position outside exchange".into());
    }
    if !matches!(tiles, 1 | 2 | 4 | 8) || (tiles > 1 && depth.is_none_or(|d| 1 << (d - 7) < tiles))
    {
        return Err("tile count must divide the digit exchange".into());
    }
    let Some(f) = m.functions.get(root) else {
        return Err("missing exchange function".into());
    };
    if m.stage.is_some()
        || m.entry.is_some()
        || !(1..=32).contains(&rounds)
        || m.functions
            .iter()
            .any(|function| exceeds_exchange_rights(&function.body, table.is_some()))
        || f.params.len() != (if depth.is_some() { 6 } else { 4 })
        || f.params.iter().any(|p| p.by_ref || p.ty != Ty::U32)
        || f.ret != Some(Ty::array(Ty::U32, 4))
    {
        return Err(
            "expected an authorized exchange function with matching layout and 1..32 rounds".into(),
        );
    }
    Ok(CheckedExchange {
        module: m,
        entry: ExchangeEntry {
            root,
            rounds,
            depth,
            tiles,
            table,
        },
    })
}

/// A shared square kernel accepts both pass tags. A specialized axis
/// only accepts its own tag, even if the two axes have equal size.
#[derive(Clone, Copy, Debug)]
pub enum RegisterPass {
    Square,
    First {
        second_bits: u32,
    },
    Second {
        first_bits: u32,
    },
    /// A late reader of a proper prefix of the first digit. The upper
    /// half of the register result supplies the copy on round zero.
    /// Binding 3 must be disjoint from the input, output and table.
    FirstWithSnapshot {
        second_bits: u32,
        prefix_bits: u32,
    },
}

impl RegisterPass {
    pub(crate) fn column_bits(self, depth: u32) -> u32 {
        match self {
            Self::Square => depth,
            Self::First { second_bits } | Self::FirstWithSnapshot { second_bits, .. } => {
                second_bits
            }
            Self::Second { first_bits } => first_bits,
        }
    }
}

/// A matrix axis factored into equal power-of-two digits. A lane maps
/// one digit in registers. Adjacent rounds rotate the next digit into
/// those registers. The first pass transposes on store, the second keeps
/// the column fixed. Each pass receives its start bit from table word 0.
#[derive(Clone, Copy, Debug)]
pub struct RegisterGrid {
    pub pass: RegisterPass,
    pub digit_bits: u32,
    pub rounds: u32,
    pub tiles: u32,
}

impl RegisterGrid {
    pub(crate) fn check(self, m: &Module, root: FuncId, max_threads: u32) -> Result<(), String> {
        let Self {
            pass,
            digit_bits,
            rounds,
            tiles,
        } = self;
        if !(1..=3).contains(&digit_bits)
            || !(2..=10).contains(&rounds)
            || digit_bits * rounds > 10
            || !tiles.is_power_of_two()
        {
            return Err("invalid register grid".into());
        }
        let column_bits = pass.column_bits(rounds * digit_bits);
        if !(1..=10).contains(&column_bits) {
            return Err("invalid register column count".into());
        }
        let size = 1u32 << (rounds * digit_bits);
        let radix = 1u32 << digit_bits;
        // Two pages and one failure word per tile, within 16 KiB.
        if tiles > (1 << column_bits)
            || tiles * (2 * size + 1) > 4096
            || tiles * (size / radix) > max_threads
        {
            return Err("register grid exceeds enabled workgroup limits".into());
        }
        let results = match pass {
            RegisterPass::FirstWithSnapshot { prefix_bits, .. } => {
                if prefix_bits == 0 || prefix_bits >= digit_bits {
                    return Err("snapshot must be a proper prefix of the first digit".into());
                }
                2 * radix
            }
            _ => radix,
        };
        let Some(f) = m.functions.get(root) else {
            return Err("missing register function".into());
        };
        if m.stage.is_some()
            || m.entry.is_some()
            || m.functions
                .iter()
                .any(|f| exceeds_exchange_rights(&f.body, true))
            || f.params.len() != 4 + radix as usize
            || f.params.iter().any(|p| p.by_ref || p.ty != Ty::U32)
            || f.ret != Some(Ty::array(Ty::U32, results))
        {
            return Err("expected one register digit and an immutable parameter table".into());
        }
        Ok(())
    }
}
