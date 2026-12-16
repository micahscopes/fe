mod common;

use common::cases::orbit_step::cases;
use fe_gpu::interp::run;
use fe_gpu::lower::{Options, lower_function_with};

#[test]
fn orbit_step() {
    common::with_fixture("orbit_step.fe", |db, top_mod| {
        let f = common::find_func(db, top_mod, "orbit_step").expect("orbit_step");
        let cases = cases();
        let mut escapes = 0;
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
            escapes = 0;
            for case in &cases {
                escapes += *case.want.last().unwrap();
                let out = run(&lowered.module, lowered.root, case.args.clone())
                    .unwrap_or_else(|e| panic!("run failed: {e}"));
                assert_eq!(
                    common::vals::words(&out.ret.unwrap()),
                    case.want,
                    "args={:?} {options:?}",
                    case.args
                );
            }
            eprintln!(
                "orbit_step {options:?}: {} cases ok, {escapes} escape flags set",
                cases.len()
            );
            let (own, naga_text) = common::wgsl_roundtrip(&lowered.module);
            eprintln!(
                "orbit_step {options:?}: own={} naga={}",
                own.len(),
                naga_text.len()
            );
        }
        assert!(
            escapes > 0 && (escapes as usize) < cases.len(),
            "escape flag is exercised both ways"
        );
    });
}
