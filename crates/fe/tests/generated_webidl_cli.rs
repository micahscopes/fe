//! Exercises the parser-backed Web IDL client through the CLI and inspects the
//! signatures installed by package preparation.

use std::{fs, path::Path, process::Command};

use common::{
    InputDb,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use driver::{DriverDataBase, generation::prepare_ingots, init_ingot};
use hir::hir_def::{HirIngot, ItemKind};
use tempfile::tempdir;
use url::Url;

const EXAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/ctfe-lexer");
const CLIENT: &str = "src/webidl_interface.fe";
const SCHEMA: &str = "interface GPUDevice {\n    undefined destroy();\n    GPUBuffer createBuffer(GPUBufferDescriptor descriptor);\n};";
const ADAPTER_SIGNATURE: &str =
    "fn createBuffer(self, _ descriptor: GPUBufferDescriptor) -> GPUBuffer";
const CALL_ARGS: &str = "GPUBufferDescriptor { size: 17 }";

fn copy_example(dir: &Path) -> String {
    let example = Path::new(EXAMPLE);
    fs::copy(example.join("fe.toml"), dir.join("fe.toml")).unwrap();
    fs::create_dir(dir.join("src")).unwrap();
    for entry in fs::read_dir(example.join("src")).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), dir.join("src").join(entry.file_name())).unwrap();
    }
    fs::read_to_string(dir.join(CLIENT)).unwrap()
}

fn replace_once(source: &str, from: &str, to: &str) -> String {
    assert_eq!(source.matches(from).count(), 1, "fixture changed: {from}");
    source.replacen(from, to, 1)
}

fn fe(dir: &Path, args: &[&str], status: i32) -> String {
    let mut command = if cfg!(target_os = "linux") {
        let mut command = Command::new("timeout");
        command.args([
            "120",
            "prlimit",
            "--as=12000000000",
            "--",
            env!("CARGO_BIN_EXE_fe"),
        ]);
        command
    } else {
        Command::new(env!("CARGO_BIN_EXE_fe"))
    };
    let output = command
        .args(args)
        .arg(dir)
        .env("NO_COLOR", "1")
        .output()
        .expect("run fe");
    let report = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(status), "{args:?}: {report}");
    report
}

fn check_fails(dir: &Path, source: &str, expected: &[&str]) {
    fs::write(dir.join(CLIENT), source).unwrap();
    let report = fe(dir, &["check"], 1);
    for part in expected {
        assert!(report.contains(part), "expected {part:?}: {report}");
    }
}

fn run_test(dir: &Path, name: &str) {
    let report = fe(dir, &["test", "--filter", name], 0);
    assert!(
        report
            .lines()
            .any(|line| line.contains("PASS") && line.contains(name)),
        "{report}"
    );
    assert!(
        report.contains("test result: ok. 1 passed; 0 failed"),
        "{report}"
    );
}

fn load_example(dir: &Path) -> (DriverDataBase, Url) {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let root = Url::from_directory_path(dir.canonicalize().unwrap()).unwrap();
    assert!(!init_ingot(&mut db, &root));
    (db, root)
}

fn assert_input_label(dir: &Path, headline: &str, schema: &str) {
    let (mut db, root) = load_example(dir);
    let error = prepare_ingots(&mut db, std::slice::from_ref(&root))
        .expect_err("unsupported or malformed Web IDL must fail generation");
    let diagnostics = error.complete_diagnostics(&db);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one generation diagnostic: {}", error.located(&db));
    };
    assert_eq!(diagnostic.message, headline);
    let label = diagnostic
        .sub_diagnostics
        .iter()
        .find(|label| label.message == "provider input supplied here")
        .expect("diagnostic must label the provider input");
    let span = label.span.as_ref().expect("input label needs a span");
    assert_eq!(span.file.url(&db).unwrap(), root.join(CLIENT).unwrap());
    assert_eq!(
        &span.file.text(&db)[usize::from(span.range.start())..usize::from(span.range.end())],
        format!("b\"{schema}\"")
    );
}

fn assert_signatures(
    dir: &Path,
    method_name: &str,
    expected_params: &[(&str, &str)],
    copies: usize,
) {
    let (mut db, root) = load_example(dir);
    prepare_ingots(&mut db, std::slice::from_ref(&root))
        .unwrap_or_else(|err| panic!("package preparation failed: {}", err.located(&db)));
    let ingot = db.workspace().containing_ingot(&db, root).unwrap();
    let interfaces: Vec<_> = ingot
        .all_modules(&db)
        .iter()
        .copied()
        .flat_map(|module| module.children_nested(&db))
        .filter_map(|item| match item {
            ItemKind::Trait(interface)
                if interface
                    .name(&db)
                    .to_opt()
                    .is_some_and(|name| name.data(&db) == "GPUDevice") =>
            {
                Some(interface)
            }
            _ => None,
        })
        .collect();
    assert_eq!(interfaces.len(), copies);
    for (i, interface) in interfaces.iter().copied().enumerate() {
        assert!(!interfaces[..i].contains(&interface));
        let mut methods = interface.methods(&db);
        let destroy = methods.next().expect("destroy");
        assert_eq!(destroy.name(&db).to_opt().unwrap().data(&db), "destroy");
        assert_eq!(destroy.params(&db).count(), 1);
        assert_eq!(destroy.return_ty(&db).pretty_print(&db), "()");
        let create = methods.next().expect("buffer operation");
        assert_eq!(create.name(&db).to_opt().unwrap().data(&db), method_name);
        assert_eq!(create.return_ty(&db).pretty_print(&db), "GPUBuffer");
        assert!(methods.next().is_none());
        let mut params = create.params(&db);
        assert!(params.next().expect("receiver").is_self_param(&db));
        for (expected_name, expected_type) in expected_params {
            let param = params.next().expect("operation parameter");
            assert_eq!(param.name(&db).unwrap().data(&db), *expected_name);
            assert!(param.is_label_suppressed(&db));
            assert_eq!(param.ty(&db).pretty_print(&db), *expected_type);
        }
        assert!(params.next().is_none());
    }
}

#[test]
fn webidl_generates_typed_methods() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let original = copy_example(dir);
    run_test(dir, "generated_gpu_device");
    run_test(dir, "test_runtime_use_webidl_method_table");
    assert_signatures(
        dir,
        "createBuffer",
        &[("descriptor", "GPUBufferDescriptor")],
        1,
    );

    let wrong_argument = replace_once(&original, CALL_ARGS, "17 as u256");
    check_fails(
        dir,
        &wrong_argument,
        &[
            "error[8-0000]: type mismatch",
            "GPUBufferDescriptor",
            "17 as u256",
        ],
    );

    let renamed_schema = SCHEMA
        .replace("createBuffer", "allocate")
        .replace("descriptor", "input");
    let renamed = replace_once(&original, SCHEMA, &renamed_schema);
    check_fails(
        dir,
        &renamed,
        &[
            "method `createBuffer` is not defined in trait `GPUDevice`",
            "missing implementations: allocate",
        ],
    );
    let renamed_adapter = replace_once(
        &renamed,
        ADAPTER_SIGNATURE,
        "fn allocate(self, _ input: GPUBufferDescriptor) -> GPUBuffer",
    );
    let renamed_adapter = replace_once(&renamed_adapter, "descriptor.size", "input.size");
    check_fails(dir, &renamed_adapter, &["no method named `createBuffer`"]);
    let renamed_call = replace_once(&renamed_adapter, "second.createBuffer(", "second.allocate(");
    fs::write(dir.join(CLIENT), &renamed_call).unwrap();
    run_test(dir, "generated_gpu_device");
    assert_signatures(dir, "allocate", &[("input", "GPUBufferDescriptor")], 1);

    let two_param_schema = SCHEMA.replace("descriptor)", "descriptor, boolean enabled)");
    let two_params = replace_once(&original, SCHEMA, &two_param_schema);
    let two_params = replace_once(
        &two_params,
        ADAPTER_SIGNATURE,
        "fn createBuffer(self, _ descriptor: GPUBufferDescriptor, _ enabled: bool) -> GPUBuffer",
    );
    let two_params = replace_once(
        &two_params,
        "GPUBuffer { size: descriptor.size }",
        "GPUBuffer { size: if enabled { descriptor.size } else { 0 } }",
    );
    check_fails(
        dir,
        &two_params,
        &["error[8-0023]: argument number mismatch"],
    );
    let two_args = replace_once(&two_params, CALL_ARGS, &format!("{CALL_ARGS}, true"));
    fs::write(dir.join(CLIENT), two_args).unwrap();
    run_test(dir, "generated_gpu_device");
    assert_signatures(
        dir,
        "createBuffer",
        &[("descriptor", "GPUBufferDescriptor"), ("enabled", "bool")],
        1,
    );

    let twice = format!(
        "{original}\n{}",
        r#"pub mod other_gpu with (Bindings)

impl other_gpu::GPUDevice for Device {
    fn destroy(self) {}

    fn createBuffer(self, _ descriptor: GPUBufferDescriptor) -> GPUBuffer {
        GPUBuffer { size: descriptor.size + 1 }
    }
}
"#
    );
    fs::write(dir.join(CLIENT), twice).unwrap();
    assert_signatures(
        dir,
        "createBuffer",
        &[("descriptor", "GPUBufferDescriptor")],
        2,
    );
    fe(dir, &["check"], 0);

    let missing_semicolon = SCHEMA.strip_suffix(';').unwrap();
    let eof = missing_semicolon.len();
    let unsupported_type = SCHEMA.replace("GPUBuffer createBuffer", "Unmapped createBuffer");
    let type_start = unsupported_type.find("Unmapped").unwrap();
    let unsupported_member = SCHEMA.replace("undefined destroy()", "static undefined destroy()");
    let member_start = unsupported_member.find("static").unwrap();
    let member_end = member_start + "static undefined destroy();".len();
    let over_capacity = format!(
        "interface GPUDevice {{ {} }};",
        "undefined destroy(); ".repeat(9)
    );
    let overflow_start = over_capacity.rfind("undefined").unwrap();
    for (schema, code, start, end) in [
        (missing_semicolon, 11, eof, eof),
        (
            &unsupported_type,
            19,
            type_start,
            type_start + "Unmapped".len(),
        ),
        (&unsupported_member, 20, member_start, member_end),
        (
            &over_capacity,
            18,
            overflow_start,
            overflow_start + "undefined".len(),
        ),
    ] {
        let invalid = replace_once(&original, SCHEMA, schema);
        let headline = format!("provider evaluation panicked with value ({code}, {start}, {end})");
        check_fails(dir, &invalid, &[&headline, "provider input supplied here"]);
        assert_input_label(dir, &headline, schema);
    }
}
