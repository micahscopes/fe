//! Share identical immutable word tables within a function. Repeated projections
//! of one CTFE constant can otherwise materialize a private array per use.
use super::renumber_stmts;
use crate::gir::*;
use std::collections::HashMap;

#[derive(Default, Clone, Copy)]
struct Uses {
    read: bool,
    writes: usize,
    borrowed: bool,
}

fn borrow(args: &[Arg], uses: &mut [Uses]) {
    for arg in args {
        if let Arg::Ref(Place {
            var: Var::Local(i), ..
        }) = arg
        {
            uses[*i].borrowed = true;
        }
    }
}

fn record(stmt: &Stmt, uses: &mut [Uses]) {
    stmt.each_expr(&mut |e| {
        visit_expr(e, &mut |x| match x {
            Expr::Read(Place {
                var: Var::Local(i), ..
            }) => uses[*i].read = true,
            Expr::Call { args, .. } => borrow(args, uses),
            _ => {}
        })
    });
    match stmt {
        Stmt::Assign { place, .. } => {
            if let Var::Local(i) = place.var {
                uses[i].writes += 1;
            }
        }
        Stmt::Call { args, .. } => borrow(args, uses),
        Stmt::If { then, els, .. } => {
            for s in then.iter().chain(els) {
                record(s, uses);
            }
        }
        Stmt::Loop { body } | Stmt::Block { body } => {
            for s in body {
                record(s, uses);
            }
        }
        _ => {}
    }
}

fn init(stmt: &Stmt) -> Option<(usize, &[Expr])> {
    match stmt {
        Stmt::Assign {
            place: Place {
                var: Var::Local(i),
                path,
            },
            value:
                Expr::MakeArray {
                    elem: Ty::U32,
                    items,
                },
        } if path.is_empty() => Some((*i, items)),
        _ => None,
    }
}

pub(super) fn share(f: &mut Function) {
    if !f.body.iter().any(|s| init(s).is_some()) {
        return;
    }
    // Only straight-line initializers dominate all subsequent reads. Even a
    // conditional read before initialization may observe the default value.
    let mut uses = vec![Uses::default(); f.locals.len()];
    let mut candidates = Vec::new();
    for stmt in &f.body {
        if let Some((i, items)) = init(stmt)
            && !uses[i].read
            && f.locals[i].ty == Ty::array(Ty::U32, items.len() as u32)
        {
            candidates.push((i, items));
        }
        record(stmt, &mut uses);
    }
    let mut map: Vec<_> = (0..f.locals.len()).collect();
    let mut first = HashMap::new();
    let mut hoist = vec![false; f.locals.len()];
    for (i, items) in candidates {
        if !uses[i].read || uses[i].writes != 1 || uses[i].borrowed {
            continue;
        }
        let words: Option<Vec<_>> = items
            .iter()
            .map(|x| match x {
                Expr::ConstU32(word) => Some(*word),
                _ => None,
            })
            .collect();
        if let Some(words) = words {
            map[i] = *first.entry(words).or_insert(i);
            hoist[i] = map[i] == i;
        }
    }
    if !first.is_empty() {
        // Place closed literal initializers before control flow. They cannot
        // fault, and a path that exits early cannot observe these private
        // writes. Keep every guard, call and dynamic index in source order.
        let mut entry = Vec::with_capacity(first.len());
        let mut rest = Vec::with_capacity(f.body.len());
        for stmt in f.body.drain(..) {
            if let Some((i, _)) = init(&stmt) {
                if map[i] != i {
                    continue;
                }
                if hoist[i] {
                    entry.push(stmt);
                    continue;
                }
            }
            rest.push(stmt);
        }
        entry.append(&mut rest);
        f.body = entry;
        renumber_stmts(&mut f.body, &map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_word(i: usize, word: Expr) -> Stmt {
        Stmt::Assign {
            place: Place::local(i),
            value: Expr::MakeArray {
                elem: Ty::U32,
                items: vec![word],
            },
        }
    }

    fn table(i: usize) -> Stmt {
        init_word(i, Expr::ConstU32(11))
    }

    fn element(i: usize) -> Place {
        Place::local(i).index(Expr::ConstU32(0))
    }

    fn function(body: Vec<Stmt>) -> Function {
        Function {
            name: "tables".into(),
            params: vec![],
            ret: Some(Ty::U32),
            locals: (0..2)
                .map(|i| LocalDecl {
                    name: format!("t{i}"),
                    ty: Ty::array(Ty::U32, 1),
                })
                .collect(),
            body,
        }
    }

    #[test]
    fn first_in_execution_order_wins_and_guards_stay_put() {
        let guard = Stmt::If {
            cond: Expr::ConstBool(false),
            then: vec![Stmt::Fault(50)],
            els: vec![],
        };
        let mut f = function(vec![
            guard.clone(),
            table(1),
            Stmt::Call {
                func: 1,
                args: vec![Arg::Value(Expr::read(element(1)))],
            },
            table(0),
            Stmt::Return(Some(Expr::read(element(0)))),
        ]);
        share(&mut f);
        assert_eq!(
            f.body,
            vec![
                table(1),
                guard,
                Stmt::Call {
                    func: 1,
                    args: vec![Arg::Value(Expr::read(element(1)))]
                },
                Stmt::Return(Some(Expr::read(element(1))))
            ]
        );
    }

    #[test]
    fn preserve_distinct_values_and_storage() {
        let conditional = |stmt| Stmt::If {
            cond: Expr::ConstBool(true),
            then: vec![stmt],
            els: vec![],
        };
        let args = vec![Arg::Ref(element(1))];
        let call = Expr::Call {
            func: 0,
            args: vec![Arg::Ref(element(1))],
        };
        let store = Stmt::Assign {
            place: element(1),
            value: Expr::ConstU32(9),
        };
        let early = Stmt::Call {
            func: 1,
            args: vec![Arg::Value(Expr::read(element(1)))],
        };
        for body in [
            vec![table(0), init_word(1, Expr::ConstU32(12))],
            vec![init_word(0, call.clone()), init_word(1, call.clone())],
            vec![table(0), conditional(table(1))],
            vec![table(0), conditional(early), table(1)],
            vec![table(0), store.clone(), table(1)],
            vec![
                table(0),
                table(1),
                Stmt::Loop {
                    body: vec![conditional(store), Stmt::Break],
                },
            ],
            vec![
                table(0),
                table(1),
                Stmt::Block {
                    body: vec![Stmt::Call { func: 0, args }],
                },
            ],
            vec![
                table(0),
                table(1),
                Stmt::Return(Some(Expr::bin(BinOp::Add, call, Expr::ConstU32(1)))),
            ],
        ] {
            let mut body = body;
            body.insert(
                body.len() - usize::from(matches!(body.last(), Some(Stmt::Return(_)))),
                Stmt::Call {
                    func: 1,
                    args: vec![
                        Arg::Value(Expr::read(element(0))),
                        Arg::Value(Expr::read(element(1))),
                    ],
                },
            );
            let mut f = function(body.clone());
            share(&mut f);
            assert_eq!(f.body, body);
        }
    }
}
