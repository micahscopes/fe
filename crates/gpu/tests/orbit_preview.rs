mod common;

use ::common::{InputDb, compilation::Target};
use common::{device, find_func, out_dir, wgsl_roundtrip};
use driver::DriverDataBase;
use fe_gpu::{
    gir::FaultKind,
    interp::{Dispatch, StageState, run_dispatch},
    lower::{Lowered, lower_function},
};
use salsa::Setter;
use std::{collections::BTreeMap, path::Path};
use url::Url;

const SENTINEL: u32 = 0xdead_beef;
const CURRENT: &[u32] = &[19, 3, 19, 3];
const STALE: &[u32] = &[18, 3, 19, 3];
const STALE_HIGH: &[u32] = &[19, 2, 19, 3];
const WORKGROUP: usize = 64;

struct Stage {
    lowered: Lowered,
    wgsl: String,
    output: u32,
}

impl Stage {
    fn check(
        &self,
        case: &str,
        inputs: &[&[u32]],
        expected: Result<&[u32], (FaultKind, u32)>,
    ) -> Vec<u32> {
        assert_eq!(inputs.len(), self.output as usize);
        let covered = match expected {
            Ok(pixels) => pixels.len(),
            Err((_, invocation)) => invocation as usize + 1,
        };
        let workgroups = covered.div_ceil(WORKGROUP) + 1;
        let threads = workgroups * WORKGROUP;
        let mut buffers: BTreeMap<u32, Vec<u32>> = inputs
            .iter()
            .enumerate()
            .map(|(slot, words)| (slot as u32, words.to_vec()))
            .collect();
        buffers.insert(self.output, vec![SENTINEL; threads]);

        let mut state = StageState {
            buffers: buffers.clone(),
            global_x: 0,
        };
        let dispatch = run_dispatch(
            &self.lowered.module,
            self.lowered.root,
            &mut state,
            threads as u32,
        )
        .unwrap_or_else(|err| panic!("{case} GIR dispatch: {err}"));
        let want_dispatch = match expected {
            Err((kind, invocation)) => Dispatch::Faulted {
                code: kind.code(),
                invocation,
            },
            Ok(_) => Dispatch::Completed,
        };
        assert_eq!(dispatch, want_dispatch, "{case} GIR status");

        let gpu = device::run_stage(&self.wgsl, &buffers, self.output, workgroups as u32, true);
        assert!(
            gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
            "expected llvmpipe, got {}",
            gpu.adapter
        );
        let status = expected.err().map_or(0, |(kind, _)| kind.code());
        assert_eq!(gpu.status, Some(status), "{case} Vulkan status");
        // A faulted dispatch has unspecified output on both backends.
        let mut output = Vec::new();
        if let Ok(pixels) = expected {
            let mut want = vec![SENTINEL; threads];
            want[..pixels.len()].copy_from_slice(pixels);
            assert_eq!(state.buffers[&self.output], want, "{case} GIR pixels");
            assert_eq!(gpu.output, want, "{case} Vulkan pixels");
            output.extend_from_slice(&gpu.output[..pixels.len()]);
            println!(
                "{case} dispatched {threads} invocations in {workgroups} workgroups, with {} expected writes and {} untouched slots",
                pixels.len(),
                threads - pixels.len(),
            );
        }
        println!(
            "{case} matched on GIR and {} with status {status}",
            gpu.adapter
        );
        output
    }
}

fn pack(channels: [u8; 4]) -> u32 {
    u32::from_le_bytes(channels)
}

// Use signed offsets and clamp coordinates before converting them to linear indices.
// Quotient and remainder express ties explicitly, independently of the Fe rounding bias.
fn reference_blur(src: &[u32], width: usize, height: usize, axis: [isize; 2]) -> Vec<u32> {
    let mut result = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0u16; 4];
            for (offset, weight) in [(-1, 1), (0, 2), (1, 1)] {
                let sx = (x as isize + offset * axis[0]).clamp(0, width as isize - 1);
                let sy = (y as isize + offset * axis[1]).clamp(0, height as isize - 1);
                let rgba = src[sy as usize * width + sx as usize].to_le_bytes();
                for (total, value) in sum.iter_mut().zip(rgba) {
                    *total += weight * u16::from(value);
                }
            }
            result.push(pack(sum.map(|n| (n / 4 + u16::from(n % 4 >= 2)) as u8)));
        }
    }
    result
}

fn reference_mix(a: u32, b: u32, progress: u32) -> u32 {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    pack(std::array::from_fn(|c| {
        let start = f64::from(a[c]);
        let change = f64::from(b[c]) - start;
        (start + change * f64::from(progress) / 255.0).round() as u8
    }))
}

#[test]
fn orbit_preview() {
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../demos/orbit/fe/orbit_preview")
        .canonicalize()
        .expect("Orbit preview ingot directory");
    let url = Url::from_directory_path(path).expect("Orbit preview ingot URL");
    assert!(
        !driver::init_ingot(&mut db, &url),
        "ingot resolution failed"
    );
    let ingot = db
        .workspace()
        .containing_ingot(&db, url)
        .expect("registered ingot");
    let diags = db.run_on_ingot(ingot);
    assert!(diags.is_empty(), "{}", diags.format_diags(&db));
    let top = db.top_mod(ingot.root_file(&db).expect("Orbit preview root file"));
    let [horizontal, vertical, fade, fade_pixel_centre_witness] = [
        ("horizontal", 3),
        ("vertical", 3),
        ("fade", 6),
        ("fade_pixel_centre_witness", 6),
    ]
    .map(|(name, output)| {
        let entry = find_func(&db, top, name).expect("preview entry");
        let lowered = lower_function(&db, entry).unwrap_or_else(|err| panic!("{name}: {err}"));
        let manifest = lowered.manifest.as_ref().expect("preview stage manifest");
        assert!(manifest.status, "{name} status binding");
        assert_eq!(
            manifest.buffers.iter().map(|b| b.slot).collect::<Vec<_>>(),
            (0..=output).collect::<Vec<_>>(),
            "{name} buffer bindings"
        );
        let (wgsl, _) = wgsl_roundtrip(&lowered.module);
        if let Some(dir) = out_dir() {
            std::fs::create_dir_all(&dir).expect("create WGSL output directory");
            std::fs::write(dir.join(format!("orbit_{name}.wgsl")), &wgsl)
                .expect("write Orbit preview shader");
        }
        Stage {
            lowered,
            wgsl,
            output,
        }
    });

    let mut impulse = vec![0; 15];
    impulse[7] = pack([255, 122, 5, 83]);
    let varied = (0..15)
        .map(|i| pack([13 * i + 1, 252 - 17 * i, 9 * i + 4, 21 + 3 * i]))
        .collect();
    let mut blurred = Vec::new();
    for (name, src, width, height) in [
        ("impulse 3x5", impulse, 3, 5),
        ("constant 3x5", vec![pack([8, 101, 244, 36]); 15], 3, 5),
        ("single pixel", vec![pack([81, 0, 255, 127])], 1, 1),
        ("asymmetric 3x5", varied, 3, 5),
    ] {
        let size = [width as u32, height as u32];
        let h = reference_blur(&src, width, height, [1, 0]);
        let v = reference_blur(&h, width, height, [0, 1]);
        if name == "impulse 3x5" {
            assert_eq!(h[6..9], [0x1501_1f40, 0x2a03_3d80, 0x1501_1f40]);
            assert_eq!(v[7], 0x1502_1f40);
        } else if name == "constant 3x5" || name == "single pixel" {
            assert_eq!(h, src);
            assert_eq!(v, src);
        }
        let scratch = horizontal.check(
            &format!("{name} horizontal"),
            &[CURRENT, &size, &src],
            Ok(&h),
        );
        blurred = vertical.check(
            &format!("{name} vertical"),
            &[CURRENT, &size, &scratch],
            Ok(&v),
        );
    }

    let sharp: Vec<_> = (0..77)
        .map(|i| pack([251 - 3 * i, 3 * i, 179 - i, (193u16 + u16::from(i)) as u8]))
        .collect();
    // Independently enumerate which source pixel owns each sharp column and row.
    let expanded: Vec<_> = [0, 0, 1, 1, 2, 2, 2, 3, 3, 4, 4]
        .into_iter()
        .flat_map(|row| [0, 0, 1, 1, 1, 2, 2].map(|col| blurred[3 * row + col]))
        .collect();
    for (progress, expected) in [
        (0, expanded.clone()),
        (
            128,
            expanded
                .iter()
                .zip(&sharp)
                .map(|(&a, &b)| reference_mix(a, b, 128))
                .collect(),
        ),
        (255, sharp.clone()),
        (u32::MAX, sharp.clone()),
    ] {
        let (coarse_size, preview): (&[u32], &[u32]) = match progress {
            255 => (&[4097, 4097], &blurred[..1]),
            u32::MAX => (&[0], &blurred[..1]),
            _ => (&[3, 5], &blurred),
        };
        let original = if progress == 0 { &sharp[..1] } else { &sharp };
        fade.check(
            &format!("fade 3x5 to 7x11 at {progress}"),
            &[
                CURRENT,
                coarse_size,
                &[7, 11],
                preview,
                original,
                &[progress],
            ],
            Ok(&expected),
        );
    }

    let (a, b) = (pack([0, 255, 14, 193]), pack([255, 0, 221, 0]));
    // Each coarse column owns two sharp centres except the middle column,
    // which owns only column 32. Column 33 is the first centre in column 17.
    let coarse: Vec<_> = (0..33 * 3).collect();
    let columns: Vec<_> = (0..16)
        .flat_map(|col| [col, col])
        .chain([16])
        .chain((17..33).flat_map(|col| [col, col]))
        .collect();
    let expected: Vec<_> = [0, 0, 1, 2, 2]
        .into_iter()
        .flat_map(|row| columns.iter().map(move |&col| 33 * row + col))
        .collect();
    fade_pixel_centre_witness.check(
        "fade pixel centres 33x3 to 65x5",
        &[CURRENT, &[33, 3], &[65, 5], &coarse, &[b], &[0]],
        Ok(&expected),
    );

    // On each 4-to-6 axis, sharp centres 1 and 4 lie on coarse boundaries.
    // The cells on the higher side of those boundaries own those centres.
    let coarse: Vec<_> = (0..16).collect();
    let cells = [0, 1, 1, 2, 3, 3];
    let expected: Vec<_> = cells
        .into_iter()
        .flat_map(|row| cells.map(|col| 4 * row + col))
        .collect();
    fade_pixel_centre_witness.check(
        "fade pixel centre ties 4x4 to 6x6",
        &[CURRENT, &[4, 4], &[6, 6], &coarse, &[b], &[0]],
        Ok(&expected),
    );

    for (progress, expected) in [(0, a), (128, reference_mix(a, b, 128)), (255, b)] {
        fade.check(
            &format!("single pixel fade at {progress}"),
            &[CURRENT, &[1, 1], &[1, 1], &[a], &[b], &[progress]],
            Ok(&[expected]),
        );
    }

    // Malformed extents would fault on a current frame. Stale dispatches must return
    // before reading them, even at the sharp endpoint.
    for (name, stage, size) in [
        ("horizontal", &horizontal, [2, 1]),
        ("vertical", &vertical, [1, 2]),
    ] {
        stage.check(&format!("stale {name}"), &[STALE, &[2], &[a]], Ok(&[]));
        stage.check(
            &format!("stale high word {name}"),
            &[STALE_HIGH, &[2], &[a]],
            Ok(&[]),
        );
        stage.check(
            &format!("{name} truncated source"),
            &[CURRENT, &size, &[a]],
            Err((FaultKind::IndexOutOfBounds, 0)),
        );
    }
    fade.check(
        "stale fade",
        &[STALE, &[3], &[7], &[a], &[b], &[255]],
        Ok(&[]),
    );
    fade.check(
        "fade truncated preview",
        &[CURRENT, &[2, 1], &[2, 1], &[a], &[b, b], &[128]],
        Err((FaultKind::IndexOutOfBounds, 1)),
    );

    let max_strip: Vec<u32> = (0..4096).collect();
    for (axis, stage, size, oversized, direction) in [
        ("width", &horizontal, [4096, 1], [4097, 1], [1, 0]),
        ("height", &vertical, [1, 4096], [1, 4097], [0, 1]),
    ] {
        let filtered = reference_blur(&max_strip, size[0] as usize, size[1] as usize, direction);
        stage.check(
            &format!("blur at maximum {axis}"),
            &[CURRENT, &size, &max_strip],
            Ok(&filtered),
        );
        fade.check(
            &format!("fade at maximum {axis}"),
            &[CURRENT, &size, &size, &max_strip, &[b], &[0]],
            Ok(&max_strip),
        );

        let invalid_extent = Err((FaultKind::AssertFailed, 0));
        stage.check(
            &format!("blur above maximum {axis}"),
            &[CURRENT, &oversized, &[a]],
            invalid_extent,
        );
        fade.check(
            &format!("sharp above maximum {axis} at the sharp endpoint"),
            &[CURRENT, &[1], &oversized, &[a], &[b], &[255]],
            invalid_extent,
        );
        fade.check(
            &format!("preview above maximum {axis}"),
            &[CURRENT, &oversized, &[1, 1], &[a], &[b], &[0]],
            invalid_extent,
        );
    }

    fade.check(
        "fade with oversized stale extents",
        &[STALE_HIGH, &[4097, 1], &[1, 4097], &[a], &[b], &[128]],
        Ok(&[]),
    );
    horizontal.check("blur with empty output", &[CURRENT, &[0, 1], &[a]], Ok(&[]));
    fade.check(
        "fade with empty output",
        &[CURRENT, &[1], &[1, 0], &[a], &[b], &[128]],
        Ok(&[]),
    );
    fade.check(
        "fade with empty sampled preview",
        &[CURRENT, &[0, 1], &[1, 1], &[a], &[b], &[128]],
        Err((FaultKind::AssertFailed, 0)),
    );
}
