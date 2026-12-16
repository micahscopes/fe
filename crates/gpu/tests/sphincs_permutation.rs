#[path = "sphincs_permutation/browser.rs"]
mod browser;
mod common;
#[path = "sphincs_permutation/vector.rs"]
mod vector;

use ::common::{InputDb, compilation::Target};
use common::{device, find_func, rng::Rng, wgsl_roundtrip};
use driver::DriverDataBase;
use fe_gpu::{
    gir::{Access, Binding, Ty},
    interp::{Dispatch, StageState, run_dispatch},
    lower::lower_function,
};
use salsa::Setter;
use std::{collections::BTreeMap, path::Path};
use url::Url;

type State = [u64; 25];
const WORDS: usize = 50;
const WORKGROUP: usize = 64;
const SENTINEL: u32 = 0xdead_beef;

const ROUND_CONSTANTS: [u64; 24] = [
    0x0000_0000_0000_0001,
    0x0000_0000_0000_8082,
    0x8000_0000_0000_808a,
    0x8000_0000_8000_8000,
    0x0000_0000_0000_808b,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8009,
    0x0000_0000_0000_008a,
    0x0000_0000_0000_0088,
    0x0000_0000_8000_8009,
    0x0000_0000_8000_000a,
    0x0000_0000_8000_808b,
    0x8000_0000_0000_008b,
    0x8000_0000_0000_8089,
    0x8000_0000_0000_8003,
    0x8000_0000_0000_8002,
    0x8000_0000_0000_0080,
    0x0000_0000_0000_800a,
    0x8000_0000_8000_000a,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8080,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8008,
];

const ZERO_ANSWER: State = [
    0xf125_8f79_40e1_dde7,
    0x84d5_ccf9_33c0_478a,
    0xd598_261e_a65a_a9ee,
    0xbd15_4730_6f80_494d,
    0x8b28_4e05_6253_d057,
    0xff97_a42d_7f8e_6fd4,
    0x90fe_e5a0_a446_47c4,
    0x8c5b_da0c_d619_2e76,
    0xad30_a6f7_1b19_059c,
    0x3093_5ab7_d08f_fc64,
    0xeb5a_a93f_2317_d635,
    0xa9a6_e626_0d71_2103,
    0x81a5_7c16_dbcf_555f,
    0x43b8_31cd_0347_c826,
    0x01f2_2f1a_11a5_569f,
    0x05e5_635a_21d9_ae61,
    0x64be_fef2_8cc9_70f2,
    0x6136_7095_7bc4_6611,
    0xb87c_5a55_4fd0_0ecb,
    0x8c3e_e88a_1ccf_32c8,
    0x940c_7922_ae3a_2614,
    0x1841_f924_a2c5_09e4,
    0x16f5_3526_e704_65c2,
    0x75f6_44e9_7f30_a13b,
    0xeaf1_ff7b_5cec_a249,
];

// Work in native u64 lanes and apply theta, rho/pi, chi and iota in coordinate order.
fn keccak_f1600(state: State) -> State {
    keccak_prefix(state, 24)
}

fn keccak_prefix(mut state: State, end: usize) -> State {
    const RHO: [u32; 25] = [
        0, 1, 62, 28, 27, 36, 44, 6, 55, 20, 3, 10, 43, 25, 39, 41, 45, 15, 21, 8, 18, 2, 61, 56,
        14,
    ];
    for &rc in &ROUND_CONSTANTS[..end] {
        let parity: [u64; 5] =
            std::array::from_fn(|x| (0..5).fold(0, |sum, y| sum ^ state[x + 5 * y]));
        let mut rotated = [0; 25];
        for y in 0..5 {
            for x in 0..5 {
                let lane = x + 5 * y;
                let theta = state[lane] ^ parity[(x + 4) % 5] ^ parity[(x + 1) % 5].rotate_left(1);
                rotated[y + 5 * ((2 * x + 3 * y) % 5)] = theta.rotate_left(RHO[lane]);
            }
        }
        for (row, shuffled) in state
            .as_chunks_mut::<5>()
            .0
            .iter_mut()
            .zip(rotated.as_chunks::<5>().0)
        {
            for x in 0..5 {
                row[x] = shuffled[x] ^ (!shuffled[(x + 1) % 5] & shuffled[(x + 2) % 5]);
            }
        }
        state[0] ^= rc;
    }
    state
}

fn words(state: State) -> [u32; WORDS] {
    std::array::from_fn(|i| (state[i / 2] >> (32 * (i % 2))) as u32)
}

#[test]
fn sphincs_permutation() {
    let zero = [0; 25];
    assert_eq!(keccak_f1600(zero), ZERO_ANSWER, "zero-state known answer");
    let zero_words = words(ZERO_ANSWER);
    // Pin the lane order across a row boundary and check both halves of each lane.
    assert_eq!(zero_words[2..4], [0x33c0_478a, 0x84d5_ccf9]); // (1, 0)
    assert_eq!(zero_words[10..12], [0x7f8e_6fd4, 0xff97_a42d]); // (0, 1)

    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../demos/sphincs/fe/permutation")
        .canonicalize()
        .expect("permutation ingot directory");
    let url = Url::from_directory_path(path).expect("permutation ingot URL");
    assert!(
        !driver::init_ingot(&mut db, &url),
        "ingot resolution failed"
    );
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db
        .workspace()
        .containing_ingot(&db, url)
        .expect("registered ingot");
    let diags = db.run_on_ingot(ingot);
    assert!(diags.is_empty(), "{}", diags.format_diags(&db));
    let top = db.top_mod(ingot.root_file(&db).expect("permutation root file"));
    let entry = find_func(&db, top, "permute_batch").expect("permute_batch entry");
    let lowered = lower_function(&db, entry).unwrap_or_else(|err| panic!("permute_batch: {err}"));
    let manifest = lowered
        .manifest
        .as_ref()
        .expect("permutation stage manifest");
    assert_eq!(
        manifest.buffers,
        [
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
        ]
    );
    let (wgsl, _) = wgsl_roundtrip(&lowered.module);

    let mut asymmetric = [0; 25];
    asymmetric[1] = 0x0123_4567_89ab_cdef;
    asymmetric[5] = 0x8000_0000_0000_0001;
    let mut rng = Rng(0x4b45_4343_414b_1600);
    let states: Vec<_> = [zero, asymmetric]
        .into_iter()
        .chain((2..65).map(|_| std::array::from_fn(|_| rng.next_u64())))
        .collect();
    for (case, batch) in [
        ("zero count", &[][..]),
        ("mixed", &states[..3]),
        ("65 states", &states[..]),
    ] {
        let workgroups = batch.len().div_ceil(WORKGROUP).max(1);
        let threads = workgroups * WORKGROUP;
        // The input has no padding. Every excess invocation has writable sentinel space.
        let input = std::iter::once(batch.len() as u32)
            .chain(batch.iter().copied().flat_map(words))
            .collect();
        let buffers = BTreeMap::from([(0, input), (1, vec![SENTINEL; threads * WORDS])]);
        let expected: Vec<_> = batch
            .iter()
            .copied()
            .map(|state| words(keccak_f1600(state)))
            .collect();
        let mut state = StageState {
            buffers: buffers.clone(),
            global_x: 0,
        };
        let dispatch = run_dispatch(&lowered.module, lowered.root, &mut state, threads as u32)
            .unwrap_or_else(|err| panic!("{case} GIR dispatch: {err}"));
        assert_eq!(dispatch, Dispatch::Completed, "{case} GIR status");

        let gpu = device::run_stage(&wgsl, &buffers, 1, workgroups as u32, manifest.status);
        assert!(
            gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
            "expected llvmpipe, got {}",
            gpu.adapter
        );
        assert_eq!(
            gpu.status,
            manifest.status.then_some(0),
            "{case} Vulkan status"
        );
        for (backend, output) in [("GIR", &state.buffers[&1]), ("Vulkan", &gpu.output)] {
            assert_eq!(output.len(), threads * WORDS, "{case} {backend} length");
            let (active, tail) = output.split_at(batch.len() * WORDS);
            for (index, (got, want)) in active
                .as_chunks::<WORDS>()
                .0
                .iter()
                .zip(&expected)
                .enumerate()
            {
                assert_eq!(got, want, "{case} {backend} state {index}");
            }
            assert!(
                tail.iter().all(|&word| word == SENTINEL),
                "{case} {backend} wrote the tail"
            );
        }
    }

    if let Some(path) = std::env::var_os("FE_SPHINCS_EXPORT") {
        std::fs::write(&path, &wgsl).unwrap();
        browser::check(Path::new(&path));
    } else {
        vector::check(
            |s| *s = keccak_f1600(*s),
            |xs| {
                for s in xs {
                    *s = keccak_f1600(*s);
                }
            },
        );
    }
}

#[test]
fn keygen_chains() {
    check_chains(false);
}

#[test]
fn signing_chains() {
    check_chains(true);
}

fn check_chains(signing: bool) {
    let (plan_name, entry_name, export) = if signing {
        ("signing_plan", "signing_chains", "FE_SIGNING_EXPORT")
    } else {
        ("keygen_plan", "keygen_chains", "FE_KEYGEN_EXPORT")
    };
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../demos/sphincs/fe/chains")
        .canonicalize()
        .unwrap();
    let url = Url::from_directory_path(path).unwrap();
    assert!(!driver::init_ingot(&mut db, &url));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(diags.is_empty(), "{}", diags.format_diags(&db));
    let top = db.top_mod(ingot.root_file(&db).unwrap());
    let plan = lower_function(&db, find_func(&db, top, plan_name).unwrap()).unwrap();
    let mut state = StageState {
        buffers: BTreeMap::from([(0, vec![0; 5])]),
        global_x: 0,
    };
    assert_eq!(
        run_dispatch(&plan.module, plan.root, &mut state, 1).unwrap(),
        Dispatch::Completed
    );
    let schedule = &state.buffers[&0];
    let [tile, group, steps, leaves, columns] = schedule[..] else {
        unreachable!()
    };
    assert!(tile.is_power_of_two() && leaves.is_multiple_of(tile));
    assert!(group > 0 && group <= steps && columns > 0);
    println!("Fe schedule {schedule:?}");
    let entry = find_func(&db, top, entry_name).unwrap();
    let lowered = lower_function(&db, entry).unwrap();
    let (wgsl, _) = wgsl_roundtrip(&lowered.module);
    for row in if signing { vec![31, 32] } else { vec![513] } {
        for offset in [0, steps - 1] {
            let (input, expected) = vector::chain_case(
                row,
                signing,
                offset as usize,
                (offset + group).min(steps) as usize,
            );
            let mut stage = StageState {
                buffers: BTreeMap::from([(0, input), (1, vec![SENTINEL; 15])]),
                global_x: 0,
            };
            let status = lowered.manifest.as_ref().unwrap().status;
            let gpu = device::run_stage(&wgsl, &stage.buffers, 1, 1, status);
            assert_eq!(gpu.status, status.then_some(0));
            assert_eq!(
                run_dispatch(&lowered.module, lowered.root, &mut stage, 3).unwrap(),
                Dispatch::Completed
            );
            assert_eq!(gpu.output, stage.buffers[&1], "{entry_name} {row} {offset}");
            let (result, tail) = stage.buffers[&1].split_at(expected.len());
            assert_eq!(result, expected);
            assert_eq!(tail, &[SENTINEL; 5]);
        }
    }
    if let Some(path) = std::env::var_os(export) {
        assert_eq!(steps as usize, 15);
        assert_eq!(columns, 36);
        std::fs::write(
            Path::new(&path).with_extension("expected"),
            vector::chain_reference(signing, leaves as usize),
        )
        .unwrap();
        std::fs::write(
            Path::new(&path).with_extension("plan"),
            format!("{schedule:?}"),
        )
        .unwrap();
        std::fs::write(path, wgsl).unwrap();
    }
}

#[test]
fn checkpoint_chains() {
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../demos/sphincs/fe/chains")
        .canonicalize()
        .unwrap();
    let url = Url::from_directory_path(path).unwrap();
    assert!(!driver::init_ingot(&mut db, &url));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(diags.is_empty(), "{}", diags.format_diags(&db));
    let top = db.top_mod(ingot.root_file(&db).unwrap());
    let plan = lower_function(&db, find_func(&db, top, "checkpoint_plan").unwrap()).unwrap();
    let mut state = StageState {
        buffers: BTreeMap::from([(0, vec![0; 28])]),
        global_x: 0,
    };
    assert_eq!(
        run_dispatch(&plan.module, plan.root, &mut state, 1).unwrap(),
        Dispatch::Completed
    );
    let stops = &state.buffers[&0];
    let kernel = lower_function(&db, find_func(&db, top, "checkpoint_chains").unwrap()).unwrap();
    let (wgsl, _) = wgsl_roundtrip(&kernel.module);
    let status = kernel.manifest.as_ref().unwrap().status;
    assert!(status);
    let (pairs, remainder) = stops.as_chunks::<2>();
    assert!(remainder.is_empty());
    for (i, pair) in pairs.iter().enumerate() {
        let k = i as u32 + 1;
        assert!(pair.contains(&k));
        let row = 31 + i % 2;
        let mut start = 0;
        let mut prev: Option<Vec<u32>> = None;
        for end in [pair[0], pair[1], 15] {
            assert!((1..=7).contains(&(end - start)));
            let (mut input, expected) = vector::chain_case(row, true, start as usize, end as usize);
            input.insert(9, k);
            if let Some(last) = prev {
                assert_eq!(input[10..], last);
                input[10..].copy_from_slice(&last);
            }
            let mut stage = StageState {
                buffers: BTreeMap::from([(0, input), (1, vec![SENTINEL; 15])]),
                global_x: 0,
            };
            if k == 8 {
                let gpu = device::run_stage(&wgsl, &stage.buffers, 1, 1, status);
                assert_eq!(gpu.status, Some(0));
                assert_eq!(gpu.output[..10], expected);
                assert_eq!(gpu.output[10..], [SENTINEL; 5]);
            }
            assert_eq!(
                run_dispatch(&kernel.module, kernel.root, &mut stage, 3).unwrap(),
                Dispatch::Completed
            );
            assert_eq!(stage.buffers[&1][..10], expected);
            assert_eq!(stage.buffers[&1][10..], [SENTINEL; 5]);
            prev = Some(stage.buffers[&1][..10].to_vec());
            start = end;
        }
    }
    for (k, start) in [(0, 0), (15, 0), (8, 14)] {
        let (mut input, _) = vector::chain_case(31, true, 0, 0);
        input[2] = start;
        input.insert(9, k);
        let mut stage = StageState {
            buffers: BTreeMap::from([(0, input), (1, vec![SENTINEL; 15])]),
            global_x: 0,
        };
        assert!(matches!(
            run_dispatch(&kernel.module, kernel.root, &mut stage, 3).unwrap(),
            Dispatch::Faulted { .. }
        ));
        assert_eq!(stage.buffers[&1], [SENTINEL; 15]);
    }
    if let Some(path) = std::env::var_os("FE_CHECKPOINT_EXPORT") {
        let expected: Vec<_> = (1..=15)
            .flat_map(|steps| vector::chain_prefix(true, 64, steps))
            .collect();
        std::fs::write(Path::new(&path).with_extension("expected"), expected).unwrap();
        std::fs::write(
            Path::new(&path).with_extension("plan"),
            format!("{stops:?}"),
        )
        .unwrap();
        std::fs::write(path, wgsl).unwrap();
    }
}

#[test]
fn observed_rounds() {
    check_observer(false);
}

#[test]
fn observed_chains() {
    check_observer(true);
}

// Two independently labelled inputs. Keep the same output buffer between
// launches so the second pass must preserve a first-pass observation.
fn check_observer(chains: bool) {
    let (package, entry, steps, width, header) = if chains {
        ("chains", "observed_chains", 15, 5, 10)
    } else {
        ("permutation", "observed_rounds", 24, WORDS, 3)
    };
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../demos/sphincs/fe")
        .join(package)
        .canonicalize()
        .unwrap();
    let url = Url::from_directory_path(path).unwrap();
    assert!(!driver::init_ingot(&mut db, &url));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(diags.is_empty(), "{}", diags.format_diags(&db));
    let top = db.top_mod(ingot.root_file(&db).unwrap());
    let kernel = lower_function(&db, find_func(&db, top, entry).unwrap()).unwrap();
    let (wgsl, _) = wgsl_roundtrip(&kernel.module);
    assert!(kernel.manifest.as_ref().unwrap().status);
    let split = entry.replace("observed_", "split_");
    let boundary = lower_function(&db, find_func(&db, top, &split).unwrap()).unwrap();
    let (split_code, _) = wgsl_roundtrip(&boundary.module);
    assert!(boundary.manifest.as_ref().unwrap().status);
    let plan = lower_function(&db, find_func(&db, top, "observation_plan").unwrap()).unwrap();
    let mut state = StageState {
        buffers: BTreeMap::from([(0, vec![0; 3 * (steps - 1)])]),
        global_x: 0,
    };
    assert_eq!(
        run_dispatch(&plan.module, plan.root, &mut state, 1).unwrap(),
        Dispatch::Completed
    );
    let plan = &state.buffers[&0];
    let mut cases = Vec::new();
    let initial = [
        [0; 25],
        std::array::from_fn(|i| (i as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15)),
    ];
    let empty = vec![SENTINEL; 5 * width];
    for k in 1..steps {
        let cut = if chains {
            if k == 8 { 8 } else { 7 }
        } else {
            12
        };
        let reference = |end| {
            if chains {
                vector::chain_case(31 + k % 2, true, 0, end).1
            } else {
                initial
                    .iter()
                    .flat_map(|s| words(keccak_prefix(*s, end)))
                    .collect()
            }
        };
        let [saved, a, b] = plan.as_chunks::<3>().0[k - 1].map(|x| x as usize);
        assert_eq!(saved, cut);
        assert!(0 < a && a < b && b < steps && (k == a || k == b));
        let mut input = if chains {
            let mut v = vector::chain_case(31 + k % 2, true, 0, 0).0;
            v.insert(9, k as u32);
            v
        } else {
            let mut v = vec![2, k as u32, 0];
            v.extend(reference(0));
            v
        };
        for end in [a, b, steps] {
            let mut stage = StageState {
                buffers: BTreeMap::from([(0, input.clone()), (1, empty.clone())]),
                global_x: 0,
            };
            assert_eq!(
                run_dispatch(&boundary.module, boundary.root, &mut stage, 3).unwrap(),
                Dispatch::Completed
            );
            let mut want = empty.clone();
            want[..2 * width].copy_from_slice(&reference(end));
            assert_eq!(stage.buffers[&1], want);
            input[2] = end as u32;
            input[header..].copy_from_slice(&stage.buffers[&1][..2 * width]);
        }
        let mut current = reference(0);
        let mut output = empty.clone();
        for (start, end) in [(0, cut), (cut, steps)] {
            let mut input = if chains {
                let mut v = vector::chain_case(31 + k % 2, true, start, end).0;
                v.insert(9, k as u32);
                v
            } else {
                let mut v = vec![2, k as u32, start as u32];
                v.extend(reference(start));
                v
            };
            assert_eq!(&input[header..], current);
            input[header..].copy_from_slice(&current);
            let mut expected = empty.clone();
            expected[..2 * width].copy_from_slice(&reference(end));
            if k <= end {
                expected[2 * width..4 * width].copy_from_slice(&reference(k));
            }
            let mut stage = StageState {
                buffers: BTreeMap::from([(0, input.clone()), (1, output)]),
                global_x: 0,
            };
            if [1, cut, steps - 1].contains(&k) {
                let gpu = device::run_stage(&wgsl, &stage.buffers, 1, 1, true);
                assert_eq!(gpu.status, Some(0));
                assert_eq!(gpu.output, expected, "device {entry} k={k} start={start}");
            }
            assert_eq!(
                run_dispatch(&kernel.module, kernel.root, &mut stage, 3).unwrap(),
                Dispatch::Completed
            );
            output = stage.buffers.remove(&1).unwrap();
            assert_eq!(output, expected, "GIR {entry} k={k} start={start}");
            current.copy_from_slice(&output[..2 * width]);
            cases.push([input, expected]);
        }
    }
    for (k, start) in [(0, 0), (steps, 0), (1, 1)] {
        let mut input = cases[0][0].clone();
        input[if chains { 9 } else { 1 }] = k as u32;
        input[2] = start;
        let mut stage = StageState {
            buffers: BTreeMap::from([(0, input), (1, empty.clone())]),
            global_x: 0,
        };
        assert!(matches!(
            run_dispatch(&kernel.module, kernel.root, &mut stage, 3).unwrap(),
            Dispatch::Faulted { .. }
        ));
        assert_eq!(stage.buffers[&1], empty);
    }
    if let Some(dir) = common::out_dir() {
        std::fs::write(dir.join(format!("{split}.wgsl")), split_code).unwrap();
        std::fs::write(dir.join(format!("{entry}.plan")), format!("{plan:?}")).unwrap();
        if !chains {
            // Distinct, reproducible states across 64 full workgroups.
            for end in [0, 8, 16, 24] {
                let bytes: Vec<_> = (0..4096u32)
                    .flat_map(|lane| {
                        let state = std::array::from_fn(|i| {
                            let x = lane * 50 + 2 * i as u32;
                            u64::from(x.wrapping_mul(2654435761))
                                | (u64::from((x + 1).wrapping_mul(2654435761)) << 32)
                        });
                        keccak_prefix(state, end)
                            .into_iter()
                            .flat_map(u64::to_le_bytes)
                    })
                    .collect();
                std::fs::write(dir.join(format!("rounds-{end}.expected")), bytes).unwrap();
            }
        }
        std::fs::write(dir.join(format!("{entry}.wgsl")), wgsl).unwrap();
        std::fs::write(dir.join(format!("{entry}.json")), format!("{cases:?}")).unwrap();
    }
}
