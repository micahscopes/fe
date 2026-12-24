//! riffcat-core admits ordered graphs. riffcat-graph uses a separate store
//! of content-addressed payloads and typed facts about those payloads.
use camino::Utf8Path;
use codegen::Snapshots;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, BufWriter, Write},
    sync::Arc,
};

const RECIPE: &str = "sonatina-ir/1";

fn envelope(graph: Value, label: &str, ordinal: usize) -> Value {
    let mut unit = json!({"recipe":RECIPE,"population":"sonatina-validate/battery-1","name":label});
    unit["graph"] = graph;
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
        lines.push_str(&envelope(module.post.clone(), &format!("{stem}:{i}"), i).to_string());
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

fn row(out: &mut impl Write, value: impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, &value)?;
    out.write_all(b"\n")
}

fn fact(out: &mut Vec<u8>, kind: &str, data: impl Serialize) -> io::Result<String> {
    let id = hash(&serde_json::to_vec(&("riffcat-graph/1", kind, &data))?);
    let mut record = serde_json::to_value(data)?;
    record["id"] = json!(id);
    row(out, record)?;
    Ok(id)
}

mod pack;
pub(super) use pack::write_pack;

trait PassWriter {
    fn mir(&mut self, label: &str, bytes: &[u8]) -> io::Result<String>;
    fn snapshot(
        &mut self,
        graph: &Arc<codegen::PassGraph>,
        label: &str,
        ordinal: usize,
    ) -> io::Result<String>;
    fn edge(&mut self, edge: Edge<'_>) -> io::Result<String>;
    fn witness(&mut self, witness: Value) -> io::Result<()>;
}

struct Streams<'a> {
    store: &'a Utf8Path,
    snapshots: BufWriter<fs::File>,
    units: Vec<u8>,
    edges: Vec<u8>,
    witnesses: Vec<u8>,
}

impl PassWriter for Streams<'_> {
    fn mir(&mut self, label: &str, bytes: &[u8]) -> io::Result<String> {
        self.unit("fe-mir/1", "fe-mir", label, bytes)
    }
    fn edge(&mut self, edge: Edge<'_>) -> io::Result<String> {
        fact(&mut self.edges, "edge", edge)
    }
    fn witness(&mut self, witness: Value) -> io::Result<()> {
        row(&mut self.witnesses, witness)
    }
    fn snapshot(
        &mut self,
        graph: &Arc<codegen::PassGraph>,
        label: &str,
        ordinal: usize,
    ) -> io::Result<String> {
        let graph = graph.to_json();
        let bytes = serde_json::to_vec(&graph)?;
        let address = self.unit(RECIPE, "sonatina", label, &bytes)?;
        row(&mut self.snapshots, envelope(graph, label, ordinal))?;
        Ok(address)
    }
}

impl Streams<'_> {
    fn unit(
        &mut self,
        recipe: &str,
        language_or_ir: &str,
        label: &str,
        bytes: &[u8],
    ) -> io::Result<String> {
        let digest = hash(bytes);
        let address = hash(&serde_json::to_vec(&("artifact/1", recipe, &digest))?);
        fs::write(self.store.join("blobs").join(&digest), bytes)?;
        fact(
            &mut self.units,
            "unit",
            Unit {
                address: &address,
                recipe,
                language_or_ir,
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
    let mut streams = Streams {
        store: &store,
        snapshots: BufWriter::new(fs::File::create(dir.join("units.jsonl"))?),
        units: Vec::new(),
        edges: Vec::new(),
        witnesses: Vec::new(),
    };
    write_chain(&mut streams, stem, modules, settings)?;
    streams.snapshots.flush()?;
    fs::write(dir.join("witnesses.jsonl"), streams.witnesses)?;
    fs::write(store.join("units.jsonl"), streams.units)?;
    fs::write(store.join("edges.jsonl"), streams.edges)?;
    fs::write(store.join("metrics.jsonl"), [])
}

fn write_chain(
    streams: &mut impl PassWriter,
    stem: &str,
    modules: &[Arc<Snapshots>],
    settings: Value,
) -> io::Result<()> {
    for (i, module) in modules.iter().enumerate() {
        let pipeline = module
            .pipeline
            .as_ref()
            .ok_or_else(|| io::Error::other("missing pass chain"))?;
        let label = format!("{stem}:{i}");
        let bytes = module
            .mir
            .as_deref()
            .ok_or_else(|| io::Error::other("missing frontend MIR"))?;
        let mir = streams.mir(&format!("{label}:mir"), bytes)?;
        // Interleave ordinals by package, so an edit changing one chain's
        // length does not renumber its siblings. No passes means no optimization edge
        // and therefore no edge-linked layout witness.
        let mut src = streams.snapshot(&pipeline.pre, &format!("{label}:start"), i)?;
        streams.edge(Edge {
            src: &mir,
            dst: &src,
            kind: "lowering",
            producer: "fe",
            rule_or_pass: "fe-mir-to-sonatina",
            evidence: "unverified_attempt",
            fork_env: &pipeline.fork,
            scope_note: &format!("{label} {settings}"),
        })?;
        let mut terminal = None;
        for (index, pass) in pipeline.passes.iter().enumerate() {
            let dst = streams.snapshot(
                &pass.post,
                &format!("{label}:{index}:{}", pass.name),
                (index + 1) * modules.len() + i,
            )?;
            terminal = Some(streams.edge(Edge {
                src: &src,
                dst: &dst,
                kind: "optimization",
                producer: "fe/sonatina",
                rule_or_pass: pass.name,
                evidence: "unverified_attempt",
                fork_env: &pipeline.fork,
                scope_note: &format!("{label} pass={index} changed={} {settings}", pass.changed),
            })?);
            src = dst;
        }
        let Some(edge_id) = terminal else { continue };
        for mut witness in pipeline.layouts.iter().cloned() {
            witness["edge_id"] = json!(edge_id);
            streams.witness(witness)?;
        }
    }
    Ok(())
}
