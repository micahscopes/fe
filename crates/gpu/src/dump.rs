//! A debugging aid: print a normalized semantic body in a short form.

use std::fmt::Write;

use hir::analysis::{
    diagnostics::SpannedHirAnalysisDb,
    semantic::{
        NBorrowRoot, NExpr, NSPlace, NSPlaceRoot, NSStmtKind, NSTerminatorKind,
        NormalizedBindingLowering, SConst, get_or_build_semantic_instance, normalize_semantic_body,
        root_semantic_instance_key,
    },
    ty::ty_check::{BodyOwner, LocalBinding},
};
use hir::hir_def::Func;

pub fn dump_normalized<'db>(db: &'db dyn SpannedHirAnalysisDb, func: Func<'db>) -> String {
    let key = root_semantic_instance_key(db, BodyOwner::Func(func)).expect("root key");
    let inst = get_or_build_semantic_instance(db, key);
    let body = normalize_semantic_body(db, inst).expect("normalize");
    let mut out = String::new();
    writeln!(out, "== {:?}", func.name(db).to_opt().map(|n| n.data(db).to_string())).unwrap();
    for (i, l) in body.locals.iter().enumerate() {
        writeln!(
            out,
            "  local {i}: {} src={} lowering={}",
            l.ty.pretty_print(db),
            fmt_src(&l.source),
            fmt_lowering(&l.lowering),
        )
        .unwrap();
    }
    writeln!(
        out,
        "  roots: {}",
        body.borrow_roots
            .iter()
            .enumerate()
            .map(|(i, r)| format!("R{i}={}", fmt_root(r)))
            .collect::<Vec<_>>()
            .join(" ")
    )
    .unwrap();
    for (bi, b) in body.blocks.iter().enumerate() {
        writeln!(out, "  bb{bi}:").unwrap();
        for s in &b.stmts {
            match &s.kind {
                NSStmtKind::Assign { dst, expr } => {
                    writeln!(out, "    _{} = {}", dst.as_u32(), fmt_expr(db, expr)).unwrap()
                }
                NSStmtKind::Store { dst, src } => writeln!(
                    out,
                    "    store {} <- _{} ({:?})",
                    fmt_place(dst),
                    src.local.as_u32(),
                    src.mode
                )
                .unwrap(),
            }
        }
        match &b.terminator.kind {
            NSTerminatorKind::Goto(t) => writeln!(out, "    goto bb{}", t.as_u32()).unwrap(),
            NSTerminatorKind::Branch { cond, then_bb, else_bb } => writeln!(
                out,
                "    branch _{} bb{} bb{}",
                cond.local.as_u32(),
                then_bb.as_u32(),
                else_bb.as_u32()
            )
            .unwrap(),
            NSTerminatorKind::Return(v) => {
                writeln!(out, "    return {:?}", v.map(|v| v.local.as_u32())).unwrap()
            }
            NSTerminatorKind::MatchEnum { .. } => writeln!(out, "    match-enum").unwrap(),
        }
    }
    out
}

fn fmt_expr<'db>(db: &'db dyn SpannedHirAnalysisDb, e: &NExpr<'db>) -> String {
    match e {
        NExpr::Call { callee, args, effect_args, .. } => {
            let name = match callee.key.owner(db) {
                BodyOwner::Func(f) => {
                    let n = f.name(db).to_opt().map(|n| n.data(db).to_string()).unwrap_or_default();
                    match f.containing_trait(db) {
                        Some(t) => format!(
                            "{}::{n}",
                            t.name(db).to_opt().map(|n| n.data(db).to_string()).unwrap_or_default()
                        ),
                        None => n,
                    }
                }
                other => format!("{other:?}"),
            };
            format!(
                "call {name} args={:?} eff={}",
                args.iter().map(|a| (a.local.as_u32(), a.mode)).collect::<Vec<_>>(),
                effect_args.len(),
            )
        }
        NExpr::Const(c) => format!(
            "const {}",
            match c {
                SConst::Value(v) => v.pretty_print(db),
                other => format!("{other:?}"),
            }
        ),
        NExpr::ReadPlace { place, mode } => format!("read {} ({mode:?})", fmt_place(place)),
        NExpr::Borrow { place, kind, .. } => format!("borrow {kind:?} {}", fmt_place(place)),
        NExpr::Use(o) => format!("use _{} ({:?})", o.local.as_u32(), o.mode),
        NExpr::AggregateMake { fields, .. } => format!(
            "aggregate {:?}",
            fields.iter().map(|f| f.local.as_u32()).collect::<Vec<_>>()
        ),
        other => format!("{other:?}"),
    }
}

fn fmt_root(r: &NBorrowRoot<'_>) -> String {
    match r {
        NBorrowRoot::Param { local, param_idx } => format!("Param(_{} #{param_idx})", local.as_u32()),
        NBorrowRoot::LocalSlot { local } => format!("Slot(_{})", local.as_u32()),
        NBorrowRoot::Provider { .. } => "Provider".into(),
    }
}

fn fmt_src(s: &Option<LocalBinding<'_>>) -> String {
    match s {
        None => "-".into(),
        Some(LocalBinding::Param { idx, mode, is_mut, .. }) => {
            format!("Param#{idx}({mode:?}, mut={is_mut})")
        }
        Some(LocalBinding::Local { is_mut, .. }) => format!("Local(mut={is_mut})"),
        Some(_) => "Effect".into(),
    }
}

pub fn fmt_place(p: &NSPlace<'_>) -> String {
    let root = match &p.root {
        NSPlaceRoot::Root(r) => format!("R{}", r.as_u32()),
        NSPlaceRoot::CarrierDerefLocal(l) => format!("*_{}", l.as_u32()),
    };
    let path: Vec<String> = p.path.iter().map(|s| format!("{s:?}")).collect();
    format!("{root}[{}]", path.join(","))
}

fn fmt_lowering(l: &NormalizedBindingLowering<'_>) -> String {
    match l {
        NormalizedBindingLowering::Erased => "Erased".into(),
        NormalizedBindingLowering::ValueLocal { place } => format!("Value({})", fmt_place(place)),
        NormalizedBindingLowering::PlaceBoundValue { place, .. } => {
            format!("PlaceBound({})", fmt_place(place))
        }
        NormalizedBindingLowering::CarrierLocal { root, provider, .. } => {
            format!("Carrier(root={:?}, provider={})", root.map(|r| r.as_u32()), provider.is_some())
        }
    }
}
