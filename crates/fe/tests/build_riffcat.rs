use std::{fs, process::Command};

#[test]
fn riffcat_is_opt_in_and_reuses_optimized_ir() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("scalar.fe");
    fs::write(
        &input,
        r#"
msg M {
    #[selector = sol("get(uint256)")]
    Get { x: u256 } -> u256,
}
pub contract Scalar {
    recv M { Get { x } -> u256 { x ^ 42 } }
}
"#,
    )
    .unwrap();
    let build = |emit: &str| {
        let out = dir.path().join(emit);
        let result = Command::new(env!("CARGO_BIN_EXE_fe"))
            .args(["build", "--emit", emit, "--out-dir"])
            .arg(&out)
            .arg(&input)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        out
    };
    let plain = build("ir");
    let both = build("ir,riffcat-sonatina");
    let only = build("riffcat-sonatina");
    let units = "scalar.units.jsonl";
    assert!(!plain.join(units).exists());
    assert_eq!(fs::read_dir(&only).unwrap().count(), 1);
    assert_eq!(
        fs::read(plain.join("scalar.sona")).unwrap(),
        fs::read(both.join("scalar.sona")).unwrap()
    );
    let text = fs::read_to_string(only.join(units)).unwrap();
    assert_eq!(text, fs::read_to_string(both.join(units)).unwrap());
    assert_eq!(text.lines().count(), 1);
    let unit: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(unit["recipe"], "sonatina-ir/1");
    let graph = &unit["graph"];
    let nodes = graph["nodes"].as_array().unwrap();
    let children = graph["children"].as_array().unwrap();
    assert_eq!(nodes[0][1]["kind"], "sonatina.ir");
    assert_eq!(nodes[1][1]["fields"][0]["value"]["value"], "program");
    assert_eq!(nodes.len(), children.len() + 1);
    assert!(children.iter().all(|child| child["ordinal"] == 0));
    assert!(
        nodes
            .iter()
            .any(|n| n[1]["fields"][0]["value"]["value"] == "xor")
    );
    let object = nodes
        .iter()
        .find(|n| n[1]["fields"][0]["value"]["value"] == "object")
        .unwrap();
    let text = object[1]["fields"][2]["value"]["value"].as_str().unwrap();
    assert!(text.contains("object @Scalar"));
    assert!(text.contains("section init"));
    assert!(text.contains("entry %contract_init_root_Scalar;"));
    assert!(text.contains("section runtime"));
    assert!(text.contains("entry %contract_runtime_root_Scalar;"));
}

#[test]
fn riffcat_ingot_modules_have_distinct_admission_keys() {
    let out = tempfile::tempdir().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fe"))
        .args(["build", "--emit", "riffcat-sonatina", "--out-dir"])
        .arg(out.path())
        .arg("tests/fixtures/embedded_contract_bytecode")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let text =
        fs::read_to_string(out.path().join("embedded_contract_bytecode.units.jsonl")).unwrap();
    let units: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(units.len(), 2);
    assert_ne!(
        units[0]["graph"]["graph_key"],
        units[1]["graph"]["graph_key"]
    );
}
