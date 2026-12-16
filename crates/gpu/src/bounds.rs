//! Context-sensitive unsigned bounds for acyclic, by-value exchange helpers.
//! Unknown calls, control transfers or exhausted analysis budget cancel the pass.
//! Each guard must be impossible in every calling context of the same body.
use crate::gir::*;

#[derive(Clone, Debug)]
enum Value {
    Unknown,
    Word(u32, u32),
    Fields(Vec<Value>),
}
use Value::*;

impl Value {
    fn join(&self, other: &Self) -> Self {
        match (self, other) {
            (Word(a, b), Word(c, d)) => Word(*a.min(c), *b.max(d)),
            (Fields(a), Fields(b)) if a.len() == b.len() => {
                Fields(a.iter().zip(b).map(|(x, y)| x.join(y)).collect())
            }
            _ => Unknown,
        }
    }
}

fn binary(op: BinOp, a: Value, b: Value) -> Value {
    let (Word(l, h), Word(m, n)) = (a, b) else {
        return Unknown;
    };
    match op {
        BinOp::Add if h.checked_add(n).is_some() => Word(l + m, h + n),
        BinOp::Sub if l >= n => Word(l - n, h - m),
        BinOp::Mul if h.checked_mul(n).is_some() => Word(l * m, h * n),
        BinOp::RemNonZero if m > 0 => Word(0, h.min(n - 1)),
        BinOp::And => Word(0, h.min(n)),
        BinOp::Shr if n < 32 => Word(l >> n, h >> m),
        _ => Word(0, u32::MAX),
    }
}

#[derive(Clone)]
struct Env {
    args: Vec<Value>,
    locals: Vec<Value>,
}

impl Env {
    fn read(&self, p: &Place) -> Value {
        let mut v = match p.var {
            Var::Param(i) => &self.args[i],
            Var::Local(i) => &self.locals[i],
        };
        for step in &p.path {
            match (v, step) {
                (Fields(f), Step::Field(i)) => v = &f[*i],
                _ => return Unknown,
            }
        }
        v.clone()
    }
    fn atom(&self, e: &Expr) -> Value {
        match e {
            Expr::ConstU32(v) => Word(*v, *v),
            Expr::Read(p) if p.path.iter().all(|s| matches!(s, Step::Field(_))) => self.read(p),
            _ => Unknown,
        }
    }
}

struct Analysis<'a> {
    module: &'a Module,
    safe: Vec<Vec<bool>>,
    fuel: usize,
}

impl Analysis<'_> {
    fn call(&mut self, id: usize, args: Vec<Value>, depth: usize) -> Option<Value> {
        if depth > 48 {
            return None;
        }
        let f = &self.module.functions[id];
        if f.params.iter().any(|p| p.by_ref) {
            return None;
        }
        let mut env = Env {
            args,
            locals: vec![Unknown; f.locals.len()],
        };
        let mut result = None;
        self.walk(id, &f.body, &mut env, &mut result, &mut 0, depth)?;
        Some(result.unwrap_or(Unknown))
    }

    fn eval(&mut self, e: &Expr, env: &Env, depth: usize) -> Option<Value> {
        self.fuel = self.fuel.checked_sub(1)?;
        let mut sub = |x: &Expr| self.eval(x, env, depth);
        Some(match e {
            Expr::Read(p) => {
                for s in &p.path {
                    if let Step::Index(i) = s {
                        sub(i)?;
                    }
                }
                env.read(p)
            }
            Expr::ConstU32(x) => Word(*x, *x),
            Expr::ConstI32(_) | Expr::ConstBool(_) => Unknown,
            Expr::GlobalX | Expr::BufLen { .. } => Word(0, u32::MAX),
            Expr::BufLoad { index, elem, .. } => {
                sub(index)?;
                if *elem == Ty::U32 {
                    Word(0, u32::MAX)
                } else {
                    Unknown
                }
            }
            Expr::Unary(_, x)
            | Expr::Cast { value: x, .. }
            | Expr::ArrayRepeat { value: x, .. } => {
                sub(x)?;
                Unknown
            }
            Expr::Binary(op, a, b) => binary(*op, sub(a)?, sub(b)?),
            Expr::MakeStruct { fields, .. } => {
                // Keep flat records only. Recursive pairs could otherwise expand
                // exponentially even in a short sequence of assignments.
                let values: Vec<_> = fields.iter().map(sub).collect::<Option<_>>()?;
                if values.len() <= 8 && !values.iter().any(|v| matches!(v, Fields(_))) {
                    Fields(values)
                } else {
                    Unknown
                }
            }
            Expr::MakeArray { items, .. } => {
                for x in items {
                    sub(x)?;
                }
                Unknown
            }
            Expr::Select { cond, a, b } => {
                sub(cond)?;
                sub(a)?.join(&sub(b)?)
            }
            Expr::Call { func, args } => {
                let inputs = args
                    .iter()
                    .map(|a| match a {
                        Arg::Value(x) => sub(x),
                        _ => None,
                    })
                    .collect::<Option<_>>()?;
                self.call(*func, inputs, depth + 1)?
            }
        })
    }

    fn walk(
        &mut self,
        id: usize,
        body: &[Stmt],
        env: &mut Env,
        result: &mut Option<Value>,
        index: &mut usize,
        depth: usize,
    ) -> Option<()> {
        // For t = x + y immediately followed by t < x, the upper
        // bounds rule out wrap even when the two ranges overlap.
        let mut sum: Option<(&Place, &Expr)> = None;
        for stmt in body {
            self.fuel = self.fuel.checked_sub(1)?;
            let last = sum.take();
            match stmt {
                Stmt::Assign { place, value } => {
                    let Var::Local(i) = place.var else {
                        return None;
                    };
                    if !place.path.is_empty() {
                        return None;
                    }
                    let v = self.eval(value, env, depth)?;
                    if let Expr::Binary(BinOp::Add, x, y) = value
                        && let (Word(_, h), Word(_, n)) = (env.atom(x), env.atom(y))
                        && h.checked_add(n).is_some()
                        && !matches!(&**x,Expr::Read(p) if p.var==place.var)
                    {
                        sum = Some((place, x));
                    }
                    env.locals[i] = v;
                }
                Stmt::If { cond, then, els } => {
                    self.eval(cond, env, depth)?;
                    let mut left = env.clone();
                    let mut right = env.clone();
                    let slot = *index;
                    *index += 1;
                    let mut impossible = false;
                    if let Expr::Binary(op, a, b) = cond
                        && let (Word(l, h), Word(m, n)) = (env.atom(a), env.atom(b))
                    {
                        impossible = match op {
                            BinOp::Gt => h <= m,
                            BinOp::Lt => {
                                l >= n
                                    || last.is_some_and(|(p, x)| {
                                        matches!(&**a,Expr::Read(q) if p==q) && x == &**b
                                    })
                            }
                            _ => false,
                        };
                        if *op == BinOp::Ge
                            && m == n
                            && l < m
                            && m <= h
                            && let Expr::Read(Place {
                                var: Var::Local(i),
                                path,
                            }) = &**a
                            && path.is_empty()
                        {
                            left.locals[*i] = Word(m, h);
                            right.locals[*i] = Word(l, m - 1);
                        }
                    }
                    let safe = &mut self.safe[id];
                    if safe.len() <= slot {
                        safe.resize(slot + 1, true);
                    }
                    safe[slot] &=
                        impossible && matches!(then.as_slice(), [Stmt::Fault(_)]) && els.is_empty();
                    self.walk(id, then, &mut left, result, index, depth)?;
                    self.walk(id, els, &mut right, result, index, depth)?;
                    for ((out, x), y) in env.locals.iter_mut().zip(left.locals).zip(right.locals) {
                        *out = x.join(&y);
                    }
                }
                Stmt::Return(Some(x)) => {
                    let v = self.eval(x, env, depth)?;
                    *result = Some(match result {
                        Some(old) => old.join(&v),
                        None => v,
                    });
                }
                Stmt::Fault(_) | Stmt::Return(None) => {}
                Stmt::Call { func, args } => {
                    let inputs = args
                        .iter()
                        .map(|a| match a {
                            Arg::Value(x) => self.eval(x, env, depth),
                            _ => None,
                        })
                        .collect::<Option<_>>()?;
                    self.call(*func, inputs, depth + 1)?;
                }
                _ => return None,
            }
        }
        Some(())
    }
}

fn prune(body: &mut Vec<Stmt>, safe: &mut std::slice::Iter<'_, bool>) {
    body.retain_mut(|stmt| {
        if let Stmt::If { then, els, .. } = stmt {
            let remove = *safe.next().unwrap();
            prune(then, safe);
            prune(els, safe);
            !remove
        } else {
            true
        }
    });
}

pub(crate) fn optimize(m: &Module, root: FuncId) -> Option<Module> {
    let mut a = Analysis {
        module: m,
        safe: vec![vec![]; m.functions.len()],
        fuel: 50000,
    };
    let args = m.functions[root]
        .params
        .iter()
        .map(|p| {
            if p.ty == Ty::U32 {
                Word(0, u32::MAX)
            } else {
                Unknown
            }
        })
        .collect();
    a.call(root, args, 0)?;
    if !a.safe.iter().flatten().any(|x| *x) {
        return None;
    }
    let mut out = m.clone();
    for (f, safe) in out.functions.iter_mut().zip(a.safe) {
        if !safe.is_empty() {
            prune(&mut f.body, &mut safe.iter());
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_increment_needs_every_call_site() {
        let read = Expr::read(Place::param(0));
        let param = Param {
            name: "x".into(),
            ty: Ty::U32,
            by_ref: false,
        };
        let helper = Function {
            name: "inc".into(),
            params: vec![param.clone()],
            ret: Some(Ty::U32),
            locals: vec![LocalDecl {
                name: "sum".into(),
                ty: Ty::U32,
            }],
            body: vec![
                Stmt::Assign {
                    place: Place::local(0),
                    value: Expr::bin(BinOp::Add, read.clone(), Expr::ConstU32(1)),
                },
                Stmt::If {
                    cond: Expr::bin(BinOp::Lt, Expr::read(Place::local(0)), read.clone()),
                    then: vec![Stmt::Fault(17)],
                    els: vec![],
                },
                Stmt::Return(Some(Expr::read(Place::local(0)))),
            ],
        };
        let call = |x| Stmt::Call {
            func: 1,
            args: vec![Arg::Value(x)],
        };
        let limited = Expr::bin(BinOp::RemNonZero, read.clone(), Expr::ConstU32(2013265921));
        let root = Function {
            name: "root".into(),
            params: vec![param],
            ret: None,
            locals: vec![],
            body: vec![call(limited), Stmt::Return(None)],
        };
        let mut m = Module {
            functions: vec![root, helper],
            ..Default::default()
        };
        assert_eq!(optimize(&m, 0).unwrap().functions[1].body.len(), 2);
        for x in [read, Expr::ConstU32(u32::MAX)] {
            for i in [0, 1] {
                m.functions[0].body.insert(i, call(x.clone()));
                assert!(optimize(&m, 0).is_none());
                m.functions[0].body.remove(i);
            }
        }
        m.functions[1].params[0].by_ref = true;
        assert!(optimize(&m, 0).is_none());
    }
}
