// Compile the emitted WGSL through standalone Naga and inspect a Vulkan
// compute pipeline. These are sibling pipelines, not wgpu handles.
use ash::{khr::pipeline_executable_properties as props, vk};
use naga::{back::spv, valid::*};
fn main() {
    // No dispatch. Both binding layouts mirror the NTT's storage ABI.
    unsafe {
        let entry = ash::Entry::load().unwrap();
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_2);
        let instance = entry
            .create_instance(
                &vk::InstanceCreateInfo::default().application_info(&app),
                None,
            )
            .unwrap();
        let physical = instance.enumerate_physical_devices().unwrap()[0];
        let family = instance
            .get_physical_device_queue_family_properties(physical)
            .iter()
            .position(|f| f.queue_flags.contains(vk::QueueFlags::COMPUTE))
            .unwrap() as u32;
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&[1.0])];
        let mut capture = vk::PhysicalDevicePipelineExecutablePropertiesFeaturesKHR::default()
            .pipeline_executable_info(true);
        let ext = [props::NAME.as_ptr()];
        let features = vk::PhysicalDeviceFeatures::default().shader_int64(true);
        let device = instance
            .create_device(
                physical,
                &vk::DeviceCreateInfo::default()
                    .push_next(&mut capture)
                    .enabled_features(&features)
                    .queue_create_infos(&queues)
                    .enabled_extension_names(&ext),
                None,
            )
            .unwrap();
        let query = props::Device::new(&instance, &device);
        let sets = [3, 1].map(|n| {
            let bindings: Vec<_> = (0..n)
                .map(|i| {
                    vk::DescriptorSetLayoutBinding::default()
                        .binding(i)
                        .descriptor_count(1)
                        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                        .stage_flags(vk::ShaderStageFlags::COMPUTE)
                })
                .collect();
            device
                .create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                    None,
                )
                .unwrap()
        });
        let layout = device
            .create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().set_layouts(&sets),
                None,
            )
            .unwrap();
        for file in std::env::args().skip(1) {
            let text = std::fs::read_to_string(&file).unwrap();
            let m = naga::front::wgsl::parse_str(&text).unwrap();
            let info = Validator::new(ValidationFlags::all(), Capabilities::all())
                .validate(&m)
                .unwrap();
            let mut opts = spv::Options {
                lang_version: (1, 3),
                ..Default::default()
            };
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
            let words = spv::write_vec(&m, &info, &opts, None).unwrap();
            println!("{file} {} SPIR-V words", words.len());
            let shader = device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
                .unwrap();
            let stage = vk::PipelineShaderStageCreateInfo::default()
                .module(shader)
                .stage(vk::ShaderStageFlags::COMPUTE)
                .name(c"main");
            let pipeline = device
                .create_compute_pipelines(
                    vk::PipelineCache::null(),
                    &[vk::ComputePipelineCreateInfo::default()
                        .stage(stage)
                        .layout(layout)
                        .flags(
                            vk::PipelineCreateFlags::CAPTURE_STATISTICS_KHR
                                | vk::PipelineCreateFlags::CAPTURE_INTERNAL_REPRESENTATIONS_KHR,
                        )],
                    None,
                )
                .unwrap()[0];
            for (i, _) in query
                .get_pipeline_executable_properties(
                    &vk::PipelineInfoKHR::default().pipeline(pipeline),
                )
                .unwrap()
                .iter()
                .enumerate()
            {
                let p = vk::PipelineExecutableInfoKHR::default()
                    .pipeline(pipeline)
                    .executable_index(i as u32);
                for s in query.get_pipeline_executable_statistics(&p).unwrap() {
                    let v = match s.format {
                        vk::PipelineExecutableStatisticFormatKHR::UINT64 => s.value.u64.to_string(),
                        vk::PipelineExecutableStatisticFormatKHR::INT64 => s.value.i64.to_string(),
                        vk::PipelineExecutableStatisticFormatKHR::BOOL32 => s.value.b32.to_string(),
                        vk::PipelineExecutableStatisticFormatKHR::FLOAT64 => {
                            s.value.f64.to_string()
                        }
                        _ => continue,
                    };
                    println!("{} {v}", s.name_as_c_str().unwrap().to_string_lossy());
                }
                let reps = query
                    .get_pipeline_executable_internal_representations(&p)
                    .unwrap();
                println!("{} internal representations", reps.len());
                for r in reps {
                    println!(
                        "{} {}",
                        r.name_as_c_str().unwrap().to_string_lossy(),
                        r.data_size
                    );
                }
            }
            device.destroy_pipeline(pipeline, None);
            device.destroy_shader_module(shader, None);
        }
        device.destroy_pipeline_layout(layout, None);
        for set in sets {
            device.destroy_descriptor_set_layout(set, None);
        }
        device.destroy_device(None);
        instance.destroy_instance(None);
    }
}
