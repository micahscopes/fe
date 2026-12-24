use std::{fs, process::Command};

use serde_json::Value;
use sha2::{Digest, Sha256};

fn rows(path: std::path::PathBuf) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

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

#[test]
fn riffcat_passes_link_snapshots_and_filter_contracts() {
    let out = tempfile::tempdir().unwrap();
    let build = |emit: &str, child: bool| {
        let dest = out.path().join(emit);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fe"));
        cmd.args(["build", "--emit", emit, "--out-dir"]).arg(&dest);
        if child {
            cmd.args(["--contract", "Child"]);
        }
        let result = cmd
            .arg("tests/fixtures/embedded_contract_bytecode")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        dest
    };
    let dir = build("ir,riffcat-sonatina,riffcat-passes", false);
    let passes = dir.join("embedded_contract_bytecode.passes");
    let store = passes.join("graph");
    use std::io::{BufRead, BufReader};
    let mut snapshots = BufReader::new(fs::File::open(passes.join("units.jsonl")).unwrap()).lines();
    let optimized = rows(dir.join("embedded_contract_bytecode.units.jsonl"));
    let units = rows(store.join("units.jsonl"));
    let edges = rows(store.join("edges.jsonl"));
    let witnesses = rows(passes.join("witnesses.jsonl"));
    assert_eq!(optimized.len(), 2);
    assert_eq!(units.len(), edges.len() + optimized.len());
    assert!(dir.join("embedded_contract_bytecode.sona").is_file());
    let mut keys = std::collections::HashSet::new();
    let mut terminals = Vec::new();
    let mut cursor = 0;
    let mut edges = edges.iter();
    for (package, optimized) in optimized.iter().enumerate() {
        let prefix = format!("embedded_contract_bytecode:{package}:");
        let mir = &units[cursor];
        assert_eq!(mir["recipe"], "fe-mir/1");
        assert_eq!(mir["label"], format!("{prefix}mir"));
        cursor += 1;
        let lowering = edges.next().unwrap();
        assert_eq!(lowering["src"], mir["address"]);
        assert_eq!(lowering["dst"], units[cursor]["address"]);
        assert_eq!(units[cursor]["label"], format!("{prefix}start"));
        assert_eq!(lowering["kind"], "lowering");
        assert_eq!(lowering["rule_or_pass"], "fe-mir-to-sonatina");
        assert_eq!(lowering["evidence"], "unverified_attempt");
        let mut count = 0;
        let mut previous = None;
        let mut terminal = None;
        while let Some(unit) = units
            .get(cursor)
            .filter(|u| u["label"].as_str().unwrap().starts_with(&prefix))
        {
            let mut snapshot: Value =
                serde_json::from_str(&snapshots.next().unwrap().unwrap()).unwrap();
            let graph = &mut snapshot["graph"];
            assert!(keys.insert(graph["graph_key"]["local"].clone()));
            graph["graph_key"]["local"] = "entry".into();
            let bytes = fs::read(
                store
                    .join("blobs")
                    .join(unit["payload_sha256"].as_str().unwrap()),
            )
            .unwrap();
            assert_eq!(&serde_json::from_slice::<Value>(&bytes).unwrap(), graph);
            let hash = hex::encode(Sha256::digest(&bytes));
            assert_eq!(unit["payload_sha256"], hash);
            let address = hex::encode(Sha256::digest(
                serde_json::to_vec(&("artifact/1", "sonatina-ir/1", hash)).unwrap(),
            ));
            assert_eq!(unit["address"], address);
            if let Some(src) = previous {
                let edge = edges.next().unwrap();
                assert_eq!(edge["src"], src);
                assert_eq!(edge["dst"], address);
                assert_eq!(edge["evidence"], "unverified_attempt");
                assert_ne!(edge["rule_or_pass"], "evm-optimize");
                assert_eq!(
                    unit["label"],
                    format!("{prefix}{count}:{}", edge["rule_or_pass"].as_str().unwrap())
                );
                assert!(
                    edge["scope_note"]
                        .as_str()
                        .unwrap()
                        .contains(&format!("pass={count} changed="))
                );
                terminal = Some(&edge["id"]);
                count += 1;
            }
            previous = Some(address);
            cursor += 1;
        }
        assert!(count > 1);
        let mut post = optimized["graph"].clone();
        post["graph_key"]["local"] = "entry".into();
        let bytes = fs::read(
            store
                .join("blobs")
                .join(units[cursor - 1]["payload_sha256"].as_str().unwrap()),
        )
        .unwrap();
        assert_eq!(post, serde_json::from_slice::<Value>(&bytes).unwrap());
        let id = terminal.unwrap();
        assert!(witnesses.iter().any(|w| &w["edge_id"] == id));
        terminals.push(id);
    }
    assert!(snapshots.next().is_none() && edges.next().is_none());
    let mut recorded = 0;
    for w in witnesses {
        assert!(terminals.contains(&&w["edge_id"]));
        assert_eq!(w["kind"], "backend_layout");
        for f in w["functions"].as_array().unwrap() {
            for b in f["blocks"].as_array().unwrap() {
                assert_eq!(b["entry_stack_recorded"], true);
                assert!(b["entry_stack"].is_array());
                assert_eq!(b["offset"].is_null(), b["byte_len"].is_null());
                if let Some(start) = b["offset"].as_u64() {
                    assert!(
                        start + b["byte_len"].as_u64().unwrap() <= w["code_size"].as_u64().unwrap()
                    );
                }
                recorded += 1;
            }
        }
    }
    assert!(recorded > 0);
    let child = build("riffcat-passes", true);
    assert_eq!(fs::read_dir(&child).unwrap().count(), 1);
    let graph = child.join("embedded_contract_bytecode.passes/graph");
    let selected_units = rows(graph.join("units.jsonl"));
    let mut frontends = selected_units.iter().filter(|u| u["recipe"] == "fe-mir/1");
    let unit = frontends.next().unwrap();
    assert!(frontends.next().is_none());
    let blob = graph
        .join("blobs")
        .join(unit["payload_sha256"].as_str().unwrap());
    let payload: Value = serde_json::from_slice(&fs::read(blob).unwrap()).unwrap();
    assert_eq!(payload["roots"], serde_json::json!(["Child"]));
    let selected =
        fs::File::open(child.join("embedded_contract_bytecode.passes/units.jsonl")).unwrap();
    let mut count = 0;
    for line in BufReader::new(selected).lines() {
        let text = line.unwrap();
        assert!(text.contains("contract_runtime_root_Child"));
        assert!(!text.contains("contract_runtime_root_Factory"));
        count += 1;
    }
    assert!(count > 2);
}

#[test]
fn frontend_is_relocatable_and_links_even_without_optimization() {
    fn digest(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    // Fact IDs use declaration order, independent of the JSONL map order.
    fn check_id(row: &Value, kind: &str, keys: &str) {
        let fields = keys
            .split_whitespace()
            .map(|key| format!(r#""{key}":{}"#, row[key]))
            .collect::<Vec<_>>()
            .join(",");
        let data = format!(r#"["riffcat-graph/1","{kind}",{{{fields}}}]"#);
        assert_eq!(row["id"], digest(data.as_bytes()));
    }

    let build = || {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("branch.fe");
        fs::write(
            &input,
            r#"
msg M {
    #[selector = sol("get(uint256)")]
    Get { x: u256 } -> u256,
}
pub contract Branch {
    recv M { Get { x } -> u256 { if x > 9 { x - 9 } else { x + 42 } } }
}
"#,
        )
        .unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_fe"))
            .args(["build", "-O", "0", "--emit", "riffcat-passes", "--out-dir"])
            .arg(dir.path())
            .arg(input)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let passes = dir.path().join("branch.passes");
        let graph = passes.join("graph");
        let units = rows(graph.join("units.jsonl"));
        let edges = rows(graph.join("edges.jsonl"));
        assert_eq!(units.len(), 2);
        assert_eq!(edges.len(), 1);
        assert!(rows(passes.join("witnesses.jsonl")).is_empty());
        let mir = &units[0];
        let edge = &edges[0];
        assert_eq!(mir["language_or_ir"], "fe-mir");
        assert_eq!(units[1]["recipe"], "sonatina-ir/1");
        assert_eq!(edge["src"], mir["address"]);
        assert_eq!(edge["dst"], units[1]["address"]);
        assert_eq!(edge["producer"], "fe");
        assert_eq!(edge["evidence"], "unverified_attempt");
        check_id(
            mir,
            "unit",
            "address recipe language_or_ir label payload_sha256 payload_size",
        );
        check_id(
            edge,
            "edge",
            "src dst kind producer rule_or_pass evidence fork_env scope_note",
        );
        let bytes = fs::read(
            graph
                .join("blobs")
                .join(mir["payload_sha256"].as_str().unwrap()),
        )
        .unwrap();
        assert_eq!(mir["payload_size"], bytes.len());
        assert_eq!(mir["payload_sha256"], digest(&bytes));
        let address = serde_json::to_vec(&("artifact/1", "fe-mir/1", digest(&bytes))).unwrap();
        assert_eq!(mir["address"], digest(&address));
        let mut payload: Value = serde_json::from_slice(&bytes).unwrap();
        payload.sort_all_objects();
        assert_eq!(payload["recipe"], "fe-mir/1");
        assert_eq!(serde_json::to_vec(&payload).unwrap(), bytes);
        assert!(payload["functions"].as_object().unwrap().values().any(|f| {
            f["blocks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["terminator"]["tag"] == "Branch")
        }));
        (units, edges, bytes)
    };
    assert_eq!(build(), build());
}
