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
fn nested_products() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/nested");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
    let mut rows = inputs().to_vec();
    for j in 0..16 {
        let mut basis = [0; 16];
        basis[j] = 1;
        rows.push(basis);
    }
    let mut expected: Vec<_> = rows
        .iter()
        .flat_map(|row| direct_sum(row, 2_013_265_921, 31))
        .collect();
    expected.push(POISON);
    let mut shaders = Vec::new();
    for name in ["tight", "roomy", "iterative"] {
        let entry = find_func(&db, ingot.root_mod(&db), name).unwrap();
        let stage = lower_function(&db, entry).unwrap_or_else(|d| panic!("{name}: {d}"));
        let (wgsl, _) = wgsl_roundtrip(&stage.module);
        let buffers = BTreeMap::from([(0, rows.concat()), (1, vec![POISON; expected.len()])]);
        let (state, dispatch, gpu) = run(&stage, &wgsl, buffers);
        assert_eq!(dispatch, Dispatch::Completed);
        assert_eq!(gpu.status, Some(0));
        assert_eq!(state.buffers[&1], expected);
        assert_eq!(gpu.output, expected);
        if let Some(dir) = common::out_dir() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{name}.wgsl")), &wgsl).unwrap();
        }
        println!("{name} {} bytes on {}", wgsl.len(), gpu.adapter);
        shaders.push(wgsl);
    }
    assert_ne!(shaders[0], shaders[1]);
}

// The setup invocation that publishes the GPU plan also determines
// which specializations to export. Interpret only lane zero. Its root
// table writes still need a full-size destination.
type NativeChoice = (Vec<u32>, Vec<(u32, u32)>, bool);

fn selected_stages(setup: &Lowered) -> NativeChoice {
    let n = 1 << 22;
    let mut state = StageState {
        buffers: BTreeMap::from([
            (0, vec![POISON]),
            (1, vec![POISON; n + 2]),
            (2, vec![0xffff_fff4]),
        ]),
        global_x: 0,
    };
    assert_eq!(
        run_dispatch(&setup.module, setup.root, &mut state, 1).unwrap(),
        Dispatch::Completed
    );
    let mut packed = state.buffers[&1][0];
    let mut tiles = Vec::new();
    let mut word = state.buffers[&1][n + 1];
    // The optional native product plan must preserve the portable cover.
    state.buffers.get_mut(&2).unwrap()[0] = 0xffff_fff3;
    state.buffers.get_mut(&1).unwrap().fill(POISON);
    assert_eq!(
        run_dispatch(&setup.module, setup.root, &mut state, 1).unwrap(),
        Dispatch::Completed
    );
    let products = state.buffers[&1][0];
    assert_eq!(state.buffers[&1][n + 1], word);
    assert_eq!(products & 0xffff, packed);
    assert_eq!(products >> 31, 1);
    let mask = (products >> 16) & 0x7fff;
    assert_eq!(mask, if (word, packed) == (17879, 36) { 5 } else { 0 });
    state.buffers.get_mut(&2).unwrap()[0] = 0xffff_fff2;
    state.buffers.get_mut(&1).unwrap().fill(POISON);
    assert_eq!(
        run_dispatch(&setup.module, setup.root, &mut state, 1).unwrap(),
        Dispatch::Completed
    );
    let rounds = state.buffers[&1][0];
    assert_eq!(state.buffers[&1][n + 1], word);
    assert_eq!(rounds & !0x2000_0000, products | 0x4000_0000);
    let expanded = rounds & 0x2000_0000 != 0;
    let mut stages = Vec::new();
    let mut start = 0;
    while word != 0 {
        let width = word & 7;
        assert!(matches!(width, 1 | 2 | 4 | 7));
        if width == 7 {
            let count = packed & 7;
            assert!(matches!(count, 1 | 2 | 4));
            tiles.push(count);
            packed >>= 3;
        }
        stages.push((start, width));
        word >>= 3;
        start += width;
    }
    assert_eq!(start, 22);
    assert_eq!(packed, 0);
    (tiles, stages, expanded)
}

#[test]
fn compact_ntt() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/compact");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let original = check_cover(&db, &url, false);

    // Withdraw prices for covers longer than four passes in this
    // database only. Three bits encode a pass. Avoid pinning any price
    // or chosen cut in the exporter.
    let file = db
        .workspace()
        .get(&db, &url.join("src/lib.fe").unwrap())
        .unwrap();
    let source = file.text(&db).clone();
    // Change just the round price, then withdraw the expansion budget.
    // Neither may change the cover, tile positions or arithmetic.
    assert!(original.2);
    for (needle, replacement) in [
        ("[256784, 220480]", "[1, 2]"),
        ("PRODUCTS22, 7, ROUND_NS", "PRODUCTS22, 6, ROUND_NS"),
    ] {
        let changed = source.replacen(needle, replacement, 1);
        assert_ne!(changed, source);
        file.set_text(&mut db).to(changed);
        driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
        let ingot = db.workspace().containing_ingot(&db, url.clone()).unwrap();
        let top = ingot.root_mod(&db);
        let setup = lower_function(&db, find_func(&db, top, "mixed22").unwrap()).unwrap();
        let (tiles, stages, expanded) = selected_stages(&setup);
        assert_eq!(tiles, original.0);
        assert_eq!(stages, original.1);
        assert!(!expanded);
    }
    let edited = source.replacen(
        "let ns = rows[i][1]",
        "let ns = if depth == 22 && rows[i][0] >> 12 != 0 { 0 } else { rows[i][1] }",
        1,
    );
    assert_ne!(edited, source);
    file.set_text(&mut db).to(edited);
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let alternate = check_cover(&db, &url, true);
    assert_ne!(original.0, alternate.0);
    assert_ne!(original.1, alternate.1);
    assert!(alternate.1.len() <= 4);
    assert!(!alternate.2);

    // Re-enable the observations in the same database and check that
    // previously removed declarations return and obsolete ones vanish.
    file.set_text(&mut db).to(source);
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let top = ingot.root_mod(&db);
    let setup = lower_function(&db, find_func(&db, top, "mixed22").unwrap()).unwrap();
    assert_eq!(selected_stages(&setup), original);
    check_positions(&db, top, &original.1);
}

fn check_positions<'db>(
    db: &'db DriverDataBase,
    top: hir::hir_def::TopLevelMod<'db>,
    stages: &[(u32, u32)],
) {
    for start in 0..22 {
        let expected = stages.iter().any(|&(s, width)| s == start && width != 7);
        assert_eq!(
            find_func(db, top, &format!("pass{start:02}")).is_some(),
            expected
        );
    }
}

fn check_cover(db: &DriverDataBase, url: &Url, repriced: bool) -> NativeChoice {
    let ingot = db.workspace().containing_ingot(db, url.clone()).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(db), "{}", diags.format_diags(db));
    let input: Vec<u32> = (0..256u32)
        .map(|i| (i + 1).wrapping_mul(2654435761))
        .collect();
    let want = direct_sum(&input, 2_013_265_921, 31);
    let top = ingot.root_mod(db);
    let setup = lower_function(db, find_func(db, top, "mixed22").unwrap()).unwrap();
    let (tiles, stages, expanded) = selected_stages(&setup);
    println!("setup selected {tiles:?} tiles and stages {stages:?}");
    let output = common::out_dir().map(|dir| if repriced { dir.join("repriced") } else { dir });
    check_positions(db, top, &stages);
    let base: &[&str] = if repriced {
        &["mixed22", "shared22"]
    } else {
        &[
            "b256",
            "l256",
            "r256",
            "b65536",
            "l65536",
            "r65536",
            "win65536",
            "mixed18",
            "mixed20",
            "mixed22",
            "shared22",
            "square16",
            "zig65536",
            "zag65536",
            "fit65536",
            "trained65536",
        ]
    };
    let mut entries: Vec<_> = base.iter().map(|name| (name.to_string(), None)).collect();
    let mut chosen_tiles = tiles.iter();
    for &(start, width) in &stages {
        if width == 7 {
            let chosen = *chosen_tiles.next().expect("missing Fe tile count");
            let large = find_func(db, top, "large_round").unwrap();
            // Keep the logical cover fixed while pricing each legal
            // workgroup size. The selected one is in this same family.
            for count in [1, 2, 4] {
                let fixed =
                    fe_gpu::lower::lower_split_exchange_at(db, large, 22, count, 256, start)
                        .unwrap();
                common::naga_roundtrip(&fixed).unwrap();
                let emit = |form| {
                    fe_gpu::lower::lower_table_with(
                        db,
                        large,
                        22,
                        count,
                        256,
                        fe_gpu::exchange::TableHeader::At(start),
                        |checked| fe_gpu::wgsl::emit_exchange_rounds(checked, form),
                    )
                    .unwrap()
                };
                let specialized = emit(fe_gpu::wgsl::RoundForm::Unrolled);
                let alternating = emit(fe_gpu::wgsl::RoundForm::Alternating);
                common::naga_roundtrip(&alternating).unwrap();
                assert_eq!(alternating.matches("workgroupBarrier();").count(), 7);
                assert!(alternating.contains(&format!("scratch: array<u32, {}>", 256 * count)));
                common::naga_roundtrip(&specialized).unwrap();
                assert_eq!(specialized.matches("workgroupBarrier();").count(), 13);
                // The real limb product must bound both Montgomery additions.
                // Address arithmetic remains checked for arbitrary round inputs.
                for shader in [&fixed, &specialized] {
                    let helper = |name: &str| {
                        shader
                            .split_once(&format!("fn {name}("))
                            .unwrap()
                            .1
                            .split_once("\n}")
                            .unwrap()
                            .0
                    };
                    for name in ["redc", "add", "sub"] {
                        assert!(!helper(name).contains("fault = 17u;"), "{name}");
                    }
                    assert!(helper("source_word").contains("fault = 17u;"));
                }
                if let Some(dir) = output.as_ref() {
                    std::fs::create_dir_all(dir).unwrap();
                    if count == chosen {
                        let form = if expanded { "expanded" } else { "loop" };
                        let selected = if expanded { &specialized } else { &fixed };
                        let file = format!("selected-{form}-{count}-{start}.wgsl");
                        std::fs::write(dir.join(file), selected).unwrap();
                    }
                    std::fs::write(
                        dir.join(format!("alternating-{count}-{start}.wgsl")),
                        alternating,
                    )
                    .unwrap();
                    let file = format!("placed-{count}-{start}.wgsl");
                    std::fs::write(dir.join(file), fixed).unwrap();
                    std::fs::write(
                        dir.join(format!("unrolled-{count}-{start}.wgsl")),
                        specialized,
                    )
                    .unwrap();
                }
            }
        } else {
            entries.push((format!("pass{start:02}"), Some((start, 1u32 << width))));
        }
    }
    assert!(chosen_tiles.next().is_none());
    for (name, header) in entries {
        let entry = find_func(db, top, &name).unwrap();
        let stage = lower_function(db, entry).unwrap_or_else(|d| panic!("{name}: {d}"));
        let (wgsl, _) = wgsl_roundtrip(&stage.module);
        if name == "square16" {
            // A single workgroup reads DC and the high end of the spectrum.
            let n = 65536usize;
            let p = 2013265921u128;
            let inverse = p - (p - 1) / n as u128;
            let input: Vec<_> = (0..n as u32)
                .map(|i| i.wrapping_mul(2654435761) % p as u32)
                .collect();
            let mut want = vec![POISON; 65];
            for (i, slot) in want[..64].iter_mut().enumerate() {
                let x = u128::from(input[(n - i) % n]);
                *slot = (x * x * inverse % p) as u32;
            }
            let buffers = BTreeMap::from([(0, input), (1, vec![POISON; 65])]);
            let (state, dispatch, gpu) = run(&stage, &wgsl, buffers);
            assert_eq!(dispatch, Dispatch::Completed);
            assert_eq!(gpu.status, Some(0));
            assert_eq!(state.buffers[&1], want);
            assert_eq!(gpu.output, want);
        }
        if let Some((start, radix)) = header {
            // A mismatched artifact must fail before any source or table
            // access. The one-word buffers would otherwise fault or change.
            for header in [vec![start + 1, radix], vec![start, radix * 2]] {
                let buffers =
                    BTreeMap::from([(0, vec![0]), (1, vec![POISON]), (2, vec![0]), (3, header)]);
                let (state, dispatch, gpu) = run(&stage, &wgsl, buffers);
                let code = FaultKind::AssertFailed.code();
                assert_eq!(
                    dispatch,
                    Dispatch::Faulted {
                        code,
                        invocation: 0
                    }
                );
                assert_eq!(gpu.status, Some(code));
                assert_eq!(state.buffers[&1], [POISON]);
                assert_eq!(gpu.output, [POISON]);
            }
        }
        if name.ends_with("256") {
            let mut values = input.clone();
            for layer in 0..8 {
                let buffers =
                    BTreeMap::from([(0, values), (1, vec![POISON; 257]), (2, vec![layer])]);
                let mut state = StageState {
                    buffers: buffers.clone(),
                    global_x: 0,
                };
                assert_eq!(
                    run_dispatch(&stage.module, stage.root, &mut state, 128).unwrap(),
                    Dispatch::Completed
                );
                let gpu = device::run_stage(&wgsl, &buffers, 1, 2, true);
                assert_eq!(gpu.status, Some(0));
                assert_eq!(gpu.output, state.buffers[&1]);
                assert_eq!(gpu.output[256], POISON);
                values = gpu.output[..256].to_vec();
            }
            assert_eq!(values, want);
            let invoke = |input: Vec<u32>, params: Vec<u32>, count| {
                let mut state = StageState {
                    buffers: BTreeMap::from([(0, input), (1, vec![POISON; 258]), (2, params)]),
                    global_x: 0,
                };
                assert_eq!(
                    run_dispatch(&stage.module, stage.root, &mut state, count).unwrap(),
                    Dispatch::Completed
                );
                let output = state.buffers.remove(&1).unwrap();
                assert_eq!(output[257], POISON);
                output
            };
            let table = invoke(input.clone(), vec![u32::MAX], 256);
            for depth in [1u32, 2, 4] {
                let mut params = table[..257].to_vec();
                if depth > 1 {
                    params.push(1 << depth);
                }
                let mut values = input.clone();
                for layer in (0..8).step_by(depth as usize) {
                    params[0] = layer;
                    let output = invoke(values, params.clone(), 256 >> depth);
                    assert_eq!(output[256], POISON);
                    values = output[..256].to_vec();
                }
                assert_eq!(values, want);
            }
        }
        if let Some(dir) = output.as_ref() {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(format!("{name}.wgsl")), &wgsl).unwrap();
        }
        println!("{name} {} bytes", wgsl.len());
    }
    (tiles, stages, expanded)
}

#[test]
fn compact_ntt_products() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/compact");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
    // Three independent products in one workgroup with inactive lanes.
    let a: Vec<u32> = (0..48u32).map(|i| i.wrapping_mul(2654435761)).collect();
    let b: Vec<u32> = (0..48u32).map(|i| u32::MAX - i * 13007).collect();
    let mut expected = vec![0; 49];
    expected[48] = POISON;
    for start in [0, 16, 32] {
        for i in 0..16 {
            for j in 0..16 {
                let k = start + (i + j) % 16;
                let term = u128::from(a[start + i]) * u128::from(b[start + j]);
                expected[k] = ((u128::from(expected[k]) + term) % 2_013_265_921) as u32;
            }
        }
    }
    let buffers = BTreeMap::from([(0, a), (1, vec![POISON; 49]), (2, b)]);
    for name in ["poly_mm", "poly_mc", "poly_cm", "poly_cc", "poly_selected"] {
        let entry = find_func(&db, ingot.root_mod(&db), name).unwrap();
        let stage = lower_function(&db, entry).unwrap_or_else(|d| panic!("{name}: {d}"));
        let (wgsl, _) = wgsl_roundtrip(&stage.module);
        assert!(
            !wgsl.contains("if true {") && !wgsl.contains("if false {"),
            "{name}"
        );
        let mut state = StageState {
            buffers: buffers.clone(),
            global_x: 0,
        };
        assert_eq!(
            run_dispatch(&stage.module, stage.root, &mut state, 64).unwrap(),
            Dispatch::Completed
        );
        assert_eq!(state.buffers[&1], expected, "{name} interpreter");
        let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
        assert_eq!(gpu.status, Some(0));
        assert_eq!(gpu.output, expected, "{name} Vulkan");
        if let Some(dir) = common::out_dir() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{name}.wgsl")), &wgsl).unwrap();
        }
        println!("{name} {} bytes, three verified products", wgsl.len());
    }
}

#[test]
fn association_blocks() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/compact");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
    let mut unique = std::collections::BTreeSet::new();
    let fixtures = (0..8).map(|i| (format!("block{i}"), format!("tile{i}"), None));
    let choices = [
        (
            "joint_private".to_string(),
            "private_round".to_string(),
            Some(62),
        ),
        (
            "joint_visible".to_string(),
            "visible_round".to_string(),
            Some(221),
        ),
        (
            "active_private".to_string(),
            "active_private_round".to_string(),
            Some(62),
        ),
        (
            "active_visible".to_string(),
            "active_visible_round".to_string(),
            Some(221),
        ),
    ];
    for (name, round_name, expected) in fixtures.chain(choices) {
        let entry = find_func(&db, ingot.root_mod(&db), &name).unwrap();
        let stage = lower_function(&db, entry).unwrap_or_else(|d| panic!("{name}: {d}"));
        let (wgsl, _) = wgsl_roundtrip(&stage.module);
        if let Some(word) = expected {
            let mut state = StageState {
                buffers: BTreeMap::from([
                    (0, vec![0]),
                    (1, vec![POISON; 65539]),
                    (2, vec![0xfffffff6]),
                ]),
                global_x: 0,
            };
            assert_eq!(
                run_dispatch(&stage.module, stage.root, &mut state, 1).unwrap(),
                Dispatch::Completed
            );
            assert_eq!(state.buffers[&1][65537..], [word, POISON]);
        }
        let round = find_func(&db, ingot.root_mod(&db), &round_name).unwrap();
        let tile = fe_gpu::lower::lower_striped_exchange(&db, round, 16, 4, 256).unwrap();
        common::naga_roundtrip(&tile).unwrap();
        assert!(
            !tile.contains("array<array<u32, 16>"),
            "unfolded masks in {name}"
        );
        if let Some(dir) = common::out_dir() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{round_name}.wgsl")), &tile).unwrap();
            std::fs::write(dir.join(format!("{name}.wgsl")), &wgsl).unwrap();
        }
        assert!(
            !wgsl.contains("array<array<Layer"),
            "unfolded table in {name}"
        );
        assert!(unique.insert(wgsl), "duplicate shader for {name}");
    }
}

#[test]
fn witnessed_cuts() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/compact");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
    let input: Vec<u32> = (1..=16u32).map(|i| i.wrapping_mul(2654435761)).collect();
    let p = 2_013_265_921u64;
    let expected = direct_sum(&input, p as u32, 31);
    let mut first = Vec::new();
    for i in 0..8 {
        let a = u64::from(input[i]) % p;
        let b = u64::from(input[i + 8]) % p;
        first.extend([((a + b) % p) as u32, ((a + p - b) % p) as u32]);
    }
    let mut shared = None;
    for name in [
        "split16",
        "private16",
        "publish16",
        "observed16",
        "middle16",
        "left16",
        "right16",
        "hybrid16",
        "guarded16",
    ] {
        let entry = find_func(&db, ingot.root_mod(&db), name).unwrap();
        let stage = lower_function(&db, entry).unwrap_or_else(|d| panic!("{name}: {d}"));
        let (wgsl, _) = wgsl_roundtrip(&stage.module);
        let mut values = input.clone();
        let mut trace = vec![0];
        while *trace.last().unwrap() < 4 {
            let start = *trace.last().unwrap();
            let buffers = BTreeMap::from([(0, values), (1, vec![POISON; 34]), (2, vec![start])]);
            let (state, dispatch, gpu) = run(&stage, &wgsl, buffers);
            assert_eq!(dispatch, Dispatch::Completed);
            assert_eq!(gpu.status, Some(0));
            assert_eq!(gpu.output, state.buffers[&1]);
            assert_eq!(gpu.output[33], POISON);
            let end = gpu.output[32];
            assert!(start < end && end <= 4);
            trace.push(end);
            values = gpu.output[..16].to_vec();
            if end == 1 {
                assert_eq!(values, first);
            }
            if end == 2 && matches!(name, "right16" | "hybrid16") {
                assert_ne!(&values, shared.as_ref().unwrap());
            } else if end == 2 {
                assert_eq!(&values, shared.get_or_insert_with(|| values.clone()));
            }
            if name == "publish16" && start == 0 {
                assert_eq!(gpu.output[16..32], first);
            } else if name == "middle16" && start == 1 {
                assert_eq!(&gpu.output[16..32], shared.as_ref().unwrap().as_slice());
            } else {
                assert_eq!(gpu.output[16..32], [POISON; 16]);
            }
        }
        if name == "middle16" {
            assert_eq!(trace, [0, 1, 3, 4]);
        } else if matches!(name, "split16" | "observed16") {
            assert_eq!(trace, [0, 1, 2, 4]);
        } else {
            assert_eq!(trace, [0, 2, 4]);
        }
        assert_eq!(values, expected);
        if let Some(dir) = common::out_dir() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{name}.wgsl")), &wgsl).unwrap();
        }
        // Every recipe skips at least one interior start. An attempt
        // to launch it must fault before publishing data or a receipt.
        let skipped = (1..4).find(|x| !trace.contains(x)).unwrap();
        let untouched = vec![POISON; 34];
        let buffers = BTreeMap::from([
            (0, input.clone()),
            (1, untouched.clone()),
            (2, vec![skipped]),
        ]);
        let (state, dispatch, gpu) = run(&stage, &wgsl, buffers);
        let code = FaultKind::AssertFailed.code();
        assert_eq!(
            dispatch,
            Dispatch::Faulted {
                code,
                invocation: 0
            }
        );
        assert_eq!(gpu.status, Some(code));
        assert_eq!(state.buffers[&1], untouched);
        assert_eq!(gpu.output, untouched);
        println!("{name} completed layers {trace:?}");
    }
}

#[test]
fn cooperative_tile() {
    use fe_gpu::wgsl::print_exchange;
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/compact");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let bush = find_func(&db, ingot.root_mod(&db), "bush_round").unwrap();
    use fe_gpu::lower::lower_table_exchange;
    assert!(lower_table_exchange(&db, bush, 16).is_err());
    let table = find_func(&db, ingot.root_mod(&db), "table_round").unwrap();
    assert!(lower_function(&db, table).is_err());
    let cached = lower_table_exchange(&db, table, 16).unwrap();
    common::naga_roundtrip(&cached).unwrap();
    for (entry, file) in [
        ("l_round", "cachedL.wgsl"),
        ("r_round", "cachedR.wgsl"),
        ("win_round", "cachedWin.wgsl"),
    ] {
        let func = find_func(&db, ingot.root_mod(&db), entry).unwrap();
        let shader = lower_table_exchange(&db, func, 16).unwrap();
        common::naga_roundtrip(&shader).unwrap();
        if let Some(dir) = std::env::var_os("FE_GPU_OUT_DIR") {
            std::fs::write(std::path::Path::new(&dir).join(file), shader).unwrap();
        }
    }
    let large = find_func(&db, ingot.root_mod(&db), "large_round").unwrap();
    for width in [1, 2, 4] {
        let split = fe_gpu::lower::lower_split_exchange(&db, large, 22, width, 256).unwrap();
        common::naga_roundtrip(&split).unwrap();
        assert!(split.contains("let digit_pos = tile_header[0]"));
        if let Some(dir) = common::out_dir() {
            std::fs::write(dir.join(format!("shared_tile{width}.wgsl")), split).unwrap();
        }
    }
    let cached22 = lower_table_exchange(&db, large, 22).unwrap();
    common::naga_roundtrip(&cached22).unwrap();
    for width in [2, 4] {
        let striped = fe_gpu::lower::lower_striped_exchange(&db, table, 16, width, 256).unwrap();
        common::naga_roundtrip(&striped).unwrap();
        if let Some(dir) = std::env::var_os("FE_GPU_OUT_DIR") {
            std::fs::write(
                PathBuf::from(dir).join(format!("cached{width}.wgsl")),
                striped,
            )
            .unwrap();
        }
    }
    for width in [2, 4, 8] {
        let striped = fe_gpu::lower::lower_striped_exchange(&db, large, 22, width, 512).unwrap();
        common::naga_roundtrip(&striped).unwrap();
        if let Some(dir) = std::env::var_os("FE_GPU_OUT_DIR") {
            std::fs::write(
                PathBuf::from(dir).join(format!("striped{width}.wgsl")),
                striped,
            )
            .unwrap();
        }
    }
    let lowered = lower_function(&db, bush).unwrap();
    let digit = |depth| fe_gpu::wgsl::print_digit_exchange(&lowered.module, lowered.root, depth);
    assert!(digit(6).is_err() && digit(23).is_err());
    let shader = digit(16).unwrap();
    common::naga_roundtrip(&shader).unwrap();
    let invalid = BTreeMap::from([(0, vec![1; 65536]), (1, vec![POISON; 65536]), (2, vec![10])]);
    let rejected = device::run_stage(&shader, &invalid, 1, 512, true);
    assert_eq!(rejected.status, Some(FaultKind::IndexOutOfBounds.code()));
    assert_eq!(rejected.output, invalid[&1]);
    // The first seven layers on ones leave only the DC term per tile.
    let mut valid = invalid;
    valid.insert(2, vec![0]);
    let missing = device::run_stage(&cached, &valid, 1, 512, true);
    assert_eq!(missing.status, Some(FaultKind::IndexOutOfBounds.code()));
    assert_eq!(missing.output, valid[&1]);
    let first = device::run_stage(&shader, &valid, 1, 512, true);
    let mut powers = vec![0u32];
    let mut w = (1u64 << 32) % 2013265921;
    // Use the primitive 65536th root 31^30720.
    let mut root = 1u64;
    for _ in 0..30720 {
        root = root * 31 % 2013265921;
    }
    for _ in 0..65536 {
        powers.push(w as u32);
        w = w * root % 2013265921;
    }
    valid.insert(2, powers);
    let via_table = device::run_stage(&cached, &valid, 1, 512, true);
    assert_eq!(via_table.status, Some(0));
    assert_eq!(via_table.output, first.output);
    assert_eq!(first.status, Some(0));
    for (i, word) in first.output.iter().enumerate() {
        assert_eq!(*word, if i % 128 == 0 { 128 } else { 0 }, "word {i}");
    }
    let f = find_func(&db, ingot.root_mod(&db), "tile_round").unwrap();
    let entry = lower_function(&db, f).unwrap();
    assert!(print_exchange(&entry.module, entry.root, 0).is_err());
    assert!(print_exchange(&entry.module, entry.root, 33).is_err());
    let mut impure = entry.module.clone();
    impure.functions[entry.root]
        .body
        .push(fe_gpu::gir::Stmt::Block {
            body: vec![fe_gpu::gir::Stmt::Return(Some(fe_gpu::gir::Expr::GlobalX))],
        });
    assert!(print_exchange(&impure, entry.root, 7).is_err());
    let text = print_exchange(&entry.module, entry.root, 7).unwrap();
    common::naga_roundtrip(&text).unwrap();
    let input: Vec<u32> = (1..=256u32).map(|i| i.wrapping_mul(2654435761)).collect();
    let mut expected: Vec<_> = input
        .as_chunks::<128>()
        .0
        .iter()
        .flat_map(|xs| direct_sum(xs, 2_013_265_921, 31))
        .collect();
    expected.push(POISON);
    let buffers = BTreeMap::from([(0, input.clone()), (1, vec![POISON; 257])]);
    let gpu = device::run_stage(&text, &buffers, 1, 2, true);
    assert_eq!(gpu.status, Some(0));
    assert_eq!(gpu.output, expected);
    let short = BTreeMap::from([(0, input[..255].to_vec()), (1, vec![POISON; 257])]);
    let failed = device::run_stage(&text, &short, 1, 2, true);
    assert_eq!(failed.status, Some(FaultKind::IndexOutOfBounds.code()));
    assert_eq!(failed.output, short[&1]);
    if let Some(dir) = common::out_dir() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cached22.wgsl"), &cached22).unwrap();
        std::fs::write(dir.join("cached.wgsl"), &cached).unwrap();
        std::fs::write(dir.join("digit.wgsl"), &shader).unwrap();
        std::fs::write(dir.join("tile128.wgsl"), &text).unwrap();
    }
}

#[test]
fn cooperative_faults() {
    let source = r#"
use std::gpu::{Invocation, ReadBuffer, WriteBuffer}
pub fn isolated(_ start: u32, _ group: u32, _ step: u32, _ lane: u32, _ a: u32, _ b: u32) -> [u32; 4]
    uses (data: ReadBuffer<2, u32>) {
    let bad = data.load(1)
    assert(group != bad || step != data.load(2) || lane != 37)
    [a, b, 2*lane, 2*lane+1]
}
pub fn wrong_slot() uses (data: ReadBuffer<3, u32>) {}
pub fn writable() uses (data: mut WriteBuffer<2, u32>) {}
pub fn device_id() uses (data: ReadBuffer<2, u32>, at: Invocation) {}

pub fn invalid(_ step: u32, _ lane: u32, _ a: u32, _ b: u32) -> [u32; 4] {
    let port: u32 = if lane == 37 && step == 2 { 128 } else { 0 }
    [a, b, port, 1]
}
pub fn early(_ step: u32, _ lane: u32, _ a: u32, _ b: u32) -> [u32; 4] {
    assert(lane != 37 || step != 2)
    [a, b, 0, 1]
}
"#;
    common::with_source("exchange.fe", source, Target::Gpu, |db, top| {
        let f = find_func(db, top, "isolated").unwrap();
        let emit =
            |depth, tiles, limit| fe_gpu::lower::lower_striped_exchange(db, f, depth, tiles, limit);
        for (depth, tiles, limit) in [
            (7, 2, 128),
            (9, 0, 256),
            (9, 3, 256),
            (10, 8, 256),
            (9, 4, 255),
            (12, 16, 1024),
        ] {
            assert!(emit(depth, tiles, limit).is_err());
        }
        // A non-text consumer can inspect the same authorized lane and
        // dispatch geometry without invoking the WGSL printer.
        use fe_gpu::{exchange::TableHeader, lower::lower_table_with};
        let inspect = |lane, start| {
            lower_table_with(db, lane, 9, 4, 256, TableHeader::At(start), |checked| {
                let entry = checked.entry();
                let function = &checked.module().functions[entry.root];
                Ok::<_, String>((entry, function.params.len()))
            })
        };
        let (entry, arity) = inspect(f, 2).unwrap();
        assert_eq!(
            (arity, entry.rounds, entry.depth, entry.tiles),
            (6, 7, Some(9), 4)
        );
        assert_eq!(entry.table, Some(TableHeader::At(2)));
        for (lane, header) in [(f, 3), (find_func(db, top, "device_id").unwrap(), 2)] {
            let denied = lower_table_with(
                db,
                lane,
                9,
                4,
                256,
                TableHeader::At(header),
                |_| -> Result<(), String> { panic!("invalid lane reached consumer") },
            );
            assert!(denied.is_err());
        }
        let shader = emit(9, 4, 256).unwrap();
        common::naga_roundtrip(&shader).unwrap();
        let split = fe_gpu::lower::lower_split_exchange(db, f, 9, 4, 256).unwrap();
        common::naga_roundtrip(&split).unwrap();
        let mut separate = BTreeMap::from([
            (0, (0..512).collect()),
            (1, vec![POISON; 512]),
            (2, vec![POISON, 99]),
            (3, vec![2, 128]),
        ]);
        let good = device::run_stage(&split, &separate, 1, 1, true);
        assert_eq!(good.status, Some(0));
        assert_eq!(good.output, separate[&0]);
        let at = |n| fe_gpu::lower::lower_split_exchange_at(db, f, 9, 4, 256, n);
        assert!(at(3).is_err());
        assert!(at(u32::MAX).is_err());
        let fixed = at(2).unwrap();
        common::naga_roundtrip(&fixed).unwrap();
        let matching = device::run_stage(&fixed, &separate, 1, 1, true);
        assert_eq!(matching.status, Some(0));
        assert_eq!(matching.output, good.output);
        let specialize = |header, form| {
            lower_table_with(db, f, 9, 4, 256, header, |checked| {
                fe_gpu::wgsl::emit_exchange_rounds(checked, form)
            })
            .unwrap()
        };
        use fe_gpu::wgsl::RoundForm::{Alternating, Unrolled};
        let alternate = specialize(TableHeader::At(2), Alternating);
        let alternate_inline = specialize(TableHeader::Inline, Alternating);
        common::naga_roundtrip(&alternate).unwrap();
        let alternate_ok = device::run_stage(&alternate, &separate, 1, 1, true);
        assert_eq!(alternate_ok.status, matching.status);
        assert_eq!(alternate_ok.output, matching.output);
        let expanded = specialize(TableHeader::At(2), Unrolled);
        let expanded_inline = specialize(TableHeader::Inline, Unrolled);
        let replay = device::run_stage(&expanded, &separate, 1, 1, true);
        assert_eq!(replay.status, matching.status);
        assert_eq!(replay.output, matching.output);
        // Position 1 is valid for the dynamic kernel but wrong here.
        separate.get_mut(&3).unwrap()[0] = 1;
        let stale = device::run_stage(&fixed, &separate, 1, 1, true);
        assert_eq!(stale.status, Some(FaultKind::IndexOutOfBounds.code()));
        assert_eq!(stale.output, separate[&1]);
        let alternate_stale = device::run_stage(&alternate, &separate, 1, 1, true);
        assert_eq!(alternate_stale.status, stale.status);
        assert_eq!(alternate_stale.output, stale.output);
        let rejected = device::run_stage(&expanded, &separate, 1, 1, true);
        assert_eq!(rejected.status, stale.status);
        assert_eq!(rejected.output, stale.output);
        separate.get_mut(&3).unwrap()[0] = 3;
        let invalid = device::run_stage(&split, &separate, 1, 1, true);
        assert_eq!(invalid.status, Some(FaultKind::IndexOutOfBounds.code()));
        assert_eq!(invalid.output, separate[&1]);
        // A fault on the final write still suppresses the entire tile.
        for (bad, phase) in (0..4).flat_map(|tile| [0, 3, 6].map(|step| (tile, step))) {
            let buffers = BTreeMap::from([
                (0, (0..512).collect()),
                (1, vec![POISON; 512]),
                (2, vec![2, bad, phase]),
            ]);
            let run = device::run_stage(&shader, &buffers, 1, 1, true);
            assert_eq!(run.status, Some(FaultKind::AssertFailed.code()));
            let alt = device::run_stage(&alternate_inline, &buffers, 1, 1, true);
            assert_eq!(alt.status, run.status);
            assert_eq!(alt.output, run.output);
            let replay = device::run_stage(&expanded_inline, &buffers, 1, 1, true);
            assert_eq!(replay.status, run.status);
            assert_eq!(replay.output, run.output);
            for (i, value) in run.output.iter().enumerate() {
                let expected = if i as u32 % 4 == bad {
                    POISON
                } else {
                    i as u32
                };
                assert_eq!(*value, expected, "tile {bad}, index {i}");
            }
        }
        for name in ["wrong_slot", "writable", "device_id"] {
            let f = find_func(db, top, name).unwrap();
            let denied = fe_gpu::lower::lower_split_exchange(db, f, 9, 4, 256).unwrap_err();
            assert!(denied.to_string().contains("requires only ReadBuffer"));
            let err = fe_gpu::lower::lower_table_exchange(db, f, 16).unwrap_err();
            assert!(err.to_string().contains("requires only ReadBuffer"));
        }
        for (name, fault) in [
            ("invalid", FaultKind::IndexOutOfBounds),
            ("early", FaultKind::AssertFailed),
        ] {
            let f = find_func(db, top, name).unwrap();
            let entry = lower_function(db, f).unwrap();
            let text = fe_gpu::wgsl::print_exchange(&entry.module, entry.root, 7).unwrap();
            common::naga_roundtrip(&text).unwrap();
            let buffers = BTreeMap::from([(0, vec![1; 128]), (1, vec![POISON; 128])]);
            let gpu = device::run_stage(&text, &buffers, 1, 1, true);
            assert_eq!(gpu.status, Some(fault.code()));
            assert_eq!(gpu.output, buffers[&1]);
        }
    });
}

#[test]
fn nested_inverse() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/nested");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
    const P: u32 = 2_013_265_921;
    let mut input = vec![0; 16];
    input.extend([0, P, 2 * P, u32::MAX, P - 1, P + 1, 1, 2].repeat(2));
    for hole in 0..=16 {
        input.extend((0..16).map(|i| if i == hole { 0 } else { P - i - 1 }));
    }
    for name in ["inverse_tight", "inverse_roomy", "inverse_direct"] {
        let entry = find_func(&db, ingot.root_mod(&db), name).unwrap();
        let stage = lower_function(&db, entry).unwrap_or_else(|d| panic!("{name}: {d}"));
        let (wgsl, _) = wgsl_roundtrip(&stage.module);
        let buffers = BTreeMap::from([(0, input.clone()), (1, vec![POISON; input.len() + 1])]);
        let groups = if name == "inverse_direct" { 5 } else { 1 };
        let mut state = StageState {
            buffers: buffers.clone(),
            global_x: 0,
        };
        let dispatch = run_dispatch(
            &stage.module,
            stage.root,
            &mut state,
            groups * WORKGROUP_SIZE,
        )
        .unwrap();
        let gpu = device::run_stage(&wgsl, &buffers, 1, groups, true);
        assert_eq!(dispatch, Dispatch::Completed);
        assert_eq!(gpu.status, Some(0));
        assert_eq!(state.buffers[&1], gpu.output);
        assert_eq!(gpu.output[input.len()], POISON);
        for (&x, &y) in input.iter().zip(&gpu.output) {
            assert!(y < P);
            if x % P == 0 {
                assert_eq!(y, 0);
            } else {
                assert_eq!(u64::from(x) * u64::from(y) % u64::from(P), 1);
            }
        }
        if let Some(dir) = common::out_dir() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{name}.wgsl")), &wgsl).unwrap();
        }
        println!("{name} {} bytes on {}", wgsl.len(), gpu.adapter);
    }
}

#[test]
fn prefix_exchange() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/nested");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
    let input: Vec<u32> = (0..256u32)
        .map(|i| i.wrapping_mul(2654435761) | 1)
        .collect();
    let mut want = vec![POISON; 257];
    for tile in [0, 128] {
        for row in (tile..tile + 64).step_by(16) {
            let (mut m, mut b) = (1u16, 0u16);
            for i in row..row + 16 {
                want[i] = u32::from(m) | (u32::from(b) << 16);
                let k = input[i] as u16;
                m = k.wrapping_mul(m);
                b = k.wrapping_mul(b).wrapping_add(input[i + 64] as u16);
            }
            want[row + 64..row + 80].fill(u32::from(m) | (u32::from(b) << 16));
        }
    }
    // Eight independent 16-point transforms per workgroup. Inputs and
    // outputs are two 64-word planes. Use direct powers in natural order.
    let mut spectrum = vec![POISON; 257];
    for tile in [0, 128] {
        for row in (tile..tile + 64).step_by(8) {
            for k in 0..16 {
                let mut sum = 0;
                for i in 0..16 {
                    let power = (0..i * k).fold(1, |w, _| w * 3 % 17);
                    sum += input[row + i % 8 + 64 * (i / 8)] % 17 * power;
                }
                spectrum[row + k % 8 + 64 * (k / 8)] = sum % 17;
            }
        }
    }
    for name in [
        "adjacent_round",
        "interleaved_round",
        "moving_round",
        "moving_ntt",
        "packed_ntt",
        "fixed_ntt",
        "local_ntt",
        "table_ntt",
        "packed_round",
        "fixed_round",
        "four_sparse",
        "five_round",
        "five_sparse",
        "six_round",
        "six_sparse",
    ] {
        let f = find_func(&db, ingot.root_mod(&db), name).unwrap();
        let entry = lower_function(&db, f).unwrap();
        let transform = name.ends_with("_ntt");
        let rounds = match name {
            "five_round" | "five_sparse" => 6,
            "six_round" | "six_sparse" => 7,
            _ if transform => 4,
            _ => 5,
        };
        let shader = fe_gpu::wgsl::print_exchange(&entry.module, entry.root, rounds).unwrap();
        if name == "moving_ntt" {
            let literal = "array<u32, 128>(";
            assert_eq!(shader.matches(literal).count(), 1);
            let body = shader.split_once("fn moving_ntt(").unwrap().1;
            assert!(body.find(literal).unwrap() < body.find("fault = ").unwrap());
        }
        common::naga_roundtrip(&shader).unwrap();
        let buffers = BTreeMap::from([(0, input.clone()), (1, vec![POISON; 257])]);
        let gpu = device::run_stage(&shader, &buffers, 1, 2, true);
        assert_eq!(gpu.status, Some(0));
        assert_eq!(&gpu.output, if transform { &spectrum } else { &want });
        if let Some(dir) = common::out_dir() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{name}.wgsl")), shader).unwrap();
        }
    }
}

#[test]
fn register_grid() {
    use fe_gpu::exchange::{RegisterGrid, RegisterPass};
    use fe_gpu::lower::lower_register_grid;
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/compact");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
    let find = |name| find_func(&db, ingot.root_mod(&db), name).unwrap();
    let private = lower_function(&db, find("register_sixteen")).unwrap();
    // A CTFE table of references should leave only scalar/pair locals.
    // Input, powers and result arrays are part of the function boundary.
    let bush = private
        .module
        .functions
        .iter()
        .find(|f| f.name == "bush")
        .expect("generated private transform");
    assert!(
        bush.locals
            .iter()
            .all(|v| !matches!(v.ty, Ty::Array { .. })),
        "unexpected temporary array in the generated transform: {:?}",
        bush.locals
    );
    let (shader, _) = wgsl_roundtrip(&private.module);
    if let Some(dir) = common::out_dir() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("register_sixteen.wgsl"), &shader).unwrap();
    }
    for input in inputs() {
        let expected = direct_sum(&input, 2_013_265_921, 31);
        let buffers = BTreeMap::from([(0, input.to_vec()), (1, vec![POISON; 17])]);
        let (state, dispatch, gpu) = run(&private, &shader, buffers);
        assert_eq!(dispatch, Dispatch::Completed);
        assert_eq!(gpu.status, Some(0));
        assert_eq!(gpu.output, state.buffers[&1]);
        assert_eq!(gpu.output[..16], expected);
        assert_eq!(gpu.output[16], POISON);
    }
    let prefix_setup = lower_function(&db, find("prefix_setup")).unwrap();
    let (prefix_shader, _) = wgsl_roundtrip(&prefix_setup.module);
    let axis_setup = lower_function(&db, find("axis_setup")).unwrap();
    let (axis_shader, _) = wgsl_roundtrip(&axis_setup.module);
    let setup = lower_function(&db, find("register_setup")).unwrap();
    let (setup_shader, _) = wgsl_roundtrip(&setup.module);
    let geometry = lower_function(&db, find("register_geometry")).unwrap();
    let result = fe_gpu::interp::run(&geometry.module, geometry.root, vec![]).unwrap();
    use fe_gpu::gir::Val::{Array, U32};
    let Some(Array(fields)) = result.ret else {
        panic!("missing grid")
    };
    let &[U32(digit_bits), U32(rounds), U32(tiles), U32(groups)] = fields.as_slice() else {
        panic!("invalid grid");
    };
    let grid = RegisterGrid {
        pass: RegisterPass::Square,
        digit_bits,
        rounds,
        tiles,
    };
    assert_eq!((digit_bits, rounds, tiles, groups), (2, 4, 4, 64));
    let entry = find("register_round");
    assert!(lower_register_grid(&db, find("bush_round"), grid, 256).is_err());
    assert!(lower_register_grid(&db, find("table_round"), grid, 256).is_err());
    assert!(lower_register_grid(&db, entry, grid, 255).is_err());
    for bad in [
        RegisterGrid {
            pass: RegisterPass::First { second_bits: 0 },
            ..grid
        },
        RegisterGrid {
            pass: RegisterPass::Second { first_bits: 11 },
            ..grid
        },
        RegisterGrid {
            pass: RegisterPass::First { second_bits: 1 },
            ..grid
        },
        RegisterGrid { tiles: 3, ..grid },
        RegisterGrid { tiles: 8, ..grid },
        RegisterGrid { rounds: 0, ..grid },
        RegisterGrid {
            digit_bits: 1,
            ..grid
        },
    ] {
        assert!(lower_register_grid(&db, entry, bad, 1024).is_err());
    }
    let shader = lower_register_grid(&db, entry, grid, 256).unwrap();
    common::naga_roundtrip(&shader).unwrap();
    if let Some(dir) = common::out_dir() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("prefix_setup.wgsl"), prefix_shader).unwrap();
        std::fs::write(dir.join("axis_setup.wgsl"), axis_shader).unwrap();
        std::fs::write(dir.join("register_setup.wgsl"), setup_shader).unwrap();
        std::fs::write(dir.join("register_round.wgsl"), &shader).unwrap();
        for tiles in [1, 2, 4] {
            let code =
                lower_register_grid(&db, entry, RegisterGrid { tiles, ..grid }, 256).unwrap();
            common::naga_roundtrip(&code).unwrap();
            std::fs::write(dir.join(format!("register_{tiles}.wgsl")), code).unwrap();
        }
    }
    let n = 65536;
    let p = 2013265921u64;
    let root = (0..(p - 1) / n as u64).fold(1, |w, _| w * 31 % p);
    let mut table = vec![0];
    let mut w = 1;
    for _ in 0..n {
        table.push(((w << 32) % p) as u32);
        w = w * root % p;
    }
    // Dense geometric input admits a direct oracle for both the private
    // matrix and the published vector. For q = 31 * root^k the sum of
    // q^j over one column, times (1-q^columns), is q^column*(1-31^n).
    let mut power = 1u64;
    let dense: Vec<u32> = (0..n)
        .map(|_| {
            let x = power;
            power = power * 31 % p;
            x as u32
        })
        .collect();
    let numerator = (p + 1 - power) % p;
    assert_ne!(numerator, 0);
    let prefix = lower_function(&db, find("prefix_choice")).unwrap();
    let selected = fe_gpu::interp::run(&prefix.module, prefix.root, vec![]).unwrap();
    assert!(matches!(selected.ret, Some(U32(1))));
    let plan = lower_function(&db, find("axis_plan")).unwrap();
    let result = fe_gpu::interp::run(&plan.module, plan.root, vec![]).unwrap();
    let Some(Array(selected)) = result.ret else {
        panic!("missing axis plan")
    };
    let &[U32(winner), U32(left), U32(right)] = selected.as_slice() else {
        panic!("invalid axis plan")
    };
    assert_eq!(winner, 10);
    for cut in [6u32, 8, 10] {
        let mut input = dense.clone();
        for start in [0, cut] {
            let depth = if start == 0 { cut } else { 16 - cut };
            let (descriptor, kernel) = match depth {
                6 => ("short_geometry", "short_round"),
                8 => ("register_geometry", "register_round"),
                10 => ("long_geometry", "long_round"),
                _ => unreachable!(),
            };
            let axis = lower_function(&db, find(descriptor)).unwrap();
            let Some(Array(words)) = fe_gpu::interp::run(&axis.module, axis.root, vec![])
                .unwrap()
                .ret
            else {
                panic!("missing axis")
            };
            let &[U32(digit_bits), U32(rounds), U32(tiles), U32(count)] = words.as_slice() else {
                panic!("invalid axis")
            };
            assert_eq!(digit_bits * rounds, depth);
            let columns = 1u32 << (16 - depth);
            assert_eq!(tiles * count, columns);
            if cut == winner {
                assert_eq!(count, if start == 0 { left } else { right });
            }
            let pass = if start == 0 {
                RegisterPass::First {
                    second_bits: 16 - cut,
                }
            } else {
                RegisterPass::Second { first_bits: cut }
            };
            let spec = RegisterGrid {
                digit_bits,
                rounds,
                tiles,
                pass,
            };
            let code = lower_register_grid(&db, find(kernel), spec, 256).unwrap();
            common::naga_roundtrip(&code).unwrap();
            if let Some(dir) = common::out_dir() {
                std::fs::write(dir.join(format!("axis_{cut}_{start}.wgsl")), &code).unwrap();
            }
            let mut params = table.clone();
            params[0] = if start == 0 { cut } else { 0 };
            let mut buffers = BTreeMap::from([(0, input), (1, vec![POISON; n + 1]), (2, params)]);
            let wrong = device::run_stage(&code, &buffers, 1, count, true);
            assert_eq!(wrong.status, Some(FaultKind::IndexOutOfBounds.code()));
            assert!(wrong.output.iter().all(|&x| x == POISON));
            buffers.get_mut(&2).unwrap()[0] = start;
            let mut actual = device::run_stage(&code, &buffers, 1, count, true);
            assert_eq!(actual.status, Some(0));
            assert_eq!(actual.output.pop(), Some(POISON));
            input = actual.output;
            if start == 0 {
                let observer = find(match cut {
                    6 => "short_snapshot",
                    8 => "square_snapshot",
                    10 => "long_snapshot",
                    _ => unreachable!(),
                });
                let observed = |prefix_bits| RegisterGrid {
                    pass: RegisterPass::FirstWithSnapshot {
                        second_bits: 16 - cut,
                        prefix_bits,
                    },
                    ..spec
                };
                assert!(lower_register_grid(&db, observer, spec, 256).is_err());
                assert!(lower_register_grid(&db, find(kernel), observed(1), 256).is_err());
                for invalid in [0, 2, u32::MAX] {
                    assert!(lower_register_grid(&db, observer, observed(invalid), 256).is_err());
                }
                let copied = lower_register_grid(&db, observer, observed(1), 256).unwrap();
                common::naga_roundtrip(&copied).unwrap();
                if let Some(dir) = common::out_dir() {
                    std::fs::write(dir.join(format!("snapshot_{cut}.wgsl")), &copied).unwrap();
                }
                buffers.insert(3, vec![POISON; n + 1]);
                let main = device::run_stage(&copied, &buffers, 1, count, true);
                assert_eq!(main.status, Some(0));
                assert_eq!(main.output[n], POISON);
                assert_eq!(main.output[..n], input);
                let snapshot = device::run_stage(&copied, &buffers, 3, count, true);
                assert_eq!(snapshot.status, Some(0));
                assert_eq!(snapshot.output[n], POISON);
                for j in 0..n / 2 {
                    let (a, b) = (u64::from(dense[j]), u64::from(dense[j + n / 2]));
                    assert_eq!(u64::from(snapshot.output[2 * j]), (a + b) % p);
                    assert_eq!(u64::from(snapshot.output[2 * j + 1]), (a + p - b) % p);
                }
                // A late table fault must suppress the saved first round as
                // well. A short snapshot must refuse the entire dispatch.
                buffers.insert(2, vec![0]);
                let failed = device::run_stage(&copied, &buffers, 3, count, true);
                assert_eq!(failed.status, Some(FaultKind::IndexOutOfBounds.code()));
                assert!(failed.output.iter().all(|&x| x == POISON));
                buffers.insert(2, table.clone());
                buffers.insert(3, vec![POISON; n - 1]);
                let short = device::run_stage(&copied, &buffers, 1, count, true);
                assert_eq!(short.status, Some(FaultKind::IndexOutOfBounds.code()));
                assert!(short.output.iter().all(|&x| x == POISON));
            }
            let stride = if start == 0 { columns as usize } else { 1 };
            let mut q = 31;
            for k in 0..n / stride {
                let mut step = q;
                for _ in 0..stride.trailing_zeros() {
                    step = step * step % p;
                }
                assert_ne!(step, 1);
                let mut expected = numerator;
                for j in 0..stride {
                    let address = j * (n / stride) + k;
                    let word = u64::from(input[address]);
                    assert!(word < p);
                    assert_eq!(
                        word * (p + 1 - step) % p,
                        expected,
                        "cut {cut} start {start} address {address}"
                    );
                    expected = expected * q % p;
                }
                q = q * root % p;
            }
        }
    }
    let run = |xs: Vec<u32>, params: Vec<u32>, groups| {
        let buffers = BTreeMap::from([(0, xs), (1, vec![POISON; n + 1]), (2, params)]);
        device::run_stage(&shader, &buffers, 1, groups, true)
    };
    let mut xs = vec![0; n];
    xs[1] = 1;
    let mut first = run(xs.clone(), table.clone(), groups);
    assert_eq!(first.status, Some(0));
    assert_eq!(first.output.pop(), Some(POISON));
    for (i, &word) in first.output.iter().enumerate() {
        assert_eq!(u64::from(word), if i / 256 == 1 { w } else { 0 });
        if i / 256 == 1 {
            w = w * root % p;
        }
    }
    table[0] = 8;
    let second = run(first.output, table, groups);
    assert_eq!(second.status, Some(0));
    assert_eq!(second.output[n], POISON);
    w = 1;
    for &word in &second.output[..n] {
        assert_eq!(u64::from(word), w);
        w = w * root % p;
    }
    for (params, groups) in [(vec![0], 64), (vec![1], 64), (vec![8], 63)] {
        let failed = run(xs.clone(), params, groups);
        assert_eq!(failed.status, Some(FaultKind::IndexOutOfBounds.code()));
        assert!(failed.output.iter().all(|&x| x == POISON));
    }
}

#[test]
fn scan_publication() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../demos/shapes-const-probe/nested");
    let url = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(!init_ingot(&mut db, &url));
    let ingot = db.workspace().containing_ingot(&db, url).unwrap();
    let diags = db.run_on_ingot(ingot);
    assert!(!diags.has_errors(&db), "{}", diags.format_diags(&db));
    let execute = |name: &str, input: &[u32], expected: &[u32]| {
        let f = find_func(&db, ingot.root_mod(&db), name).unwrap();
        let entry = lower_function(&db, f).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (wgsl, _) = wgsl_roundtrip(&entry.module);
        // Only the fused entry may contain both halves. A flattened
        // block used to leave the resume call after a WGSL break.
        let calls = if name == "scan_saved" { 2 } else { 1 };
        assert_eq!(wgsl.matches(" = routed_steps(").count(), calls, "{name}");
        let mut want = expected.to_vec();
        want.push(POISON);
        let buffers = BTreeMap::from([(0, input.to_vec()), (1, vec![POISON; want.len()])]);
        let (state, dispatch, gpu) = run(&entry, &wgsl, buffers);
        assert_eq!(dispatch, Dispatch::Completed);
        assert_eq!(gpu.status, Some(0));
        assert_eq!(state.buffers[&1], want, "{name} interpreter");
        assert_eq!(gpu.output, want, "{name} device");
        if let Some(dir) = common::out_dir() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{name}.wgsl")), &wgsl).unwrap();
        }
        println!("{name} {} bytes on {}", wgsl.len(), gpu.adapter);
        gpu.output[..expected.len()].to_vec()
    };
    let mut input: Vec<_> = (0..16 * 13u32)
        .map(|i| i.wrapping_mul(2654435761))
        .collect();
    input[..2].copy_from_slice(&[0x10002, 0x10003]);
    input[16..32].fill(u32::MAX);
    let mut full = Vec::new();
    let mut block = Vec::new();
    let mut saved = Vec::new();
    for xs in input.as_chunks::<16>().0 {
        let mut result = vec![1];
        let mut checkpoint = Vec::new();
        let mut total = (1u16, 0u16);
        let mut local = total;
        for (i, &word) in xs.iter().enumerate() {
            if i % 4 == 0 {
                local = (1, 0);
            }
            let m = word as u16;
            let b = (word >> 16) as u16;
            for (a, c) in [&mut total, &mut local] {
                *a = m.wrapping_mul(*a);
                *c = m.wrapping_mul(*c).wrapping_add(b);
            }
            let pack = |(a, c): (u16, u16)| u32::from(a) | (u32::from(c) << 16);
            result.push(pack(total));
            checkpoint.push(pack(local));
        }
        full.extend_from_slice(&result);
        block.extend_from_slice(&checkpoint);
        saved.extend(result);
        saved.extend(checkpoint);
    }
    assert_eq!(block[1], 0x40006); // Reversing the first two maps gives 0x30006.
    let actual = execute("scan_boundary", &input, &block);
    execute("scan_resume", &actual, &full);
    execute("scan_saved", &input, &saved);
}
