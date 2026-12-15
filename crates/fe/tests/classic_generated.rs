use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::Mutex,
};

use parser::ast::{self, prelude::AstNode};
use serde_json::Value;
use tempfile::tempdir;
use tiny_keccak::{Hasher, Keccak};

mod generated_modules_support;
use generated_modules_support::{assert_ok, run_fe_command, write_package};

static CLI: Mutex<()> = Mutex::new(());
const COUNTER: &str = "contract Counter { uint256 count; function inc(uint256 x) external returns (uint256) { count += x; return count; } }";
const COUNTER_ARGS: &str = "parse_solidity_full<116,64,16,8,4,4,2,2,32,16>";
const DUPLICATE: &str = "contract Dup {\n        function f(uint x) external {}\n        function f(uint256 y) external {}\n    }";
const UNSUPPORTED: &str = "contract Unsupported {\n    event Marker(uint256 value);\n    function run() external { emit Marker(1); }\n}\n";
const PACKED_PAIR: &str = "contract PackedPair {
    uint8 left;
    uint8 right;
    function setLeft(uint8 value) external { left = value; }
    function setRight(uint8 value) external { right = value; }
    function getLeft() external view returns (uint8) { return left; }
    function getRight() external view returns (uint8) { return right; }
}
";
const BODIES: &str = "contract Bodies {
    function unnamed(uint256) external pure returns (uint256) { return 17; }
    function run() external pure returns (uint256) {
        uint256 n = 1;
        while (n < 8) {
            n *= 2;
        }
        if (n == 8) {
            return 12;
        } else {
            return 0;
        }
    }
}
";
const EMITTER_NAMES: &[&str] = &[
    "emit",
    "write_fe_type",
    "emit_fe_msg_block",
    "emit_fe_contract_fields",
    "emit_fe_contract_full",
    "emit_fe_expr",
    "emit_fe_stmt",
];

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn run_fe(args: &[&OsStr]) -> Output {
    let mut command = Command::new("timeout");
    command.args([
        "120",
        "prlimit",
        "--as=12000000000",
        "--",
        env!("CARGO_BIN_EXE_fe"),
    ]);
    run_fe_command(&mut command, args)
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn copy_ingot(root: &Path, relative: &Path, temp: &Path, production: bool) -> PathBuf {
    let source = root.join(relative);
    let copied = temp.join(relative);
    if copied.join("fe.toml").is_file() {
        return copied;
    }
    let manifest = read(&source.join("fe.toml"));
    let config: toml::Value = toml::from_str(&manifest).unwrap();
    fs::create_dir_all(&copied).unwrap();
    fs::write(copied.join("fe.toml"), manifest).unwrap();
    let pinned = production && relative == Path::new("classic_solidity");
    for entry in walkdir::WalkDir::new(source.join("src")) {
        let entry = entry.unwrap();
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path().strip_prefix(&source).unwrap();
        if pinned && path == Path::new("src/tests.fe") {
            // The parser and layout controls run separately below.
            continue;
        }
        if production
            && relative == Path::new("classic_generation")
            && path
                .file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| name.ends_with("_tests.fe"))
        {
            // Compile only the production translator in the dependency copy.
            continue;
        }
        let target = copied.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        if pinned {
            assert!(
                !matches!(path.to_str(), Some("src/emit.fe" | "src/runner.fe")),
                "text emitter in production dependency"
            );
        }
        fs::copy(entry.path(), &target).unwrap();
    }
    if pinned {
        check_production_source(&copied, &[]);
    }
    if let Some(dependencies) = config.get("dependencies").and_then(toml::Value::as_table) {
        for dependency in dependencies.values() {
            let path = dependency
                .get("path")
                .and_then(toml::Value::as_str)
                .expect("Classic comparison dependencies must be local fixture ingots");
            assert!(Path::new(path).is_relative(), "absolute dependency: {path}");
            let dep = source.join(path).canonicalize().unwrap();
            let dep_relative = dep
                .strip_prefix(root)
                .expect("dependency under fixture root");
            copy_ingot(root, dep_relative, temp, production);
        }
    }
    copied
}

fn install_runtime_tests(authored: &Path, generated: &Path) {
    let tests = read(&authored.join("src/tests.fe"));
    let suite = generated.join("src/classic_cli_runtime.fe");
    assert!(!suite.exists(), "reserved runtime test module");
    fs::write(suite, tests).unwrap();
}

fn test_one(ingot: &Path, name: &str) {
    let out = run_fe(&[
        "test".as_ref(),
        "--jobs".as_ref(),
        "1".as_ref(),
        "--filter".as_ref(),
        name.as_ref(),
        ingot.as_os_str(),
    ]);
    assert_ok(name, &out);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout
            .lines()
            .any(|line| line.starts_with("PASS") && line.split_whitespace().last() == Some(name))
            && stdout.contains("test result: ok. 1 passed; 0 failed"),
        "{} did not run exactly {name}:\n{stdout}",
        ingot.display(),
    );
}

fn artifacts(ingot: &Path, contract: &str, out_dir: &Path) -> (Vec<Value>, Vec<u8>) {
    let out = run_fe(&[
        "build".as_ref(),
        "--emit".as_ref(),
        "runtime-bytecode,abi".as_ref(),
        "--contract".as_ref(),
        contract.as_ref(),
        "--out-dir".as_ref(),
        out_dir.as_os_str(),
        ingot.as_os_str(),
    ]);
    assert_ok(contract, &out);
    let mut abi: Vec<Value> =
        serde_json::from_str(&read(&out_dir.join(format!("{contract}.abi.json")))).unwrap();
    // Preserve parameter order, types, mutability and all ABI metadata.
    abi.sort_by_cached_key(Value::to_string);
    let bytecode = read(&out_dir.join(format!("{contract}.runtime.bin")));
    let bytecode = hex::decode(bytecode.trim()).expect("runtime artifact must contain hex bytes");
    assert!(!bytecode.is_empty(), "{contract}: empty runtime artifact");
    (abi, bytecode)
}

fn compare_runtime(contract: &str, authored: &[u8], generated: &[u8]) {
    let differences: Vec<_> = (0..authored.len().max(generated.len()))
        .filter_map(|offset| {
            let written = authored.get(offset);
            let quoted = generated.get(offset);
            (written != quoted).then_some((offset, written, quoted))
        })
        .collect();
    assert!(
        differences.is_empty(),
        "{contract}: runtime has {} authored bytes and {} generated bytes. Differing offsets and values (authored, generated) in hex: {:02x?}",
        authored.len(),
        generated.len(),
        differences,
    );
}

fn manifest_settings(ingot: &Path) -> toml::Value {
    let mut config: toml::Value = toml::from_str(&read(&ingot.join("fe.toml"))).unwrap();
    config.as_table_mut().unwrap().remove("dependencies");
    config
}

fn compare_artifacts(authored: &Path, generated: &Path, temp: &Path, contract: &str) -> Vec<Value> {
    assert_eq!(
        manifest_settings(authored),
        manifest_settings(generated),
        "{contract}: ingot settings differ"
    );
    let (written_abi, written_runtime) = artifacts(
        authored,
        contract,
        &temp.join(format!("{contract}-written")),
    );
    let (generated_abi, generated_runtime) = artifacts(
        generated,
        contract,
        &temp.join(format!("{contract}-generated")),
    );
    assert_eq!(
        generated_abi, written_abi,
        "{contract}: normalized ABI differs"
    );
    compare_runtime(contract, &written_runtime, &generated_runtime);
    generated_abi
}

fn assert_function(abi: &[Value], name: &str, inputs: &[(&str, &str)], output: Option<&str>) {
    let entries: Vec<_> = abi
        .iter()
        .filter(|entry| entry["type"] == "function" && entry["name"] == name)
        .collect();
    let [entry] = entries.as_slice() else {
        panic!("expected exactly one function {name}: {abi:?}");
    };
    let actual: Vec<_> = entry["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| (arg["name"].as_str().unwrap(), arg["type"].as_str().unwrap()))
        .collect();
    assert_eq!(actual, inputs, "{name} input ABI");
    let actual: Vec<_> = entry["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        actual,
        output.into_iter().collect::<Vec<_>>(),
        "{name} output ABI"
    );
}

fn check_production_source(ingot: &Path, contracts: &[&str]) -> String {
    let mut all = String::new();
    for entry in walkdir::WalkDir::new(ingot.join("src")) {
        let entry = entry.unwrap();
        if entry.path().extension() != Some("fe".as_ref()) {
            continue;
        }
        let source = read(entry.path());
        let (green, errors) = parser::parse_source_file(&source, parser::RecoveryMode::Recover);
        assert!(errors.is_empty(), "{}: {errors:?}", entry.path().display());
        let syntax = parser::SyntaxNode::new_root(green);
        for contract in syntax.descendants().filter_map(ast::Contract::cast) {
            if let Some(name) = contract.name()
                && contracts.contains(&name.text())
            {
                assert!(
                    contract
                        .syntax()
                        .ancestors()
                        .any(|node| ast::QuoteExpr::can_cast(node.kind())),
                    "{}: {} must be generated",
                    entry.path().display(),
                    name.text(),
                );
            }
        }
        for token in syntax
            .descendants_with_tokens()
            .filter_map(|element| element.into_token())
        {
            if token.kind() == parser::SyntaxKind::Ident {
                assert!(
                    !EMITTER_NAMES.contains(&token.text()),
                    "{} still references {}",
                    entry.path().display(),
                    token.text()
                );
            }
        }
        all.push_str(&source);
        all.push('\n');
    }
    all
}

fn assert_counter_selector_test(ingot: &Path) {
    let test = ingot.join("src/classic_cli_runtime.fe");
    let source = read(&test);
    let mut digest = [0; 32];
    let mut hash = Keccak::v256();
    hash.update(b"inc(uint256)");
    hash.finalize(&mut digest);
    let selector = hex::encode(&digest[..4]);
    let anchor = "let selector_word = (digest >> 224) << 224";
    assert_eq!(source.matches(anchor).count(), 1);
    let source = source.replace(
        anchor,
        &format!("assert!((digest >> 224) == 0x{selector})\n    let selector_word: u256 = 0x{selector} << 224"),
    );
    fs::write(test, source).unwrap();
}

fn failed_check(ingot: &Path) -> String {
    let out = run_fe(&[
        "check".as_ref(),
        "--color".as_ref(),
        "never".as_ref(),
        ingot.as_os_str(),
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn error_blocks(report: &str) -> Vec<&str> {
    report
        .match_indices("error[")
        .map(|(offset, _)| {
            let rest = &report[offset..];
            &rest[..rest[1..].find("error[").map_or(rest.len(), |next| next + 1)]
        })
        .collect()
}

fn effect_errors(report: &str, generated: bool) -> Vec<(&str, Vec<&str>)> {
    let mut result = Vec::new();
    for block in error_blocks(report) {
        let heading = block.lines().next().unwrap();
        let labels: Vec<_> = block
            .lines()
            .filter_map(|line| line.split_once('│').map(|(_, text)| text))
            .map(str::trim)
            .filter(|text| text.starts_with('^') || text.starts_with('-'))
            .filter_map(|text| text.split_once(' ').map(|(_, label)| label.trim()))
            .filter(|label| *label != "module requested here")
            .collect();
        assert!(!labels.is_empty(), "unlocated diagnostic: {block}");
        assert_eq!(
            block.matches("module requested here").count(),
            usize::from(generated),
            "{block}"
        );
        let lines: Vec<_> = block.lines().collect();
        let has_source = lines.windows(2).any(|pair| {
            let Some((line_number, source)) = pair[0].split_once('│') else {
                return false;
            };
            if line_number.trim().parse::<usize>().is_err() {
                return false;
            }
            let Some((_, marker)) = pair[1].split_once('│') else {
                return false;
            };
            let Some(start) = marker.find('^') else {
                return false;
            };
            let length = marker[start..].bytes().take_while(|&b| b == b'^').count();
            let Some(highlight) = source.get(start..start + length) else {
                return false;
            };
            let field = if generated {
                highlight.starts_with("${") && highlight.ends_with('}')
            } else {
                highlight == "count"
            };
            let expected_context = if heading.contains("8-0051") {
                source.contains("uses")
            } else {
                source.contains("+=") || (generated && source.contains("quote"))
            };
            field && expected_context
        });
        assert!(
            has_source,
            "diagnostic must label the field use or assignment: {block}"
        );
        let mut causes = labels;
        causes.extend(
            block
                .lines()
                .filter_map(|line| line.trim_start().strip_prefix("= ")),
        );
        causes.sort_unstable();
        result.push((heading, causes));
    }
    result.sort_unstable();
    result
}

fn compare_effect_failures(root: &Path, authored: &Path, generated_fixture: &str, temp: &Path) {
    let written = read(&authored.join("src/lib.fe"));
    let written = written.replace(
        "pub mod token {",
        "const count: u256 = 40\n\npub mod token {\n    const count: u256 = 90",
    );
    for (case, from, to, codes) in [
        (
            "missing_field",
            "        mut count: u256,\n",
            "",
            &["8-0017", "8-0051"][..],
        ),
        ("absent_effect", " uses (mut count)", "", &["8-0017"][..]),
        (
            "immutable_effect",
            " uses (mut count)",
            " uses (count)",
            &["8-0018"][..],
        ),
    ] {
        let case_dir = temp.join(case);
        let control = case_dir.join("written");
        assert_eq!(
            written.matches(from).count(),
            1,
            "{case}: authored edit anchor"
        );
        write_package(
            &control,
            "classic_counter",
            &[],
            &[("src/lib.fe", &written.replace(from, to))],
        );
        let quoted = copy_ingot(
            root,
            Path::new(generated_fixture),
            &case_dir.join("quoted"),
            true,
        );
        let dependency = case_dir.join("quoted/classic_generation/src");
        let (file, anchor, replacement) = match case {
            "missing_field" => (
                "generate.fe",
                "let fields = storage.fields",
                "let fields = empty<Fields>()",
            ),
            "absent_effect" => ("bodies.fe", "quote uses { mut ${name} }", "empty<Uses>()"),
            "immutable_effect" => (
                "bodies.fe",
                "quote uses { mut ${name} }",
                "quote uses { ${name} }",
            ),
            _ => unreachable!(),
        };
        let path = dependency.join(file);
        let source = read(&path);
        assert_eq!(
            source.matches(anchor).count(),
            1,
            "{case}: production mutation anchor in {file}"
        );
        fs::write(path, source.replace(anchor, replacement)).unwrap();

        let expected_report = failed_check(&control);
        let actual_report = failed_check(&quoted);
        let expected = effect_errors(&expected_report, false);
        let actual = effect_errors(&actual_report, true);
        let actual_codes: Vec<_> = actual
            .iter()
            .map(|(heading, _)| {
                heading
                    .split_once('[')
                    .unwrap()
                    .1
                    .split_once(']')
                    .unwrap()
                    .0
            })
            .collect();
        assert_eq!(actual_codes, codes, "{case}: {actual_report}");
        assert_eq!(
            actual, expected,
            "{case}:\n{actual_report}\n{expected_report}"
        );
    }
}

fn assert_generation_failure(
    root: &Path,
    fixture: &str,
    temp: &Path,
    case: &str,
    payload: &[usize],
) {
    let scratch = temp.join(case);
    let ingot = copy_ingot(root, Path::new(fixture), &scratch, true);
    let source = read(&root.join(fixture).join("cases").join(format!("{case}.fe")));
    let input = match case {
        "collision" => DUPLICATE,
        "unsupported" => UNSUPPORTED,
        _ => unreachable!("unknown negative fixture {case}"),
    };
    assert!(
        source.contains(&format!("b\"{input}\"")),
        "{case}: wrong Solidity input"
    );
    fs::write(ingot.join("src/lib.fe"), source).unwrap();
    if ingot.join("src/tests.fe").is_file() {
        // Positive layout assertions may name types from the successful request.
        fs::write(ingot.join("src/tests.fe"), "").unwrap();
    }
    let artifacts = scratch.join("artifacts");
    let out = run_fe(&[
        "build".as_ref(),
        "--emit".as_ref(),
        "abi,runtime-bytecode".as_ref(),
        "--out-dir".as_ref(),
        artifacts.as_os_str(),
        ingot.as_os_str(),
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{case}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let blocks = error_blocks(&report);
    let [error] = blocks.as_slice() else {
        panic!("{case}: {report}");
    };
    let want = format!(
        "({})",
        payload
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(
        error.starts_with("error[19-0000]: provider evaluation panicked with value "),
        "{case}: {report}"
    );
    assert!(
        error.lines().next().unwrap().ends_with(&want),
        "{case}: expected Solidity span payload {want}\n{report}"
    );
    assert!(error.contains("module requested here"), "{case}: {report}");
    assert!(
        !artifacts.exists() || fs::read_dir(artifacts).unwrap().next().is_none(),
        "{case} published a contract after generation failed"
    );
}

#[test]
fn classic_generated_counter() {
    let _serial = CLI.lock().unwrap_or_else(|error| error.into_inner());
    let root = fixtures().canonicalize().unwrap();
    let temp = tempdir().unwrap();
    let asked = "classic_counter_generated";
    let source = check_production_source(&root.join(asked), &["Counter"]);
    let writer = read(&root.join("classic_generation/src/bodies.fe"));
    let decoys: BTreeSet<_> = [&source, &writer]
        .into_iter()
        .map(|file| {
            let values: Vec<_> = file
                .lines()
                .filter_map(|line| line.trim().strip_prefix("const count: u256 = "))
                .collect();
            let [value] = values.as_slice() else {
                panic!("expected one count decoy per scope: {values:?}");
            };
            *value
        })
        .collect();
    assert_eq!(
        decoys.len(),
        2,
        "Counter writer and outer decoys must differ"
    );
    assert!(
        source.contains("pub mod token with ("),
        "Counter must be generated under token"
    );
    assert!(
        source.contains(&format!("b\"{COUNTER}\"")),
        "expected exact 116-byte Solidity Counter"
    );
    assert!(
        source
            .split_whitespace()
            .collect::<String>()
            .contains(COUNTER_ARGS),
        "expected original parser capacities"
    );

    let authored = copy_ingot(
        &root,
        Path::new("classic_counter_authored"),
        temp.path(),
        false,
    );
    let generated = copy_ingot(&root, Path::new(asked), temp.path(), true);
    let abi = compare_artifacts(&authored, &generated, temp.path(), "Counter");
    assert_eq!(abi.len(), 1, "Counter has exactly one ABI entry");
    assert_function(&abi, "inc", &[("x", "uint256")], Some("uint256"));

    install_runtime_tests(&authored, &generated);
    assert_counter_selector_test(&generated);
    for ingot in [&authored, &generated] {
        test_one(ingot, "counter_dispatch_and_storage");
    }
    compare_effect_failures(&root, &authored, asked, temp.path());
}

#[test]
fn classic_generated_layout_and_bodies() {
    let _serial = CLI.lock().unwrap_or_else(|error| error.into_inner());
    let root = fixtures().canonicalize().unwrap();
    let temp = tempdir().unwrap();
    let asked = "classic_layout_generated";
    let source = check_production_source(&root.join(asked), &["Packed", "PackedPair", "Bodies"]);
    let pinned = read(&root.join("classic_solidity/src/tests.fe"));
    let packed = pinned
        .split_once("const SRC_PACKED: [u8; 291] = b\"")
        .unwrap()
        .1
        .split_once("\"")
        .unwrap()
        .0;
    assert_eq!(packed.len(), 291);
    assert!(
        ["token", "pair", "bodies"]
            .iter()
            .all(|name| source.contains(&format!("pub mod {name} with ("))),
        "each layout input must have its own generation request"
    );
    for input in [PACKED_PAIR, BODIES] {
        assert!(
            source.contains(&format!("b\"{input}\"")),
            "missing Solidity input {input}"
        );
    }
    assert!(
        source.contains(&format!("b\"{packed}\"")),
        "expected original SRC_PACKED input"
    );

    let authored = copy_ingot(
        &root,
        Path::new("classic_layout_authored"),
        temp.path(),
        false,
    );
    let generated = copy_ingot(&root, Path::new(asked), temp.path(), true);
    let packed_abi = compare_artifacts(&authored, &generated, temp.path(), "Packed");
    assert_eq!(
        packed_abi
            .iter()
            .filter(|entry| entry["type"] == "function")
            .count(),
        2
    );
    assert_function(&packed_abi, "foo", &[("x", "uint256")], Some("uint256"));
    assert_function(&packed_abi, "bar", &[("x", "uint256")], Some("uint256"));
    compare_artifacts(&authored, &generated, temp.path(), "PackedPair");
    let bodies_abi = compare_artifacts(&authored, &generated, temp.path(), "Bodies");
    assert_function(
        &bodies_abi,
        "unnamed",
        &[("p0", "uint256")],
        Some("uint256"),
    );

    install_runtime_tests(&authored, &generated);
    for ingot in [&authored, &generated] {
        for name in [
            "classic_packed_dispatch",
            "classic_packed_writes_preserve_other_lanes_and_instances",
            "classic_unnamed_parameter_and_loop",
        ] {
            test_one(ingot, name);
        }
    }
    test_one(&generated, "classic_packed_layout_matches_parser");

    assert_eq!(DUPLICATE.len(), 101);
    let names: Vec<_> = DUPLICATE
        .match_indices("function f")
        .map(|(start, _)| start + "function ".len())
        .collect();
    let [first, second] = names[..] else {
        unreachable!()
    };
    assert_generation_failure(
        &root,
        asked,
        temp.path(),
        "collision",
        &[1, second, 1, first, 1],
    );
    let statement = "emit";
    assert_generation_failure(
        &root,
        asked,
        temp.path(),
        "unsupported",
        &[2, UNSUPPORTED.find(statement).unwrap(), statement.len()],
    );

    let legacy_ingot = copy_ingot(
        &root,
        Path::new("classic_solidity"),
        &temp.path().join("legacy"),
        false,
    );
    let legacy = run_fe(&[
        "test".as_ref(),
        "--jobs".as_ref(),
        "1".as_ref(),
        legacy_ingot.as_os_str(),
    ]);
    assert_ok("pinned Classic controls", &legacy);
    let stdout = String::from_utf8_lossy(&legacy.stdout);
    for name in [
        "test_keccak256_known_selectors",
        "test_ctfe_erc20_selectors_and_topic0",
        "test_erc20_kernel_ir_structure",
        "test_over_128_byte_canonical_signature",
        "test_lexer_errors_and_tokens",
        "test_pratt_precedence_and_stmt_block",
        "test_ctfe_full_contract_with_bodies",
        "test_ctfe_storage_packing_and_selector_collision",
        "test_layout_fixed_array_slots_and_interleaved_transient",
        "test_counter_layout_and_selector",
        "classic_state_initializer_provenance_preserves_value_and_absence",
        "classic_state_initializer_provenance_refuses_partial_expressions",
        "classic_local_declarations_preserve_types_and_unsupported_spans",
        "test_derive_sol_struct_meta_and_enum_eq",
    ] {
        assert!(
            stdout.lines().any(
                |line| line.starts_with("PASS") && line.split_whitespace().last() == Some(name)
            ),
            "{stdout}"
        );
    }
    assert!(
        stdout.lines().any(|line| line.starts_with("test result: ok. ") && line.ends_with("passed; 0 failed")),
        "{stdout}"
    );
}
