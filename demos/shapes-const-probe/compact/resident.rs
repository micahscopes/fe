// Native timing fixture for Fe-generated WGSL. Each pass gets its own fault word.
use std::time::Instant;
use wgpu::*;
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let wide = std::env::args().nth(2).as_deref() == Some("wide");
    let bounded = std::env::args().nth(2).as_deref() == Some("bounded");
    let reverse = std::env::args().nth(2).as_deref() == Some("cooperative-reverse");
    let cooperative = reverse || std::env::args().nth(2).as_deref() == Some("cooperative");
    let planned = std::env::args().nth(2).as_deref() == Some("planned");
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let a = pollster::block_on(instance.enumerate_adapters(Backends::VULKAN))
        .into_iter()
        .next()
        .unwrap();
    println!("{}", a.get_info().name);
    let (d, q) = pollster::block_on(a.request_device(&DeviceDescriptor {
        required_features: Features::TIMESTAMP_QUERY
            | if wide {
                Features::SHADER_INT64
            } else {
                Features::empty()
            },
        ..Default::default()
    }))
    .unwrap();
    for (name, n) in [
        ("b65536", 65536u32),
        ("mixed18", 1 << 18),
        ("mixed20", 1 << 20),
        ("mixed22", 1 << 22),
    ] {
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
        let compile = |code: String| {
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
        let pipe = compile(code);
        let tile = cooperative.then(|| {
            let file = if n.ilog2() == 16 {
                "cached"
            } else {
                "cached22"
            };
            compile(std::fs::read_to_string(format!("{dir}/{file}.wgsl")).unwrap())
        });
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
            count: 2,
        });
        let resolve = buf(256, BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC);
        let read = buf(size + 256, BufferUsages::COPY_DST | BufferUsages::MAP_READ);
        let command = if cooperative {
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
            enc.copy_buffer_to_buffer(&flags[0], 0, &read, 4, 4);
        }
        q.submit([enc.finish()]);
        let mut cuts = if planned || cooperative {
            read.slice(..).map_async(MapMode::Read, |r| r.unwrap());
            d.poll(PollType::wait_indefinitely()).unwrap();
            let view = read.slice(..).get_mapped_range();
            assert_eq!(&view[4..8], &[0; 4]);
            let radix = u32::from_le_bytes(view[..4].try_into().unwrap());
            drop(view);
            read.unmap();
            if cooperative {
                let mut word = radix;
                let mut steps = Vec::new();
                while word != 0 {
                    steps.push(match word & 3 {
                        1 => 1,
                        2 => 2,
                        3 => 7,
                        _ => panic!("bad tag"),
                    });
                    word >>= 2;
                }
                assert_eq!(steps.iter().sum::<u32>(), n.ilog2());
                assert!(steps.contains(&7));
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
        let layers = storage(4 * n.ilog2() as u64);
        for i in 0..n.ilog2() {
            q.write_buffer(&layers, 4 * i as u64, &i.to_le_bytes());
        }
        if reverse {
            cuts.reverse();
        }
        for steps in cuts {
            let passes = steps.len() as u32;
            let label = steps.iter().copied().max().unwrap();
            // The current compact protocol has one radix word for all
            // noncollective passes. Refuse a path requiring a mid-run change.
            let cut = steps.iter().copied().find(|&w| w != 7).unwrap_or(1);
            assert!(steps.iter().all(|&w| w == 7 || w == cut));
            // A table without a final radix word selects the unfused path.
            let params = if planned {
                params.clone()
            } else if cut == 1 {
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
                for i in 0..passes {
                    let width = steps[i as usize];
                    let (pipeline, groups, status, count) = if width == 7 {
                        let (t, g, s) = tile_bindings.as_ref().unwrap();
                        (*t, g, s, n / 128)
                    } else {
                        (&pipe, &groups, &status, n / (64 << width))
                    };
                    enc.copy_buffer_to_buffer(&layers, (begin * 4) as u64, &params, 0, 4);
                    begin += width;
                    let mut p = enc.begin_compute_pass(&ComputePassDescriptor {
                        timestamp_writes: (i == 0 || i + 1 == passes).then_some(
                            ComputePassTimestampWrites {
                                query_set: &queries,
                                beginning_of_pass_write_index: (i == 0).then_some(0),
                                end_of_pass_write_index: (i + 1 == passes).then_some(1),
                            },
                        ),
                        ..Default::default()
                    });
                    p.set_pipeline(pipeline);
                    p.set_bind_group(0, &groups[(i % 2) as usize], &[]);
                    p.set_bind_group(1, &status[i as usize + 1], &[]);
                    p.dispatch_workgroups(count, 1, 1);
                }
                enc.resolve_query_set(&queries, 0..2, &resolve, 0);
                enc.copy_buffer_to_buffer(&resolve, 0, &read, 0, 16);
                for i in 0..=passes {
                    enc.copy_buffer_to_buffer(&flags[i as usize], 0, &read, 16 + i as u64 * 4, 4);
                }
                for i in 0..2 {
                    enc.copy_buffer_to_buffer(&x[i], size, &read, 128 + 4 * i as u64, 4);
                }
                enc.copy_buffer_to_buffer(&x[(passes % 2) as usize], 0, &read, 256, size);
                q.submit([enc.finish()]);
                read.slice(..).map_async(MapMode::Read, |r| r.unwrap());
                d.poll(PollType::wait_indefinitely()).unwrap();
                let view = read.slice(..).get_mapped_range();
                let host = start.elapsed().as_secs_f64() * 1e3;
                let ticks = u64::from_le_bytes(view[8..16].try_into().unwrap())
                    - u64::from_le_bytes(view[..8].try_into().unwrap());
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
                for (i, y) in view[256..].chunks_exact(4).enumerate() {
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
