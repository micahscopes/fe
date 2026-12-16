mod common;

use common::cases::butterfly::cases;
use fe_gpu::interp::run;
use fe_gpu::lower::{Options, lower_function_with};

#[test]
fn butterfly() {
    common::with_fixture("butterfly.fe", |db, top_mod| {
        let f = common::find_func(db, top_mod, "butterfly").expect("butterfly");
        let cases = cases();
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
            for case in &cases {
                let out = run(&lowered.module, lowered.root, case.args.clone())
                    .unwrap_or_else(|e| panic!("run failed: {e}"));
                assert_eq!(
                    common::vals::words(&out.ret.unwrap()),
                    case.want,
                    "args={:?} {options:?}",
                    case.args
                );
            }
            eprintln!("butterfly {options:?}: {} cases ok", cases.len());
            let (own, naga_text) = common::wgsl_roundtrip(&lowered.module);
            eprintln!(
                "butterfly {options:?}: own={} naga={}",
                own.len(),
                naga_text.len()
            );
        }
    });
}
