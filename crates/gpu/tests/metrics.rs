mod common;

use fe_gpu::lower::{Options, lower_function_with, lower_scalar_kernel_with};
use fe_gpu::wgsl::print_module_with_stats;
use std::fmt::Write;

struct Row {
    kernel: &'static str,
    variant: &'static str,
    own_bytes: usize,
    naga_bytes: usize,
    functions: usize,
    statements: usize,
    flag_exits: usize,
    max_params: usize,
}

fn measure(
    kernel: &'static str,
    fixture: &str,
    options: Options,
    variant: &'static str,
    write_files: bool,
) -> Row {
    common::with_fixture(fixture, |db, top_mod| {
        let f = common::find_func(db, top_mod, kernel).expect("kernel");
        let lowered = if write_files {
            lower_scalar_kernel_with(db, f, options)
        } else {
            lower_function_with(db, f, options)
        }
        .unwrap_or_else(|e| panic!("{e}"));
        let mut module = lowered.module;
        let entry = module.entry.take();
        let (own, print_stats) = print_module_with_stats(&module).expect("print");
        let naga_text = common::naga_roundtrip(&own).unwrap_or_else(|e| panic!("naga: {e}"));
        if write_files {
            module.entry = entry;
            let (entry_text, _) = print_module_with_stats(&module).expect("print entry");
            common::naga_roundtrip(&entry_text).unwrap_or_else(|e| panic!("naga (entry): {e}"));
            if let Some(out_dir) = common::out_dir() {
                let dir = out_dir.join("wgsl");
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join(format!("{kernel}.own.wgsl")), &own).unwrap();
                std::fs::write(dir.join(format!("{kernel}.naga.wgsl")), &naga_text).unwrap();
                std::fs::write(dir.join(format!("{kernel}.entry.wgsl")), &entry_text).unwrap();
            }
        }
        Row {
            kernel,
            variant,
            own_bytes: own.len(),
            naga_bytes: naga_text.len(),
            functions: module.functions.len(),
            statements: module.statement_count(),
            flag_exits: lowered.stats.flag_exits + print_stats.flag_exits,
            max_params: module.max_params(),
        }
    })
}

#[test]
fn metrics() {
    let kernels = [
        ("fixed_add", "fixed_add.fe"),
        ("orbit_step", "orbit_step.fe"),
        ("butterfly", "butterfly.fe"),
    ];
    let mut rows = Vec::new();
    for (k, fixture) in kernels {
        rows.push(measure(k, fixture, Options::default(), "default", true));
        rows.push(measure(
            k,
            fixture,
            Options {
                forward_temps: false,
                simplify: false,
            },
            "no_forwarding_no_simplify",
            false,
        ));
    }
    let mut json = String::from("[\n");
    for (i, r) in rows.iter().enumerate() {
        let prefix = if r.variant == "default" {
            "METRIC"
        } else {
            "METRIC_UNOPTIMIZED"
        };
        println!(
            "{prefix} {} own_bytes={} naga_bytes={} functions={} statements={} flag_exits={} max_params={}",
            r.kernel,
            r.own_bytes,
            r.naga_bytes,
            r.functions,
            r.statements,
            r.flag_exits,
            r.max_params
        );
        writeln!(
            json,
            "  {{\"kernel\": \"{}\", \"variant\": \"{}\", \"own_bytes\": {}, \"naga_bytes\": {}, \"functions\": {}, \"statements\": {}, \"flag_exits\": {}, \"max_params\": {}}}{}",
            r.kernel, r.variant, r.own_bytes, r.naga_bytes, r.functions, r.statements, r.flag_exits, r.max_params,
            if i + 1 == rows.len() { "" } else { "," }
        )
        .unwrap();
    }
    json.push_str("]\n");
    if let Some(out_dir) = common::out_dir() {
        std::fs::create_dir_all(&out_dir).unwrap();
        std::fs::write(out_dir.join("metrics.json"), json).unwrap();
    }
}
