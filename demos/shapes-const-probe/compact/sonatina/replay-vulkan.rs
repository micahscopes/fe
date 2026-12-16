// Native diagnostic for trusted emit_pair_pass output only. Validate every
// SPIR-V module before handing the original words to wgpu's Vulkan backend.
use std::{fs, path::Path, time::Instant};
use wgpu::*;
const ROW: u64 = 65536 * 4;
unsafe extern "C" {
    fn spvContextCreate(env: i32) -> *mut std::ffi::c_void;
    fn spvContextDestroy(ctx: *mut std::ffi::c_void);
    fn spvValidateBinary(
        ctx: *mut std::ffi::c_void,
        words: *const u32,
        n: usize,
        diagnostic: *mut *mut std::ffi::c_void,
    ) -> i32;
    fn spvDiagnosticPrint(diag: *mut std::ffi::c_void) -> i32;
    fn spvDiagnosticDestroy(diag: *mut std::ffi::c_void);
}

fn validated(file: &Path) -> Vec<u32> {
    let bytes = fs::read(file).unwrap();
    assert_eq!(bytes.len() % 4, 0);
    let words: Vec<_> = bytes
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    unsafe {
        let ctx = spvContextCreate(18); // SPV_ENV_VULKAN_1_1
        assert!(!ctx.is_null());
        let mut diag = std::ptr::null_mut();
        let status = spvValidateBinary(ctx, words.as_ptr(), words.len(), &mut diag);
        if !diag.is_null() {
            spvDiagnosticPrint(diag);
            spvDiagnosticDestroy(diag);
        }
        spvContextDestroy(ctx);
        assert_eq!(status, 0, "{}", file.display());
    }
    words
}

struct Pass {
    pipe: ComputePipeline,
    group: BindGroup,
    output: Buffer,
    groups: u32,
    cuts: Vec<u32>,
}
fn buffer(d: &Device, size: u64, usage: BufferUsages) -> Buffer {
    d.create_buffer(&BufferDescriptor {
        label: None,
        size,
        usage,
        mapped_at_creation: false,
    })
}
fn load(dir: &Path, name: &str, rows: u64) -> Vec<u8> {
    let bytes = fs::read(dir.join(name)).unwrap();
    assert_eq!(bytes.len() as u64, rows * ROW);
    bytes
}
fn build(d: &Device, dir: &Path, mode: &str, input: &Buffer, params: &Buffer) -> Vec<Pass> {
    let entries: Vec<_> = (0..3)
        .map(|binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Storage {
                    read_only: binding != 1,
                },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        })
        .collect();
    let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: None,
        entries: &entries,
    });
    let pipeline_layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let mut passes: Vec<Pass> = vec![];
    let mut depth = 0;
    for line in fs::read_to_string(dir.join("plan")).unwrap().lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields[0] != mode {
            continue;
        }
        let [start, width, mask] = [1, 2, 3].map(|i| fields[i].parse::<u32>().unwrap());
        assert_eq!(start, depth);
        assert!((1..=11).contains(&width) && start + width <= 16);
        assert_eq!(mask >> (width - 1), 1);
        if mode == "trace" {
            assert_eq!(mask, (1 << width) - 1);
        }
        let cuts: Vec<_> = (0..width)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| start + i)
            .collect();
        let size = ROW * cuts.len() as u64;
        let output = buffer(
            d,
            size,
            BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        );
        let source = passes.last().map_or(input, |prev| &prev.output);
        let bindings = [
            (source, source.size() - ROW, ROW),
            (&output, 0, size),
            (params, start as u64 * ROW, width as u64 * ROW),
        ];
        let entries: Vec<_> = bindings
            .into_iter()
            .enumerate()
            .map(|(i, (buffer, offset, len))| BindGroupEntry {
                binding: i as u32,
                resource: BindingResource::Buffer(BufferBinding {
                    buffer,
                    offset,
                    size: BufferSize::new(len),
                }),
            })
            .collect();
        let group = d.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &entries,
        });
        let words = validated(&dir.join(fields[4]));
        // The producer fixes the storage ABI. Every binding above covers the
        // exact declared number of words, including all published cuts.
        let module = unsafe {
            d.create_shader_module_passthrough(ShaderModuleDescriptorPassthrough {
                spirv: Some(words.into()),
                ..Default::default()
            })
        };
        let pipe = d.create_compute_pipeline(&ComputePipelineDescriptor {
            label: None,
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("pair_pass"),
            compilation_options: Default::default(),
            cache: None,
        });
        passes.push(Pass {
            pipe,
            group,
            output,
            groups: 65536 >> width,
            cuts,
        });
        depth += width;
    }
    assert_eq!(depth, 16);
    passes
}

fn run(d: &Device, q: &Queue, dir: &Path, mode: &str, repeats: usize, poll: bool, ones: bool) {
    let input = buffer(d, ROW, BufferUsages::STORAGE | BufferUsages::COPY_DST);
    let params = buffer(d, 16 * ROW, BufferUsages::STORAGE | BufferUsages::COPY_DST);
    q.write_buffer(&params, 0, &load(dir, "params", 16));
    let passes = build(d, dir, mode, &input, &params);
    let read = buffer(
        d,
        16 * ROW + 256,
        BufferUsages::COPY_DST | BufferUsages::MAP_READ,
    );
    let resolve = buffer(d, 256, BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC);
    let queries = d.create_query_set(&QuerySetDescriptor {
        label: None,
        ty: QueryType::Timestamp,
        count: 2,
    });
    let profile = dir.file_name().unwrap().to_str().unwrap();
    let vectors: Vec<_> = (0..3)
        .map(|i| {
            (
                load(dir, &format!("input{i}"), 1),
                load(dir, &format!("cuts{i}"), 16),
            )
        })
        .collect();
    // Match the raw canonical input of sppark.cu. Montgomery twiddles
    // act linearly on both canonical and scaled data.
    let control = [true, false].map(|edit| {
        let mut xs = 1u32.to_le_bytes().repeat(65536);
        xs[4] += u8::from(edit);
        let mut ys = vec![0; ROW as usize];
        let mut w = u64::from(edit);
        for (k, y) in ys.chunks_exact_mut(4).enumerate() {
            y.copy_from_slice(&((w as u32) + if k == 0 { 65536 } else { 0 }).to_le_bytes());
            w = w * 1421947380 % 2013265921;
        }
        (xs, ys)
    });
    let warmup = usize::from(ones && repeats > 0);
    let mut samples = vec![];
    for round in 0..3 + warmup + repeats {
        let canonical = ones && round >= 3;
        let (xs, expected) = if canonical {
            &control[usize::from(round > 3)]
        } else {
            &vectors[round % 3]
        };
        let verify = round < 3;
        if verify {
            for p in &passes {
                q.write_buffer(&p.output, 0, &vec![255; p.output.size() as usize]);
            }
        }
        let start = Instant::now();
        q.write_buffer(&input, 0, xs);
        let mut enc = d.create_command_encoder(&Default::default());
        for (i, p) in passes.iter().enumerate() {
            let mut pass = enc.begin_compute_pass(&ComputePassDescriptor {
                label: None,
                timestamp_writes: if i == 0 || i + 1 == passes.len() {
                    Some(ComputePassTimestampWrites {
                        query_set: &queries,
                        beginning_of_pass_write_index: (i == 0).then_some(0),
                        end_of_pass_write_index: (i + 1 == passes.len()).then_some(1),
                    })
                } else {
                    None
                },
            });
            pass.set_pipeline(&p.pipe);
            pass.set_bind_group(0, &p.group, &[]);
            pass.dispatch_workgroups(p.groups + u32::from(verify), 1, 1);
        }
        enc.resolve_query_set(&queries, 0..2, &resolve, 0);
        enc.copy_buffer_to_buffer(&resolve, 0, &read, 0, 16);
        let mut rows = vec![];
        for p in &passes {
            for (i, &cut) in p.cuts.iter().enumerate() {
                if verify || cut == 15 {
                    enc.copy_buffer_to_buffer(
                        &p.output,
                        i as u64 * ROW,
                        &read,
                        256 + rows.len() as u64 * ROW,
                        ROW,
                    );
                    rows.push(cut);
                }
            }
        }
        q.submit([enc.finish()]);
        let slice = read.slice(..256 + rows.len() as u64 * ROW);
        if poll {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            slice.map_async(MapMode::Read, move |r| tx.send(r).unwrap());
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
                    Err(_) => panic!("lost map callback"),
                }
            }
        } else {
            slice.map_async(MapMode::Read, |r| r.unwrap());
            d.poll(PollType::wait_indefinitely()).unwrap();
        }
        let view = slice.get_mapped_range();
        let host = start.elapsed().as_nanos();
        let stamp = |i: usize| u64::from_le_bytes(view[i..i + 8].try_into().unwrap());
        let gpu = ((stamp(8) - stamp(0)) as f64 * q.get_timestamp_period() as f64).round() as u64;
        for (i, &cut) in rows.iter().enumerate() {
            let at = 256 + i * ROW as usize;
            let from = if canonical {
                0
            } else {
                cut as usize * ROW as usize
            };
            let got = &view[at..at + ROW as usize];
            let want = &expected[from..from + ROW as usize];
            if let Some(j) = got.iter().zip(want).position(|(a, b)| a != b) {
                panic!(
                    "{profile} {mode} round {round} layer {} word {}",
                    cut + 1,
                    j / 4
                );
            }
        }
        drop(view);
        read.unmap();
        if verify {
            println!("verified {profile} {mode} {round} {}", rows.len() * 65536);
        } else if round >= 3 + warmup {
            samples.push((gpu, host));
        }
    }
    for (i, (gpu, host)) in samples.iter().enumerate() {
        println!("ns {profile} {i} {gpu} {host}");
    }
}

fn main() {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.enumerate_adapters(Backends::VULKAN))
        .into_iter()
        .next()
        .unwrap();
    println!("{:?}", adapter.get_info());
    let (d, q) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        required_features: Features::TIMESTAMP_QUERY | Features::PASSTHROUGH_SHADERS,
        ..Default::default()
    }))
    .unwrap();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let poll = args.iter().any(|a| a == "--poll");
    let ones = args.iter().any(|a| a == "--ones");
    println!("poll={poll} ones={ones}");
    for dir in args.iter().filter(|a| *a != "--poll" && *a != "--ones") {
        run(&d, &q, Path::new(dir), "trace", 0, poll, ones);
        run(
            &d,
            &q,
            Path::new(dir),
            "scheduled",
            if ones { 10 } else { 21 },
            poll,
            ones,
        );
    }
}
