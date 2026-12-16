//! Diagnose the GPU lowering boundary of the Fe perturbation ingot.

mod common;

use ::common::{InputDb, compilation::Target};
use common::{find_func, out_dir, wgsl_roundtrip, with_source};
use driver::{DriverDataBase, init_ingot};
use fe_gpu::gir::{FaultKind, Val};
use fe_gpu::interp::{Dispatch, EvalError, StageState, run, run_dispatch};
use fe_gpu::lower::{LowerDiag, Lowered, lower_function};
use hir::hir_def::{HirIngot, TopLevelMod};
use salsa::Setter;
use std::path::PathBuf;
use url::Url;

const CONTROLS: &str = r#"
struct Flag { present: bool, word: u32 }
fn record(_ present: bool, _ word: u32) -> u32 {
    let flag = Flag { present, word }
    if flag.present { flag.word } else { 0 }
}

fn represented_enum(_ present: bool, _ word: u32) -> u32 {
    let value = if present { Option::Some(word) } else { Option::None }
    match value { Option::Some(word) => word, Option::None => 0 }
}

fn checked_u32(_ a: u32, _ b: u32) -> u32 { a + b }
fn checked_u64(_ a: u64, _ b: u64) -> u64 { a + b }

trait WordSource {
    fn word(self) -> u32
}
impl WordSource for std::gpu::Host {
    fn word(self) -> u32 { 7 }
}
struct StoredWord { value: u32 }
impl WordSource for StoredWord {
    fn word(self) -> u32 { self.value }
}

fn from_provider() -> u32 uses (provider: WordSource) {
    provider.word()
}

#[test]
fn root_provider() uses (provider: WordSource) {
    assert(from_provider() == 7)
}

fn data_provider(_ value: u32) -> u32 {
    with (WordSource = StoredWord { value }) {
        from_provider()
    }
}
"#;

const PIXEL_CONSUMER: &str = r#"
use ingot::{Complex, PixelOutcome, Real, RootArithmetic, build, perturb_pixel}

fn check_pixel() -> bool uses (arithmetic: RootArithmetic) {
    let re = match Real::from_scaled(false, [0, 0, 0, 3]) {
        Option::Some(re) => re,
        Option::None => return false,
    }
    let reference = build(Complex::zero(), 1)
    let pixel = Complex { re, im: Real::zero() }
    let result = perturb_pixel(ref reference, pixel, 1)
    match result.outcome {
        PixelOutcome::Escaped => {},
        _ => return false,
    }
    let center = result.sample.center
    let re = center.re.scaled_magnitude()
    let im = center.im.scaled_magnitude()
    result.certified_steps == 1 && result.sample.radius == 0
        && !center.re.negative() && !center.im.negative()
        && re[0] == 0 && re[1] == 0 && re[2] == 0 && re[3] == 3
        && im[0] == 0 && im[1] == 0 && im[2] == 0 && im[3] == 0
}
"#;

fn lower<'db>(
    db: &'db DriverDataBase,
    module: TopLevelMod<'db>,
    name: &str,
) -> Result<Lowered, LowerDiag> {
    let function = find_func(db, module, name).unwrap_or_else(|| panic!("missing {name}"));
    let result = lower_function(db, function);
    match &result {
        Ok(lowered) => println!(
            "LOWER {name}: accepted ({} GIR functions)",
            lowered.module.functions.len()
        ),
        Err(diag) => println!("LOWER {name}: {diag}"),
    }
    result
}

fn probe_controls() {
    with_source(
        "perturb_controls.fe",
        CONTROLS,
        Target::Gpu,
        |db, module| {
            println!("FRONTEND controls: accepted");
            let record = lower(db, module, "record").expect("record and branch control");
            let result = run(
                &record.module,
                record.root,
                vec![Val::Bool(true), Val::U32(7)],
            );
            assert_eq!(result.unwrap().ret, Some(Val::U32(7)));
            let represented_enum =
                lower(db, module, "represented_enum").expect("represented enum control");
            for (present, expected) in [(true, 7), (false, 0)] {
                let result = run(
                    &represented_enum.module,
                    represented_enum.root,
                    vec![Val::Bool(present), Val::U32(7)],
                );
                assert_eq!(result.unwrap().ret, Some(Val::U32(expected)));
            }
            println!("GIR represented_enum: Some(7) returned 7, None returned 0");

            let add = lower(db, module, "checked_u32").expect("checked u32 control");
            let add_words = |a, b| run(&add.module, add.root, vec![Val::U32(a), Val::U32(b)]);
            assert_eq!(add_words(6, 1).unwrap().ret, Some(Val::U32(7)));
            assert_eq!(
                add_words(u32::MAX, 1),
                Err(EvalError::Fault(FaultKind::Overflow.code()))
            );
            println!("GIR checked_u32: ordinary sum and overflow fault verified");
            match lower(db, module, "checked_u64") {
                Err(diag) => assert_eq!(diag.message, "type `u64` (U64) is not supported"),
                Ok(_) => panic!("checked u64 unexpectedly lowered"),
            }

            let host = lower(db, module, "root_provider").expect("GPU root provider control");
            run(&host.module, host.root, vec![]).expect("GPU root provider assertion");
            let _ = lower(db, module, "data_provider");
        },
    );
}

// Independent packet literals. At c = 1 the exact iterates are 1, 2, 5.
// One complete edge must rebase and escape at 3. A partial edge is invalid.
fn check_packet(stage: &Lowered) {
    const EMPTY: u32 = 0xdead_beef;
    let header = [1, 1, 3, 96, 0, 0, 0, 1, 0, 0, 0, 0];
    let edge = [0, 0, 0, 1, 0, 0, 0, 0, 0];
    for count in 0..=edge.len() {
        let input = [header.as_slice(), &edge[..count]].concat();
        let mut state = StageState {
            buffers: [(0, input), (1, vec![EMPTY; 2])].into(),
            global_x: 0,
        };
        let dispatch = run_dispatch(&stage.module, stage.root, &mut state, 2).unwrap();
        if count == 0 || count == edge.len() {
            assert_eq!(dispatch, Dispatch::Completed);
            assert_eq!(state.buffers[&1], [3, EMPTY]);
        } else {
            assert_eq!(
                dispatch,
                Dispatch::Faulted {
                    code: FaultKind::AssertFailed.code(),
                    invocation: 0,
                }
            );
            assert_eq!(state.buffers[&1], [EMPTY; 2]);
        }
    }
}

// The square explorer interprets word three as a binary32 zoom. Old
// discrete frames and off-grid zooms must fail before touching output.
fn check_explorer(stage: &Lowered) {
    const EMPTY: u32 = 0xdead_beef;
    let header = [1, 1, 3, 0x33271301, 0, 0, 0, 1, 0, 0, 0, 0];
    for (slot, value, extra) in [
        (0, 1, 0),
        (0, 0, 0),
        (0, 3, 0),
        (1, 2, 0),
        (2, 0, 0),
        (2, 8193, 0),
        (3, 96, 0),
        (3, 0x7f800000, 0),
        (3, 0x129e74d2, 0),
        (0, 1, 1),
        (0, 1, 36),
    ] {
        let mut input = header.to_vec();
        input[slot] = value;
        input.resize(header.len() + extra, 0);
        let mut state = StageState {
            buffers: [(0, input), (1, vec![0, 1]), (2, vec![EMPTY; 2])].into(),
            global_x: 0,
        };
        let result = run_dispatch(&stage.module, stage.root, &mut state, 2).unwrap();
        if (slot, value, extra) == (0, 1, 0) {
            assert_eq!(result, Dispatch::Completed);
            assert_eq!(state.buffers[&2], [3, EMPTY]);
        } else {
            assert!(matches!(result, Dispatch::Faulted { invocation: 0, .. }));
            assert_eq!(state.buffers[&2], [EMPTY; 2]);
        }
    }
    for window in [
        vec![0],
        vec![0, 0],
        vec![1, 1],
        vec![0, 2],
        vec![u32::MAX, 2],
        vec![0, 1, 0],
    ] {
        let mut state = StageState {
            buffers: [(0, header.to_vec()), (1, window), (2, vec![EMPTY; 2])].into(),
            global_x: 0,
        };
        let result = run_dispatch(&stage.module, stage.root, &mut state, 2).unwrap();
        assert!(matches!(result, Dispatch::Faulted { invocation: 0, .. }));
        assert_eq!(state.buffers[&2], [EMPTY; 2]);
    }
}

fn check_slices(stage: &Lowered) {
    const EMPTY: u32 = 0xdead_beef;
    let header = vec![1, 1, 4, 0x33271301, 0, 0, 0, 1, 0, 0, 0, 0];
    let run = |start, stop, bank: Vec<u32>| {
        let mut state = StageState {
            buffers: [
                (0, header.clone()),
                (1, vec![0, 1, start, stop]),
                (2, bank),
                (3, vec![EMPTY; 15]),
            ]
            .into(),
            global_x: 0,
        };
        let result = run_dispatch(&stage.module, stage.root, &mut state, 2).unwrap();
        (result, state.buffers.remove(&3).unwrap())
    };
    let mut bank = vec![0; 14];
    for start in 0..4 {
        let (result, mut output) = run(start, start + 1, bank);
        assert_eq!(result, Dispatch::Completed);
        assert_eq!(output.pop(), Some(EMPTY));
        assert_eq!(output[0], if start < 2 { 0 } else { 3 });
        assert_eq!(output[1], start + 1);
        bank = output;
    }
    for (start, stop, size) in [(0, 0, 14), (0, 5, 14), (1, 2, 14), (0, 1, 13)] {
        let (result, output) = run(start, stop, vec![0; size]);
        assert!(matches!(result, Dispatch::Faulted { invocation: 0, .. }));
        assert_eq!(output, [EMPTY; 15]);
    }
}

#[test]
fn perturb_probe() {
    probe_controls();

    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../demos/orbit/fe/perturb_reference")
        .canonicalize()
        .expect("perturbation ingot directory");
    let url = Url::from_directory_path(dir).expect("ingot URL");
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    assert!(
        !init_ingot(&mut db, &url),
        "ingot loading reported diagnostics"
    );
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let ingot = db
        .workspace()
        .containing_ingot(&db, url.clone())
        .expect("ingot");
    let diagnostics = db.run_on_ingot(ingot);
    let hir = diagnostics.format_diags(&db);
    println!("FRONTEND original ingot HIR: {hir:?}");
    assert!(!diagnostics.has_errors(&db), "{hir}");
    drop(diagnostics);
    let mir = db.mir_diagnostics_for_ingot(ingot);
    let mir_text = db.format_complete_diagnostics(&mir);
    println!("FRONTEND original ingot MIR: {mir_text:?}");
    assert!(mir.is_empty(), "{mir_text}");

    let pixel = lower(&db, ingot.root_mod(&db), "perturb_pixel")
        .expect("original perturb_pixel must lower");
    let (own, naga) = wgsl_roundtrip(&pixel.module);
    println!(
        "WGSL perturb_pixel: accepted by Naga, own={} bytes, naga={} bytes",
        own.len(),
        naga.len()
    );
    if let Some(dir) = out_dir() {
        std::fs::create_dir_all(&dir).expect("create WGSL output directory");
        std::fs::write(dir.join("perturb_pixel.own.wgsl"), own).expect("write Fe WGSL");
        std::fs::write(dir.join("perturb_pixel.naga.wgsl"), naga).expect("write Naga WGSL");
    }

    let stage = lower(&db, ingot.root_mod(&db), "orbit_pixels").expect("frame stage");
    check_packet(&stage);
    let (code, _) = wgsl_roundtrip(&stage.module);
    if let Some(dir) = out_dir() {
        std::fs::write(dir.join("orbit_pixels.wgsl"), &code).unwrap();
    }

    let explorer = lower(&db, ingot.root_mod(&db), "explorer_pixels").expect("explorer stage");
    check_explorer(&explorer);
    let (code, _) = wgsl_roundtrip(&explorer.module);
    if let Some(dir) = out_dir() {
        std::fs::write(dir.join("explorer_pixels.wgsl"), &code).unwrap();
    }

    let sliced = lower(&db, ingot.root_mod(&db), "explorer_slice").expect("checkpoint stage");
    check_slices(&sliced);
    let (code, _) = wgsl_roundtrip(&sliced.module);
    if let Some(dir) = out_dir() {
        std::fs::write(dir.join("explorer_slice.wgsl"), &code).unwrap();
    }

    let preview = lower(&db, ingot.root_mod(&db), "explorer_preview").expect("preview stage");
    let (code, _) = wgsl_roundtrip(&preview.module);
    if let Some(dir) = out_dir() {
        std::fs::write(dir.join("explorer_preview.wgsl"), &code).unwrap();
    }

    let opened = lower(&db, ingot.root_mod(&db), "explorer_opened").expect("opening stage");
    let (code, _) = wgsl_roundtrip(&opened.module);
    if let Some(dir) = out_dir() {
        std::fs::write(dir.join("explorer_opened.wgsl"), &code).unwrap();
    }

    let distance = lower(&db, ingot.root_mod(&db), "explorer_distance").expect("distance stage");
    let (code, _) = wgsl_roundtrip(&distance.module);
    if let Some(dir) = out_dir() {
        std::fs::write(dir.join("explorer_distance.wgsl"), &code).unwrap();
    }

    let consumer_url = url.join("src/pixel_probe.fe").expect("pixel consumer URL");
    let consumer = db
        .workspace()
        .touch(&mut db, consumer_url, Some(PIXEL_CONSUMER.into()));
    driver::generation::prepare_ingots(&mut db, std::slice::from_ref(&url)).unwrap();
    let module = db.top_mod(consumer);
    let diagnostics = db.run_on_top_mod(module);
    assert!(
        !diagnostics.has_errors(&db),
        "{}",
        diagnostics.format_diags(&db)
    );
    let check = lower(&db, module, "check_pixel").expect("pixel consumer must lower");
    let result = run(&check.module, check.root, vec![]).expect("interpret pixel consumer");
    // The first iterate is exactly 3 + 0i, beyond the bailout radius of 2.
    assert_eq!(result.ret, Some(Val::Bool(true)), "pixel at c = 3 + 0i");
    println!("GIR check_pixel: escaped at step 1 with center 3 + 0i and radius 0");
}
