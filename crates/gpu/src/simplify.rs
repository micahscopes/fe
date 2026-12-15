//! Meaning-preserving cleanups of a GIR function.
//!
//! * A `Leave(0)` at the end of a `Block` and a `Continue` at the end of a
//!   `Loop` do nothing and are removed.
//! * A `Block` that nothing leaves is replaced by its body.
//! * Assignments to locals that are never read are removed, then the unused
//!   locals are dropped.

use std::collections::HashSet;

use crate::gir::*;

pub fn simplify_function(f: &mut Function) {
    simplify_function_with(f, &HashSet::new());
}

/// As `simplify_function`. `writers` are the functions whose call must not be dropped: those
/// that write a buffer and those that can fault, directly or through a callee. An assignment
/// that calls one is kept even when its target is never read.
pub fn simplify_function_with(f: &mut Function, writers: &HashSet<FuncId>) {
    fold_literal_branches(&mut f.body);
    strip_tails(&mut f.body);
    flatten_blocks(&mut f.body);
    remove_dead_locals(f, writers);
}

// An If introduces neither a leave target nor a loop. Its selected arm can
// replace it in place without renumbering transfers. Only literal conditions
// qualify, so no potentially faulting condition evaluation is discarded.
fn fold_literal_branches(body: &mut Vec<Stmt>) {
    let original = std::mem::take(body);
    body.reserve(original.len());
    for mut stmt in original {
        match stmt {
            Stmt::If {
                cond: Expr::ConstBool(test),
                then,
                els,
            } => {
                let mut selected = if test { then } else { els };
                fold_literal_branches(&mut selected);
                body.append(&mut selected);
            }
            _ => {
                match &mut stmt {
                    Stmt::If { then, els, .. } => {
                        fold_literal_branches(then);
                        fold_literal_branches(els);
                    }
                    Stmt::Loop { body } | Stmt::Block { body } => fold_literal_branches(body),
                    _ => {}
                }
                body.push(stmt);
            }
        }
        // A selected transfer may now precede the old continuation.
        if matches!(
            body.last(),
            Some(Stmt::Break | Stmt::Continue | Stmt::Leave(_) | Stmt::Return(_) | Stmt::Fault(_))
        ) {
            break;
        }
    }
}

#[test]
fn literal_arm_preserves_first_transfer_and_dynamic_condition() {
    for transfer in [
        Stmt::Break,
        Stmt::Continue,
        Stmt::Leave(1),
        Stmt::Return(None),
        Stmt::Fault(7),
    ] {
        let mut body = vec![Stmt::If {
            cond: Expr::read(Place::param(0)),
            then: vec![
                Stmt::If {
                    cond: Expr::ConstBool(false),
                    then: vec![Stmt::Fault(8)],
                    els: vec![Stmt::If {
                        cond: Expr::ConstBool(true),
                        then: vec![transfer.clone()],
                        els: vec![Stmt::Fault(9)],
                    }],
                },
                Stmt::Fault(10),
            ],
            els: vec![Stmt::Fault(11)],
        }];
        fold_literal_branches(&mut body);
        assert_eq!(
            body,
            vec![Stmt::If {
                cond: Expr::read(Place::param(0)),
                then: vec![transfer],
                els: vec![Stmt::Fault(11)],
            }]
        );
    }
}

fn strip_tail_leave(body: &mut Vec<Stmt>) {
    match body.last_mut() {
        Some(Stmt::Leave(0)) => {
            body.pop();
        }
        Some(Stmt::If { then, els, .. }) => {
            strip_tail_leave(then);
            strip_tail_leave(els);
        }
        _ => {}
    }
}

fn strip_tail_continue(body: &mut Vec<Stmt>) {
    match body.last_mut() {
        Some(Stmt::Continue) => {
            body.pop();
        }
        Some(Stmt::If { then, els, .. }) => {
            strip_tail_continue(then);
            strip_tail_continue(els);
        }
        _ => {}
    }
}

fn strip_tails(body: &mut [Stmt]) {
    for s in body.iter_mut() {
        match s {
            Stmt::If { then, els, .. } => {
                strip_tails(then);
                strip_tails(els);
            }
            Stmt::Loop { body } => {
                strip_tails(body);
                strip_tail_continue(body);
            }
            Stmt::Block { body } => {
                strip_tails(body);
                strip_tail_leave(body);
            }
            _ => {}
        }
    }
}

/// Does `body` contain a `Leave` that leaves the block `depth` blocks out?
fn leaves_target(body: &[Stmt], depth: u32) -> bool {
    body.iter().any(|s| match s {
        Stmt::Leave(d) => *d == depth,
        Stmt::If { then, els, .. } => leaves_target(then, depth) || leaves_target(els, depth),
        Stmt::Loop { body } => leaves_target(body, depth),
        Stmt::Block { body } => leaves_target(body, depth + 1),
        _ => false,
    })
}

/// After removing a block, leaves that went past it now count one fewer block.
fn shift_leaves(body: &mut [Stmt], depth: u32) {
    for s in body.iter_mut() {
        match s {
            Stmt::Leave(d) if *d > depth => *d -= 1,
            Stmt::If { then, els, .. } => {
                shift_leaves(then, depth);
                shift_leaves(els, depth);
            }
            Stmt::Loop { body } => shift_leaves(body, depth),
            Stmt::Block { body } => shift_leaves(body, depth + 1),
            _ => {}
        }
    }
}

fn flatten_blocks(body: &mut Vec<Stmt>) {
    let old = std::mem::take(body);
    for mut s in old {
        match &mut s {
            Stmt::If { then, els, .. } => {
                flatten_blocks(then);
                flatten_blocks(els);
            }
            Stmt::Loop { body } | Stmt::Block { body } => flatten_blocks(body),
            _ => {}
        }
        if let Stmt::Block { body: inner } = &mut s
            && !leaves_target(inner, 0)
        {
            let mut inner = std::mem::take(inner);
            shift_leaves(&mut inner, 0);
            body.extend(inner);
            continue;
        }
        body.push(s);
    }
}

fn mark_expr(e: &Expr, read: &mut [bool]) {
    match e {
        Expr::Read(p) => mark_place(p, read, true),
        Expr::Unary(_, a) => mark_expr(a, read),
        Expr::Binary(_, a, b) => {
            mark_expr(a, read);
            mark_expr(b, read);
        }
        Expr::Cast { value, .. } | Expr::ArrayRepeat { value, .. } => mark_expr(value, read),
        Expr::MakeStruct { fields, .. } => fields.iter().for_each(|x| mark_expr(x, read)),
        Expr::MakeArray { items, .. } => items.iter().for_each(|x| mark_expr(x, read)),
        Expr::Call { args, .. } => mark_args(args, read),
        Expr::Select { cond, a, b } => {
            mark_expr(cond, read);
            mark_expr(a, read);
            mark_expr(b, read);
        }
        Expr::BufLoad { index, .. } => mark_expr(index, read),
        Expr::ConstBool(_)
        | Expr::ConstU32(_)
        | Expr::ConstI32(_)
        | Expr::GlobalX
        | Expr::BufLen { .. } => {}
    }
}

fn mark_args(args: &[Arg], read: &mut [bool]) {
    for a in args {
        match a {
            Arg::Value(e) => mark_expr(e, read),
            Arg::Ref(p) => mark_place(p, read, true),
        }
    }
}

fn mark_place(p: &Place, read: &mut [bool], root_read: bool) {
    if root_read && let Var::Local(l) = p.var {
        read[l] = true;
    }
    for s in &p.path {
        if let Step::Index(i) = s {
            mark_expr(i, read);
        }
    }
}

fn mark_stmts(body: &[Stmt], read: &mut [bool]) {
    for s in body {
        match s {
            Stmt::Assign { place, value } => {
                mark_place(place, read, false);
                mark_expr(value, read);
            }
            Stmt::If { cond, then, els } => {
                mark_expr(cond, read);
                mark_stmts(then, read);
                mark_stmts(els, read);
            }
            Stmt::Loop { body } | Stmt::Block { body } => mark_stmts(body, read),
            Stmt::Return(Some(e)) => mark_expr(e, read),
            Stmt::Call { args, .. } => mark_args(args, read),
            Stmt::BufStore { index, value, .. } => {
                mark_expr(index, read);
                mark_expr(value, read);
            }
            _ => {}
        }
    }
}

/// Whether evaluating `e` can change something other than its value: a call that takes a place
/// by reference, or one to a function in `writers`.
fn expr_has_effects(e: &Expr, writers: &HashSet<FuncId>) -> bool {
    match e {
        Expr::Call { func, args } => {
            writers.contains(func)
                || args.iter().any(|a| match a {
                    Arg::Ref(_) => true,
                    Arg::Value(e) => expr_has_effects(e, writers),
                })
        }
        Expr::Unary(_, a) => expr_has_effects(a, writers),
        Expr::Binary(_, a, b) => expr_has_effects(a, writers) || expr_has_effects(b, writers),
        Expr::Cast { value, .. } | Expr::ArrayRepeat { value, .. } => {
            expr_has_effects(value, writers)
        }
        Expr::BufLoad { index, .. } => expr_has_effects(index, writers),
        Expr::MakeStruct { fields, .. } => fields.iter().any(|x| expr_has_effects(x, writers)),
        Expr::MakeArray { items, .. } => items.iter().any(|x| expr_has_effects(x, writers)),
        Expr::Select { cond, a, b } => {
            expr_has_effects(cond, writers)
                || expr_has_effects(a, writers)
                || expr_has_effects(b, writers)
        }
        _ => false,
    }
}

fn drop_dead_assigns(body: &mut Vec<Stmt>, read: &[bool], writers: &HashSet<FuncId>) -> bool {
    let mut changed = false;
    let old = std::mem::take(body);
    for mut s in old {
        match &mut s {
            Stmt::Assign { place, value } => {
                if let Var::Local(l) = place.var
                    && !read[l]
                    && !expr_has_effects(value, writers)
                {
                    changed = true;
                    continue;
                }
            }
            Stmt::If { then, els, .. } => {
                changed |= drop_dead_assigns(then, read, writers);
                changed |= drop_dead_assigns(els, read, writers);
            }
            Stmt::Loop { body } | Stmt::Block { body } => changed |= drop_dead_assigns(body, read, writers),
            _ => {}
        }
        body.push(s);
    }
    changed
}

fn renumber_place(p: &mut Place, map: &[usize]) {
    if let Var::Local(l) = &mut p.var {
        *l = map[*l];
    }
    for s in &mut p.path {
        if let Step::Index(i) = s {
            renumber_expr(i, map);
        }
    }
}

fn renumber_expr(e: &mut Expr, map: &[usize]) {
    match e {
        Expr::Read(p) => renumber_place(p, map),
        Expr::Unary(_, a) => renumber_expr(a, map),
        Expr::Binary(_, a, b) => {
            renumber_expr(a, map);
            renumber_expr(b, map);
        }
        Expr::Cast { value, .. } | Expr::ArrayRepeat { value, .. } => renumber_expr(value, map),
        Expr::MakeStruct { fields, .. } => fields.iter_mut().for_each(|x| renumber_expr(x, map)),
        Expr::MakeArray { items, .. } => items.iter_mut().for_each(|x| renumber_expr(x, map)),
        Expr::Call { args, .. } => renumber_args(args, map),
        Expr::Select { cond, a, b } => {
            renumber_expr(cond, map);
            renumber_expr(a, map);
            renumber_expr(b, map);
        }
        Expr::BufLoad { index, .. } => renumber_expr(index, map),
        _ => {}
    }
}

fn renumber_args(args: &mut [Arg], map: &[usize]) {
    for a in args {
        match a {
            Arg::Value(e) => renumber_expr(e, map),
            Arg::Ref(p) => renumber_place(p, map),
        }
    }
}

fn renumber_stmts(body: &mut [Stmt], map: &[usize]) {
    for s in body {
        match s {
            Stmt::Assign { place, value } => {
                renumber_place(place, map);
                renumber_expr(value, map);
            }
            Stmt::If { cond, then, els } => {
                renumber_expr(cond, map);
                renumber_stmts(then, map);
                renumber_stmts(els, map);
            }
            Stmt::Loop { body } | Stmt::Block { body } => renumber_stmts(body, map),
            Stmt::Return(Some(e)) => renumber_expr(e, map),
            Stmt::Call { args, .. } => renumber_args(args, map),
            Stmt::BufStore { index, value, .. } => {
                renumber_expr(index, map);
                renumber_expr(value, map);
            }
            _ => {}
        }
    }
}

fn remove_dead_locals(f: &mut Function, writers: &HashSet<FuncId>) {
    loop {
        let mut read = vec![false; f.locals.len()];
        mark_stmts(&f.body, &mut read);
        if !drop_dead_assigns(&mut f.body, &read, writers) {
            break;
        }
    }
    // Keep locals that are still mentioned anywhere (read, or written for effect).
    let mut used = vec![false; f.locals.len()];
    mark_stmts(&f.body, &mut used);
    mark_written(&f.body, &mut used);
    let mut map = vec![usize::MAX; f.locals.len()];
    let mut kept = Vec::new();
    for (i, l) in f.locals.iter().enumerate() {
        if used[i] {
            map[i] = kept.len();
            kept.push(l.clone());
        }
    }
    renumber_stmts(&mut f.body, &map);
    f.locals = kept;
}

fn mark_written(body: &[Stmt], used: &mut [bool]) {
    for s in body {
        match s {
            Stmt::Assign { place, .. } => {
                if let Var::Local(l) = place.var {
                    used[l] = true;
                }
            }
            Stmt::If { then, els, .. } => {
                mark_written(then, used);
                mark_written(els, used);
            }
            Stmt::Loop { body } | Stmt::Block { body } => mark_written(body, used),
            _ => {}
        }
    }
}
