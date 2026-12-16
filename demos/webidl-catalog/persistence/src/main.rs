// Experiment only. Run from a scratch directory beside the Fe-built catalog.
use salsa::{Database, DatabaseImpl, Setter};
use std::{env, fs, process::Command};

#[salsa::input(persist, singleton)]
struct Sources {
    #[returns(ref)]
    descriptor: String,
    #[returns(ref)]
    stage: String,
    #[returns(ref)]
    compiler: Vec<u8>,
}

fn surface(db: &dyn Database, name: &str, source: &str) -> String {
    let compiler = Sources::get(db).compiler(db);
    let tool = fs::canonicalize("catalog").unwrap();
    assert_eq!(&fs::read(&tool).unwrap(), compiler);
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("input.idl"), source).unwrap();
    let result = Command::new(tool)
        .current_dir(dir.path())
        .args(["--surface", name, "input.idl"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    eprintln!("computed {name}");
    String::from_utf8(result.stdout).unwrap()
}

#[salsa::tracked(persist, returns(ref))]
fn descriptor(db: &dyn Database) -> String {
    surface(db, "GPUBufferDescriptor", Sources::get(db).descriptor(db))
}

#[salsa::tracked(persist, returns(ref))]
fn stage(db: &dyn Database) -> String {
    surface(db, "GPUProgrammableStage", Sources::get(db).stage(db))
}

fn main() {
    let mut db = DatabaseImpl::default();
    let source = fs::read_to_string("descriptor.idl").unwrap();
    let other = fs::read_to_string("stage.idl").unwrap();
    let compiler = fs::read("catalog").unwrap();
    match env::args().nth(1).as_deref() {
        Some("cold") => {
            Sources::new(&db, source, other, compiler);
        }
        Some("restore") => {
            let bytes = fs::read("snapshot.json").unwrap();
            <dyn Database>::deserialize(&mut db, &mut serde_json::Deserializer::from_slice(&bytes))
                .unwrap();
            let input = Sources::get(&db);
            if input.descriptor(&db) != &source {
                input.set_descriptor(&mut db).to(source);
            }
            if input.stage(&db) != &other {
                input.set_stage(&mut db).to(other);
            }
            if input.compiler(&db) != &compiler {
                input.set_compiler(&mut db).to(compiler);
            }
        }
        _ => panic!("expected cold or restore"),
    }
    print!("{}{}", descriptor(&db), stage(&db));
    let bytes = serde_json::to_vec(&<dyn Database>::as_serialize(&mut db)).unwrap();
    fs::write("snapshot.json", bytes).unwrap();
}
