#![allow(dead_code)]

use common::InputDb;
use common::compilation::Target;
use driver::DriverDataBase;
use hir::hir_def::TopLevelMod;
use salsa::Setter;
use std::path::PathBuf;
use url::Url;

pub mod cases;
pub mod device;
pub mod rng;
pub mod vals;

/// Load a fixture from `tests/fixtures`, check that Fe accepts it under the GPU target, and
/// run `f` on its top-level module.
pub fn with_fixture<R>(
    name: &str,
    f: impl for<'db> FnOnce(&'db DriverDataBase, TopLevelMod<'db>) -> R,
) -> R {
    with_fixture_for(name, Target::Gpu, f)
}

/// As `with_fixture`, compiling for `target`.
pub fn with_fixture_for<R>(
    name: &str,
    target: Target,
    f: impl for<'db> FnOnce(&'db DriverDataBase, TopLevelMod<'db>) -> R,
) -> R {
    let mut db = DriverDataBase::default();
    db.compilation_settings().set_target(&mut db).to(target);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let url = Url::from_file_path(&path).expect("absolute fixture path");
    let content = std::fs::read_to_string(&path).expect("fixture should load");
    db.workspace().touch(&mut db, url.clone(), Some(content));
    let file = db
        .workspace()
        .get(&db, &url)
        .expect("file should be loaded");
    driver::generation::prepare_file(&mut db, file)
        .unwrap_or_else(|error| panic!("{}", error.located(&db)));
    let top_mod = db.top_mod(file);
    let diags = db.run_on_top_mod(top_mod);
    assert!(
        !diags.has_errors(&db),
        "fixture {name} has errors:\n{}",
        diags.format_diags(&db)
    );
    f(&db, top_mod)
}

/// Print with the printer, validate with naga, return (own text, naga text).
pub fn wgsl_roundtrip(module: &fe_gpu::gir::Module) -> (String, String) {
    let own = fe_gpu::wgsl::print_module(module).unwrap_or_else(|e| panic!("print failed: {e}"));
    let naga_text = naga_roundtrip(&own).unwrap_or_else(|e| panic!("naga rejected:\n{e}"));
    (own, naga_text)
}

pub fn naga_roundtrip(src: &str) -> Result<String, String> {
    let module = naga::front::wgsl::parse_str(src)
        .map_err(|e| format!("{}\n{src}", e.emit_to_string(src)))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map_err(|e| format!("{e:?}\n{src}"))?;
    naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
        .map_err(|e| format!("{e:?}"))
}

/// The formatted front-end diagnostics of the standalone Fe file `source`, checked for
/// `target`. Empty when the file is accepted.
pub fn diagnostics_for(name: &str, source: &str, target: Target) -> String {
    let mut db = DriverDataBase::default();
    db.compilation_settings().set_target(&mut db).to(target);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let url = Url::from_file_path(&path).expect("absolute fixture path");
    db.workspace()
        .touch(&mut db, url.clone(), Some(source.to_string()));
    let file = db
        .workspace()
        .get(&db, &url)
        .expect("file should be loaded");
    driver::generation::prepare_file(&mut db, file)
        .unwrap_or_else(|error| panic!("{}", error.located(&db)));
    let top_mod = db.top_mod(file);
    db.run_on_top_mod(top_mod).format_diags(&db)
}

/// As `with_fixture_for`, with the program given as text. `name` only names the file.
pub fn with_source<R>(
    name: &str,
    source: &str,
    target: Target,
    f: impl for<'db> FnOnce(&'db DriverDataBase, TopLevelMod<'db>) -> R,
) -> R {
    let mut db = DriverDataBase::default();
    db.compilation_settings().set_target(&mut db).to(target);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let url = Url::from_file_path(&path).expect("absolute fixture path");
    db.workspace()
        .touch(&mut db, url.clone(), Some(source.to_string()));
    let file = db
        .workspace()
        .get(&db, &url)
        .expect("file should be loaded");
    driver::generation::prepare_file(&mut db, file)
        .unwrap_or_else(|error| panic!("{}", error.located(&db)));
    let top_mod = db.top_mod(file);
    let diags = db.run_on_top_mod(top_mod);
    assert!(
        !diags.has_errors(&db),
        "program {name} has errors:\n{}",
        diags.format_diags(&db)
    );
    f(&db, top_mod)
}

/// Find a function of `top_mod` by the name a test gives it. This looks up an item the test
/// wrote; it is not how the lowering recognizes anything.
pub fn find_func<'db>(
    db: &'db DriverDataBase,
    top_mod: TopLevelMod<'db>,
    name: &str,
) -> Option<hir::hir_def::Func<'db>> {
    top_mod.all_funcs(db).iter().copied().find(|f| {
        f.name(db)
            .to_opt()
            .is_some_and(|n| n.data(db).as_str() == name)
    })
}

/// Optional output directory for tests that save generated WGSL and measurement JSON.
/// Controlled by `FE_GPU_OUT_DIR`; when unset, tests validate in memory without writing files.
pub fn out_dir() -> Option<PathBuf> {
    std::env::var_os("FE_GPU_OUT_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}
