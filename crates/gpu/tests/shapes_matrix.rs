//! The library transforms and inverses on the interpreter and software Vulkan.

mod common;

use ::common::{InputDb, compilation::Target};
use common::{device, find_func, wgsl_roundtrip};
use driver::{DriverDataBase, init_ingot};
use fe_gpu::gir::{Access, Binding, FaultKind, Manifest, Ty};
use fe_gpu::interp::{Dispatch, StageState, run_dispatch};
use fe_gpu::lower::{Lowered, lower_function};
use hir::hir_def::HirIngot;
use salsa::Setter;
use std::{collections::BTreeMap, path::PathBuf, time::Instant};
use url::Url;

const CASES: [&str; 4] = ["ramp", "boundaries", "impulse", "edited"];
const FIELDS: [(&str, u32, u128); 2] = [("F17", 17, 3), ("BabyBear", 2_013_265_921, 31)];
const WORKGROUP_SIZE: u32 = 64;
const POISON: u32 = 0xDEAD_BEEF;

// Read the Fe literal so both targets exercise exactly the same input words.
fn inputs() -> [[u32; 16]; CASES.len()] {
    let source = include_str!("../../../demos/shapes/gpu-matrix/src/vectors.fe");
    let (_, literal) = source.split_once('=').expect("Fe input constant");
    let words: Vec<u32> = literal
        .split(|c: char| c == '[' || c == ']' || c == ',' || c.is_ascii_whitespace())
        .filter(|token| !token.is_empty())
        .map(|token| token.parse().expect("decimal Fe input word"))
        .collect();
    assert_eq!(words.len(), CASES.len() * 16);
    std::array::from_fn(|row| words[row * 16..(row + 1) * 16].try_into().unwrap())
}

fn direct_sum(input: &[u32], modulus: u32, generator: u128) -> Vec<u32> {
    let p = u128::from(modulus);
    let n = input.len();
    let mut root = 1;

    let mut base = generator;
    let mut exponent = (p - 1) / n as u128;
    while exponent != 0 {
        if exponent & 1 != 0 {
            root = root * base % p;
        }
        base = base * base % p;
        exponent >>= 1;
    }
    assert_eq!((0..n).fold(1, |w, _| w * root % p), 1);
    assert_ne!((0..n / 2).fold(1, |w, _| w * root % p), 1);

    (0..n)
        .map(|k| {
            let step = (0..k).fold(1, |w, _| w * root % p);
            let mut power = 1;
            let mut sum = 0;
            for &x in input {
                sum = (sum + u128::from(x) * power) % p;
                power = power * step % p;
            }
            u32::try_from(sum).unwrap()
        })
        .collect()
}

#[test]
fn shapes_matrix() {
    let start = Instant::now();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes/gpu-matrix");
    let url = Url::from_directory_path(dir.canonicalize().expect("matrix directory")).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(
        !init_ingot(&mut db, &url),
        "ingot loading reported diagnostics"
    );
    let ingot = db.workspace().containing_ingot(&db, url).expect("ingot");
    let diags = db.run_on_ingot(ingot);
    assert!(
        !diags.has_errors(&db),
        "GPU front-end diagnostics:\n{}",
        diags.format_diags(&db)
    );

    let input = inputs();
    for (name, n) in [
        ("lpow8", 8),
        ("rpow8", 8),
        ("lpow16", 16),
        ("rpow16", 16),
        ("bush16", 16),
    ] {
        let func = find_func(&db, ingot.root_mod(&db), name).expect(name);
        let stage = lower_function(&db, func)
            .unwrap_or_else(|diag| panic!("GPU lowering refused {name}: {diag}"));
        assert_eq!(
            stage.manifest.as_ref().expect("stage manifest"),
            &Manifest {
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
            },
            "{name}"
        );
        let (wgsl, _) = wgsl_roundtrip(&stage.module);
        let buffers = BTreeMap::from([
            (
                0,
                input
                    .iter()
                    .flat_map(|row| row[..n].iter().copied())
                    .collect(),
            ),
            (1, vec![POISON; CASES.len() * 4 * n + 1]),
        ]);
        let (state, dispatch, gpu) = run(&stage, &wgsl, buffers);
        assert_eq!(dispatch, Dispatch::Completed, "{name}: interpreter fault");
        assert_eq!(gpu.status, Some(0), "{name}: Vulkan status");

        for (row, (case, words)) in CASES.iter().zip(&input).enumerate() {
            for (field, &(label, modulus, generator)) in FIELDS.iter().enumerate() {
                let spectrum = direct_sum(&words[..n], modulus, generator);
                let recovered: Vec<_> = words[..n].iter().map(|x| x % modulus).collect();
                let base = (row * 4 + field * 2) * n;
                for (path, output) in [("GIR", &state.buffers[&1]), ("Vulkan", &gpu.output)] {
                    assert_eq!(
                        &output[base..base + n],
                        spectrum,
                        "{name} {case} {label} {path} spectrum"
                    );
                    assert_eq!(
                        &output[base + n..base + 2 * n],
                        recovered,
                        "{name} {case} {label} {path} inverse"
                    );
                }
            }
        }
        assert_eq!(
            state.buffers[&1].last(),
            Some(&POISON),
            "{name}: GIR sentinel"
        );
        assert_eq!(gpu.output.last(), Some(&POISON), "{name}: Vulkan sentinel");
        println!(
            "{name}: {} vectors over both fields passed GIR and {} (pipeline {:.1} ms)",
            CASES.len(),
            gpu.adapter,
            gpu.pipeline_ms
        );

        if name == "lpow8" {
            let output = vec![POISON; CASES.len() * 4 * n + 1];
            let buffers = BTreeMap::from([(0, input[0][..n - 1].to_vec()), (1, output.clone())]);
            let (state, dispatch, gpu) = run(&stage, &wgsl, buffers);
            let code = FaultKind::IndexOutOfBounds.code();
            assert_eq!(
                dispatch,
                Dispatch::Faulted {
                    code,
                    invocation: 0
                }
            );
            assert_eq!(gpu.status, Some(code));
            assert_eq!(state.buffers[&1], output);
            assert_eq!(gpu.output, output);
            println!("{name}: short input raised IndexOutOfBounds before storing");
        }
    }
    println!(
        "shapes matrix passed in {:.2}s",
        start.elapsed().as_secs_f64()
    );
}

fn run(
    stage: &Lowered,
    wgsl: &str,
    buffers: BTreeMap<u32, Vec<u32>>,
) -> (StageState, Dispatch, device::DeviceRun) {
    let mut state = StageState {
        buffers: buffers.clone(),
        global_x: 0,
    };
    let dispatch = run_dispatch(&stage.module, stage.root, &mut state, WORKGROUP_SIZE)
        .unwrap_or_else(|e| panic!("interpreter: {e}"));
    let gpu = device::run_stage(wgsl, &buffers, 1, 1, true);
    assert!(
        gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
        "expected llvmpipe, got {}",
        gpu.adapter
    );
    (state, dispatch, gpu)
}

#[test]
fn planned_ntt() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes/gpu-matrix");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
    for (name, expected_passes) in [("plan_small", 4), ("plan_medium", 2), ("plan_large", 1)] {
        let entry = find_func(&db, ingot.root_mod(&db), name).unwrap();
        let stage = lower_function(&db, entry).unwrap();
        let (wgsl, _) = wgsl_roundtrip(&stage.module);
        if let Some(dir) = common::out_dir() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{name}.wgsl")), &wgsl).unwrap();
        }
        for x in inputs() {
            let mut values = x.to_vec();
            let mut width = 1;
            for _ in 0..expected_passes {
                let buffers =
                    BTreeMap::from([(0, values), (1, vec![POISON; 19]), (2, vec![width])]);
                let mut interp = StageState {
                    buffers: buffers.clone(),
                    global_x: 0,
                };
                assert_eq!(
                    run_dispatch(&stage.module, stage.root, &mut interp, 64).unwrap(),
                    Dispatch::Completed
                );
                let v = &interp.buffers[&1];
                assert_eq!(v[18], POISON);
                assert!(v[16] > width && v[16] <= 16);
                assert_eq!(v[17], v[16] / width);
                width = v[16];

                let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
                assert_eq!(gpu.status, Some(0));
                assert_eq!(gpu.output, *v);
                values = v[..16].to_vec();
            }
            assert_eq!(width, 16);
            assert_eq!(values, direct_sum(&x, 17, 3));
        }
        println!(
            "{name} passes={expected_passes} shader_bytes={}",
            wgsl.len()
        );
    }
}
