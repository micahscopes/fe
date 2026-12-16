//! The Orbit explorer's compute stage (`demos/orbit/fe/orbit_stage`), generated through this
//! crate and checked on its software route: the shader is printed, accepted by Naga, run on a
//! wgpu adapter and run by the GIR interpreter, and the escape counts are compared with an
//! oracle written directly on big integers (the mathematics of `common::cases::orbit_step`).
//!
//! `FE_GPU_OUT_DIR`, when set, receives `main.wgsl` and `stage.json`, which the page serves.
//! The adapter is chosen as in `stage_run.rs`.

mod common;

use ::common::InputDb;
use ::common::compilation::Target;
use common::{device, find_func, naga_roundtrip};
use driver::DriverDataBase;
use fe_gpu::gir::Access;
use fe_gpu::interp::{Dispatch, StageState, run_dispatch, run_stage as interpret_stage};
use fe_gpu::lower::{Options, lower_function_with};
use num_bigint::BigUint;
use salsa::Setter;
use std::collections::BTreeMap;
use std::path::PathBuf;
use url::Url;

const WORKGROUP: u32 = 64;
const FRAC: u32 = 91;

fn demo_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../demos/orbit")
        .canonicalize()
        .expect("demos/orbit exists")
}

// ----- the view -----

/// A coordinate `sign * numerator / 2^k`.
#[derive(Clone, Copy)]
struct Dyadic {
    negative: bool,
    numerator: u32,
    k: u32,
}

#[derive(Clone)]
struct Spec {
    name: &'static str,
    width: u32,
    height: u32,
    limit: u32,
    centre_re: Dyadic,
    centre_im: Dyadic,
    half_pixel: Dyadic,
}

fn dyadic(sign: &str, numerator: &str, k: &str) -> Dyadic {
    Dyadic {
        negative: sign == "-",
        numerator: numerator.parse().expect("numerator"),
        k: k.parse().expect("k"),
    }
}

/// The specified frame, from the line-based `site/view.txt` that the page reads too.
fn specified_view() -> Spec {
    let text = std::fs::read_to_string(demo_dir().join("site/view.txt")).expect("view.txt");
    let mut spec = Spec {
        name: "specified",
        width: 0,
        height: 0,
        limit: 0,
        centre_re: dyadic("+", "0", "0"),
        centre_im: dyadic("+", "0", "0"),
        half_pixel: dyadic("+", "0", "0"),
    };
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
    {
        let f: Vec<&str> = line.split_whitespace().collect();
        match f[0] {
            "width" => spec.width = f[1].parse().unwrap(),
            "height" => spec.height = f[1].parse().unwrap(),
            "limit" => spec.limit = f[1].parse().unwrap(),
            "centre_re" => spec.centre_re = dyadic(f[1], f[2], f[3]),
            "centre_im" => spec.centre_im = dyadic(f[1], f[2], f[3]),
            "half_pixel" => spec.half_pixel = dyadic(f[1], f[2], f[3]),
            other => panic!("unknown field {other}"),
        }
    }
    spec
}

/// A small frame at a scale of 2^-26 per pixel on the boundary of the set, chosen with the
/// big-integer oracle (`demos/orbit/site/oracle.mjs`) because it crosses the boundary: of its
/// 384 pixels the oracle finds 189 that escape (counts 364 to 511) and 195 that do not escape
/// within 512 steps. Its coordinates use fractional digits that the specified frame leaves zero.
fn deep_view() -> Spec {
    Spec {
        name: "deep",
        width: 24,
        height: 16,
        limit: 512,
        centre_re: dyadic("-", "1596963571", "31"),
        centre_im: dyadic("+", "283095004", "31"),
        half_pixel: dyadic("+", "1", "27"),
    }
}

// ----- the oracle: sign and magnitude on big integers -----

#[derive(Clone)]
struct Fx {
    neg: bool,
    mag: BigUint,
}

fn modulus() -> BigUint {
    BigUint::from(1u32) << 104u32
}

fn from_dyadic(d: Dyadic) -> Fx {
    Fx {
        neg: d.negative,
        mag: BigUint::from(d.numerator) << (FRAC - d.k),
    }
}

fn digits(v: &BigUint) -> [u32; 8] {
    let mut out = [0u32; 8];
    let mut rest = v.clone();
    for slot in out.iter_mut() {
        *slot = (&rest % 8192u32)
            .to_u32_digits()
            .first()
            .copied()
            .unwrap_or(0);
        rest /= 8192u32;
    }
    out
}

fn add(a: &Fx, b: &Fx) -> Fx {
    if a.neg == b.neg {
        Fx {
            neg: a.neg,
            mag: (&a.mag + &b.mag) % modulus(),
        }
    } else if a.mag < b.mag {
        Fx {
            neg: b.neg,
            mag: &b.mag - &a.mag,
        }
    } else {
        Fx {
            neg: a.neg,
            mag: &a.mag - &b.mag,
        }
    }
}

fn neg(a: &Fx) -> Fx {
    Fx {
        neg: !a.neg,
        mag: a.mag.clone(),
    }
}

fn mul(a: &Fx, b: &Fx) -> Fx {
    let half = BigUint::from(1u32) << (FRAC - 1);
    Fx {
        neg: a.neg != b.neg,
        mag: (((&a.mag * &b.mag) + half) >> FRAC) % modulus(),
    }
}

fn integer(negative: bool, magnitude: u32) -> Fx {
    Fx {
        neg: negative,
        mag: BigUint::from(magnitude) << FRAC,
    }
}

fn half_pixels_from_middle(doubled: u32, extent: u32) -> Fx {
    if doubled >= extent {
        integer(false, doubled - extent)
    } else {
        integer(true, extent - doubled)
    }
}

fn escape_count(spec: &Spec, x: u32, y: u32) -> u32 {
    let (re0, im0, hp) = (
        from_dyadic(spec.centre_re),
        from_dyadic(spec.centre_im),
        from_dyadic(spec.half_pixel),
    );
    let dx = half_pixels_from_middle(2 * x + 1, spec.width);
    let dy = half_pixels_from_middle(2 * y + 1, spec.height);
    let cr = add(&re0, &mul(&dx, &hp));
    let ci = add(&im0, &neg(&mul(&dy, &hp)));
    let four = BigUint::from(4u32) << FRAC;
    let (mut zr, mut zi) = (integer(false, 0), integer(false, 0));
    for n in 1..=spec.limit {
        let xx = mul(&zr, &zr);
        let yy = mul(&zi, &zi);
        let xy = mul(&zr, &zi);
        zr = add(&add(&xx, &neg(&yy)), &cr);
        zi = add(&add(&xy, &xy), &ci);
        let norm = add(&mul(&zr, &zr), &mul(&zi, &zi));
        if norm.mag > four {
            return n;
        }
    }
    0
}

fn params_words(spec: &Spec) -> Vec<u32> {
    let mut w = vec![spec.width, spec.height, spec.limit];
    for d in [spec.centre_re, spec.centre_im, spec.half_pixel] {
        let fx = from_dyadic(d);
        w.push(fx.neg as u32);
        w.extend(digits(&fx.mag));
    }
    w
}

fn mismatches(got: &[u32], want: &[u32]) -> usize {
    got.len().abs_diff(want.len()) + got.iter().zip(want).filter(|(a, b)| a != b).count()
}

// ----- the stage -----

fn with_stage<R>(
    f: impl for<'db> FnOnce(&'db DriverDataBase, hir::hir_def::TopLevelMod<'db>) -> R,
) -> R {
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    let url = Url::from_directory_path(demo_dir().join("fe/orbit_stage")).expect("directory url");
    assert!(
        !driver::init_ingot(&mut db, &url),
        "ingot resolution has diagnostics"
    );
    let ingot = db
        .workspace()
        .containing_ingot(&db, url.clone())
        .expect("ingot is registered");
    let diags = db.run_on_ingot(ingot);
    assert!(
        diags.is_empty(),
        "front-end diagnostics:\n{}",
        diags.format_diags(&db)
    );
    let top_mod = db.top_mod(ingot.root_file(&db).expect("root file"));
    f(&db, top_mod)
}

#[test]
fn orbit_stage() {
    with_stage(|db, top_mod| {
        let main = find_func(db, top_mod, "main").expect("entry `main`");
        let lowered =
            lower_function_with(db, main, Options::default()).unwrap_or_else(|e| panic!("{e}"));
        let manifest = lowered.manifest.clone().expect("a stage has a manifest");
        let text = fe_gpu::wgsl::print_module(&lowered.module)
            .unwrap_or_else(|e| panic!("print failed: {e}"));
        let naga_text = naga_roundtrip(&text).unwrap_or_else(|e| panic!("naga rejected:\n{e}"));
        println!(
            "ORBITSTAGE bytes={} naga_bytes={} functions={} statements={} bindings={} status={}",
            text.len(),
            naga_text.len(),
            lowered.module.functions.len(),
            lowered.module.statement_count(),
            manifest.buffers.len(),
            manifest.status
        );
        if let Some(out) = common::out_dir() {
            std::fs::create_dir_all(&out).expect("output directory");
            std::fs::write(out.join("main.wgsl"), &text).expect("write wgsl");
            let buffers: Vec<String> = manifest
                .buffers
                .iter()
                .map(|b| {
                    let access = match b.access {
                        Access::Read => "read",
                        Access::ReadWrite => "read_write",
                    };
                    format!("{{\"slot\":{},\"access\":\"{access}\"}}", b.slot)
                })
                .collect();
            let json = format!(
                "{{\"entry\":\"main\",\"workgroup_size\":{WORKGROUP},\"status_binding\":{},\"buffers\":[{}]}}\n",
                manifest.status,
                buffers.join(",")
            );
            std::fs::write(out.join("stage.json"), json).expect("write manifest");
        }

        for spec in [specified_view(), deep_view()] {
            let pixels = (spec.width * spec.height) as usize;
            let workgroups = (pixels as u32).div_ceil(WORKGROUP) + 1;
            let threads = workgroups * WORKGROUP;
            let buffers: BTreeMap<u32, Vec<u32>> = BTreeMap::from([
                (0, params_words(&spec)),
                (1, vec![0xDEAD_BEEF; threads as usize]),
                (2, vec![0xDEAD_BEEF; threads as usize]),
            ]);
            let want: Vec<u32> = (0..pixels as u32)
                .map(|i| escape_count(&spec, i % spec.width, i / spec.width))
                .collect();
            let mut want_buffer = vec![0xDEAD_BEEF; threads as usize];
            want_buffer[..pixels].copy_from_slice(&want);

            let counts = device::run_stage(&text, &buffers, 1, workgroups, manifest.status);
            let colours = device::run_stage(&text, &buffers, 2, workgroups, manifest.status);
            assert_eq!(
                counts.status.unwrap_or(0),
                0,
                "an invocation reported a fault"
            );
            let adapter_mismatches = mismatches(&counts.output, &want_buffer);

            // The interpreter runs the small frame only: it is slow on 35,840 long orbits.
            let (interp_mismatches, interp_colour_mismatches) = if pixels <= 1024 {
                let mut state = StageState {
                    buffers: buffers.clone(),
                    global_x: 0,
                };
                let outcome = run_dispatch(&lowered.module, lowered.root, &mut state, threads)
                    .unwrap_or_else(|e| panic!("interpreter: {e}"));
                assert_eq!(outcome, Dispatch::Completed);
                (
                    mismatches(&state.buffers[&1], &want_buffer),
                    mismatches(&state.buffers[&2], &colours.output),
                )
            } else {
                (usize::MAX, usize::MAX)
            };
            let escaped = want.iter().filter(|c| **c != 0).count();
            println!("ADAPTER {}", counts.adapter);
            println!(
                "ORBITRUN view={} pixels={} escaped={} interior={} mismatches_oracle={} mismatches_interpreter={} colour_mismatches_interpreter={} pipeline_ms={:.2}",
                spec.name,
                pixels,
                escaped,
                pixels - escaped,
                adapter_mismatches,
                if interp_mismatches == usize::MAX {
                    "not-run".to_string()
                } else {
                    interp_mismatches.to_string()
                },
                if interp_colour_mismatches == usize::MAX {
                    "not-run".to_string()
                } else {
                    interp_colour_mismatches.to_string()
                },
                counts.pipeline_ms
            );
            assert_eq!(adapter_mismatches, 0, "{}: adapter vs oracle", spec.name);
            assert!(
                interp_mismatches == 0 || interp_mismatches == usize::MAX,
                "{}: interpreter vs oracle",
                spec.name
            );
            assert!(
                interp_colour_mismatches == 0 || interp_colour_mismatches == usize::MAX,
                "{}: interpreter colours vs adapter",
                spec.name
            );
            assert!(
                escaped > 0 && escaped < pixels,
                "{}: the frame has both escaping and interior points",
                spec.name
            );
        }
    });
}

// ----- the GIR interpreter on a representative subset of the specified frame -----

/// One checked pixel: its coordinates, the escape count and the packed colour word that the
/// independent expected file `site/expected.json` holds for it, and why it was chosen.
struct Pick {
    x: u32,
    y: u32,
    count: u32,
    colour: u32,
    reason: &'static str,
}

fn ref_pick(x: u32, y: u32, count: u32, colour: u32, reason: &'static str) -> Pick {
    Pick {
        x,
        y,
        count,
        colour,
        reason,
    }
}

/// The numbers of `"key":[...]` in `site/expected.json`, a single line written by
/// `demos/orbit/tools/expected.mjs` (big-integer oracle and independent palette).
fn expected_array(text: &str, key: &str) -> Vec<u32> {
    let start = text
        .find(&format!("\"{key}\":["))
        .unwrap_or_else(|| panic!("no `{key}` array"))
        + key.len()
        + 4;
    let end = start + text[start..].find(']').expect("array end");
    text[start..end]
        .split(',')
        .map(|n| n.parse().expect("number"))
        .collect()
}

/// Interpret the current lowering of the Orbit stage for chosen invocations.
///
/// Corners, workgroup and row boundaries, the middle, pixels on both sides of the edge of the
/// set, the longest escape, an intermediate escape and mirror images are checked one invocation
/// at a time (`run_stage` with `global_x` set to the linear index, never a whole-frame
/// dispatch). The expected counts and colours are literals taken from `site/expected.json`
/// and are also compared with that file and with the big-integer oracle in this file. No
/// adapter is requested: nothing here calls `device`.
#[test]
fn orbit_reference_gir() {
    const POISON: u32 = 0xDEAD_BEEF;
    let picks = [
        ref_pick(0, 0, 1, 0xfff56360, "top-left corner; first invocation"),
        ref_pick(
            223,
            0,
            2,
            0xffef5f6f,
            "top-right corner; last pixel of a row",
        ),
        ref_pick(
            0,
            1,
            1,
            0xfff56360,
            "first pixel of the second row, directly after the row wraps",
        ),
        ref_pick(
            63,
            16,
            2,
            0xffef5f6f,
            "last lane of a workgroup; the next lane has a different count",
        ),
        ref_pick(64, 16, 3, 0xffe85984, "first lane of the next workgroup"),
        ref_pick(
            127,
            24,
            4,
            0xffdf529c,
            "last lane of a workgroup, where counts change from pixel to pixel",
        ),
        ref_pick(128, 24, 5, 0xffd74bb5, "first lane of the next workgroup"),
        ref_pick(
            159,
            37,
            16,
            0xff38a0fa,
            "last lane of a workgroup at a mid-sized count",
        ),
        ref_pick(
            160,
            37,
            24,
            0xff91c32e,
            "first lane of the next workgroup, with a different count",
        ),
        ref_pick(0, 159, 1, 0xfff56360, "bottom-left corner"),
        ref_pick(
            223,
            159,
            2,
            0xffef5f6f,
            "bottom-right corner; last lane of the last workgroup",
        ),
        ref_pick(
            112,
            80,
            0,
            0xff100809,
            "central interior pixel, which never escapes",
        ),
        ref_pick(
            147,
            38,
            0,
            0xff100809,
            "interior pixel immediately left of the longest escape",
        ),
        ref_pick(148, 38, 125, 0xffd74bb5, "longest escape in the frame"),
        ref_pick(
            148,
            37,
            0,
            0xff100809,
            "interior pixel immediately above the longest escape",
        ),
        ref_pick(
            147,
            121,
            0,
            0xff100809,
            "mirror image of the interior pixel at (147, 38)",
        ),
        ref_pick(
            148,
            121,
            125,
            0xffd74bb5,
            "mirror image of the longest escape at (148, 38)",
        ),
        ref_pick(148, 26, 65, 0xff93c22e, "intermediate escape count"),
    ];

    let spec = specified_view();
    assert_eq!(
        (spec.width, spec.height, spec.limit),
        (224, 160, 128),
        "the specified frame changed"
    );
    let pixels = spec.width * spec.height;
    let params = params_words(&spec);
    assert_eq!(params.len(), 30, "the parameter buffer is 30 words");

    // The expected file is the independent record (big-integer oracle in JavaScript and a
    // palette written again from its documentation): the literals above must agree with it.
    let expected =
        std::fs::read_to_string(demo_dir().join("site/expected.json")).expect("expected.json");
    let (file_counts, file_colours) = (
        expected_array(&expected, "counts"),
        expected_array(&expected, "colours"),
    );
    assert_eq!(
        expected_array(&expected, "parameterWords"),
        params,
        "parameter words differ from expected.json"
    );
    assert_eq!(
        (file_counts.len(), file_colours.len()),
        (pixels as usize, pixels as usize)
    );
    for p in &picks {
        let i = (p.y * spec.width + p.x) as usize;
        assert_eq!(
            (file_counts[i], file_colours[i]),
            (p.count, p.colour),
            "literal for ({}, {}) differs from expected.json",
            p.x,
            p.y
        );
        assert_eq!(
            escape_count(&spec, p.x, p.y),
            p.count,
            "big-integer oracle in this file at ({}, {})",
            p.x,
            p.y
        );
    }

    with_stage(|db, top_mod| {
        let main = find_func(db, top_mod, "main").expect("entry `main`");
        let lowered =
            lower_function_with(db, main, Options::default()).unwrap_or_else(|e| panic!("{e}"));
        let text = fe_gpu::wgsl::print_module(&lowered.module)
            .unwrap_or_else(|e| panic!("print failed: {e}"));
        let phone_verified = include_bytes!("fixtures/orbit/phone-verified.wgsl").as_slice();
        let served = std::fs::read(demo_dir().join("site/generated/main.wgsl"))
            .expect("site/generated/main.wgsl");
        assert!(
            served.as_slice() == phone_verified,
            "site/generated/main.wgsl differs from phone-verified.wgsl"
        );
        assert!(
            text.as_bytes() == phone_verified,
            "emitted WGSL differs from phone-verified.wgsl"
        );

        // One more workgroup than the frame needs, as in `orbit_stage`, so that the first
        // invocation past the frame has a slot to write if the stage did not guard it.
        let threads = (pixels.div_ceil(WORKGROUP) + 1) * WORKGROUP;
        let mut state = StageState {
            buffers: BTreeMap::from([
                (0, params.clone()),
                (1, vec![POISON; threads as usize]),
                (2, vec![POISON; threads as usize]),
            ]),
            global_x: 0,
        };
        let mut indices: Vec<u32> = Vec::new();
        for p in &picks {
            let index = p.y * spec.width + p.x;
            assert!(
                !indices.contains(&index),
                "pixel ({}, {}) listed twice",
                p.x,
                p.y
            );
            indices.push(index);
            state.global_x = index;
            interpret_stage(&lowered.module, lowered.root, &mut state).unwrap_or_else(|e| {
                panic!("interpreter fault or error at ({}, {}): {e}", p.x, p.y)
            });
            let (count, colour) = (
                state.buffers[&1][index as usize],
                state.buffers[&2][index as usize],
            );
            println!(
                "ORBITGIR x={} y={} index={} count={} colour={:#010x} reason=\"{}\"",
                p.x, p.y, index, count, colour, p.reason
            );
            assert_eq!(count, p.count, "count at ({}, {}): {}", p.x, p.y, p.reason);
            assert_eq!(
                colour, p.colour,
                "colour at ({}, {}): {}",
                p.x, p.y, p.reason
            );
        }

        // The first invocation past the frame must write nothing and must not fault.
        state.global_x = pixels;
        interpret_stage(&lowered.module, lowered.root, &mut state)
            .unwrap_or_else(|e| panic!("interpreter fault or error past the frame: {e}"));

        // Every slot that was not chosen is still poison, in both output buffers; the
        // parameter buffer is unchanged.
        for slot in [1u32, 2] {
            for (i, word) in state.buffers[&slot].iter().enumerate() {
                if !indices.contains(&(i as u32)) {
                    assert_eq!(
                        *word, POISON,
                        "buffer {slot} word {i} was written by an unselected invocation"
                    );
                }
            }
        }
        assert_eq!(
            state.buffers[&0], params,
            "the parameter buffer was written"
        );
        println!(
            "ORBITGIR pixels={} escaping={} interior={} frame={}x{} limit={} wgsl_bytes={} served_matches_phone_verified=true emitted_matches_phone_verified=true",
            indices.len(),
            picks.iter().filter(|p| p.count != 0).count(),
            picks.iter().filter(|p| p.count == 0).count(),
            spec.width,
            spec.height,
            spec.limit,
            text.len()
        );
    });
}
