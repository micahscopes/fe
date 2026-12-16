//! A generated entry can select a row of a literal table by a computed
//! constant. Resolve the projection before dead-local elimination, so
//! neither the full table nor its indexing machinery reaches the shader.
use crate::gir::*;
use std::collections::HashMap;

#[derive(Default)]
struct Facts<'a> {
    words: HashMap<usize, Val>,
    tables: HashMap<usize, &'a [Expr]>,
}

fn literal(e: &Expr) -> bool {
    match e {
        Expr::ConstU32(_) | Expr::ConstI32(_) | Expr::ConstBool(_) => true,
        Expr::MakeArray { items, .. } => items.iter().all(literal),
        Expr::MakeStruct { fields, .. } => fields.iter().all(literal),
        Expr::ArrayRepeat { value, .. } => literal(value),
        _ => false,
    }
}

impl Facts<'_> {
    fn eval(&self, e: &Expr) -> Option<Val> {
        match e {
            Expr::ConstU32(x) => Some(Val::U32(*x)),
            Expr::ConstI32(x) => Some(Val::I32(*x)),
            Expr::ConstBool(x) => Some(Val::Bool(*x)),
            Expr::Read(Place {
                var: Var::Local(i),
                path,
            }) if path.is_empty() => self.words.get(i).cloned(),
            Expr::Binary(op, a, b) => crate::interp::binary(*op, self.eval(a)?, self.eval(b)?).ok(),
            _ => None,
        }
    }

    fn replace(&self, e: &mut Expr) {
        let Expr::Read(Place {
            var: Var::Local(i),
            path,
        }) = e
        else {
            return;
        };
        let [Step::Index(index)] = path.as_slice() else {
            return;
        };
        let Some(Val::U32(k)) = self.eval(index) else {
            return;
        };
        if let Some(item) = self.tables.get(i).and_then(|rows| rows.get(k as usize)) {
            *e = item.clone();
        }
    }
}

// Only propagate along a straight line. An unknown branch, call or
// transfer ends the prefix. No fact can cross an aliasing write.
pub(super) fn project(f: &mut Function) -> bool {
    if !f.body.iter().any(|s| {
        matches!(
            s,
            Stmt::Assign {
                value: Expr::MakeArray { .. },
                ..
            }
        )
    }) {
        return false;
    }
    let mut facts = Facts::default();
    let mut folded = false;
    for stmt in &mut f.body {
        // A direct call consumes its arguments before executing its body.
        // Do not substitute across a nested call in any argument or index.
        let mut calls = 0;
        stmt.each_expr(&mut |e| {
            visit_expr(e, &mut |x| {
                if matches!(x, Expr::Call { .. }) {
                    calls += 1;
                }
            })
        });
        if calls != 0 || matches!(stmt, Stmt::Call { .. }) {
            let args = match stmt {
                Stmt::Call { args, .. } if calls == 0 => args,
                Stmt::Return(Some(Expr::Call { args, .. }))
                | Stmt::Assign {
                    value: Expr::Call { args, .. },
                    ..
                } if calls == 1 => args,
                _ => break,
            };
            for arg in args {
                if let Arg::Value(e) = arg {
                    facts.replace(e);
                }
            }
            break;
        }
        match stmt {
            Stmt::Assign {
                place:
                    Place {
                        var: Var::Local(i),
                        path,
                    },
                value,
            } if path.is_empty() => {
                facts.replace(value);
                let scalar = facts.eval(value);
                facts.words.remove(i);
                facts.tables.remove(i);
                if let Some(v) = scalar {
                    facts.words.insert(*i, v);
                } else if let Expr::MakeArray { items, .. } = value
                    && items.iter().all(literal)
                {
                    facts.tables.insert(*i, items);
                }
            }
            Stmt::If { cond, then, els } => {
                let Some(Val::Bool(test)) = facts.eval(cond) else {
                    break;
                };
                *cond = Expr::ConstBool(test);
                folded = true;
                if !(if test { then } else { els }).is_empty() {
                    break;
                }
            }
            Stmt::Return(Some(e)) => {
                facts.replace(e);
                break;
            }
            _ => break,
        }
    }
    folded
}
