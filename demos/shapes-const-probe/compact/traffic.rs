// Diagnostic for the 4M Fe path. No field arithmetic or exchange.
// Preserve the number of invocations, per-pass input and output address
// sets, and the tiny parameter copies between dispatches.
use wgpu::*;
const N: u32 = 1 << 22;
const SIZE: u64 = N as u64 * 4;
const PATH: [u32; 5] = [7, 2, 7, 2, 4];
fn shader(width: u32, permute: bool, stripe: u32) -> String {
    let tile = width == 7;
    let threads = if tile { 64 * stripe } else { 64 };
    let count = if tile { 2 } else { 1 << width };
    let addressing = if tile && permute {
        format!("let i=group.x*{stripe}u + lane%{stripe}u; let k=lane/{stripe}u + 64u*j;")
    } else {
        "let i=id.x; let k=j;".into()
    };
    let from = if permute {
        "i + k * (4194304u >> WIDTH)"
    } else {
        "id.x + j * (4194304u / COUNT)"
    };
    let to = if permute {
        "(i & mask) | ((i & ~mask) << WIDTH) | (k << start)"
    } else {
        "src"
    };
    format!(
        r#"
@group(0) @binding(0) var<storage,read> input_data: array<u32>;
@group(0) @binding(1) var<storage,read_write> output_data: array<u32>;
@group(0) @binding(2) var<storage,read> params: array<u32>;
const WIDTH = {width}u;
const COUNT = {count}u;
@compute @workgroup_size({threads})
fn main(@builtin(global_invocation_id) id:vec3<u32>, @builtin(workgroup_id) group:vec3<u32>, @builtin(local_invocation_index) lane:u32) {{
  let start = params[0];
  if start > 22u-WIDTH {{ return; }}
  let mask = (1u << start)-1u;
  for(var j=0u;j<COUNT;j++) {{
    {addressing}
    let src = {from};
    let dst = {to};
    output_data[dst]=input_data[src];
  }}
}}"#
    )
}
fn main() {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let a = pollster::block_on(instance.enumerate_adapters(Backends::VULKAN))
        .into_iter()
        .next()
        .unwrap();
    println!("{}", a.get_info().name);
    let (d, q) = pollster::block_on(a.request_device(&DeviceDescriptor {
        required_features: Features::TIMESTAMP_QUERY,
        required_limits: Limits {
            max_compute_invocations_per_workgroup: 1024,
            max_compute_workgroup_size_x: 1024,
            ..Default::default()
        },
        ..Default::default()
    }))
    .unwrap();
    let buf = |size, usage| {
        d.create_buffer(&BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let data = |size| {
        buf(
            size,
            BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
        )
    };
    let x = [data(SIZE), data(SIZE)];
    let params = data(SIZE + 8);
    let meta = data(40);
    let queries = d.create_query_set(&QuerySetDescriptor {
        label: None,
        ty: QueryType::Timestamp,
        count: 10,
    });
    let resolve = buf(256, BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC);
    let read = buf(SIZE + 256, BufferUsages::COPY_DST | BufferUsages::MAP_READ);
    let input: Vec<_> = (0..N).flat_map(u32::to_le_bytes).collect();
    let mut start = 0u32;
    let mut starts = vec![];
    for (i, w) in PATH.iter().enumerate() {
        starts.push(start);
        q.write_buffer(&meta, 8 * i as u64, &start.to_le_bytes());
        q.write_buffer(&meta, 8 * i as u64 + 4, &(1u32 << w).to_le_bytes());
        start += w;
    }
    assert_eq!(start, 22);
    let constants: Vec<_> = starts
        .iter()
        .map(|v| {
            let b = data(8);
            q.write_buffer(&b, 0, &v.to_le_bytes());
            b
        })
        .collect();
    for (label, permute, stripe) in [
        ("linear", false, 4),
        ("original", true, 1),
        ("striped", true, 4),
        ("eight", true, 8),
        ("sixteen", true, 16),
        ("fixed", true, 4),
        ("joined", true, 4),
        ("joined_linear", false, 4),
        ("joined_linear", false, 4),
        ("joined", true, 4),
        ("fixed", true, 4),
        ("sixteen", true, 16),
        ("eight", true, 8),
        ("striped", true, 4),
        ("original", true, 1),
        ("linear", false, 4),
    ] {
        let joined = label.starts_with("joined");
        let fixed = joined || label == "fixed";
        let mut pipes = vec![];
        for (i, &w) in PATH.iter().enumerate() {
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: None,
                source: ShaderSource::Wgsl(shader(w, permute, stripe).into()),
            });
            let pipe = d.create_compute_pipeline(&ComputePipelineDescriptor {
                label: None,
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });
            let group = d.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &pipe.get_bind_group_layout(0),
                entries: &[
                    &x[i % 2],
                    &x[1 - i % 2],
                    if fixed { &constants[i] } else { &params },
                ]
                .iter()
                .enumerate()
                .map(|(j, b)| BindGroupEntry {
                    binding: j as u32,
                    resource: b.as_entire_binding(),
                })
                .collect::<Vec<_>>(),
            });
            pipes.push((pipe, group));
        }
        // Invert the insertions in reverse order with division and remainder.
        let expected: Vec<_> = (0..N)
            .map(|mut dst| {
                if permute {
                    for (&w, &start) in PATH.iter().zip(&starts).rev() {
                        let low = 1u32 << start;
                        let radix = 1u32 << w;
                        let k = (dst / low) % radix;
                        dst = dst % low + low * (dst / low / radix) + k * (N / radix);
                    }
                }
                dst
            })
            .collect();
        for round in 0..=10 {
            q.write_buffer(&x[0], 0, &input);
            q.write_buffer(&x[1], 0, &vec![255; SIZE as usize]);
            let mut enc = d.create_command_encoder(&Default::default());
            let mut current = 0;
            let mut combined = joined.then(|| {
                enc.begin_compute_pass(&ComputePassDescriptor {
                    label: None,
                    timestamp_writes: Some(ComputePassTimestampWrites {
                        query_set: &queries,
                        beginning_of_pass_write_index: Some(0),
                        end_of_pass_write_index: Some(1),
                    }),
                })
                .forget_lifetime()
            });
            for (i, &w) in PATH.iter().enumerate() {
                if !fixed {
                    enc.copy_buffer_to_buffer(&meta, 8 * i as u64, &params, 0, 4);
                    if w != 7 && current != w {
                        enc.copy_buffer_to_buffer(&meta, 8 * i as u64 + 4, &params, SIZE + 4, 4);
                        current = w;
                    }
                }
                let mut individual;
                let p = if let Some(pass) = combined.as_mut() {
                    pass
                } else {
                    individual = enc
                        .begin_compute_pass(&ComputePassDescriptor {
                            label: None,
                            timestamp_writes: Some(ComputePassTimestampWrites {
                                query_set: &queries,
                                beginning_of_pass_write_index: Some(2 * i as u32),
                                end_of_pass_write_index: Some(2 * i as u32 + 1),
                            }),
                        })
                        .forget_lifetime();
                    &mut individual
                };
                p.set_pipeline(&pipes[i].0);
                p.set_bind_group(0, &pipes[i].1, &[]);
                p.dispatch_workgroups(
                    if w == 7 {
                        N / (128 * stripe)
                    } else {
                        N / (64 << w)
                    },
                    1,
                    1,
                );
            }
            drop(combined);
            let nq = if joined { 2 } else { 10 };
            enc.resolve_query_set(&queries, 0..nq, &resolve, 0);
            enc.copy_buffer_to_buffer(&resolve, 0, &read, 0, 80);
            enc.copy_buffer_to_buffer(&x[1], 0, &read, 256, SIZE);
            q.submit([enc.finish()]);
            read.slice(..).map_async(MapMode::Read, |r| r.unwrap());
            d.poll(PollType::wait_indefinitely()).unwrap();
            let view = read.slice(..).get_mapped_range();
            for (i, b) in view[256..].chunks_exact(4).enumerate() {
                assert_eq!(
                    u32::from_le_bytes(b.try_into().unwrap()),
                    expected[i],
                    "{label} at {i}"
                );
            }
            let times: Vec<_> = view[..4 * 2 * nq as usize]
                .chunks_exact(8)
                .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
                .collect();
            let us = |ticks: u64| ticks as f64 * q.get_timestamp_period() as f64 / 1000.;
            print!("{label} {round} {}", us(times[times.len() - 1] - times[0]));
            for pair in times.chunks_exact(2) {
                print!(" {}", us(pair[1] - pair[0]));
            }
            println!();
            drop(view);
            read.unmap();
        }
    }
}
