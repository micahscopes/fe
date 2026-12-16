// Diagnostic for trusted Sonatina checked maps. Each case is an input,
// expected status and expected output. Faults leave the output untouched.
mod validated;
use std::{fs, path::Path};
use wgpu::util::DeviceExt;
use wgpu::*;

fn replay(d: &Device, q: &Queue, root: &Path, entry: &str, param_words: Option<usize>) {
    let rows = fs::read(root.join(format!("{entry}.cases"))).unwrap();
    assert!(!rows.is_empty() && rows.len().is_multiple_of(12));
    let n = rows.len() / 12;
    let input: Vec<_> = rows
        .chunks_exact(12)
        .flat_map(|r| r[..4].iter().copied())
        .collect();
    let sentinel = 0xdeadbeef_u32.to_le_bytes().repeat(n + 1);
    let size = sentinel.len() as u64;
    let mut payloads = vec![&input, &sentinel, &sentinel];
    let params;
    if let Some(words) = param_words {
        params = fs::read(root.join(format!("{entry}.params"))).unwrap();
        assert_eq!(params.len(), words.checked_mul(4).unwrap());
        payloads.push(&params);
    }
    let buffers: Vec<_> = payloads
        .into_iter()
        .map(|contents| {
            d.create_buffer_init(&util::BufferInitDescriptor {
                label: None,
                contents,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
            })
        })
        .collect();
    let entries: Vec<_> = (0..buffers.len() as u32)
        .map(|binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Storage {
                    read_only: binding == 0 || binding == 3,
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
    let entries: Vec<_> = (0..buffers.len() as u32)
        .map(|binding| BindGroupEntry {
            binding,
            resource: buffers[binding as usize].as_entire_binding(),
        })
        .collect();
    let group = d.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &entries,
    });
    let words = validated::validated(&root.join(format!("{entry}.spv")));
    // SAFETY: trusted compiler output only, validated for Vulkan 1.1. The
    // checked map guards every array length and uses the declared shared word count.
    let module = unsafe {
        d.create_shader_module_passthrough(ShaderModuleDescriptorPassthrough {
            spirv: Some(words.into()),
            ..Default::default()
        })
    };
    let pipeline = d.create_compute_pipeline(&ComputePipelineDescriptor {
        label: None,
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    });
    let read = d.create_buffer(&BufferDescriptor {
        label: None,
        size: size * 2,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = d.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(u32::try_from(n).unwrap().div_ceil(16), 1, 1);
    }
    enc.copy_buffer_to_buffer(&buffers[1], 0, &read, 0, size);
    enc.copy_buffer_to_buffer(&buffers[2], 0, &read, size, size);
    q.submit([enc.finish()]);
    let slice = read.slice(..);
    slice.map_async(MapMode::Read, |r| r.unwrap());
    d.poll(PollType::wait_indefinitely()).unwrap();
    let data = slice.get_mapped_range();
    let (values, status) = data.split_at(size as usize);
    for (i, r) in rows.chunks_exact(12).enumerate() {
        assert_eq!(&status[i * 4..][..4], &r[4..8], "status {i}");
        let want = if r[4..8] == [0; 4] {
            &r[8..]
        } else {
            &sentinel[..4]
        };
        assert_eq!(&values[i * 4..][..4], want, "value {i}");
    }
    for plane in [values, status] {
        assert_eq!(&plane[n * 4..], &sentinel[..4])
    }
    println!("{entry}: {n} checked, both guards intact");
}
fn main() {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.enumerate_adapters(Backends::VULKAN))
        .into_iter()
        .next()
        .unwrap();
    println!("{:?}", adapter.get_info());
    let (d, q) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        required_features: Features::PASSTHROUGH_SHADERS,
        ..Default::default()
    }))
    .unwrap();
    let mut args = std::env::args().skip(1);
    let dir = args.next().unwrap();
    for entry in args {
        let (name, words) = match entry.split_once(':') {
            Some((name, n)) => (name, Some(n.parse::<usize>().unwrap())),
            None => (entry.as_str(), None),
        };
        replay(&d, &q, Path::new(&dir), name, words)
    }
}
