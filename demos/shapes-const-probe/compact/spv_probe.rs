use wgpu::*;
#[path = "spv_words.rs"]
mod spv_words;

pub fn compile(d: &Device, text: &str, planned: bool) -> ComputePipeline {
    let mode = std::env::args().nth(5).unwrap();
    let words = spv_words::validated(text, &mode, planned);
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
