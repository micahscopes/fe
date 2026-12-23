//! riffcat-core admits ordered graphs. riffcat-graph uses a separate store
//! of content-addressed payloads and typed facts about those payloads.
use camino::Utf8Path;
use codegen::Snapshots;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, io, sync::Arc};

const RECIPE: &str = "sonatina-ir/1";

fn envelope(graph: &Value, label: &str, ordinal: usize) -> Value {
    let mut unit = json!({"recipe":RECIPE,"population":"sonatina-validate/battery-1","name":label,"graph":graph});
    // Only the admission envelope needs a file-local key. The graph blob
    // keeps the reference entry key regardless of its position or label.
    if ordinal != 0 {
        unit["graph"]["graph_key"]["local"] = format!("entry-{ordinal}").into();
    }
    unit
}

pub(super) fn optimized_units(stem: &str, modules: &[Arc<Snapshots>]) -> String {
    let mut lines = String::new();
    for (i, module) in modules.iter().enumerate() {
        lines.push_str(&envelope(&module.post, &format!("{stem}:{i}"), i).to_string());
        lines.push('\n');
    }
    lines
}

// The fact digest covers compact JSON in declaration order, excluding id.
// Keep these typed records in sync with riffcat-graph/1.
#[derive(Serialize)]
struct Unit<'a> {
    address: &'a str,
    recipe: &'a str,
    language_or_ir: &'a str,
    label: &'a str,
    payload_sha256: &'a str,
    payload_size: usize,
}

#[derive(Serialize)]
struct Edge<'a> {
    src: &'a str,
    dst: &'a str,
    kind: &'a str,
    producer: &'a str,
    rule_or_pass: &'a str,
    evidence: &'a str,
    fork_env: &'a str,
    scope_note: &'a str,
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn row(out: &mut Vec<u8>, value: impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, &value)?;
    out.push(b'\n');
    Ok(())
}

fn fact(out: &mut Vec<u8>, kind: &str, data: impl Serialize) -> io::Result<String> {
    let id = hash(&serde_json::to_vec(&("riffcat-graph/1", kind, &data))?);
    let mut record = serde_json::to_value(data)?;
    record["id"] = json!(id);
    row(out, record)?;
    Ok(id)
}

#[derive(Default)]
struct Streams {
    snapshots: Vec<u8>,
    units: Vec<u8>,
    edges: Vec<u8>,
    witnesses: Vec<u8>,
}

impl Streams {
    fn snapshot(
        &mut self,
        store: &Utf8Path,
        graph: &Value,
        label: &str,
        ordinal: usize,
    ) -> io::Result<String> {
        row(&mut self.snapshots, envelope(graph, label, ordinal))?;
        let bytes = serde_json::to_vec(graph)?;
        let digest = hash(&bytes);
        let address = hash(&serde_json::to_vec(&("artifact/1", RECIPE, &digest))?);
        fs::write(store.join("blobs").join(&digest), &bytes)?;
        fact(
            &mut self.units,
            "unit",
            Unit {
                address: &address,
                recipe: RECIPE,
                language_or_ir: "sonatina",
                label,
                payload_sha256: &digest,
                payload_size: bytes.len(),
            },
        )?;
        Ok(address)
    }
}

pub(super) fn write_passes(
    dir: &Utf8Path,
    stem: &str,
    modules: &[Arc<Snapshots>],
    settings: Value,
) -> io::Result<()> {
    let store = dir.join("graph");
    fs::create_dir_all(store.join("blobs"))?;
    let mut streams = Streams::default();
    for (i, module) in modules.iter().enumerate() {
        let pipeline = module
            .pipeline
            .as_ref()
            .ok_or_else(|| io::Error::other("missing pre-opt snapshot"))?;
        let label = format!("{stem}:{i}");
        let src = streams.snapshot(&store, &pipeline.pre, &format!("{label}:pre-opt"), 2 * i)?;
        let dst = streams.snapshot(
            &store,
            &module.post,
            &format!("{label}:post-opt"),
            2 * i + 1,
        )?;
        let edge_id = fact(
            &mut streams.edges,
            "edge",
            Edge {
                src: &src,
                dst: &dst,
                kind: "optimization",
                producer: "fe/sonatina",
                rule_or_pass: "evm-optimize",
                evidence: "unverified_attempt",
                fork_env: &pipeline.fork,
                scope_note: &format!("{label} {settings}"),
            },
        )?;
        for mut witness in pipeline.layouts.iter().cloned() {
            witness["edge_id"] = json!(edge_id);
            row(&mut streams.witnesses, witness)?;
        }
    }
    fs::write(dir.join("units.jsonl"), streams.snapshots)?;
    fs::write(dir.join("witnesses.jsonl"), streams.witnesses)?;
    fs::write(store.join("units.jsonl"), streams.units)?;
    fs::write(store.join("edges.jsonl"), streams.edges)?;
    fs::write(store.join("metrics.jsonl"), [])
}
