//! Unit tests for the GIR data types, the interpreter, the block-graph
//! structuring and the WGSL printer.

use crate::gir::*;
use crate::interp::{EvalError, Session, run};
use crate::structure::{Cfg, CfgBlock, StructureError, Term, structure};
use crate::wgsl::print_module;

// ---------- helpers ----------

fn c(v: u32) -> Expr {
    Expr::ConstU32(v)
}
fn l(i: usize) -> Expr {
    Expr::Read(Place::local(i))
}
fn p(i: usize) -> Expr {
    Expr::Read(Place::param(i))
}
fn set(i: usize, e: Expr) -> Stmt {
    Stmt::Assign {
        place: Place::local(i),
        value: e,
    }
}
fn add(a: Expr, b: Expr) -> Expr {
    Expr::bin(BinOp::Add, a, b)
}
fn lt(a: Expr, b: Expr) -> Expr {
    Expr::bin(BinOp::Lt, a, b)
}
fn eq(a: Expr, b: Expr) -> Expr {
    Expr::bin(BinOp::Eq, a, b)
}
fn gt(a: Expr, b: Expr) -> Expr {
    Expr::bin(BinOp::Gt, a, b)
}

/// Parse and validate WGSL with naga; returns naga's rewriting.
fn naga_roundtrip(src: &str) -> Result<String, String> {
    let module = naga::front::wgsl::parse_str(src)
        .map_err(|e| format!("{}\n{src}", e.emit_to_string(src)))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map_err(|e| format!("{e:?}\n{src}"))?;
    naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
        .map_err(|e| format!("{e:?}"))
}

fn local(name: &str, ty: Ty) -> LocalDecl {
    LocalDecl {
        name: name.into(),
        ty,
    }
}

fn blk(stmts: Vec<Stmt>, term: Term) -> CfgBlock {
    CfgBlock { stmts, term }
}

fn br(cond: Expr, a: usize, b: usize) -> Term {
    Term::Branch {
        cond,
        then_bb: a,
        else_bb: b,
    }
}

/// Run a block graph directly.
fn run_cfg(
    module: &Module,
    fid: FuncId,
    cfg: &Cfg,
    args: Vec<Val>,
) -> Result<Option<Val>, EvalError> {
    let mut s = Session::new(module, fid, args);
    let mut b = cfg.entry;
    for _ in 0..100_000 {
        let blk = &cfg.blocks[b];
        s.exec(&blk.stmts)?;
        match &blk.term {
            Term::Goto(t) => b = *t,
            Term::Branch {
                cond,
                then_bb,
                else_bb,
            } => {
                b = match s.eval(cond)? {
                    Val::Bool(true) => *then_bb,
                    Val::Bool(false) => *else_bb,
                    v => panic!("bad condition {v:?}"),
                }
            }
            Term::Return(e) => {
                return match e {
                    Some(e) => Ok(Some(s.eval(e)?)),
                    None => Ok(None),
                };
            }
        }
    }
    Err(EvalError::OutOfFuel)
}

struct Case {
    module: Module,
    fid: FuncId,
    cfg: Cfg,
    stats: crate::structure::StructureStats,
    wgsl: String,
}

/// Structure `cfg` as the body of `fn f(x: u32, y: u32) -> u32` with `nlocals` u32 locals,
/// check it against the graph on `inputs`, and validate the printed WGSL.
fn check_cfg(name: &str, nlocals: usize, cfg: Cfg, inputs: &[(u32, u32)]) -> Case {
    let mut locals: Vec<LocalDecl> = (0..nlocals)
        .map(|i| local(&format!("v{i}"), Ty::U32))
        .collect();
    let (body, stats) = structure(name, &cfg, &mut locals).expect("structure");
    let mut module = Module::default();
    let fid = module.add_function(Function {
        name: name.into(),
        params: vec![
            Param {
                name: "x".into(),
                ty: Ty::U32,
                by_ref: false,
            },
            Param {
                name: "y".into(),
                ty: Ty::U32,
                by_ref: false,
            },
        ],
        ret: Some(Ty::U32),
        locals,
        body,
    });
    for &(x, y) in inputs {
        let args = vec![Val::U32(x), Val::U32(y)];
        let want = run_cfg(&module, fid, &cfg, args.clone()).expect("graph run");
        let got = run(&module, fid, args).expect("gir run").ret;
        assert_eq!(
            want, got,
            "{name}: x={x} y={y}\n{:#?}",
            module.functions[fid].body
        );
    }
    let wgsl = print_module(&module).expect("print");
    if std::env::var_os("GIR_DUMP").is_some() {
        eprintln!("{name}:\n{wgsl}");
    }
    naga_roundtrip(&wgsl).unwrap_or_else(|e| panic!("{name}: naga rejected the output:\n{e}"));
    Case {
        module,
        fid,
        cfg,
        stats,
        wgsl,
    }
}

fn inputs() -> Vec<(u32, u32)> {
    let mut v = Vec::new();
    for x in 0..12 {
        for y in [0, 1, 2, 5, 9] {
            v.push((x, y));
        }
    }
    v
}

// ---------- interpreter ----------

fn simple_module(ret: Ty, expr: Expr) -> (Module, FuncId) {
    let mut m = Module::default();
    let f = m.add_function(Function {
        name: "f".into(),
        params: vec![],
        ret: Some(ret),
        locals: vec![],
        body: vec![Stmt::Return(Some(expr))],
    });
    (m, f)
}

#[test]
fn interp_wraps_and_shifts() {
    let (m, f) = simple_module(Ty::U32, add(c(u32::MAX), c(2)));
    assert_eq!(run(&m, f, vec![]).unwrap().ret, Some(Val::U32(1)));
    let (m, f) = simple_module(Ty::U32, Expr::bin(BinOp::Mul, c(65536), c(65537)));
    assert_eq!(run(&m, f, vec![]).unwrap().ret, Some(Val::U32(65536)));
    let (m, f) = simple_module(Ty::I32, Expr::bin(BinOp::Shr, Expr::ConstI32(-16), c(2)));
    assert_eq!(run(&m, f, vec![]).unwrap().ret, Some(Val::I32(-4)));
    let (m, f) = simple_module(Ty::U32, Expr::bin(BinOp::Shr, c(0x8000_0000), c(31)));
    assert_eq!(run(&m, f, vec![]).unwrap().ret, Some(Val::U32(1)));
    let (m, f) = simple_module(Ty::U32, Expr::bin(BinOp::Shl, c(1), c(32)));
    assert_eq!(run(&m, f, vec![]), Err(EvalError::ShiftCount(32)));
    let (m, f) = simple_module(Ty::U32, Expr::bin(BinOp::DivNonZero, c(1), c(0)));
    assert_eq!(run(&m, f, vec![]), Err(EvalError::DivByZero));
    let (m, f) = simple_module(
        Ty::Bool,
        Expr::bin(BinOp::Lt, Expr::ConstI32(-1), Expr::ConstI32(1)),
    );
    assert_eq!(run(&m, f, vec![]).unwrap().ret, Some(Val::Bool(true)));
    let (m, f) = simple_module(
        Ty::U32,
        Expr::Cast {
            to: Ty::U32,
            value: Box::new(Expr::ConstI32(-1)),
        },
    );
    assert_eq!(run(&m, f, vec![]).unwrap().ret, Some(Val::U32(u32::MAX)));
}

#[test]
fn interp_by_ref_and_arrays() {
    // fn bump(a: ref [u32; 3], i: u32) { a[i] = a[i] + 1 }
    // fn main(v: [u32; 3]) -> [u32; 3] { var w = v; bump(&w, 1); bump(&w, 1); return w }
    let mut m = Module::default();
    let arr = Ty::array(Ty::U32, 3);
    let bump = m.add_function(Function {
        name: "bump".into(),
        params: vec![
            Param {
                name: "a".into(),
                ty: arr.clone(),
                by_ref: true,
            },
            Param {
                name: "i".into(),
                ty: Ty::U32,
                by_ref: false,
            },
        ],
        ret: None,
        locals: vec![],
        body: vec![Stmt::Assign {
            place: Place::param(0).index(p(1)),
            value: add(Expr::Read(Place::param(0).index(p(1))), c(1)),
        }],
    });
    let main = m.add_function(Function {
        name: "main".into(),
        params: vec![Param {
            name: "v".into(),
            ty: arr.clone(),
            by_ref: false,
        }],
        ret: Some(arr.clone()),
        locals: vec![local("w", arr.clone())],
        body: vec![
            Stmt::Assign {
                place: Place::local(0),
                value: p(0),
            },
            Stmt::Call {
                func: bump,
                args: vec![Arg::Ref(Place::local(0)), Arg::Value(c(1))],
            },
            Stmt::Call {
                func: bump,
                args: vec![Arg::Ref(Place::local(0)), Arg::Value(c(1))],
            },
            Stmt::Return(Some(l(0))),
        ],
    });
    let out = run(
        &m,
        main,
        vec![Val::Array(vec![Val::U32(1), Val::U32(2), Val::U32(3)])],
    )
    .unwrap();
    assert_eq!(
        out.ret,
        Some(Val::Array(vec![Val::U32(1), Val::U32(4), Val::U32(3)]))
    );
    // by-ref entry parameter is reported back
    let out = run(
        &m,
        bump,
        vec![
            Val::Array(vec![Val::U32(0), Val::U32(0), Val::U32(0)]),
            Val::U32(2),
        ],
    )
    .unwrap();
    assert_eq!(
        out.refs[0],
        Some(Val::Array(vec![Val::U32(0), Val::U32(0), Val::U32(1)]))
    );
    // an index outside the array is an error, not a wrap
    let err = run(
        &m,
        bump,
        vec![
            Val::Array(vec![Val::U32(0), Val::U32(0), Val::U32(0)]),
            Val::U32(3),
        ],
    );
    assert!(matches!(err, Err(EvalError::OutOfRange { .. })));
    // the printed text is valid WGSL
    let text = print_module(&m).unwrap();
    assert!(text.contains("ptr<function, array<u32, 3>>"), "{text}");
    naga_roundtrip(&text).unwrap();
}

#[test]
fn block_leave_depth_counts_blocks_only() {
    // Block { Block { Loop { Leave(1) } } ; return 1 } ; return 2   (Leave(1) leaves the outer block)
    let mut m = Module::default();
    let f = m.add_function(Function {
        name: "f".into(),
        params: vec![],
        ret: Some(Ty::U32),
        locals: vec![],
        body: vec![
            Stmt::Block {
                body: vec![
                    Stmt::Block {
                        body: vec![Stmt::Loop {
                            body: vec![Stmt::Leave(1)],
                        }],
                    },
                    Stmt::Return(Some(c(1))),
                ],
            },
            Stmt::Return(Some(c(2))),
        ],
    });
    assert_eq!(run(&m, f, vec![]).unwrap().ret, Some(Val::U32(2)));
    // The printer must pass the exit through the loop and the inner switch with flags.
    let text = print_module(&m).unwrap();
    naga_roundtrip(&text).unwrap();
}

#[test]
fn break_from_block_inside_loop_uses_a_flag() {
    // loop { Block { if x == 3 { Break } ; Leave(0) } ; i = i + 1 } ; return i
    let mut m = Module::default();
    let f = m.add_function(Function {
        name: "f".into(),
        params: vec![Param {
            name: "x".into(),
            ty: Ty::U32,
            by_ref: false,
        }],
        ret: Some(Ty::U32),
        locals: vec![local("i", Ty::U32)],
        body: vec![
            Stmt::Loop {
                body: vec![
                    Stmt::Block {
                        body: vec![
                            Stmt::If {
                                cond: eq(l(0), p(0)),
                                then: vec![Stmt::Break],
                                els: vec![],
                            },
                            Stmt::Leave(0),
                        ],
                    },
                    set(0, add(l(0), c(1))),
                ],
            },
            Stmt::Return(Some(l(0))),
        ],
    });
    for x in 0..5 {
        assert_eq!(
            run(&m, f, vec![Val::U32(x)]).unwrap().ret,
            Some(Val::U32(x))
        );
    }
    let (text, stats) = crate::wgsl::print_module_with_stats(&m).unwrap();
    assert_eq!(stats.flag_exits, 1, "{text}");
    naga_roundtrip(&text).unwrap();
}

fn call(func: FuncId, args: Vec<Expr>) -> Expr {
    Expr::Call {
        func,
        args: args.into_iter().map(Arg::Value).collect(),
    }
}

/// `inner` faults for 0; `outer` calls it in a loop and in a condition; `top` calls `outer`;
/// `pure` calls nothing that can fault.
fn fault_module() -> (Module, [FuncId; 4]) {
    let mut m = Module::default();
    let param = |name: &str| Param {
        name: name.into(),
        ty: Ty::U32,
        by_ref: false,
    };
    let inner = m.add_function(Function {
        name: "inner".into(),
        params: vec![param("x")],
        ret: Some(Ty::U32),
        locals: vec![],
        body: vec![
            Stmt::If {
                cond: eq(p(0), c(0)),
                then: vec![Stmt::Fault(FaultKind::DivisionByZero.code())],
                els: vec![],
            },
            Stmt::Return(Some(p(0))),
        ],
    });
    let outer = m.add_function(Function {
        name: "outer".into(),
        params: vec![param("x")],
        ret: Some(Ty::U32),
        locals: vec![local("y", Ty::U32), local("i", Ty::U32)],
        body: vec![
            Stmt::Loop {
                body: vec![
                    Stmt::If {
                        cond: Expr::bin(BinOp::Ge, l(1), c(3)),
                        then: vec![Stmt::Break],
                        els: vec![],
                    },
                    set(0, call(inner, vec![Expr::bin(BinOp::Sub, p(0), l(1))])),
                    set(1, add(l(1), c(1))),
                ],
            },
            Stmt::If {
                cond: gt(call(inner, vec![l(0)]), c(100)),
                then: vec![set(0, c(100))],
                els: vec![],
            },
            Stmt::Return(Some(l(0))),
        ],
    });
    let top = m.add_function(Function {
        name: "top".into(),
        params: vec![],
        ret: None,
        locals: vec![],
        body: vec![Stmt::Call {
            func: outer,
            args: vec![Arg::Value(c(7))],
        }],
    });
    let pure = m.add_function(Function {
        name: "pure".into(),
        params: vec![param("a")],
        ret: Some(Ty::U32),
        locals: vec![],
        body: vec![Stmt::Return(Some(add(p(0), c(1))))],
    });
    (m, [inner, outer, top, pure])
}

#[test]
fn fault_is_a_result_of_the_interpreter() {
    let (m, [inner, outer, _, _]) = fault_module();
    assert!(m.has_fault());
    assert_eq!(
        run(&m, inner, vec![Val::U32(3)]).unwrap().ret,
        Some(Val::U32(3))
    );
    assert_eq!(
        run(&m, inner, vec![Val::U32(0)]),
        Err(EvalError::Fault(0x12))
    );
    // `outer(5)` calls `inner(5)`, `inner(4)`, `inner(3)`; `outer(2)` reaches `inner(0)` in the loop.
    assert_eq!(
        run(&m, outer, vec![Val::U32(5)]).unwrap().ret,
        Some(Val::U32(3))
    );
    assert_eq!(
        run(&m, outer, vec![Val::U32(2)]),
        Err(EvalError::Fault(0x12))
    );
}

#[test]
fn printer_propagates_faults_through_calls_and_loops() {
    let (m, ids) = fault_module();
    assert_eq!(m.may_fault(), vec![true, true, true, false]);
    let _ = ids;
    let text = print_module(&m).unwrap();
    naga_roundtrip(&text).unwrap();
    assert!(text.contains("var<private> fault: u32;"), "{text}");
    assert!(text.contains("fault = 18u;"), "{text}");
    // A condition that calls `inner` is stored and tested before the branch.
    assert!(text.contains("let cond = "), "{text}");
    // The function that cannot fault has no test: its text is the four lines of its body.
    let pure_fn = text
        .split("fn pure_(")
        .nth(1)
        .or_else(|| text.split("fn pure(").nth(1))
        .unwrap();
    assert!(!pure_fn.contains("fault"), "{text}");
}

#[test]
fn module_without_a_fault_prints_nothing_about_faults() {
    let (mut m, [_, _, _, pure]) = fault_module();
    m.functions.truncate(pure + 1);
    m.functions.drain(0..3);
    assert_eq!(m.may_fault(), vec![false]);
    let text = print_module(&m).unwrap();
    naga_roundtrip(&text).unwrap();
    assert!(!text.contains("fault"), "{text}");
    assert!(!text.contains("@group(1)"), "{text}");
}

#[test]
fn compute_entry_validates() {
    let mut m = Module::default();
    let sid = m.add_struct(
        "Pair",
        vec![("lo".into(), Ty::U32), ("hi".into(), Ty::array(Ty::U32, 2))],
    );
    let k = m.add_function(Function {
        name: "k".into(),
        params: vec![
            Param {
                name: "a".into(),
                ty: Ty::Struct(sid),
                by_ref: false,
            },
            Param {
                name: "b".into(),
                ty: Ty::U32,
                by_ref: false,
            },
        ],
        ret: Some(Ty::Struct(sid)),
        locals: vec![],
        body: vec![Stmt::Return(Some(Expr::MakeStruct {
            id: sid,
            fields: vec![
                add(Expr::Read(Place::param(0).field(0)), p(1)),
                Expr::ArrayRepeat {
                    elem: Ty::U32,
                    len: 2,
                    value: Box::new(c(0)),
                },
            ],
        }))],
    });
    m.entry = Some(ComputeEntry { kernel: k });
    let text = print_module(&m).unwrap();
    naga_roundtrip(&text).unwrap();
}

// ---------- structuring ----------

#[test]
fn diamond() {
    // b0: if x < 5 -> b1 else b2 ; b1: v0 = 1 ; b2: v0 = 2 ; b3: return v0 + y
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![], br(lt(p(0), c(5)), 1, 2)),
            blk(vec![set(0, c(1))], Term::Goto(3)),
            blk(vec![set(0, c(2))], Term::Goto(3)),
            blk(vec![], Term::Return(Some(add(l(0), p(1))))),
        ],
    };
    let case = check_cfg("diamond", 1, cfg, &inputs());
    assert_eq!(case.stats.flag_exits, 0);
    assert_eq!(case.stats.emitted_blocks, 4);
}

#[test]
fn nested_diamonds() {
    // if x < 8 { if y < 3 { v0 = 1 } else { v0 = 2 } ; v1 = v0 + 10 } else { v1 = 5 } ; return v1
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![], br(lt(p(0), c(8)), 1, 6)),
            blk(vec![], br(lt(p(1), c(3)), 2, 3)),
            blk(vec![set(0, c(1))], Term::Goto(4)),
            blk(vec![set(0, c(2))], Term::Goto(4)),
            blk(vec![set(1, add(l(0), c(10)))], Term::Goto(5)),
            blk(vec![], Term::Return(Some(l(1)))),
            blk(vec![set(1, c(5))], Term::Goto(5)),
        ],
    };
    let case = check_cfg("nested_diamonds", 2, cfg, &inputs());
    assert_eq!(case.stats.flag_exits, 0);
}

#[test]
fn short_circuit_with_shared_false_block() {
    // if x > 1 && y > 1 { v0 = 1 } else { v0 = 0 } ; return v0
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![], br(gt(p(0), c(1)), 1, 3)),
            blk(vec![], br(gt(p(1), c(1)), 2, 3)),
            blk(vec![set(0, c(1))], Term::Goto(4)),
            blk(vec![set(0, c(0))], Term::Goto(4)),
            blk(vec![], Term::Return(Some(l(0)))),
        ],
    };
    let case = check_cfg("short_circuit", 1, cfg, &inputs());
    assert_eq!(case.stats.flag_exits, 0);
}

fn while_cfg() -> Cfg {
    // v0 = i, v1 = acc ; while i < x { acc += i ; i += 1 } ; return acc + y
    Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![set(0, c(0)), set(1, c(0))], Term::Goto(1)),
            blk(vec![], br(lt(l(0), p(0)), 2, 3)),
            blk(
                vec![set(1, add(l(1), l(0))), set(0, add(l(0), c(1)))],
                Term::Goto(1),
            ),
            blk(vec![], Term::Return(Some(add(l(1), p(1))))),
        ],
    }
}

#[test]
fn while_loop() {
    let case = check_cfg("while_loop", 2, while_cfg(), &inputs());
    assert_eq!(case.stats.flag_exits, 0);
    assert_eq!(case.stats.loops, 1);
    assert_eq!(case.stats.breakable_blocks, 0, "{}", case.wgsl);
}

#[test]
fn loop_with_break_and_continue() {
    // i = 0 ; acc = 0
    // loop { if !(i < 10) break ; i += 1 ; if i == 3 continue ; if i > x break ; acc += i }
    // return acc + y
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![set(0, c(0)), set(1, c(0))], Term::Goto(1)),
            blk(vec![], br(lt(l(0), c(10)), 2, 6)),
            blk(vec![set(0, add(l(0), c(1)))], br(eq(l(0), c(3)), 1, 4)),
            blk(vec![], Term::Goto(1)), // unreachable on purpose
            blk(vec![], br(gt(l(0), p(0)), 6, 5)),
            blk(vec![set(1, add(l(1), l(0)))], Term::Goto(1)),
            blk(vec![], Term::Return(Some(add(l(1), p(1))))),
        ],
    };
    let case = check_cfg("break_continue", 2, cfg, &inputs());
    assert_eq!(case.stats.flag_exits, 0, "{}", case.wgsl);
    assert_eq!(case.stats.unreachable_blocks, 1);
}

#[test]
fn nested_loops_with_inner_return() {
    // i = 0 ; acc = 0
    // while i < 3 { j = 0 ; while j < 3 { if i * j == x { return 100 + i } ; j += 1 } ; i += 1 ; acc += 1 }
    // return acc + y
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![set(0, c(0)), set(2, c(0))], Term::Goto(1)), // 0: init
            blk(vec![], br(lt(l(0), c(3)), 2, 7)),                // 1: outer header
            blk(vec![set(1, c(0))], Term::Goto(3)),               // 2: j = 0
            blk(vec![], br(lt(l(1), c(3)), 4, 6)),                // 3: inner header
            blk(
                vec![],
                br(eq(Expr::bin(BinOp::Mul, l(0), l(1)), p(0)), 8, 5),
            ), // 4
            blk(vec![set(1, add(l(1), c(1)))], Term::Goto(3)),    // 5: j += 1
            blk(
                vec![set(0, add(l(0), c(1))), set(2, add(l(2), c(1)))],
                Term::Goto(1),
            ), // 6: i += 1
            blk(vec![], Term::Return(Some(add(l(2), p(1))))),     // 7: exit
            blk(vec![], Term::Return(Some(add(c(100), l(0))))),   // 8: return in the inner loop
        ],
    };
    let case = check_cfg("nested_loops", 3, cfg, &inputs());
    assert_eq!(case.stats.flag_exits, 0, "{}", case.wgsl);
    assert_eq!(case.stats.loops, 2);
}

#[test]
fn loop_with_short_circuit_condition() {
    // while i < x && acc < 20 { acc += i ; i += 1 } ; return acc + y
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![set(0, c(0)), set(1, c(0))], Term::Goto(1)),
            blk(vec![], br(lt(l(0), p(0)), 2, 4)),
            blk(vec![], br(lt(l(1), c(20)), 3, 4)),
            blk(
                vec![set(1, add(l(1), l(0))), set(0, add(l(0), c(1)))],
                Term::Goto(1),
            ),
            blk(vec![], Term::Return(Some(add(l(1), p(1))))),
        ],
    };
    let case = check_cfg("loop_short_circuit", 2, cfg, &inputs());
    assert_eq!(case.stats.flag_exits, 0, "{}", case.wgsl);
}

#[test]
fn loop_inside_branch_exiting_directly_to_the_merge() {
    // if x < 5 { while i < x { i += 1 } } else { v1 = 77 } ; return v1 + i
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![set(0, c(0)), set(1, c(0))], br(lt(p(0), c(5)), 1, 3)),
            blk(vec![], br(lt(l(0), p(0)), 2, 4)),
            blk(vec![set(0, add(l(0), c(1)))], Term::Goto(1)),
            blk(vec![set(1, c(77))], Term::Goto(4)),
            blk(vec![], Term::Return(Some(add(l(1), l(0))))),
        ],
    };
    let case = check_cfg("loop_to_merge", 2, cfg, &inputs());
    assert_eq!(case.stats.flag_exits, 0, "{}", case.wgsl);
}

#[test]
fn loop_with_two_exits_needs_one_flag() {
    // if x < 8 { while i < x { if i == 7 { goto merge (v1 = 5) } ; i += 1 } ; v1 = i + 1000 } else { v1 = 77 }
    // merge: return v1 + y   -- the break out of the loop jumps over the code after the loop
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![set(0, c(0)), set(1, c(0))], br(lt(p(0), c(8)), 1, 5)),
            blk(vec![], br(lt(l(0), p(0)), 2, 4)), // 1: header
            blk(vec![], br(eq(l(0), c(5)), 6, 3)), // 2: break to merge
            blk(vec![set(0, add(l(0), c(1)))], Term::Goto(1)), // 3
            blk(vec![set(1, add(l(0), c(1000)))], Term::Goto(7)), // 4: after the loop
            blk(vec![set(1, c(77))], Term::Goto(7)), // 5
            blk(vec![set(1, c(5))], Term::Goto(7)), // 6: the early exit
            blk(vec![], Term::Return(Some(add(l(1), p(1))))), // 7: merge
        ],
    };
    let case = check_cfg("two_exits", 2, cfg, &inputs());
    assert_eq!(case.stats.flag_exits, 1, "{}", case.wgsl);
}

#[test]
fn continue_of_the_outer_loop_from_the_inner_loop_uses_a_flag() {
    // i = 0 ; acc = 0
    // while i < 4 { i += 1 ; j = 0 ; while j < 4 { if j == x { continue outer } ; j += 1 ; acc += 1 } ; acc += 100 }
    // return acc + y
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![set(0, c(0)), set(2, c(0))], Term::Goto(1)),
            blk(vec![], br(lt(l(0), c(4)), 2, 8)), // 1: outer header
            blk(vec![set(0, add(l(0), c(1))), set(1, c(0))], Term::Goto(3)), // 2
            blk(vec![], br(lt(l(1), c(4)), 4, 7)), // 3: inner header
            blk(vec![], br(eq(l(1), p(0)), 1, 5)), // 4: continue outer
            blk(
                vec![set(1, add(l(1), c(1))), set(2, add(l(2), c(1)))],
                Term::Goto(3),
            ), // 5
            blk(vec![], Term::Goto(3)),            // 6: unreachable
            blk(vec![set(2, add(l(2), c(100)))], Term::Goto(1)), // 7: after the inner loop
            blk(vec![], Term::Return(Some(add(l(2), p(1))))), // 8
        ],
    };
    let case = check_cfg("continue_outer", 3, cfg, &inputs());
    assert_eq!(case.stats.flag_exits, 1, "{}", case.wgsl);
}

#[test]
fn irreducible_graph_is_an_error() {
    // b0 -> b1 or b2 ; b1 <-> b2 : a loop with two entries
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![], br(lt(p(0), c(1)), 1, 2)),
            blk(vec![], br(lt(p(0), c(5)), 2, 3)),
            blk(vec![], br(lt(p(1), c(5)), 1, 3)),
            blk(vec![], Term::Return(Some(c(0)))),
        ],
    };
    let mut locals = vec![];
    let err = structure("irreducible_fn", &cfg, &mut locals).unwrap_err();
    assert_eq!(
        err,
        StructureError::Irreducible {
            function: "irreducible_fn".into()
        }
    );
    assert!(err.to_string().contains("irreducible_fn"));
}

#[test]
fn every_reachable_block_appears_once_in_a_larger_graph() {
    // a loop containing a diamond with an early return, followed by a diamond
    let cfg = Cfg {
        entry: 0,
        blocks: vec![
            blk(vec![set(0, c(0)), set(1, c(0))], Term::Goto(1)),
            blk(vec![], br(lt(l(0), c(6)), 2, 8)),
            blk(
                vec![],
                br(eq(Expr::bin(BinOp::And, l(0), c(1)), c(0)), 3, 4),
            ),
            blk(vec![set(1, add(l(1), c(2)))], Term::Goto(5)),
            blk(vec![set(1, add(l(1), c(3)))], Term::Goto(5)),
            blk(vec![], br(gt(l(1), add(p(0), c(8))), 7, 6)),
            blk(vec![set(0, add(l(0), c(1)))], Term::Goto(1)),
            blk(vec![], Term::Return(Some(c(999)))),
            blk(vec![], br(lt(l(1), p(1)), 9, 10)),
            blk(vec![set(1, add(l(1), c(1)))], Term::Goto(11)),
            blk(vec![set(1, add(l(1), c(2)))], Term::Goto(11)),
            blk(vec![], Term::Return(Some(l(1)))),
        ],
    };
    let case = check_cfg("larger", 2, cfg, &inputs());
    assert_eq!(case.stats.emitted_blocks, 12);
    let _ = (&case.module, case.fid, &case.cfg);
}

#[test]
fn literal_table_projection_respects_guards_and_writes() {
    for (index, write, expected) in [
        (2, false, Ok(Some(Val::U32(13)))),
        (2, true, Ok(Some(Val::U32(41)))),
        (3, false, Err(EvalError::Fault(50))),
        (u32::MAX, false, Err(EvalError::Fault(17))),
    ] {
        let mut m = Module::default();
        let table = Expr::MakeArray {
            elem: Ty::U32,
            items: vec![c(7), c(9), c(11), c(13)],
        };
        let mut body = vec![
            set(0, table),
            set(1, add(c(index), c(1))),
            Stmt::If {
                cond: lt(l(1), c(index)),
                then: vec![Stmt::Fault(17)],
                els: vec![],
            },
            Stmt::If {
                cond: Expr::bin(BinOp::Ge, l(1), c(4)),
                then: vec![Stmt::Fault(50)],
                els: vec![],
            },
        ];
        let place = Place::local(0).index(l(1));
        if write {
            body.push(Stmt::Assign {
                place: place.clone(),
                value: c(41),
            });
        }
        body.push(Stmt::Return(Some(Expr::read(place))));
        let f = m.add_function(Function {
            name: "row".into(),
            params: vec![],
            locals: vec![
                local("table", Ty::array(Ty::U32, 4)),
                local("index", Ty::U32),
            ],
            ret: Some(Ty::U32),
            body,
        });
        assert_eq!(run(&m, f, vec![]).map(|r| r.ret), expected);
        crate::simplify::simplify_function(&mut m.functions[f]);
        assert_eq!(run(&m, f, vec![]).map(|r| r.ret), expected);
        if !write {
            assert!(m.functions[f].locals.is_empty());
        }
    }
}

#[test]
fn returned_table_argument_stops_at_nested_call() {
    let mut m = Module::default();
    let array = Ty::array(Ty::U32, 2);
    let mutate = m.add_function(Function {
        name: "mutate".into(),
        params: vec![Param {
            name: "a".into(),
            ty: array.clone(),
            by_ref: true,
        }],
        ret: Some(Ty::U32),
        locals: vec![],
        body: vec![
            Stmt::Assign {
                place: Place::param(0).index(c(1)),
                value: c(91),
            },
            Stmt::Return(Some(c(0))),
        ],
    });
    let take = m.add_function(Function {
        name: "second".into(),
        params: ["x", "y"]
            .map(|name| Param {
                name: name.into(),
                ty: Ty::U32,
                by_ref: false,
            })
            .to_vec(),
        ret: Some(Ty::U32),
        locals: vec![],
        body: vec![Stmt::Return(Some(p(1)))],
    });
    for nested in [false, true] {
        let first = if nested {
            Expr::Call {
                func: mutate,
                args: vec![Arg::Ref(Place::local(0))],
            }
        } else {
            c(0)
        };
        let f = m.add_function(Function {
            name: format!("caller_{nested}"),
            params: vec![],
            ret: Some(Ty::U32),
            locals: vec![local("a", array.clone())],
            body: vec![
                set(
                    0,
                    Expr::MakeArray {
                        elem: Ty::U32,
                        items: vec![c(5), c(7)],
                    },
                ),
                Stmt::Return(Some(Expr::Call {
                    func: take,
                    args: vec![
                        Arg::Value(first),
                        Arg::Value(Expr::read(Place::local(0).index(c(1)))),
                    ],
                })),
            ],
        });
        let expected = Some(Val::U32(if nested { 91 } else { 7 }));
        assert_eq!(run(&m, f, vec![]).unwrap().ret, expected);
        crate::simplify::simplify_function(&mut m.functions[f]);
        assert_eq!(run(&m, f, vec![]).unwrap().ret, expected);
        assert_eq!(m.functions[f].locals.len(), usize::from(nested));
    }
}

#[test]
fn flattened_transfer_skips_only_the_inner_continuation() {
    // Specialization removes the only branch targeting the inner block.
    // Splicing it into the parent exposes Leave(0) before a stale fault.
    let mut m = Module::default();
    let f = m.add_function(Function {
        name: "route".into(),
        params: vec![],
        ret: Some(Ty::U32),
        locals: vec![local("result", Ty::U32)],
        body: vec![
            Stmt::Block {
                body: vec![
                    Stmt::Block {
                        body: vec![
                            set(0, c(42)),
                            Stmt::If {
                                cond: Expr::ConstBool(true),
                                then: vec![Stmt::Leave(1)],
                                els: vec![Stmt::Leave(0)],
                            },
                        ],
                    },
                    Stmt::Fault(17),
                ],
            },
            Stmt::Return(Some(l(0))),
        ],
    });
    let before = run(&m, f, vec![]).unwrap().ret;
    assert_eq!(before, Some(Val::U32(42)));
    crate::simplify::simplify_function(&mut m.functions[f]);
    assert_eq!(run(&m, f, vec![]).unwrap().ret, before);
    assert_eq!(
        m.functions[f].body,
        [set(0, c(42)), Stmt::Return(Some(l(0)))]
    );
    assert!(!m.may_fault()[f]);
    naga_roundtrip(&print_module(&m).unwrap()).unwrap();
}

#[test]
fn flattened_transfer_preserves_dynamic_fault_and_loop_targets() {
    let mut m = Module::default();
    let f = m.add_function(Function {
        name: "walk".into(),
        params: vec![Param {
            name: "limit".into(),
            ty: Ty::U32,
            by_ref: false,
        }],
        ret: Some(Ty::U32),
        locals: vec![local("i", Ty::U32)],
        body: vec![
            Stmt::Loop {
                body: vec![
                    set(0, add(l(0), c(1))),
                    Stmt::If {
                        cond: eq(p(0), c(0)),
                        then: vec![Stmt::Fault(50)],
                        els: vec![],
                    },
                    Stmt::If {
                        cond: lt(l(0), p(0)),
                        then: vec![
                            Stmt::Block {
                                body: vec![Stmt::Continue],
                            },
                            Stmt::Fault(17),
                        ],
                        els: vec![],
                    },
                    Stmt::Block {
                        body: vec![Stmt::Break],
                    },
                    Stmt::Fault(18),
                ],
            },
            Stmt::Return(Some(l(0))),
        ],
    });
    let check = |m: &Module| {
        assert_eq!(run(m, f, vec![Val::U32(0)]), Err(EvalError::Fault(50)));
        for x in 1..5 {
            assert_eq!(run(m, f, vec![Val::U32(x)]).unwrap().ret, Some(Val::U32(x)));
        }
    };
    check(&m);
    crate::simplify::simplify_function(&mut m.functions[f]);
    check(&m);
    let text = print_module(&m).unwrap();
    assert!(text.contains("fault = 50u;"));
    assert!(!text.contains("fault = 17u;") && !text.contains("fault = 18u;"));
    naga_roundtrip(&text).unwrap();
}
