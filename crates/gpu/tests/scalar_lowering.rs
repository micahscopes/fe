mod common;

use common::rng::Rng;
use fe_gpu::gir::{FaultKind, Val};
use fe_gpu::interp::{EvalError, run};
use fe_gpu::lower::{Options, lower_function, lower_function_with};

fn helper(a: u32, b: u32) -> u32 {
    if a > b {
        a.wrapping_sub(b)
    } else {
        b.wrapping_sub(a)
    }
}

fn reference(n: u32, m: u32) -> u32 {
    let mut acc: u32 = 0;
    let mut i: u32 = 0;
    while i < n && acc < 1000 {
        if (i & 1) == 0 {
            acc = acc.wrapping_add(helper(i, m));
        } else {
            acc = acc.wrapping_add(i.wrapping_mul(3));
        }
        if acc > 40 * 20 {
            break;
        }
        i = i.wrapping_add(1);
    }
    acc
}

#[test]
fn scalar_lowering() {
    common::with_fixture("scalar.fe", |db, top_mod| {
        let f = common::find_func(db, top_mod, "scalar").expect("scalar");
        let mut rng = Rng(0x9E3779B97F4A7C15);
        let mut cases: Vec<(u32, u32)> =
            vec![(0, 0), (1, 0), (2, 5), (60, 1), (7, 7), (u32::MAX, 3)];
        while cases.len() < 100 {
            cases.push((rng.below(64), rng.below(2000)));
        }
        for options in [
            Options {
                forward_temps: true,
                simplify: true,
            },
            Options {
                forward_temps: false,
                simplify: false,
            },
        ] {
            let lowered = lower_function_with(db, f, options).unwrap_or_else(|e| panic!("{e}"));
            for &(n, m) in &cases {
                let out = run(
                    &lowered.module,
                    lowered.root,
                    vec![Val::U32(n), Val::U32(m)],
                )
                .unwrap_or_else(|e| panic!("run failed for n={n} m={m}: {e}"));
                assert_eq!(
                    out.ret,
                    Some(Val::U32(reference(n, m))),
                    "n={n} m={m} {options:?}"
                );
            }
            let (own, naga_text) = common::wgsl_roundtrip(&lowered.module);
            eprintln!("{options:?}: own={} naga={}", own.len(), naga_text.len());
        }
        let _ = lower_function(db, f).unwrap();
    });
}

/// Checked arithmetic lowers to a test and a fault. The interpreter ends the invocation with
/// the fault's code, and the printed module validates.
#[test]
fn checked_arithmetic_lowers_to_a_fault() {
    common::with_fixture("checked.fe", |db, top_mod| {
        let f = common::find_func(db, top_mod, "checked_add").expect("checked_add");
        let lowered = lower_function(db, f).unwrap_or_else(|e| panic!("{e}"));
        assert!(lowered.module.has_fault());
        assert_eq!(lowered.module.may_fault(), vec![true]);
        let ok = run(
            &lowered.module,
            lowered.root,
            vec![Val::U32(40), Val::U32(2)],
        )
        .expect("run");
        assert_eq!(ok.ret, Some(Val::U32(42)));
        let err = run(
            &lowered.module,
            lowered.root,
            vec![Val::U32(u32::MAX), Val::U32(1)],
        )
        .expect_err("overflow faults");
        assert_eq!(err, EvalError::Fault(FaultKind::Overflow.code()));
        let (text, _) = common::wgsl_roundtrip(&lowered.module);
        assert!(text.contains("fault"), "{text}");
    });
}

#[test]
fn unsupported_type_names_type_and_function() {
    common::with_fixture("checked.fe", |db, top_mod| {
        let f = common::find_func(db, top_mod, "wide").expect("wide");
        let err = lower_function(db, f).err().expect("u64 is unsupported");
        assert!(err.message.contains("u64"), "{err}");
        assert_eq!(err.function, "wide");
    });
}

#[test]
fn parameters_and_locals_cannot_shadow_callees() {
    common::with_fixture("scalar.fe", |db, top_mod| {
        let f = common::find_func(db, top_mod, "scalar").unwrap();
        let mut lowered = lower_function(db, f).unwrap();
        let root = lowered.root;
        let functions = &mut lowered.module.functions;
        let helper = functions
            .iter()
            .find(|f| f.name == "helper")
            .unwrap()
            .name
            .clone();
        functions[root].params[0].name = helper.clone();
        common::wgsl_roundtrip(&lowered.module);
        lowered.module.functions[root].params[0].name = "n".into();
        lowered.module.functions[root].locals[0].name = helper;
        common::wgsl_roundtrip(&lowered.module);
    });
}
