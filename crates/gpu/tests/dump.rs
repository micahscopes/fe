mod common;

#[test]
fn dump() {
    let name = std::env::var("DUMP_FIXTURE").unwrap_or("scalar.fe".into());
    let func_name = std::env::var("DUMP_FUNC").unwrap_or("scalar".into());
    common::with_fixture(&name, |db, top_mod| {
        let f = fe_gpu::lower::find_func(db, top_mod, &func_name).expect("function");
        eprintln!("{}", fe_gpu::dump::dump_normalized(db, f));
        match fe_gpu::lower::lower_function(db, f) {
            Ok(l) => {
                let text = fe_gpu::wgsl::print_module(&l.module);
                eprintln!("{}", text.unwrap_or_else(|e| format!("print error: {e}")));
            }
            Err(e) => eprintln!("lowering error: {e}"),
        }
    });
}
