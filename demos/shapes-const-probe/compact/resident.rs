#[path = "../../../crates/gpu/src/dispatch.rs"]
mod dispatch;
#[cfg(spv_probe)]
mod spv_probe;
// Native timing fixture for Fe-generated WGSL. Each pass gets its own fault word.
use std::time::Instant;
use wgpu::*;
// Independent exhaustive oracle for short 22-layer schedules.
// Also include each permutation of the six-pass private control.
fn sweep22() -> Vec<Vec<u32>> {
    fn extend(left: u32, prefix: &mut Vec<u32>, paths: &mut Vec<Vec<u32>>) {
        if left == 0 {
            paths.push(prefix.clone());
            return;
        }
        if left > 7 * (5 - prefix.len() as u32) {
            return;
        }
        for width in [1, 2, 4, 7] {
            if width <= left {
                prefix.push(width);
                extend(left - width, prefix, paths);
                prefix.pop();
            }
        }
    }
    let mut paths = Vec::new();
    extend(22, &mut Vec::new(), &mut paths);
    for i in 0..6 {
        let mut path = vec![4; 6];
        path[i] = 2;
        paths.push(path);
    }
    paths
}

fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let wide = std::env::args().nth(2).as_deref() == Some("wide");
    let probe = if matches!(
        std::env::args().nth(2).as_deref(),
        Some("trace-native" | "native" | "native-reverse")
    ) {
        std::env::args().nth(4).unwrap_or_default()
    } else {
        String::new()
    };
    let tiles = match probe.as_str() {
        "tiles-2" => 2,
        "tiles-4" | "fixed-4" | "joined-4" | "shared-4" => 4,
        "tiles-8" => 8,
        _ => 1,
    };
    let pricing = probe == "price-tiles";
    let placed = pricing || probe == "placed-auto";
    let generated = placed || probe == "generated-auto";
    let specialized = generated || probe == "edge-auto";
    let auto = specialized || matches!(probe.as_str(), "tiles-auto" | "shared-auto");
    let shared = specialized || matches!(probe.as_str(), "shared-4" | "shared-auto");
    let joined = shared || probe == "joined-4";
    let fixed = joined || matches!(probe.as_str(), "fixed" | "fixed-4");
    let int64 = probe == "int64";
    let eight = matches!(probe.as_str(), "striped8" | "linear8");
    let subgroup = cfg!(route_probe) || matches!(probe.as_str(), "paired" | "subgroup");
    assert!(fixed || int64 || eight || subgroup || auto || tiles > 1 || probe.is_empty());
    let bounded = std::env::args().nth(2).as_deref() == Some("bounded");
    let mode = std::env::args().nth(2).unwrap_or_default();
    // Diagnostic only. Active polling trades CPU for readback latency.
    let poll = std::env::args().nth(3).as_deref() == Some("poll");
    let winner = mode == "winner";
    if joined && !(placed && mode == "trace-native") {
        assert!(matches!(mode.as_str(), "native" | "native-reverse"));
    }
    let trace = matches!(mode.as_str(), "trace-shapes" | "trace-native");
    let trial = if mode == "trace-shapes" {
        Some(0)
    } else {
        mode.strip_prefix("validate-")
            .map(|s| s.parse::<usize>().unwrap())
    };
    let shapes = trial.is_some() || matches!(mode.as_str(), "shapes" | "price-shapes");
    let sweep = matches!(mode.as_str(), "sweep22" | "sweep22-reverse");
    let native = sweep
        || winner
        || shapes
        || matches!(mode.as_str(), "native" | "native-reverse" | "trace-native");
    let reverse = matches!(
        mode.as_str(),
        "cooperative-reverse" | "native-reverse" | "sweep22-reverse"
    );
    let calibrate = matches!(mode.as_str(), "calibrate" | "price-shapes");
    let cooperative =
        native || calibrate || reverse || std::env::args().nth(2).as_deref() == Some("cooperative");
    let planned = std::env::args().nth(2).as_deref() == Some("planned");
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let a = pollster::block_on(instance.enumerate_adapters(Backends::VULKAN))
        .into_iter()
        .next()
        .unwrap();
    println!("{}", a.get_info().name);
    let (d, q) = pollster::block_on(a.request_device(&DeviceDescriptor {
        required_limits: if eight || tiles == 8 {
            Limits {
                max_compute_invocations_per_workgroup: 512,
                max_compute_workgroup_size_x: 512,
                ..Limits::default()
            }
        } else {
            Limits::default()
        },
        required_features: Features::TIMESTAMP_QUERY
            | if cfg!(spv_probe) {
                Features::PASSTHROUGH_SHADERS
            } else {
                Features::empty()
            }
            | if subgroup {
                Features::SUBGROUP
            } else {
                Features::empty()
            }
            | if wide || int64 {
                Features::SHADER_INT64
            } else {
                Features::empty()
            },
        ..Default::default()
    }))
    .unwrap();
    let mut entries = [
        ("win65536", 65536),
        ("b65536", 65536u32),
        ("l65536", 65536),
        ("r65536", 65536),
        ("mixed18", 1 << 18),
        ("mixed20", 1 << 20),
        ("mixed22", 1 << 22),
    ];
    if let Some(index) = trial {
        assert!(index < 9);
        entries[1..4].rotate_left(index % 3);
    }
    for (name, n) in entries {
        if (sweep || shared) && n != 1 << 22 {
            continue;
        }
        if winner != (name == "win65536") {
            continue;
        }
        if (shapes && n != 65536) || (!shapes && matches!(name, "l65536" | "r65536")) {
            continue;
        }
        if cooperative && !matches!(n.ilog2(), 16 | 22) {
            continue;
        }
        let code = std::fs::read_to_string(format!("{dir}/{name}.wgsl")).unwrap();
        // Diagnostic control only. Change just the provider body, leaving
        // the Fe schedule, field reduction and dispatch protocol intact.
        let code = if wide || bounded {
            let mut code = code;
            let begin = code
                .find("fn mul_wide(a: u32, b: u32) -> Tuple3 {")
                .unwrap();
            let end = begin + code[begin..].find("\n}").unwrap() + 2;
            code.replace_range(
                begin..end,
                if bounded {
                    // Keep every product and carry. Each product is at most
                    // 65535^2, mid < 3*65536 and hi is floor(a*b/2^32).
                    "fn mul_wide(a: u32, b: u32) -> Tuple3 {
                        let a0 = a & 65535u; let a1 = a >> 16u;
                        let b0 = b & 65535u; let b1 = b >> 16u;
                        let p00 = a0*b0; let p01 = a0*b1;
                        let p10 = a1*b0; let p11 = a1*b1;
                        let mid = (p00 >> 16u) + (p01 & 65535u) + (p10 & 65535u);
                        let hi = p11 + (p01 >> 16u) + (p10 >> 16u) + (mid >> 16u);
                        return Tuple3(hi, (p00 & 65535u) | (mid << 16u));
                    }"
                } else {
                    "fn mul_wide(a: u32, b: u32) -> Tuple3 {
                let product = u64(a) * u64(b);
                return Tuple3(u32(product >> 32u), u32(product));
            }"
                },
            );
            code
        } else {
            code
        };
        let compile = |mut code: String, _extended: bool| {
            #[cfg(spv_probe)]
            if probe == "placed-auto" && code.contains("@binding(3)") {
                return spv_probe::compile(&d, &code, _extended);
            }
            // Native Vulkan diagnostic. Replace precisely one product body.
            if int64 {
                assert_eq!(code.matches("fn mul_wide(").count(), 1);
                let begin = code.find("fn mul_wide(").unwrap();
                let end = begin + code[begin..].find("\n}").unwrap() + 2;
                let tuple = code[begin..end]
                    .split(" -> ")
                    .nth(1)
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .to_owned();
                code.replace_range(
                    begin..end,
                    &format!(
                        "fn mul_wide(lhs: u32, rhs: u32) -> {tuple} {{
                    let product = u64(lhs) * u64(rhs);
                    return {tuple}(u32(product >> 32u), u32(product));
                }}"
                    ),
                );
            }
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: None,
                source: ShaderSource::Wgsl(code.into()),
            });
            d.create_compute_pipeline(&ComputePipelineDescriptor {
                label: None,
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipe = compile(code, false);
        let use_plan = auto && n == 1 << 22;
        let mut tiles = tiles;
        let buf = |size, usage| {
            d.create_buffer(&BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = |s| {
            buf(
                s,
                BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            )
        };
        let bind = |pipe: &ComputePipeline, i, bs: &[&Buffer]| {
            d.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &pipe.get_bind_group_layout(i),
                entries: &bs
                    .iter()
                    .enumerate()
                    .map(|(i, b)| BindGroupEntry {
                        binding: i as u32,
                        resource: b.as_entire_binding(),
                    })
                    .collect::<Vec<_>>(),
            })
        };
        let group = |i, bs: &[&Buffer]| bind(&pipe, i, bs);
        let size = n as u64 * 4;
        let x = [storage(size + 4), storage(size + 4)];
        let params = storage(size + 8);
        let cmd = storage(4);
        let flags: Vec<_> = (0..=n.ilog2()).map(|_| storage(4)).collect();
        let status: Vec<_> = flags.iter().map(|f| group(1, &[f])).collect();
        let queries = d.create_query_set(&QuerySetDescriptor {
            label: None,
            ty: QueryType::Timestamp,
            count: 2 * n.ilog2(),
        });
        let resolve = buf(512, BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC);
        let read = buf(size + 768, BufferUsages::COPY_DST | BufferUsages::MAP_READ);
        let joint = placed && !pricing;
        let mut packed_layout = None;
        let policy = std::env::args().nth(5);
        let grouped = matches!(policy.as_deref(), Some("fe-group" | "fe-group-wide"));
        let require_wide = policy.as_deref() == Some("fe-group-wide");
        assert!(
            !grouped
                || (cfg!(spv_probe)
                    && joint
                    && mode == "native"
                    && std::env::args().nth(6).is_none())
        );
        let page_probe = match policy.as_deref() {
            Some("fe-one-page") => Some("unrolled"),
            Some("fe-two-pages") => Some("alternating"),
            _ => None,
        };
        assert!(page_probe.is_none() || (cfg!(spv_probe) && joint));
        let select_rounds = policy.as_deref() == Some("fe-rounds");
        assert!(!select_rounds || (cfg!(spv_probe) && joint));
        let from_fe = cfg!(spv_probe)
            && joint
            && (grouped
                || page_probe.is_some()
                || select_rounds
                || matches!(policy.as_deref(), Some("fe" | "fe-terminal")));
        let mut round_form = None;
        let terminal_probe = policy.as_deref() == Some("fe-terminal");
        assert!(!terminal_probe || from_fe);
        // Bit i ends a compute pass after dispatch i. Keep outer timestamps only.
        let mut pass_cuts = if from_fe && mode == "native" {
            std::env::args().nth(6).map(|s| s.parse::<u32>().unwrap())
        } else {
            None
        };
        let mut products = 0u32;
        let command = if grouped {
            if require_wide {
                0xfffffff0u32
            } else {
                0xfffffff1u32
            }
        } else if select_rounds {
            0xfffffff2u32
        } else if from_fe {
            0xfffffff3u32
        } else if joint {
            0xfffffff4u32
        } else if use_plan {
            0xfffffff5u32
        } else if native {
            0xfffffff6u32
        } else if cooperative {
            0xfffffff8u32
        } else if planned {
            0xfffffffcu32
        } else {
            u32::MAX
        };
        q.write_buffer(&cmd, 0, &command.to_le_bytes());
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut p = enc.begin_compute_pass(&Default::default());
            p.set_pipeline(&pipe);
            p.set_bind_group(0, &group(0, &[&x[0], &params, &cmd]), &[]);
            p.set_bind_group(1, &status[0], &[]);
            p.dispatch_workgroups(n / 128, 1, 1);
        }
        if planned || cooperative {
            enc.copy_buffer_to_buffer(&params, size + 4, &read, 0, 4);
            if use_plan {
                enc.copy_buffer_to_buffer(&params, 0, &read, 8, 4);
            }
            enc.copy_buffer_to_buffer(&flags[0], 0, &read, 4, 4);
        }
        q.submit([enc.finish()]);
        let mut cuts = if planned || cooperative {
            read.slice(..).map_async(MapMode::Read, |r| r.unwrap());
            d.poll(PollType::wait_indefinitely()).unwrap();
            let view = read.slice(..).get_mapped_range();
            assert_eq!(&view[4..8], &[0; 4]);
            let radix = u32::from_le_bytes(view[..4].try_into().unwrap());
            if joint {
                let mut packed = u32::from_le_bytes(view[8..12].try_into().unwrap());
                if from_fe {
                    if grouped {
                        assert_eq!(packed >> 28, 10, "missing measured grouping");
                        assert_eq!(packed & 0x00e0_0000, 0, "reserved product bits");
                        assert_eq!(packed & 0xffff, 36, "unmeasured placement");
                        assert!(!require_wide || packed & 0x0010_0000 != 0);
                        pass_cuts = Some((packed >> 24) & 15);
                        round_form = Some("expanded");
                        packed = 0x8000_0000 | (packed & 0x001f_ffff);
                    } else if select_rounds {
                        assert_eq!(packed >> 30, 3, "missing round selection");
                        let form = if packed & 0x2000_0000 != 0 {
                            "expanded"
                        } else {
                            "loop"
                        };
                        round_form = Some(form);
                        eprintln!("{name} Fe rounds {form}");
                        packed &= !0x6000_0000;
                    }
                    assert_eq!(packed >> 31, 1, "missing native product plan");
                    products = (packed >> 16) & 0x7fff;
                    packed &= 0xffff;
                    eprintln!("{name} Fe product mask {products}");
                }
                packed_layout = Some(packed);
            } else if use_plan {
                tiles = u32::from_le_bytes(view[8..12].try_into().unwrap());
                assert!(matches!(tiles, 1 | 2 | 4 | 8));
                let limits = d.limits();
                assert!(tiles * 64 <= limits.max_compute_invocations_per_workgroup);
                assert!(tiles * 64 <= limits.max_compute_workgroup_size_x);
                eprintln!("{name} Fe selected {tiles} tiles");
            }
            drop(view);
            read.unmap();
            if cooperative {
                let mut word = radix;
                let mut steps = Vec::new();
                while word != 0 {
                    if native {
                        let width = word & 7;
                        assert!(matches!(width, 1 | 2 | 4 | 7));
                        steps.push(width);
                        word >>= 3;
                        continue;
                    }
                    steps.push(match word & 3 {
                        1 => 1,
                        2 => 2,
                        3 => 7,
                        _ => panic!("bad tag"),
                    });
                    word >>= 2;
                }
                assert_eq!(steps.iter().sum::<u32>(), n.ilog2());
                assert!(native || steps.contains(&7));
                eprintln!("{name} CTFE {steps:?}");
                vec![vec![2; n.ilog2() as usize / 2], steps]
            } else {
                assert!(matches!(radix, 2 | 4 | 16) && n.ilog2() % radix.ilog2() == 0);
                vec![vec![radix.ilog2(); (n.ilog2() / radix.ilog2()) as usize]]
            }
        } else {
            [1, 2, 4]
                .into_iter()
                .filter(|cut| n.ilog2() % cut == 0)
                .map(|cut| vec![cut; (n.ilog2() / cut) as usize])
                .collect()
        };
        if let Some(index) = trial {
            // All minimum-pass covers of 16 layers. Rotate independently
            // of the shape order to balance every pair of positions.
            cuts = vec![vec![2, 7, 7], vec![7, 2, 7], vec![7, 7, 2]];
            cuts.rotate_left(index / 3);
        }
        if calibrate {
            // Each legal (start, width) occurs in one full transform at
            // its offset modulo width. Fill uncovered ends with singles.
            cuts.clear();
            for width in [1, 2, 4, 7] {
                for offset in 0..width {
                    let mut path = vec![1; offset as usize];
                    let mut left = n.ilog2() - offset;
                    while left >= width {
                        path.push(width);
                        left -= width;
                    }
                    path.extend(vec![1; left as usize]);
                    cuts.push(path);
                }
            }
        }
        let layers = storage(4 * n.ilog2() as u64);
        for i in 0..n.ilog2() {
            q.write_buffer(&layers, 4 * i as u64, &i.to_le_bytes());
        }
        let per_group = if eight {
            8
        } else if n == 1 << 22 {
            tiles
        } else {
            1
        };
        let tile = (cooperative && !shared).then(|| {
            let striped = format!("striped{tiles}");
            let file = if tiles > 1 && n == 1 << 22 {
                &striped
            } else if winner {
                "cachedWin"
            } else if name == "l65536" {
                "cachedL"
            } else if name == "r65536" {
                "cachedR"
            } else if n.ilog2() == 16 {
                "cached"
            } else {
                "cached22"
            };
            compile(
                std::fs::read_to_string(format!("{dir}/{file}.wgsl")).unwrap(),
                false,
            )
        });
        // Load shared artifacts on demand. A specialized cover can be
        // exported independently of all the other measured layouts.
        let mut kernels = std::collections::BTreeMap::new();
        let radices = storage(20);
        for width in [1u32, 2, 4] {
            q.write_buffer(&radices, 4 * width as u64, &(1u32 << width).to_le_bytes());
        }
        if sweep {
            cuts = sweep22();
            // A comma-separated holdout order must be drawn from the audited set.
            if let Some(requested) = std::env::args().nth(4) {
                cuts = requested
                    .split(',')
                    .map(|label| {
                        cuts.iter()
                            .find(|path| {
                                path.iter().map(u32::to_string).collect::<String>() == label
                            })
                            .expect("unknown sweep path")
                            .clone()
                    })
                    .collect();
            }
        }
        // Price physical choices independently of the logical cover.
        // At depth 22 there are at most three seven-layer passes.
        let selected_index = cuts.len().saturating_sub(1);
        let mut jobs = Vec::new();
        for (index, steps) in cuts.into_iter().enumerate() {
            let selected = specialized && index == selected_index;
            let mut layouts = vec![vec![per_group; steps.len()]];
            if let Some(mut word) = packed_layout
                && selected
            {
                let mut plan = Vec::new();
                for (i, &width) in steps.iter().enumerate() {
                    if width == 7 {
                        let count = word & 7;
                        assert!(matches!(count, 1 | 2 | 4));
                        assert!(count * 64 <= d.limits().max_compute_invocations_per_workgroup);
                        assert!(count * 64 <= d.limits().max_compute_workgroup_size_x);
                        layouts[0][i] = count;
                        plan.push(count);
                        word >>= 3;
                    }
                }
                assert_eq!(word, 0, "trailing tile counts");
                eprintln!("{name} Fe selected per pass {plan:?}");
            } else if pricing && selected {
                for (i, &width) in steps.iter().enumerate() {
                    if width == 7 {
                        layouts = layouts
                            .into_iter()
                            .flat_map(|counts| {
                                [1, 2, 4].map(|tiles| {
                                    let mut next = counts.clone();
                                    next[i] = tiles;
                                    next
                                })
                            })
                            .collect();
                    }
                }
            }
            for counts in layouts {
                jobs.push((steps.clone(), selected, counts));
            }
        }
        if reverse {
            jobs.reverse();
        }
        for (steps, use_variants, counts) in jobs {
            let passes = steps.len() as u32;
            let label = if pricing && use_variants {
                steps
                    .iter()
                    .zip(&counts)
                    .filter(|(w, _)| **w == 7)
                    .fold(0, |label, (_, tiles)| 10 * label + tiles)
            } else if sweep || trial.is_some() {
                steps.iter().fold(0, |acc, width| 10 * acc + width)
            } else {
                steps.iter().copied().max().unwrap()
            };
            // Only change the radix word when a path mixes local widths.
            let cut = steps.iter().copied().find(|&w| w != 7).unwrap_or(1);
            let mixed = steps.iter().any(|&w| w != 7 && w != cut);
            // A table without a final radix word selects the unfused path.
            let params = if planned {
                params.clone()
            } else if cut == 1 && !mixed {
                let short = storage(size + 4);
                let mut enc = d.create_command_encoder(&Default::default());
                enc.copy_buffer_to_buffer(&params, 0, &short, 0, size + 4);
                q.submit([enc.finish()]);
                short
            } else {
                q.write_buffer(&params, size + 4, &(1u32 << cut).to_le_bytes());
                params.clone()
            };
            let groups = [
                group(0, &[&x[0], &x[1], &params]),
                group(0, &[&x[1], &x[0], &params]),
            ];

            let tile_bindings = tile.as_ref().map(|t| {
                let groups = [
                    bind(t, 0, &[&x[0], &x[1], &params]),
                    bind(t, 0, &[&x[1], &x[0], &params]),
                ];
                let status: Vec<_> = flags.iter().map(|f| bind(t, 1, &[f])).collect();
                (t, groups, status)
            });
            // Control for command-buffer copies. Duplicate the table only
            // for this experiment. All setup precedes the dense check.
            let mut immutable = Vec::new();
            // Only the Fe-selected schedule has specialized artifacts.
            // Keep the width-two reference on the original ABI.
            let mut split = Vec::new();
            let mut launches = vec![None; steps.len()];
            if shared {
                let mut begin = 0;
                if use_variants {
                    assert_eq!(products >> steps.len(), 0, "trailing product choices");
                }
                if terminal_probe && use_variants {
                    assert_eq!(steps.as_slice(), &[7, 2, 7, 2, 4]);
                    assert_eq!(products, 5);
                    products |= 1 << 4;
                    eprintln!("{name} terminal probe mask {products}");
                }
                for (index, (&width, &tiles)) in steps.iter().zip(&counts).enumerate() {
                    let file = match (use_variants, width) {
                        (true, _) if !generated => format!("edge-{tiles}-{begin}-{width}"),
                        (true, 7) if placed && page_probe.is_some() => {
                            format!("{}-{tiles}-{begin}", page_probe.unwrap())
                        }
                        (true, 7) if placed => match round_form {
                            Some(form) => format!("selected-{form}-{tiles}-{begin}"),
                            None => format!("placed-{tiles}-{begin}"),
                        },
                        (_, 7) => format!("shared_tile{tiles}"),
                        (true, _) => format!("pass{begin:02}"),
                        _ => "shared22".to_string(),
                    };
                    let extended = use_variants && products & (1 << index) != 0;
                    let source = std::fs::read_to_string(format!("{dir}/{file}.wgsl")).unwrap();
                    if placed && use_variants && width == 7 {
                        let plan = dispatch::DigitDispatch::new(n.ilog2(), tiles, begin).unwrap();
                        let plan = if page_probe == Some("alternating") {
                            plan.alternating()
                        } else {
                            plan
                        };
                        let limits = d.limits();
                        #[cfg(route_probe)]
                        if source.starts_with("// fe-route-probe ") {
                            assert_eq!((n, tiles), (1 << 22, 4));
                            let (threads, groups, bytes) = [
                                (32, 32768, 0),
                                (128, 8192, 0),
                                (128, 8192, 2048),
                                (256, 4096, 0),
                                (256, 4096, 4096),
                            ]
                            .into_iter()
                            .find(|&(t, g, b)| {
                                let suffix = if t == 32 {
                                    String::new()
                                } else {
                                    format!(" {b}")
                                };
                                source.starts_with(&format!(
                                    "// fe-route-probe 22 {begin} {t} {g}{suffix}\n"
                                ))
                            })
                            .expect("unknown subgroup probe geometry");
                            assert!(
                                threads
                                    <= limits
                                        .max_compute_workgroup_size_x
                                        .min(limits.max_compute_invocations_per_workgroup)
                            );
                            assert!(groups <= limits.max_compute_workgroups_per_dimension);
                            assert!(bytes <= limits.max_compute_workgroup_storage_size);
                            launches[index] = Some(groups);
                        }
                        if launches[index].is_none() {
                            let groups = plan
                                .check(
                                    &source,
                                    limits
                                        .max_compute_invocations_per_workgroup
                                        .min(limits.max_compute_workgroup_size_x),
                                    limits.max_compute_workgroups_per_dimension,
                                    limits.max_compute_workgroup_storage_size,
                                )
                                .expect("exchange launch contract");
                            eprintln!(
                                "checked {file} groups={groups} threads={} shared={}",
                                plan.threads(),
                                plan.shared_bytes()
                            );
                            launches[index] = Some(groups);
                        }
                    }
                    let pipeline = kernels
                        .entry((file.clone(), extended))
                        .or_insert_with(|| compile(source, extended));
                    split.push(pipeline.clone());
                    begin += width;
                }
            }
            let mut split_status = Vec::new();
            if shared {
                let mut begin = 0u32;
                for (i, &width) in steps.iter().enumerate() {
                    let pipeline = &split[i];
                    let header = storage(8);
                    q.write_buffer(&header, 0, &begin.to_le_bytes());
                    q.write_buffer(&header, 4, &(1u32 << width).to_le_bytes());
                    immutable.push(bind(
                        pipeline,
                        0,
                        &[&x[i % 2], &x[1 - i % 2], &params, &header],
                    ));
                    split_status.push(bind(pipeline, 1, &[&flags[i + 1]]));
                    begin += width;
                }
                assert_eq!(begin, n.ilog2());
            } else if fixed {
                let mut enc = d.create_command_encoder(&Default::default());
                let mut begin = 0;
                for (i, &width) in steps.iter().enumerate() {
                    let table = storage(size + 8);
                    enc.copy_buffer_to_buffer(&params, 0, &table, 0, size + 8);
                    enc.copy_buffer_to_buffer(&layers, 4 * begin, &table, 0, 4);
                    if width != 7 {
                        enc.copy_buffer_to_buffer(&radices, 4 * width as u64, &table, size + 4, 4);
                    }
                    let pipeline = if width == 7 {
                        tile.as_ref().unwrap()
                    } else {
                        &pipe
                    };
                    immutable.push(bind(pipeline, 0, &[&x[i % 2], &x[1 - i % 2], &table]));
                    begin += width as u64;
                }
                q.submit([enc.finish()]);
            }
            let boundaries = if use_variants {
                pass_cuts.unwrap_or(0)
            } else {
                0
            };
            if pass_cuts.is_some() && use_variants {
                assert_eq!(steps.as_slice(), &[7, 2, 7, 2, 4]);
                assert!(boundaries < 16);
                eprintln!("{name} boundaries {boundaries}");
            }
            let p = 2013265921u64;
            for round in (if cooperative { -1i32 } else { 0 })..=10 {
                let mut input = vec![1u32; n as usize];
                // A dense geometric sequence checks every input address and
                // every frequency independently of the FFT decomposition.
                let mut power = 1u64;
                if round == -1 {
                    for x in &mut input {
                        *x = power as u32;
                        power = power * 2 % p;
                    }
                    assert_ne!(power, 1);
                } else if round == 0 {
                    input[1] = 2;
                }
                let bytes = input
                    .iter()
                    .flat_map(|x| x.to_le_bytes())
                    .collect::<Vec<_>>();
                let start = Instant::now();
                q.write_buffer(&x[0], 0, &bytes);
                for b in &x {
                    q.write_buffer(b, size, &0xdeadbeefu32.to_le_bytes())
                }
                let mut enc = d.create_command_encoder(&Default::default());
                let mut begin = 0;
                let mut current = 0;
                // Separate passes only for attribution. Preserve fixed bindings.
                let mut combined = None;
                for i in 0..passes {
                    if joined && !trace && (i == 0 || boundaries & (1 << (i - 1)) != 0) {
                        drop(combined.take());
                        let last = boundaries >> i == 0;
                        combined = Some(
                            enc.begin_compute_pass(&ComputePassDescriptor {
                                label: None,
                                timestamp_writes: (i == 0 || last).then_some(
                                    ComputePassTimestampWrites {
                                        query_set: &queries,
                                        beginning_of_pass_write_index: (i == 0).then_some(0),
                                        end_of_pass_write_index: last.then_some(1),
                                    },
                                ),
                            })
                            .forget_lifetime(),
                        );
                    }
                    let width = steps[i as usize];
                    let count = if let Some(groups) = launches[i as usize] {
                        groups
                    } else if width == 7 {
                        n / (128 * counts[i as usize])
                    } else {
                        n / (64 << width)
                    };
                    if !fixed {
                        enc.copy_buffer_to_buffer(&layers, (begin * 4) as u64, &params, 0, 4);
                        if mixed && width != 7 && width != current {
                            enc.copy_buffer_to_buffer(
                                &radices,
                                4 * width as u64,
                                &params,
                                size + 4,
                                4,
                            );
                            current = width;
                        }
                    }
                    begin += width;
                    let mut individual;
                    let p = if let Some(pass) = combined.as_mut() {
                        pass
                    } else {
                        individual = enc
                            .begin_compute_pass(&ComputePassDescriptor {
                                timestamp_writes: if calibrate || trace {
                                    Some(ComputePassTimestampWrites {
                                        query_set: &queries,
                                        beginning_of_pass_write_index: Some(2 * i),
                                        end_of_pass_write_index: Some(2 * i + 1),
                                    })
                                } else {
                                    (i == 0 || i + 1 == passes).then_some(
                                        ComputePassTimestampWrites {
                                            query_set: &queries,
                                            beginning_of_pass_write_index: (i == 0).then_some(0),
                                            end_of_pass_write_index: (i + 1 == passes).then_some(1),
                                        },
                                    )
                                },
                                ..Default::default()
                            })
                            .forget_lifetime();
                        &mut individual
                    };
                    let (pipeline, flag, groups) = if shared {
                        (&split[i as usize], &split_status[i as usize], &groups)
                    } else if width == 7 {
                        let (t, g, s) = tile_bindings.as_ref().unwrap();
                        (*t, &s[i as usize + 1], g)
                    } else {
                        (&pipe, &status[i as usize + 1], &groups)
                    };
                    p.set_pipeline(pipeline);
                    p.set_bind_group(
                        0,
                        if fixed {
                            &immutable[i as usize]
                        } else {
                            &groups[(i % 2) as usize]
                        },
                        &[],
                    );
                    p.set_bind_group(1, flag, &[]);
                    p.dispatch_workgroups(count, 1, 1);
                }
                drop(combined);
                let count = if calibrate || trace { 2 * passes } else { 2 };
                enc.resolve_query_set(&queries, 0..count, &resolve, 0);
                enc.copy_buffer_to_buffer(&resolve, 0, &read, 256, 8 * count as u64);
                for i in 0..=passes {
                    enc.copy_buffer_to_buffer(&flags[i as usize], 0, &read, 16 + i as u64 * 4, 4);
                }
                for i in 0..2 {
                    enc.copy_buffer_to_buffer(&x[i], size, &read, 128 + 4 * i as u64, 4);
                }
                enc.copy_buffer_to_buffer(&x[(passes % 2) as usize], 0, &read, 768, size);
                let encoded = start.elapsed();
                q.submit([enc.finish()]);
                let submitted = start.elapsed();
                if poll {
                    let (tx, rx) = std::sync::mpsc::sync_channel(1);
                    read.slice(..)
                        .map_async(MapMode::Read, move |r| tx.send(r).unwrap());
                    loop {
                        d.poll(PollType::Poll).unwrap();
                        match rx.try_recv() {
                            Ok(result) => {
                                result.unwrap();
                                break;
                            }
                            Err(std::sync::mpsc::TryRecvError::Empty) => {
                                assert!(start.elapsed().as_secs() < 10, "readback timeout");
                                std::thread::yield_now();
                            }
                            Err(_) => panic!("readback callback lost"),
                        }
                    }
                } else {
                    read.slice(..).map_async(MapMode::Read, |r| r.unwrap());
                    d.poll(PollType::wait_indefinitely()).unwrap();
                }
                let view = read.slice(..).get_mapped_range();
                let host = start.elapsed().as_secs_f64() * 1e3;
                let stamp = |index: usize| {
                    let start = 256 + 8 * index;
                    u64::from_le_bytes(view[start..start + 8].try_into().unwrap())
                };
                if native && round > 0 {
                    eprintln!(
                        "host {name} {label} {round} {} {} {}",
                        encoded.as_secs_f64() * 1e3,
                        (submitted - encoded).as_secs_f64() * 1e3,
                        host - submitted.as_secs_f64() * 1e3
                    );
                }
                let ticks = stamp(count as usize - 1) - stamp(0);
                if (calibrate || trace) && round > 0 {
                    let mut start = 0;
                    for (i, width) in steps.iter().enumerate() {
                        let gap = if i == 0 {
                            0
                        } else {
                            stamp(2 * i) - stamp(2 * i - 1)
                        };
                        let ns =
                            |t: u64| (t as f64 * q.get_timestamp_period() as f64).round() as u64;
                        println!(
                            "sample {name} {round} {start} {width} {} {}",
                            ns(stamp(2 * i + 1) - stamp(2 * i)),
                            ns(gap)
                        );
                        start += width;
                    }
                }
                assert!(view[16..20 + 4 * passes as usize].iter().all(|x| *x == 0));
                for g in view[128..136].chunks_exact(4) {
                    assert_eq!(g, 0xdeadbeefu32.to_le_bytes());
                }
                let mut root = 31u64;
                for _ in n.ilog2()..27 {
                    root = root * root % p;
                }
                root = (0..15).fold(1, |a, _| a * root % p);
                let mut w = if round <= 0 { 1 } else { 0 };
                for (i, y) in view[768..].chunks_exact(4).enumerate() {
                    let value = u32::from_le_bytes(y.try_into().unwrap());
                    if round == -1 {
                        // (1 - 2*w^k) * F[k] = 1 - 2^n
                        assert!((value as u64) < p);
                        assert_eq!(
                            value as u64 * (p + 1 - 2 * w % p) % p,
                            (p + 1 - power) % p,
                            "{i}"
                        );
                    } else {
                        assert_eq!(value, if i == 0 { n + w as u32 } else { w as u32 }, "{i}");
                    }
                    w = w * root % p;
                }
                drop(view);
                read.unmap();
                if round == -1 {
                    eprintln!("{name} {label} dense verified {n}");
                    continue;
                }
                println!(
                    "{name} {label} {round} {} {host}",
                    ticks as f64 * q.get_timestamp_period() as f64 / 1e6
                );
            }
        }
    }
}
