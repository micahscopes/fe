//! Demand-driven views of a runtime package. Keep artifact names, admission
//! keys and filesystem effects outside Salsa.
use super::{
    DriverDataBase, LowerError, ModuleWriter, Optimization, RuntimePackage,
    debug_ensure_module_sonatina_ir_valid, evm_compile, format_object_compile_errors, riffcat,
    snapshot_source,
};
use serde_json::{Value, json};
use std::sync::Arc;

#[salsa::db]
trait SnapshotDb: salsa::Database {
    fn driver(&self) -> &DriverDataBase;
}

#[salsa::db]
impl SnapshotDb for DriverDataBase {
    fn driver(&self) -> &DriverDataBase {
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SnapshotOptions {
    pub optimization: Optimization,
    pub ir: bool,
    pub passes: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Snapshots {
    pub ir: Option<String>,
    pub post: Value,
    pub pipeline: Option<PipelineSnapshot>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PipelineSnapshot {
    pub pre: Value,
    pub fork: String,
    pub layouts: Vec<Value>,
}

#[cfg(test)]
thread_local! {
    pub(super) static EXECUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[salsa::tracked(returns(clone))]
fn query<'db>(
    db: &'db dyn SnapshotDb,
    package: RuntimePackage<'db>,
    options: SnapshotOptions,
) -> Result<Arc<Snapshots>, LowerError> {
    #[cfg(test)]
    EXECUTIONS.set(EXECUTIONS.get() + 1);
    capture(db.driver(), package, options).map(Arc::new)
}

pub(super) fn get<'db>(
    db: &'db DriverDataBase,
    package: RuntimePackage<'db>,
    options: SnapshotOptions,
) -> Result<Arc<Snapshots>, LowerError> {
    query(db, package, options)
}

fn capture(
    db: &DriverDataBase,
    package: RuntimePackage<'_>,
    options: SnapshotOptions,
) -> Result<Snapshots, LowerError> {
    let module = snapshot_source(db, &package)?;
    let pre = options
        .passes
        .then(|| riffcat::graph(&module))
        .transpose()?;
    let mut compiler =
        evm_compile(module, options.optimization, false).with_lowering_record(options.passes);
    let optimized = compiler.optimize();
    debug_ensure_module_sonatina_ir_valid(optimized)?;
    let ir = options
        .ir
        .then(|| ModuleWriter::new(optimized).dump_string());
    let post = riffcat::graph(optimized)?;
    let pipeline = if let Some(pre) = pre {
        let fork = optimized.ctx.triple.operating_system.to_string();
        let mut attempts = 0;
        let artifacts = compiler
            .compile_with_post_opt(|_| attempts += 1)
            .map_err(|errors| LowerError::Internal(format_object_compile_errors(&errors)))?;
        // A size-budget retry can select a different module from the one
        // returned by optimize(). Never attribute that layout to this edge.
        if attempts != 1 && riffcat::graph(compiler.module())? != post {
            return Err(LowerError::Unsupported(
                "Riffcat layout belongs to a different optimization attempt".into(),
            ));
        }
        let mut layouts = Vec::new();
        for artifact in artifacts {
            let object = artifact.object.0.as_str();
            for (name, section) in artifact.sections {
                let Some(layout) = section.lowering else {
                    continue;
                };
                let size = section.bytes.len();
                if u64::from(layout.code_size) + u64::from(layout.trailer_bytes) > size as u64
                    || layout
                        .funcs
                        .iter()
                        .any(|f| f.offset.is_some_and(|o| o >= layout.code_size))
                {
                    return Err(LowerError::Internal(format!(
                        "inconsistent lowering bounds for {object}.{}",
                        name.0
                    )));
                }
                let functions: Vec<_> = layout
                    .funcs
                    .iter()
                    .map(|f| {
                        json!({
                            "name":f.name,"offset":f.offset,"spill_count":f.spills.len()
                        })
                    })
                    .collect();
                layouts.push(json!({"kind":"backend_layout","object":object,"section":name.0.as_str(),
                    "section_bytes":size,"code_size":layout.code_size,"trailer_bytes":layout.trailer_bytes,
                    "arena_base":layout.arena_base,"dyn_base":layout.dyn_base,
                    "entry_free_ptr":layout.entry_free_ptr,"fixed_slot_spills":layout.fixed_slot_spills,
                    "functions":functions}));
            }
        }
        layouts.sort_by(|a, b| {
            (a["object"].as_str(), a["section"].as_str())
                .cmp(&(b["object"].as_str(), b["section"].as_str()))
        });
        Some(PipelineSnapshot { pre, fork, layouts })
    } else {
        None
    };
    Ok(Snapshots { ir, post, pipeline })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OptLevel, RiffcatMode, emit_sonatina_artifacts};
    use common::{InputDb, file::File};
    use url::Url;

    #[test]
    fn riffcat_is_lazy_and_reuses_the_unedited_package() {
        fn export(
            db: &DriverDataBase,
            file: File,
            mode: Option<RiffcatMode>,
        ) -> Vec<Arc<Snapshots>> {
            let top = db.top_mod(file);
            emit_sonatina_artifacts(db, top.ingot(db), Some(top), OptLevel::O1, None, true, mode)
                .unwrap()
                .snapshots
        }
        fn input(name: &str, n: u32) -> String {
            format!(
                "msg M {{\n #[selector = 1]\n Get -> u256,\n}}\npub contract {name} {{\n recv M {{ Get -> u256 {{ {n} }} }}\n}}\n"
            )
        }
        let mut db = DriverDataBase::default();
        let url = Url::from_file_path(std::env::temp_dir().join("riffcat_a.fe")).unwrap();
        let a = db
            .workspace()
            .touch(&mut db, url.clone(), Some(input("A", 1)));
        let b = db.workspace().touch(
            &mut db,
            url.join("riffcat_b.fe").unwrap(),
            Some(input("B", 2)),
        );
        EXECUTIONS.set(0);
        assert!(export(&db, a, None).is_empty());
        assert!(export(&db, a, None).is_empty());
        assert_eq!(EXECUTIONS.get(), 0);
        let first = export(&db, a, Some(RiffcatMode::Passes));
        let second = export(&db, b, Some(RiffcatMode::Passes));
        assert!(Arc::ptr_eq(
            &first[0],
            &export(&db, a, Some(RiffcatMode::Passes))[0]
        ));
        assert_eq!(EXECUTIONS.get(), 2);
        let a = db.workspace().update(&mut db, url, input("A", 3));
        assert!(Arc::ptr_eq(
            &second[0],
            &export(&db, b, Some(RiffcatMode::Passes))[0]
        ));
        assert_ne!(
            first[0].post,
            export(&db, a, Some(RiffcatMode::Passes))[0].post
        );
        assert_eq!(EXECUTIONS.get(), 3);
    }
}
