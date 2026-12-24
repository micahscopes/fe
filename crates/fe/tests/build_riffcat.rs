use std::{fs, process::Command};

use serde_json::{Value, json};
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
    let dir = build(
        "ir,riffcat-sonatina,riffcat-passes,riffcat-passes-zstd",
        false,
    );
    let pack = unpack(&dir, "embedded_contract_bytecode");
    assert_eq!(pack[0][4], 2);
    let starts: Vec<_> = pack
        .iter()
        .filter(|r| r[0] == "boundary" && r[2].as_str().unwrap().ends_with(":start"))
        .map(|r| r[3].as_u64().unwrap())
        .collect();
    assert_eq!(starts, [0, 1]);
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
    let child = build("riffcat-passes,riffcat-passes-zstd", true);
    assert_eq!(fs::read_dir(&child).unwrap().count(), 2);
    let filtered = unpack(&child, "embedded_contract_bytecode");
    assert_eq!(filtered[0][4], 1);
    assert_eq!(filtered[1][3]["roots"], json!(["Child"]));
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
            .args([
                "build",
                "-O",
                "0",
                "--emit",
                "riffcat-passes,riffcat-passes-zstd",
                "--out-dir",
            ])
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
        let pack = unpack(dir.path(), "branch");
        assert_eq!(pack.iter().filter(|r| r[0] == "boundary").count(), 1);
        assert_eq!(pack.iter().filter(|r| r[0] == "transition").count(), 1);
        assert!(!pack.iter().any(|r| r[0] == "witness"));
        (units, edges, bytes, pack)
    };
    assert_eq!(build(), build());
}

fn unpack(dir: &std::path::Path, stem: &str) -> Vec<Value> {
    let output = Command::new("zstd")
        .args(["-q", "-dc"])
        .arg(dir.join(format!("{stem}.passes.jsonl.zst")))
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

fn digest_json(v: &Value) -> String {
    hex::encode(Sha256::digest(serde_json::to_vec(v).unwrap()))
}

type Definitions = std::collections::HashMap<String, Value>;

fn definitions(pack: &[Value]) -> Option<Definitions> {
    let mut defs = Definitions::new();
    for row in pack.iter().filter(|r| r[0] == "def") {
        let id = row[1].as_str()?;
        if digest_json(&row[2]) != id {
            return None;
        }
        match row[2][0].as_str()? {
            "fe-pass-module/1" => {
                for key in row[2][1][1].as_array()? {
                    if !defs.contains_key(key.as_str()?) {
                        return None;
                    }
                }
            }
            "fe-pass-item/1" | "fe-pass-function/1" => {}
            _ => return None,
        }
        if defs.insert(id.to_owned(), row[2].clone()).is_some() {
            return None;
        }
    }
    Some(defs)
}

// Independent expansion of the list-spine encoding documented in CLI.md.
fn expanded(module: &Value, defs: &Definitions) -> Value {
    fn entity(path: &str) -> Value {
        json!({"entity":{"kind":"lingo.node","local":path,"owner":"sonatina"}})
    }
    fn emit(graph: &mut Value, parent: &str, label: &str, kind: &str, fields: &Value) -> String {
        let path = format!("{parent}/{label}");
        let key = entity(&path);
        graph["children"]
            .as_array_mut()
            .unwrap()
            .push(json!({"parent":entity(parent),"label":label,"ordinal":0,"child":key}));
        graph["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!([key,{"key":key,"kind":kind,"fields":fields}]));
        path
    }
    fn append(graph: &mut Value, parent: &str, label: &str, node: &Value) {
        let mut path = emit(graph, parent, label, "sonatina.node", &node["fields"]);
        let mut link = "children";
        for child in node["children"].as_array().unwrap() {
            path = emit(graph, &path, link, "sonatina.cons", &json!([]));
            append(graph, &path, "item", child);
            link = "next";
        }
        emit(graph, &path, link, "sonatina.nil", &json!([]));
    }
    let root = entity("root");
    let mut graph = json!({"graph_key":{"local":"entry","owner":{"kind":"lingo.entry","owner":"sonatina","local":"entry"}},
        "nodes":[[root,{"key":root,"fields":[],"kind":"sonatina.ir"}]],"children":[],"edges":[]});
    let children: Vec<_> = module[1]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| &defs[key.as_str().unwrap()][1])
        .collect();
    append(
        &mut graph,
        "root",
        "body",
        &json!({"fields":module[0],"children":children}),
    );
    graph
}

#[test]
fn pack_reconstructs_every_boundary_edge_and_witness() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("empty.fe");
    fs::write(&input, "pub contract Empty {}\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_fe"))
        .args([
            "build",
            "--emit",
            "riffcat-passes,riffcat-passes-zstd",
            "--out-dir",
        ])
        .arg(dir.path())
        .arg(&input)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let pack = unpack(dir.path(), "empty");
    let defs = definitions(&pack).unwrap();
    // A new root can change a single body without copying its neighbors.
    let functions: Vec<Vec<_>> = pack
        .iter()
        .filter(|r| r[0] == "def" && r[2][0] == "fe-pass-module/1")
        .map(|r| {
            r[2][1][1]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| defs[*id][0] == "fe-pass-function/1")
                .collect()
        })
        .collect();
    assert!(functions.windows(2).any(|w| w[0].len() > 1
        && w[0].len() == w[1].len()
        && w[0].iter().zip(&w[1]).filter(|(a, b)| a != b).count() == 1));
    assert!(functions.iter().enumerate().any(|(i, ids)| {
        functions
            .iter()
            .skip(i + 2)
            .any(|later| ids.iter().any(|id| later.contains(id)))
    }));
    let passes = dir.path().join("empty.passes");
    let store = passes.join("graph");
    let units = rows(store.join("units.jsonl"));
    let edges = rows(store.join("edges.jsonl"));
    let witnesses = rows(passes.join("witnesses.jsonl"));
    let envelopes = rows(passes.join("units.jsonl"));
    assert_eq!(
        pack[0],
        json!(["fe-pass-pack/1", "sha256", "fe-mir/1", "sonatina-ir/1", 1])
    );
    assert_eq!(
        pack.last().unwrap(),
        &json!([
            "end",
            defs.len(),
            envelopes.len(),
            edges.len(),
            witnesses.len()
        ])
    );
    assert_eq!(pack[1][0], "mir");
    assert_eq!(pack[1][1], units[0]["payload_sha256"]);
    assert_eq!(pack[1][1], digest_json(&pack[1][3]));
    let mut previous = &pack[1][1];
    let mut transitions = pack.iter().filter(|r| r[0] == "transition");
    let mut terminal = None;
    let mut roots = std::collections::HashSet::new();
    let mut count = 0;
    for r in pack.iter().filter(|r| r[0] == "boundary") {
        let unit = &units[count + 1];
        assert_eq!(r[2], unit["label"]);
        assert_eq!(r[3], count);
        let root = r[1].as_str().unwrap();
        roots.insert(root);
        let mut graph = expanded(&defs[root][1], &defs);
        assert_eq!(digest_json(&graph), unit["payload_sha256"]);
        if count != 0 {
            graph["graph_key"]["local"] = json!(format!("entry-{count}"));
        }
        assert_eq!(
            envelopes[count],
            json!({"recipe":"sonatina-ir/1","population":"sonatina-validate/battery-1","name":r[2],"graph":graph})
        );
        let t = transitions.next().unwrap();
        assert_eq!(t[1], digest_json(&json!(["fe-pass-transition/1", t[2]])));
        assert_eq!(t[2]["src"], *previous);
        assert_eq!(t[2]["dst"], root);
        let mut edge = t[2].clone();
        edge["src"] = units[count]["address"].clone();
        edge["dst"] = unit["address"].clone();
        edge["id"] = edges[count]["id"].clone();
        assert_eq!(edge, edges[count]);
        previous = &r[1];
        terminal = Some(&t[1]);
        count += 1;
    }
    assert_eq!(count, envelopes.len());
    assert!(transitions.next().is_none());
    assert!(roots.len() < count);
    let mut layouts = pack.iter().filter(|r| r[0] == "witness");
    for legacy in witnesses {
        let mut layout = layouts.next().unwrap()[1].clone();
        assert_eq!(layout["edge_id"], *terminal.unwrap());
        layout["edge_id"] = edges.last().unwrap()["id"].clone();
        assert_eq!(layout, legacy);
    }
    assert!(layouts.next().is_none());
    // Mutate a definition, then remove it. Both forms must fail resolution.
    let mut broken = pack;
    let i = broken
        .iter()
        .position(|r| r[0] == "def" && r[2][0] == "fe-pass-function/1")
        .unwrap();
    broken[i][2][1] = Value::Null;
    assert!(definitions(&broken).is_none());
    broken.remove(i);
    assert!(definitions(&broken).is_none());
}

#[test]
fn missing_zstd_preserves_previous_pack() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("empty.fe");
    let prior = dir.path().join("empty.passes.jsonl.zst");
    fs::write(&input, "pub contract Empty {}\n").unwrap();
    fs::write(&prior, "previous").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_fe"))
        .env("PATH", dir.path())
        .args(["build", "--emit", "riffcat-passes-zstd", "--out-dir"])
        .arg(dir.path())
        .arg(&input)
        .output()
        .unwrap();
    assert!(!result.status.success());
    let err = String::from_utf8_lossy(&result.stderr);
    assert!(err.contains("cannot launch zstd"), "{err}");
    assert_eq!(fs::read(&prior).unwrap(), b"previous");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}
