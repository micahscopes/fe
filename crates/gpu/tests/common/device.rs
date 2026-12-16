//! Running a printed compute stage on a wgpu adapter. The adapter is chosen by the environment
//! variable `FE_GPU_ADAPTER` (case-insensitive substring of the adapter name); the default is the
//! first adapter wgpu enumerates.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

pub fn open() -> (Gpu, String) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    let want = std::env::var("FE_GPU_ADAPTER")
        .ok()
        .filter(|s| !s.is_empty());
    let adapter = match &want {
        Some(w) => adapters
            .iter()
            .find(|a| a.get_info().name.to_lowercase().contains(&w.to_lowercase()))
            .unwrap_or_else(|| panic!("no adapter matches FE_GPU_ADAPTER={w}")),
        None => adapters
            .first()
            .expect("no wgpu adapter found (is a Vulkan ICD visible?)"),
    };
    let name = adapter.get_info().name;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("request_device");
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = errors.clone();
    device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
        sink.lock().unwrap().push(e.to_string());
    }));
    (Gpu { device, queue }, name)
}

pub fn pop_check(scope: wgpu::ErrorScopeGuard, what: &str) {
    if let Some(e) = pollster::block_on(scope.pop()) {
        panic!("{what}: {e}");
    }
}

pub fn to_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// What a dispatch left behind.
pub struct DeviceRun {
    /// The words of the buffer that was read back.
    pub output: Vec<u32>,
    /// The status word, when the shader has a status binding: zero, or the code of a fault.
    pub status: Option<u32>,
    pub pipeline_ms: f64,
    pub adapter: String,
}

fn read_back(g: &Gpu, staging: &wgpu::Buffer) -> Vec<u32> {
    let slot = Arc::new(Mutex::new(None));
    let s2 = slot.clone();
    staging
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |r| *s2.lock().unwrap() = Some(r));
    g.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    slot.lock()
        .unwrap()
        .take()
        .expect("map callback ran")
        .expect("map ok");
    let view = staging.slice(..).get_mapped_range();
    let out: Vec<u32> = view
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes)
        .collect();
    drop(view);
    staging.unmap();
    out
}

/// Bind every buffer of `buffers` at its slot of group 0 (and, when `status` is set, a zeroed
/// word at `@group(1) @binding(0)`), dispatch `workgroups` workgroups of the entry `main`, and
/// read back the buffer at slot `output` and the status word.
pub fn run_stage(
    text: &str,
    buffers: &BTreeMap<u32, Vec<u32>>,
    output: u32,
    workgroups: u32,
    status: bool,
) -> DeviceRun {
    let (g, adapter) = open();
    let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let module = g.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("stage"),
        source: wgpu::ShaderSource::Wgsl(text.into()),
    });
    pop_check(scope, "create_shader_module");
    let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let t = Instant::now();
    let pipeline = g
        .device
        .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("stage"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
    pop_check(scope, "create_compute_pipeline");
    let pipeline_ms = t.elapsed().as_secs_f64() * 1000.0;

    let usage =
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
    let mut gpu_buffers = BTreeMap::new();
    for (slot, data) in buffers {
        let buf = g.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("slot"),
            size: (data.len() * 4) as u64,
            usage,
            mapped_at_creation: false,
        });
        g.queue.write_buffer(&buf, 0, &to_bytes(data));
        gpu_buffers.insert(*slot, buf);
    }
    let entries: Vec<_> = gpu_buffers
        .iter()
        .map(|(slot, buf)| wgpu::BindGroupEntry {
            binding: *slot,
            resource: buf.as_entire_binding(),
        })
        .collect();
    let group = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    });
    // A new buffer is zeroed: no invocation writing the status word leaves it zero.
    let status_buf = status.then(|| {
        g.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("status"),
            size: 4,
            usage,
            mapped_at_creation: false,
        })
    });
    let status_group = status_buf.as_ref().map(|b| {
        g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(1),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: b.as_entire_binding(),
            }],
        })
    });
    let out_bytes = (buffers[&output].len() * 4) as u64;
    let staging_usage = wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST;
    let staging = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("staging"),
        size: out_bytes,
        usage: staging_usage,
        mapped_at_creation: false,
    });
    let status_staging = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("status staging"),
        size: 4,
        usage: staging_usage,
        mapped_at_creation: false,
    });
    let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut enc = g.device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        if let Some(sg) = &status_group {
            pass.set_bind_group(1, sg, &[]);
        }
        pass.dispatch_workgroups(workgroups, 1, 1);
    }
    enc.copy_buffer_to_buffer(&gpu_buffers[&output], 0, &staging, 0, out_bytes);
    if let Some(b) = &status_buf {
        enc.copy_buffer_to_buffer(b, 0, &status_staging, 0, 4);
    }
    g.queue.submit([enc.finish()]);
    let output_words = read_back(&g, &staging);
    let status_word = status_buf
        .is_some()
        .then(|| read_back(&g, &status_staging)[0]);
    pop_check(scope, "dispatch");
    DeviceRun {
        output: output_words,
        status: status_word,
        pipeline_ms,
        adapter,
    }
}
