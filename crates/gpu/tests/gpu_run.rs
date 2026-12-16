//! Runs the printed compute-shader entry text of each kernel on a wgpu adapter and compares
//! every output element with the independent Rust oracle. Also times module creation,
//! pipeline creation and the first dispatch, three repetitions each on a fresh device.
//!
//! The adapter is chosen by the environment variable `FE_GPU_ADAPTER` (case-insensitive
//! substring of the adapter name); the default is the first adapter wgpu enumerates,
//! software adapters included.

mod common;

use common::cases::{Case, butterfly, fixed_add, orbit_step};
use fe_gpu::lower::{Options, lower_scalar_kernel_with};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const REPS: usize = 3;
const WORKGROUP: usize = 64;

struct Kernel {
    name: &'static str,
    fixture: &'static str,
    cases: fn() -> Vec<Case>,
}

struct Layout {
    /// Bytes of one `KernelInput` element (the stride of the `input` array).
    in_stride: usize,
    /// Bytes of one output element (the stride of the `output` array).
    out_stride: usize,
}

/// Read the array strides of the two storage bindings from the shader text with naga's
/// layout computation, so the buffer layout comes from the printed struct definitions.
fn layout_of(text: &str) -> Layout {
    let module = naga::front::wgsl::parse_str(text).expect("entry text parses");
    let stride = |name: &str| -> usize {
        let gv = module
            .global_variables
            .iter()
            .map(|(_, g)| g)
            .find(|g| g.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("no global {name}"));
        match module.types[gv.ty].inner {
            naga::TypeInner::Array { stride, .. } => stride as usize,
            ref other => panic!("global {name} is not an array: {other:?}"),
        }
    };
    Layout {
        in_stride: stride("input"),
        out_stride: stride("output"),
    }
}

fn entry_text(k: &Kernel) -> String {
    common::with_fixture(k.fixture, |db, top_mod| {
        let f = common::find_func(db, top_mod, k.name).expect("kernel");
        let lowered =
            lower_scalar_kernel_with(db, f, Options::default()).unwrap_or_else(|e| panic!("{e}"));
        fe_gpu::wgsl::print_module(&lowered.module).expect("print entry")
    })
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    errors: Arc<Mutex<Vec<String>>>,
}

#[derive(Clone, Debug)]
struct AdapterDesc {
    name: String,
    backend: String,
    device_type: String,
    driver: String,
    driver_info: String,
}

/// A new instance, adapter and device. The adapter is chosen as described at the top.
fn open() -> (Gpu, AdapterDesc) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    let want = std::env::var("FE_GPU_ADAPTER")
        .ok()
        .filter(|s| !s.is_empty());
    let adapter = match &want {
        Some(w) => adapters
            .iter()
            .find(|a| a.get_info().name.to_lowercase().contains(&w.to_lowercase()))
            .unwrap_or_else(|| {
                let names: Vec<_> = adapters.iter().map(|a| a.get_info().name).collect();
                panic!("no adapter matches FE_GPU_ADAPTER={w}; available: {names:?}")
            }),
        None => adapters
            .first()
            .expect("no wgpu adapter found (is a Vulkan ICD visible?)"),
    };
    let info = adapter.get_info();
    let desc = AdapterDesc {
        name: info.name.clone(),
        backend: format!("{:?}", info.backend),
        device_type: format!("{:?}", info.device_type),
        driver: info.driver.clone(),
        driver_info: info.driver_info.clone(),
    };
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("request_device");
    let errors = Arc::new(Mutex::new(Vec::new()));
    let sink = errors.clone();
    device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
        sink.lock().unwrap().push(e.to_string());
    }));
    (
        Gpu {
            device,
            queue,
            errors,
        },
        desc,
    )
}

fn ms(t: std::time::Duration) -> f64 {
    t.as_secs_f64() * 1000.0
}

fn pop_check(scope: wgpu::ErrorScopeGuard, what: &str) {
    if let Some(e) = pollster::block_on(scope.pop()) {
        panic!("{what}: {e}");
    }
}

fn bind<'a>(
    g: &Gpu,
    pipeline: &wgpu::ComputePipeline,
    input: &'a wgpu::Buffer,
    output: &'a wgpu::Buffer,
) -> wgpu::BindGroup {
    g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: input.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
        ],
    })
}

fn to_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Dispatch `n` elements, copy the output back and return it as words.
fn dispatch(
    g: &Gpu,
    pipeline: &wgpu::ComputePipeline,
    input_words: &[u32],
    n: usize,
    lay: &Layout,
    status: bool,
) -> Vec<u32> {
    let in_bytes = (n * lay.in_stride) as u64;
    let out_bytes = (n * lay.out_stride) as u64;
    assert_eq!(
        input_words.len() * 4,
        n * lay.in_stride,
        "input data matches the element stride"
    );
    let usage = |extra| wgpu::BufferUsages::STORAGE | extra;
    let input = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("input"),
        size: in_bytes,
        usage: usage(wgpu::BufferUsages::COPY_DST),
        mapped_at_creation: false,
    });
    let output = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("output"),
        size: out_bytes,
        usage: usage(wgpu::BufferUsages::COPY_SRC),
        mapped_at_creation: false,
    });
    let staging = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("staging"),
        size: out_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    g.queue.write_buffer(&input, 0, &to_bytes(input_words));
    let group = bind(g, pipeline, &input, &output);
    // A kernel from which a fault is reachable has a status word at group 1; it starts zeroed.
    let status_buf = status.then(|| {
        g.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("status"),
            size: 4,
            usage: usage(wgpu::BufferUsages::COPY_SRC),
            mapped_at_creation: false,
        })
    });
    let status_staging = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("status staging"),
        size: 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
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
    let mut enc = g.device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        if let Some(sg) = &status_group {
            pass.set_bind_group(1, sg, &[]);
        }
        pass.dispatch_workgroups(n.div_ceil(WORKGROUP) as u32, 1, 1);
    }
    enc.copy_buffer_to_buffer(&output, 0, &staging, 0, out_bytes);
    if let Some(b) = &status_buf {
        enc.copy_buffer_to_buffer(b, 0, &status_staging, 0, 4);
    }
    g.queue.submit([enc.finish()]);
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
    if status {
        let slot = Arc::new(Mutex::new(None));
        let s2 = slot.clone();
        status_staging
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
        let view = status_staging.slice(..).get_mapped_range();
        let word = u32::from_le_bytes(view[..4].try_into().unwrap());
        drop(view);
        status_staging.unmap();
        assert_eq!(word, 0, "a kernel of this corpus reported a fault");
    }
    out
}

struct Timing {
    module_ms: Vec<f64>,
    pipeline_ms: Vec<f64>,
    first_dispatch_ms: Vec<f64>,
}

struct Row {
    kernel: &'static str,
    variant: &'static str,
    bytes: usize,
    timing: Timing,
    cases: usize,
    mismatches: usize,
}

fn min(v: &[f64]) -> f64 {
    v.iter().cloned().fold(f64::INFINITY, f64::min)
}

fn run_variant(
    k: &Kernel,
    variant: &'static str,
    text: &str,
    cases: &[Case],
    adapter: &mut Option<AdapterDesc>,
) -> Row {
    let lay = layout_of(text);
    let status = text.contains("@group(1) @binding(0)");
    println!(
        "GPUSTATUS {} variant={variant} status_binding={}",
        k.name, status as u8
    );
    let first = &cases[0];
    let first_in = first.input_words();
    assert_eq!(
        first_in.len() * 4,
        lay.in_stride,
        "{}: input stride from the printed text",
        k.name
    );
    assert_eq!(
        first.want.len() * 4,
        lay.out_stride,
        "{}: output stride from the printed text",
        k.name
    );
    let mut timing = Timing {
        module_ms: vec![],
        pipeline_ms: vec![],
        first_dispatch_ms: vec![],
    };
    let mut mismatches = 0;
    for rep in 0..REPS {
        let (g, desc) = open();
        adapter.get_or_insert(desc);
        // (a) shader module creation
        let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let t = Instant::now();
        let module = g.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(k.name),
            source: wgpu::ShaderSource::Wgsl(text.into()),
        });
        timing.module_ms.push(ms(t.elapsed()));
        pop_check(
            scope,
            &format!("{} {variant}: create_shader_module", k.name),
        );
        // (b) pipeline creation and the error-scope round trip
        let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let t = Instant::now();
        let pipeline = g
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(k.name),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });
        pop_check(
            scope,
            &format!("{} {variant}: create_compute_pipeline", k.name),
        );
        timing.pipeline_ms.push(ms(t.elapsed()));
        // (c) first dispatch of one element, to the end of the wait
        let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let t = Instant::now();
        let out = dispatch(&g, &pipeline, &first_in, 1, &lay, status);
        timing.first_dispatch_ms.push(ms(t.elapsed()));
        pop_check(scope, &format!("{} {variant}: first dispatch", k.name));
        assert_eq!(out, first.want, "{} {variant}: first element", k.name);
        if rep == 0 {
            // full run on the first device: every case in one dispatch
            let mut all_in = Vec::new();
            for c in cases {
                all_in.extend(c.input_words());
            }
            let scope = g.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let out = dispatch(&g, &pipeline, &all_in, cases.len(), &lay, status);
            pop_check(scope, &format!("{} {variant}: full dispatch", k.name));
            let w = lay.out_stride / 4;
            for (i, c) in cases.iter().enumerate() {
                let got = &out[i * w..(i + 1) * w];
                if got != c.want.as_slice() {
                    mismatches += 1;
                    if mismatches <= 3 {
                        println!(
                            "MISMATCH {} variant={variant} case={i}\n  args={:?}\n  got ={got:?}\n  want={:?}",
                            k.name, c.args, c.want
                        );
                    }
                }
            }
        }
        let errs = g.errors.lock().unwrap();
        assert!(errs.is_empty(), "uncaptured errors: {errs:?}");
    }
    Row {
        kernel: k.name,
        variant,
        bytes: text.len(),
        timing,
        cases: cases.len(),
        mismatches,
    }
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => write!(o, "\\u{:04x}", c as u32).unwrap(),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn json_list(v: &[f64]) -> String {
    let items: Vec<String> = v.iter().map(|x| format!("{x:.3}")).collect();
    format!("[{}]", items.join(", "))
}

#[test]
fn gpu_run() {
    let kernels = [
        Kernel {
            name: "fixed_add",
            fixture: "fixed_add.fe",
            cases: fixed_add::cases,
        },
        Kernel {
            name: "orbit_step",
            fixture: "orbit_step.fe",
            cases: orbit_step::cases,
        },
        Kernel {
            name: "butterfly",
            fixture: "butterfly.fe",
            cases: butterfly::cases,
        },
    ];
    let mut adapter = None;
    let mut rows = Vec::new();
    for k in &kernels {
        let own = entry_text(k);
        let naga_text = common::naga_roundtrip(&own).unwrap_or_else(|e| panic!("naga: {e}"));
        let cases = (k.cases)();
        assert!(cases.len() >= 1000);
        for (variant, text) in [("own", own), ("naga", naga_text)] {
            let row = run_variant(k, variant, &text, &cases, &mut adapter);
            if let Some(a) = adapter.as_ref()
                && rows.is_empty()
            {
                println!(
                    "ADAPTER name={} backend={} device_type={} driver={}",
                    a.name, a.backend, a.device_type, a.driver
                );
            }
            for rep in 0..REPS {
                println!(
                    "REP {} variant={variant} rep={rep} module_ms={:.3} pipeline_ms={:.3} first_dispatch_ms={:.3}",
                    k.name,
                    row.timing.module_ms[rep],
                    row.timing.pipeline_ms[rep],
                    row.timing.first_dispatch_ms[rep]
                );
            }
            println!(
                "GPURUN {} variant={variant} bytes={} module_ms={:.3} pipeline_ms={:.3} first_dispatch_ms={:.3} cases={} mismatches={}",
                row.kernel,
                row.bytes,
                min(&row.timing.module_ms),
                min(&row.timing.pipeline_ms),
                min(&row.timing.first_dispatch_ms),
                row.cases,
                row.mismatches
            );
            rows.push(row);
        }
    }
    let a = adapter.expect("adapter");
    let mut json = String::new();
    write!(
        json,
        "{{\n  \"adapter\": {{\"name\": {}, \"backend\": {}, \"device_type\": {}, \"driver\": {}, \"driver_info\": {}}},\n  \"repetitions\": {REPS},\n  \"runs\": [\n",
        json_str(&a.name),
        json_str(&a.backend),
        json_str(&a.device_type),
        json_str(&a.driver),
        json_str(&a.driver_info)
    )
    .unwrap();
    for (i, r) in rows.iter().enumerate() {
        writeln!(
            json,
            "    {{\"kernel\": \"{}\", \"variant\": \"{}\", \"bytes\": {}, \"cases\": {}, \"mismatches\": {}, \"module_ms\": {}, \"pipeline_ms\": {}, \"first_dispatch_ms\": {}, \"module_ms_min\": {:.3}, \"pipeline_ms_min\": {:.3}, \"first_dispatch_ms_min\": {:.3}}}{}",
            r.kernel,
            r.variant,
            r.bytes,
            r.cases,
            r.mismatches,
            json_list(&r.timing.module_ms),
            json_list(&r.timing.pipeline_ms),
            json_list(&r.timing.first_dispatch_ms),
            min(&r.timing.module_ms),
            min(&r.timing.pipeline_ms),
            min(&r.timing.first_dispatch_ms),
            if i + 1 == rows.len() { "" } else { "," }
        )
        .unwrap();
    }
    json.push_str("  ]\n}\n");
    if let Some(out_dir) = common::out_dir() {
        std::fs::create_dir_all(&out_dir).unwrap();
        let path = out_dir.join(format!("gpu-run-{}.json", slug(&a.name)));
        std::fs::write(&path, json).unwrap();
        println!("wrote {}", path.display());
    }
    for r in &rows {
        assert_eq!(
            r.mismatches, 0,
            "{} {}: GPU output differs from the oracle",
            r.kernel, r.variant
        );
    }
}
