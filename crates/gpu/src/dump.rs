//! A debugging aid: print a normalized semantic body in a short form.

use std::fmt::Write;

use hir::analysis::{
    diagnostics::SpannedHirAnalysisDb,
    semantic::{
        NExpr, NPlace, NPlaceBase, NRootKind, NStatementKind, NSuccessor, NTerminatorKind,
        NValueDefinition, SConst, SemanticInstance, normalize_runtime_semantic_body,
        root_semantic_instance_key,
    },
    ty::ty_check::{BodyOwner, LocalBinding},
};
use hir::hir_def::Func;

pub fn dump_normalized<'db>(db: &'db dyn SpannedHirAnalysisDb, func: Func<'db>) -> String {
    let key = root_semantic_instance_key(db, BodyOwner::Func(func, None)).expect("root key");
    let inst = SemanticInstance::new(db, key);
    let body = normalize_runtime_semantic_body(db, inst)
        .expect("normalize")
        .body;
    let mut out = String::new();
    writeln!(
        out,
        "== {:?}",
        func.name(db).to_opt().map(|n| n.data(db).to_string())
    )
    .unwrap();
    for (i, v) in body.values.iter().enumerate() {
        writeln!(
            out,
            "  value {i}: {} src={} def={}",
            v.ty.pretty_print(db),
            fmt_src(&v.source),
            fmt_def(&v.definition),
        )
        .unwrap();
    }
    for (i, r) in body.roots.iter().enumerate() {
        writeln!(
            out,
            "  root {i}: {} {}",
            r.ty.pretty_print(db),
            fmt_root(&r.kind)
        )
        .unwrap();
    }
    for (bi, b) in body.blocks.iter().enumerate() {
        writeln!(
            out,
            "  bb{bi}({}):",
            b.params
                .iter()
                .map(|p| format!("_{}", p.as_u32()))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
        for s in &b.statements {
            match &s.kind {
                NStatementKind::Define { result, expr } => {
                    writeln!(out, "    _{} = {}", result.as_u32(), fmt_expr(db, expr)).unwrap()
                }
                NStatementKind::Store { destination, value } => writeln!(
                    out,
                    "    store {} <- _{} ({:?})",
                    fmt_place(destination),
                    value.value.as_u32(),
                    value.mode
                )
                .unwrap(),
                other => writeln!(out, "    {other:?}").unwrap(),
            }
        }
        match &b.terminator.kind {
            NTerminatorKind::Goto(t) => writeln!(out, "    goto {}", fmt_succ(t)).unwrap(),
            NTerminatorKind::Branch {
                cond,
                then_target,
                else_target,
            } => writeln!(
                out,
                "    branch _{} {} {}",
                cond.value.as_u32(),
                fmt_succ(then_target),
                fmt_succ(else_target)
            )
            .unwrap(),
            NTerminatorKind::Return(v) => {
                writeln!(out, "    return {:?}", v.map(|v| v.value.as_u32())).unwrap()
            }
            other => writeln!(out, "    {other:?}").unwrap(),
        }
    }
    out
}

fn fmt_succ(s: &NSuccessor) -> String {
    format!(
        "bb{}({})",
        s.block.as_u32(),
        s.args
            .iter()
            .map(|a| format!("_{}", a.value.as_u32()))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn fmt_def(d: &NValueDefinition) -> String {
    match d {
        NValueDefinition::EntryParam { param } => format!("entry#{param}"),
        NValueDefinition::BlockParam { block, index } => {
            format!("param(bb{}, {index})", block.as_u32())
        }
        NValueDefinition::Statement { block, statement } => {
            format!("stmt(bb{}, {statement})", block.as_u32())
        }
    }
}

fn fmt_expr<'db>(db: &'db dyn SpannedHirAnalysisDb, e: &NExpr<'db>) -> String {
    match e {
        NExpr::Call {
            callee,
            args,
            effect_args,
            ..
        } => {
            let name = match callee.key.owner(db) {
                BodyOwner::Func(f, _) => {
                    let n = f
                        .name(db)
                        .to_opt()
                        .map(|n| n.data(db).to_string())
                        .unwrap_or_default();
                    match f.containing_trait(db) {
                        Some(t) => format!(
                            "{}::{n}",
                            t.name(db)
                                .to_opt()
                                .map(|n| n.data(db).to_string())
                                .unwrap_or_default()
                        ),
                        None => n,
                    }
                }
                other => format!("{other:?}"),
            };
            format!(
                "call {name} args={:?} eff={}",
                args.iter()
                    .map(|a| (a.value.as_u32(), a.mode))
                    .collect::<Vec<_>>(),
                effect_args.len(),
            )
        }
        NExpr::Const(c) => format!(
            "const {}",
            match c {
                SConst::Value(v) => v.value().pretty_print(db),
                other => format!("{other:?}"),
            }
        ),
        NExpr::Load { place, mode } => format!("load {} ({mode:?})", fmt_place(place)),
        NExpr::Borrow { place, kind, .. } => format!("borrow {kind:?} {}", fmt_place(place)),
        NExpr::MakeView { place, .. } => format!("view {}", fmt_place(place)),
        NExpr::Forward { src } => format!("forward _{} ({:?})", src.value.as_u32(), src.mode),
        NExpr::AggregateMake { fields, .. } => format!(
            "aggregate {:?}",
            fields.iter().map(|f| f.value.as_u32()).collect::<Vec<_>>()
        ),
        other => format!("{other:?}"),
    }
}

fn fmt_root(r: &NRootKind<'_>) -> String {
    match r {
        NRootKind::LocalSlot { .. } => "LocalSlot".into(),
        NRootKind::ParamPlace { param } => format!("ParamPlace(#{param})"),
        NRootKind::Provider { .. } => "Provider".into(),
        NRootKind::CapabilityRepresentation { carrier } => {
            format!("CapabilityRepresentation(_{})", carrier.as_u32())
        }
        NRootKind::Temporary { value } => format!("Temporary(_{})", value.as_u32()),
    }
}

fn fmt_src(s: &Option<LocalBinding<'_>>) -> String {
    match s {
        None => "-".into(),
        Some(LocalBinding::Param {
            idx, mode, is_mut, ..
        }) => {
            format!("Param#{idx}({mode:?}, mut={is_mut})")
        }
        Some(LocalBinding::Local { is_mut, .. }) => format!("Local(mut={is_mut})"),
        Some(_) => "Effect".into(),
    }
}

pub fn fmt_place(p: &NPlace<'_>) -> String {
    let base = match p.base {
        NPlaceBase::Root(r) => format!("R{}", r.as_u32()),
        NPlaceBase::CapabilityTarget { carrier } => format!("*_{}", carrier.as_u32()),
        NPlaceBase::Deref { pointer } => format!("ptr*_{}", pointer.as_u32()),
    };
    let path: Vec<String> = p.path.iter().map(|s| format!("{s:?}")).collect();
    format!("{base}[{}]", path.join(","))
}
