mod common;

use common::cases::fixed_add::cases;
use fe_gpu::interp::run;
use fe_gpu::lower::{Options, lower_function_with};

#[test]
fn fixed_add() {
    common::with_fixture("fixed_add.fe", |db, top_mod| {
        let f = common::find_func(db, top_mod, "fixed_add").expect("fixed_add");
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
            let mut n = 0;
            for case in cases() {
                let out = run(&lowered.module, lowered.root, case.args.clone())
                    .unwrap_or_else(|e| panic!("run failed: {e}"));
                assert_eq!(
                    common::vals::words(&out.ret.unwrap()),
                    case.want,
                    "args={:?} {options:?}",
                    case.args
                );
                n += 1;
            }
            eprintln!("fixed_add {options:?}: {n} cases ok");
            let (own, naga_text) = common::wgsl_roundtrip(&lowered.module);
            eprintln!(
                "fixed_add {options:?}: own={} naga={}",
                own.len(),
                naga_text.len()
            );
        }
    });
}
