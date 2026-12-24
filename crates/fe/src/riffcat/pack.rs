//! The packed transport hashes relative trees, never expanded graph paths.
//! Its roots belong to a separate domain from riffcat-graph/1 addresses.
use super::{Edge, PassWriter, RECIPE, hash, row, write_chain};
use camino::Utf8Path;
use codegen::{PassGraph, Snapshots};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    io::{self, BufWriter, Write},
    process::{Command, Stdio},
    sync::Arc,
};
use tempfile::NamedTempFile;

struct Pack<W> {
    out: W,
    seen: HashSet<String>,
    last: Option<(Arc<PassGraph>, String)>,
    boundaries: usize,
    transitions: usize,
    witnesses: usize,
}

impl<W: Write> Pack<W> {
    // Serialize once and embed the exact hashed bytes as a JSON value.
    fn define(&mut self, domain: &str, data: impl Serialize) -> io::Result<String> {
        let bytes = serde_json::to_vec(&(domain, data))?;
        let id = hash(&bytes);
        if self.seen.insert(id.clone()) {
            write!(self.out, "[\"def\",\"{id}\",")?;
            self.out.write_all(&bytes)?;
            self.out.write_all(b"]\n")?;
        }
        Ok(id)
    }

    fn module(&mut self, graph: &Arc<PassGraph>) -> io::Result<String> {
        if let Some((prev, id)) = &self.last
            && Arc::ptr_eq(prev, graph)
        {
            return Ok(id.clone());
        }
        let (fields, children) = graph.parts();
        let mut refs = Vec::new();
        for (function, child) in children {
            let domain = if function {
                "fe-pass-function/1"
            } else {
                "fe-pass-item/1"
            };
            refs.push(self.define(domain, child)?);
        }
        let id = self.define("fe-pass-module/1", (fields, refs))?;
        self.last = Some((Arc::clone(graph), id.clone()));
        Ok(id)
    }
}

impl<W: Write> PassWriter for Pack<W> {
    fn mir(&mut self, label: &str, bytes: &[u8]) -> io::Result<String> {
        let id = hash(bytes);
        write!(self.out, "[\"mir\",\"{id}\",")?;
        serde_json::to_writer(&mut self.out, label)?;
        self.out.write_all(b",")?;
        self.out.write_all(bytes)?;
        self.out.write_all(b"]\n")?;
        Ok(id)
    }

    fn snapshot(
        &mut self,
        graph: &Arc<PassGraph>,
        label: &str,
        ordinal: usize,
    ) -> io::Result<String> {
        let id = self.module(graph)?;
        row(&mut self.out, ("boundary", &id, label, ordinal))?;
        self.boundaries += 1;
        Ok(id)
    }

    fn edge(&mut self, edge: Edge<'_>) -> io::Result<String> {
        let data = serde_json::to_value(edge)?;
        let id = hash(&serde_json::to_vec(&("fe-pass-transition/1", &data))?);
        row(&mut self.out, ("transition", &id, data))?;
        self.transitions += 1;
        Ok(id)
    }

    fn witness(&mut self, witness: Value) -> io::Result<()> {
        row(&mut self.out, ("witness", witness))?;
        self.witnesses += 1;
        Ok(())
    }
}

fn stream(
    mut out: impl Write,
    stem: &str,
    modules: &[Arc<Snapshots>],
    settings: Value,
) -> io::Result<()> {
    row(
        &mut out,
        (
            "fe-pass-pack/1",
            "sha256",
            "fe-mir/1",
            RECIPE,
            modules.len(),
        ),
    )?;
    let mut pack = Pack {
        out,
        seen: HashSet::new(),
        last: None,
        boundaries: 0,
        transitions: 0,
        witnesses: 0,
    };
    write_chain(&mut pack, stem, modules, settings)?;
    row(
        &mut pack.out,
        (
            "end",
            pack.seen.len(),
            pack.boundaries,
            pack.transitions,
            pack.witnesses,
        ),
    )?;
    pack.out.flush()
}

fn publish(
    path: &Utf8Path,
    write_stream: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Utf8Path::new("."));
    fs::create_dir_all(dir)?;
    let tmp = NamedTempFile::new_in(dir)?;
    let mut child = Command::new("zstd")
        .args(["-q", "-3", "-T1", "--check", "-c"])
        .stdin(Stdio::piped())
        .stdout(tmp.as_file().try_clone()?)
        .spawn()
        .map_err(|err| io::Error::new(err.kind(), format!("cannot launch zstd: {err}")))?;
    // Closing stdin even on serializer failure lets the child exit before wait.
    let result = {
        let mut buf = BufWriter::new(child.stdin.take().expect("piped zstd input"));
        write_stream(&mut buf).and_then(|()| buf.flush())
    };
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!("zstd failed: {status}")));
    }
    result?;
    tmp.persist(path).map_err(|err| err.error)?;
    Ok(())
}

pub(crate) fn write_pack(
    path: &Utf8Path,
    stem: &str,
    modules: &[Arc<Snapshots>],
    settings: Value,
) -> io::Result<()> {
    publish(path, |out| stream(out, stem, modules, settings))
}
