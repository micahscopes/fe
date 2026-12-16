// Offline diagnostic for the selected compact NTT artifacts only.
use naga::{back::spv, valid::*};
use wgpu::*;

// The two scratch arrays are exclusive to Workgroup pointers. Vulkan
// disallows ArrayStride on these types without explicit workgroup layout.
fn implicit_scratch(words: &[u32]) -> Vec<u32> {
    let mut scratch = Vec::new();
    let mut i = 5;
    while i < words.len() {
        if words[i] & 65535 == 32 && words[i + 2] == 4 {
            scratch.push(words[i + 3]);
        }
        i += (words[i] >> 16) as usize;
    }
    let mut out = words[..5].to_vec();
    i = 5;
    while i < words.len() {
        let n = (words[i] >> 16) as usize;
        if !(words[i] & 65535 == 71 && words[i + 2] == 6 && scratch.contains(&words[i + 1])) {
            out.extend_from_slice(&words[i..i + n]);
        }
        i += n;
    }
    out
}

fn product(words: &[u32], extended: bool) -> Vec<u32> {
    let mut out = words[..5].to_vec();
    let mut id = None;
    let mut i = 5;
    while i < words.len() {
        let count = (words[i] >> 16) as usize;
        let op = words[i] & 65535;
        let ins = &words[i..i + count];
        if op == 5 {
            let name: Vec<_> = ins[2..].iter().flat_map(|x| x.to_le_bytes()).collect();
            if name.starts_with(b"mul_wide\0") {
                assert!(id.replace(ins[1]).is_none());
            }
        } else if extended && op == 54 && Some(ins[2]) == id {
            let ty = ins[1];
            out.extend_from_slice(ins);
            i += count;
            let mut args = vec![];
            let scalar = words[i + 1];
            while words[i] & 65535 == 55 {
                assert_eq!(words[i + 1], scalar);
                args.push(words[i + 2]);
                out.extend_from_slice(&words[i..i + 3]);
                i += 3;
            }
            assert_eq!(args.len(), 2);
            while words[i] & 65535 != 56 {
                i += (words[i] >> 16) as usize;
            }
            let b = out[3];
            out[3] += 5;
            // OpUMulExtended gives (low, high). Fe returns (high, low).
            out.extend([
                2 << 16 | 248,
                b,
                5 << 16 | 151,
                ty,
                b + 1,
                args[0],
                args[1],
                5 << 16 | 81,
                scalar,
                b + 2,
                b + 1,
                1,
                5 << 16 | 81,
                scalar,
                b + 3,
                b + 1,
                0,
                5 << 16 | 80,
                ty,
                b + 4,
                b + 2,
                b + 3,
                2 << 16 | 254,
                b + 4,
            ]);
            continue;
        } else {
            out.extend_from_slice(ins);
        }
        i += count;
    }
    assert!(id.is_some());
    assert_eq!(out[3], words[3] + if extended { 5 } else { 0 });
    out
}

unsafe extern "C" {
    fn spvContextCreate(env: i32) -> *mut std::ffi::c_void;
    fn spvContextDestroy(ctx: *mut std::ffi::c_void);
    fn spvValidateBinary(
        ctx: *mut std::ffi::c_void,
        words: *const u32,
        n: usize,
        diagnostic: *mut *mut std::ffi::c_void,
    ) -> i32;
    fn spvDiagnosticPrint(diagnostic: *mut std::ffi::c_void) -> i32;
}

pub fn compile(d: &Device, text: &str, planned: bool) -> ComputePipeline {
    let m = naga::front::wgsl::parse_str(text).unwrap();
    let info = Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&m)
        .unwrap();
    let mut opts = spv::Options {
        lang_version: (1, 3),
        ..Default::default()
    };
    opts.flags.insert(spv::WriterFlags::DEBUG);
    for (_, v) in m.global_variables.iter() {
        if let Some(k) = v.binding {
            opts.binding_map.insert(
                k,
                spv::BindingInfo {
                    descriptor_set: k.group,
                    binding: k.binding,
                    binding_array_size: None,
                },
            );
        }
    }
    let mut words = spv::write_vec(&m, &info, &opts, None).unwrap();
    words = implicit_scratch(&words);
    let mode = std::env::args().nth(5).unwrap();
    let cooperative = text.contains("fn large_round(");
    let extended = match mode.as_str() {
        "fe" | "fe-rounds" => planned,
        "extended" => true,
        "limbs" => false,
        "cooperative" => cooperative,
        "private" => !cooperative,
        _ => panic!("invalid product policy"),
    };
    words = product(&words, extended);
    eprintln!("cooperative={cooperative} extended={extended}");
    let layouts = [4, 1].map(|n| {
        d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &(0..n)
                .map(|binding| BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Storage {
                            read_only: n == 4 && binding != 1,
                        },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                })
                .collect::<Vec<_>>(),
        })
    });
    let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1])],
        immediate_size: 0,
    });
    // Only run on the trusted benchmark's storage ABI, with full-sized buffers.
    let module = unsafe {
        let ctx = spvContextCreate(18); // SPV_ENV_VULKAN_1_1
        assert!(!ctx.is_null());
        let mut diag = std::ptr::null_mut();
        if spvValidateBinary(ctx, words.as_ptr(), words.len(), &mut diag) != 0 {
            if !diag.is_null() {
                spvDiagnosticPrint(diag);
            }
            panic!("invalid SPIR-V")
        }
        spvContextDestroy(ctx);
        eprintln!("validated {mode} {} words", words.len());
        d.create_shader_module_passthrough(ShaderModuleDescriptorPassthrough {
            spirv: Some(words.into()),
            ..Default::default()
        })
    };
    d.create_compute_pipeline(&ComputePipelineDescriptor {
        label: None,
        layout: Some(&layout),
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    })
}
