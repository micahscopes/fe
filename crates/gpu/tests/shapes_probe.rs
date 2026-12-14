//! Check the sequential library transform under the GPU target and run its shader.

mod common;

use ::common::InputDb;
use ::common::compilation::Target;
use common::{device, find_func, wgsl_roundtrip};
use driver::{DriverDataBase, init_ingot};
use fe_gpu::gir::{Access, Binding, FaultKind, Manifest, Ty};
use fe_gpu::interp::{Dispatch, StageState, run_dispatch};
use fe_gpu::lower::{Lowered, lower_function};
use hir::hir_def::HirIngot;
use salsa::Setter;
use std::collections::BTreeMap;
use std::path::PathBuf;
use url::Url;

const N: usize = 8;
const WORKGROUP_SIZE: u32 = 64;
const WORKGROUPS: u32 = 2;
const POISON: u32 = 0xDEAD_BEEF;

#[test]
fn shapes_probe() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes/gpu-probe");
    let url = Url::from_directory_path(dir.canonicalize().expect("probe directory"))
        .expect("probe directory URL");
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    let load_diags = init_ingot(&mut db, &url);
    println!("PROBE ingot load diagnostics: {load_diags}");
    assert!(!load_diags, "ingot loading reported diagnostics");

    let ingot = db.workspace().containing_ingot(&db, url).expect("ingot");
    let diags = db.run_on_ingot(ingot);
    let has_errors = diags.has_errors(&db);
    println!("PROBE front end under the GPU target: errors={has_errors}");
    assert!(
        !has_errors,
        "front-end diagnostics:\n{}",
        diags.format_diags(&db)
    );

    let root = ingot.root_mod(&db);
    let lower = |name| {
        let func =
            find_func(&db, root, name).unwrap_or_else(|| panic!("missing function `{name}`"));
        let result = lower_function(&db, func);
        match &result {
            Ok(_) => println!("PROBE lowering {name}: ok"),
            Err(diag) => println!("PROBE lowering {name}: refused: {diag}"),
        }
        result
    };

    let stage = lower("transform_stage");
    let scalar = lower("scalar_product");
    for name in ["field_product", "range_loop", "closure_call"] {
        let _ = lower(name);
    }
    let stage = stage.unwrap_or_else(|diag| panic!("transform lowering failed: {diag}"));
    scalar.unwrap_or_else(|diag| panic!("scalar control lowering failed: {diag}"));
    check_transform(&stage);
}

fn direct_sum(input: &[u32; N]) -> [u32; N] {
    const MODULUS: u32 = 17;
    const ROOT: u32 = 9;
    std::array::from_fn(|k| {
        let step = (0..k).fold(1, |w, _| (w * ROOT) % MODULUS);
        let mut power = 1;
        let mut sum = 0;
        for x in input {
            sum = (sum + (x % MODULUS) * power) % MODULUS;
            power = (power * step) % MODULUS;
        }
        sum
    })
}

fn check_transform(stage: &Lowered) {
    let manifest = stage.manifest.as_ref().expect("compute stage manifest");
    assert_eq!(
        *manifest,
        Manifest {
            buffers: vec![
                Binding {
                    slot: 0,
                    elem: Ty::U32,
                    access: Access::Read
                },
                Binding {
                    slot: 1,
                    elem: Ty::U32,
                    access: Access::ReadWrite
                },
            ],
            status: true,
        }
    );
    let (wgsl, _) = wgsl_roundtrip(&stage.module);
    println!("PROBE shader validated");

    let ramp = std::array::from_fn(|i| i as u32 + 1);
    for (case, input) in std::iter::once(("ramp".to_owned(), ramp)).chain((0..N).map(|i| {
        let mut impulse = [0; N];
        impulse[i] = 1;
        (format!("impulse {i}"), impulse)
    })) {
        let mut want = vec![POISON; N + 1];
        want[..N].copy_from_slice(&direct_sum(&input));
        let (state, dispatch, device) = run_case(stage, &wgsl, &input);
        assert_eq!(dispatch, Dispatch::Completed, "{case}: interpreter fault");
        assert_eq!(device.status, Some(0), "{case}: shader fault");
        assert_eq!(state.buffers[&1], want, "{case}: interpreter output");
        assert_eq!(device.output, want, "{case}: shader output");
        println!(
            "PROBE {case}: interpreter and {} match direct sum",
            device.adapter
        );
    }

    let (_, dispatch, device) = run_case(stage, &wgsl, &ramp[..N - 1]);
    let code = FaultKind::IndexOutOfBounds.code();
    assert_eq!(
        dispatch,
        Dispatch::Faulted {
            code,
            invocation: 0
        },
        "short input"
    );
    assert_eq!(device.status, Some(code), "short input");
}

fn run_case(
    stage: &Lowered,
    wgsl: &str,
    input: &[u32],
) -> (StageState, Dispatch, device::DeviceRun) {
    let buffers = BTreeMap::from([(0, input.to_vec()), (1, vec![POISON; N + 1])]);
    let mut state = StageState {
        buffers: buffers.clone(),
        global_x: 0,
    };
    let dispatch = run_dispatch(
        &stage.module,
        stage.root,
        &mut state,
        WORKGROUPS * WORKGROUP_SIZE,
    )
    .unwrap_or_else(|e| panic!("interpreter: {e}"));
    let device = device::run_stage(wgsl, &buffers, 1, WORKGROUPS, true);
    assert!(
        device.adapter.to_ascii_lowercase().contains("llvmpipe"),
        "expected llvmpipe, got {}",
        device.adapter
    );
    (state, dispatch, device)
}
