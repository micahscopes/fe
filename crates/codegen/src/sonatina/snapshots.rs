//! Demand-driven views of a runtime package. Keep artifact names, admission
//! keys and filesystem effects outside Salsa.
use super::riffcat::PassGraph;
use super::{
    DriverDataBase, LowerError, ModuleWriter, Optimization, RuntimePackage,
    debug_ensure_module_sonatina_ir_valid, evm_compile, format_object_compile_errors, riffcat,
    snapshot_source,
};
use serde_json::{Value, json};
use sonatina_codegen::{
    object::lowering::{BlockLowering, StackSlot},
    optim::PassObserver,
};
use sonatina_ir::{Immediate, Module};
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
    pub mir: Option<Arc<Vec<u8>>>,
    pub ir: Option<String>,
    pub post: Value,
    pub pipeline: Option<PipelineSnapshot>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PipelineSnapshot {
    pub pre: Arc<PassGraph>,
    pub passes: Vec<PassSnapshot>,
    pub fork: String,
    pub layouts: Vec<Value>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PassSnapshot {
    pub name: &'static str,
    pub changed: bool,
    pub post: Arc<PassGraph>,
}

// Each pre-state must equal the previous post-state. Keep just one copy
// at shared boundaries, including no-op rounds with distinct pass indices.
#[derive(Default)]
struct Observer {
    first: Option<Arc<PassGraph>>,
    passes: Vec<PassSnapshot>,
    pending: Option<&'static str>,
    error: Option<LowerError>,
}

impl Observer {
    fn last(&self) -> Option<&Arc<PassGraph>> {
        self.passes.last().map(|p| &p.post).or(self.first.as_ref())
    }

    fn begin(
        &mut self,
        index: usize,
        name: &'static str,
        graph: PassGraph,
    ) -> Result<(), LowerError> {
        if index != self.passes.len() || self.pending.is_some() {
            return Err(LowerError::Internal(format!(
                "out-of-order pass {index}: {name}"
            )));
        }
        if let Some(last) = self.last() {
            if **last != graph {
                return Err(LowerError::Unsupported(format!(
                    "IR changed between passes before {index}: {name}"
                )));
            }
        } else {
            self.first = Some(Arc::new(graph));
        }
        self.pending = Some(name);
        Ok(())
    }

    fn end(
        &mut self,
        index: usize,
        name: &'static str,
        graph: PassGraph,
        changed: bool,
    ) -> Result<(), LowerError> {
        if index != self.passes.len() || self.pending.take() != Some(name) {
            return Err(LowerError::Internal(format!(
                "unpaired pass {index}: {name}"
            )));
        }
        let post = match self.last() {
            Some(last) if **last == graph => Arc::clone(last),
            _ => Arc::new(graph),
        };
        self.passes.push(PassSnapshot {
            name,
            changed,
            post,
        });
        Ok(())
    }

    fn finish(self, post: &PassGraph, fork: String) -> Result<PipelineSnapshot, LowerError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if self.pending.is_some() || self.last().is_some_and(|last| **last != *post) {
            return Err(LowerError::Unsupported(
                "unverified terminal pass boundary".into(),
            ));
        }
        Ok(PipelineSnapshot {
            pre: self.first.unwrap_or_else(|| Arc::new(post.clone())),
            passes: self.passes,
            fork,
            layouts: Vec::new(),
        })
    }
}

impl PassObserver for Observer {
    fn pre_pass(&mut self, index: usize, name: &'static str, module: &Module) {
        if self.error.is_none() {
            self.error = riffcat::graph(module)
                .and_then(|g| self.begin(index, name, g))
                .err();
        }
    }
    fn post_pass(&mut self, index: usize, name: &'static str, module: &Module, changed: bool) {
        if self.error.is_none() {
            self.error = riffcat::graph(module)
                .and_then(|g| self.end(index, name, g, changed))
                .err();
        }
    }
    fn on_retry(&mut self) {
        // A failed size retry can silently restore an earlier artifact.
        // The consuming compile call gives us no final module to compare.
        self.first = None;
        self.passes.clear();
        self.pending = None;
        self.error.get_or_insert_with(|| {
            LowerError::Unsupported(
                "cannot identify the committed Riffcat pass chain after a size retry".into(),
            )
        });
    }
}

fn stack_slot(slot: &StackSlot) -> Value {
    match slot {
        StackSlot::Value(id) => json!({"kind":"value","id":id.0}),
        StackSlot::Imm(imm) => {
            // Decimal strings preserve the full width of 256-bit immediates.
            let ty = match imm {
                Immediate::I1(_) => "i1",
                Immediate::I8(_) => "i8",
                Immediate::I16(_) => "i16",
                Immediate::I32(_) => "i32",
                Immediate::I64(_) => "i64",
                Immediate::I128(_) => "i128",
                Immediate::I256(_) => "i256",
                Immediate::EnumTag { enum_ty, .. } => {
                    return json!({
                        "kind":"imm", "type":"enum_tag", "enum":enum_ty.as_u32(), "value":imm.to_string()
                    });
                }
            };
            json!({"kind":"imm","type":ty,"value":imm.to_string()})
        }
        StackSlot::FuncReturn => json!({"kind":"func_return"}),
        StackSlot::CallReturn => json!({"kind":"call_return"}),
    }
}

fn recorded_block(block: &BlockLowering, code_size: u32) -> Result<Option<Value>, LowerError> {
    if !block.entry_stack_recorded {
        return Ok(None);
    }
    let valid_range = match (block.offset, block.byte_len) {
        (None, None) => true,
        (Some(start), Some(len)) => start.checked_add(len).is_some_and(|end| end <= code_size),
        _ => false,
    };
    if !valid_range {
        return Err(LowerError::Internal(format!(
            "invalid lowering range for block {}",
            block.block.0
        )));
    }
    Ok(Some(json!({
        "block":block.block.0, "sources":block.sources.iter().map(|b| b.0).collect::<Vec<_>>(),
        "alias":block.alias.map(|b| b.0), "offset":block.offset,"byte_len":block.byte_len,
        "entry_stack_recorded":true, "entry_stack":block.entry_stack.iter().map(stack_slot).collect::<Vec<_>>()
    })))
}

#[cfg(test)]
thread_local! {
    pub(super) static EXECUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FRONTENDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[salsa::tracked(returns(clone))]
fn frontend<'db>(
    db: &'db dyn SnapshotDb,
    package: RuntimePackage<'db>,
) -> Result<Arc<Vec<u8>>, LowerError> {
    #[cfg(test)]
    FRONTENDS.set(FRONTENDS.get() + 1);
    super::mir_snapshot::snapshot(db.driver(), package).map(Arc::new)
}

#[salsa::tracked(returns(clone))]
fn query<'db>(
    db: &'db dyn SnapshotDb,
    package: RuntimePackage<'db>,
    options: SnapshotOptions,
) -> Result<Arc<Snapshots>, LowerError> {
    #[cfg(test)]
    EXECUTIONS.set(EXECUTIONS.get() + 1);
    let mir = options.passes.then(|| frontend(db, package)).transpose()?;
    capture(db.driver(), package, options, mir).map(Arc::new)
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
    mir: Option<Arc<Vec<u8>>>,
) -> Result<Snapshots, LowerError> {
    let module = snapshot_source(db, &package)?;
    let mut observer = options.passes.then(Observer::default);
    let mut compiler =
        evm_compile(module, options.optimization, false).with_lowering_record(options.passes);
    let optimized = match observer.as_mut() {
        Some(observer) => compiler.optimize_with_observer(observer),
        None => compiler.optimize(),
    };
    debug_ensure_module_sonatina_ir_valid(optimized)?;
    let ir = options
        .ir
        .then(|| ModuleWriter::new(optimized).dump_string());
    let post = riffcat::graph(optimized)?;
    let pipeline = if let Some(mut observer) = observer {
        let fork = optimized.ctx.triple.operating_system.to_string();
        let artifacts = compiler
            .compile_with_observer(&mut observer)
            .map_err(|errors| LowerError::Internal(format_object_compile_errors(&errors)))?;
        let mut pipeline = observer.finish(&post, fork)?;
        let layouts = &mut pipeline.layouts;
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
                        let blocks = f.blocks.iter()
                            .filter_map(|b| recorded_block(b, layout.code_size).transpose())
                            .collect::<Result<Vec<_>, _>>()?;
                        Ok(json!({
                            "name":f.name,"offset":f.offset,"spill_count":f.spills.len(),"blocks":blocks
                        }))
                    })
                    .collect::<Result<_,LowerError>>()?;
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
        Some(pipeline)
    } else {
        None
    };
    Ok(Snapshots {
        mir,
        ir,
        post: post.to_json(),
        pipeline,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OptLevel, RiffcatMode, emit_sonatina_artifacts};
    use common::{InputDb, file::File};
    use url::Url;

    #[test]
    fn riffcat_observes_repeated_passes_and_preserves_no_ops() {
        use sonatina_codegen::optim::{Pass, Pipeline, Step};
        let mut module = Module::new(&super::super::create_evm_isa());
        let mut pipeline = Pipeline::new();
        let mut observer = Observer::default();
        pipeline.run_with_observer(&mut module, &mut observer);
        let post = riffcat::graph(&module).unwrap();
        let empty = observer.finish(&post, "osaka".into()).unwrap();
        assert_eq!(*empty.pre, post);
        assert!(empty.passes.is_empty());

        let rounds = [Pass::CfgCleanup, Pass::Adce, Pass::CfgCleanup];
        pipeline.add_step(Step::FuncPasses(rounds.to_vec()));
        let mut observer = Observer::default();
        pipeline.run_with_observer(&mut module, &mut observer);
        let chain = observer.finish(&post, "osaka".into()).unwrap();
        assert_eq!(chain.passes.len(), rounds.len());
        for (pass, expected) in chain.passes.iter().zip(rounds) {
            assert_eq!(pass.name, expected.as_str());
            assert!(Arc::ptr_eq(&chain.pre, &pass.post));
            assert!(!pass.changed);
        }
    }

    #[test]
    fn riffcat_rejects_unpaired_disconnected_and_retried_chains() {
        let mut module = Module::new(&super::super::create_evm_isa());
        let before = riffcat::graph(&module).unwrap();
        module.ctx = module.ctx.with_evm_fixed_memory_limit(4096);
        let after = riffcat::graph(&module).unwrap();
        let mut observer = Observer::default();
        assert!(observer.begin(1, "a", before.clone()).is_err());
        observer.begin(0, "a", before.clone()).unwrap();
        assert!(observer.end(0, "b", after.clone(), true).is_err());
        let chain = || {
            let mut observer = Observer::default();
            observer.begin(0, "a", before.clone()).unwrap();
            observer.end(0, "a", after.clone(), true).unwrap();
            observer
        };
        assert!(chain().begin(1, "b", before.clone()).is_err());
        assert!(chain().finish(&before, "osaka".into()).is_err());
        let mut retried = chain();
        retried.on_retry();
        assert!(retried.first.is_none() && retried.passes.is_empty());
        // Even matching the original post-state cannot identify a rolled-back attempt.
        assert!(retried.finish(&after, "osaka".into()).is_err());
    }

    #[test]
    fn riffcat_recorded_stacks_and_post_fixup_ranges() {
        use sonatina_ir::{BlockId, ValueId};
        let mut block = BlockLowering {
            block: BlockId(2),
            sources: vec![BlockId(1)],
            offset: None,
            byte_len: None,
            alias: Some(BlockId(3)),
            entry_stack_recorded: false,
            entry_stack: vec![],
        };
        assert_eq!(recorded_block(&block, 8).unwrap(), None);
        block.entry_stack_recorded = true;
        let omitted = recorded_block(&block, 8).unwrap().unwrap();
        assert_eq!(omitted["entry_stack"], json!([]));
        assert!(omitted["byte_len"].is_null());
        block.offset = Some(8);
        assert!(recorded_block(&block, 8).is_err());
        block.byte_len = Some(0);
        assert_eq!(recorded_block(&block, 8).unwrap().unwrap()["byte_len"], 0);
        block.byte_len = Some(2);
        assert!(recorded_block(&block, 8).is_err());
        block.offset = Some(u32::MAX);
        assert!(recorded_block(&block, u32::MAX).is_err());
        block.offset = Some(6);
        block.entry_stack = vec![
            StackSlot::Value(ValueId(4)),
            StackSlot::Imm(Immediate::I8(-1)),
            StackSlot::FuncReturn,
            StackSlot::CallReturn,
        ];
        let row = recorded_block(&block, 8).unwrap().unwrap();
        assert_eq!(row["alias"], 3);
        assert_eq!(row["sources"], json!([1]));
        assert_eq!(
            row["entry_stack"],
            json!([
                {"kind":"value","id":4}, {"kind":"imm","type":"i8","value":"-1"},
                {"kind":"func_return"},{"kind":"call_return"}
            ])
        );
    }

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
        FRONTENDS.set(0);
        assert!(export(&db, a, None).is_empty());
        assert!(export(&db, a, None).is_empty());
        assert_eq!(EXECUTIONS.get(), 0);
        assert!(
            export(&db, a, Some(RiffcatMode::Optimized))[0]
                .mir
                .is_none()
        );
        assert_eq!(FRONTENDS.get(), 0);
        EXECUTIONS.set(0);
        let first = export(&db, a, Some(RiffcatMode::Passes));
        let second = export(&db, b, Some(RiffcatMode::Passes));
        assert!(Arc::ptr_eq(
            &first[0],
            &export(&db, a, Some(RiffcatMode::Passes))[0]
        ));
        assert_eq!(EXECUTIONS.get(), 2);
        let top = db.top_mod(a);
        let other = emit_sonatina_artifacts(
            &db,
            top.ingot(&db),
            Some(top),
            OptLevel::O0,
            None,
            false,
            Some(RiffcatMode::Passes),
        )
        .unwrap();
        assert!(Arc::ptr_eq(
            first[0].mir.as_ref().unwrap(),
            other.snapshots[0].mir.as_ref().unwrap()
        ));
        assert_eq!(FRONTENDS.get(), 2);
        let a = db.workspace().update(&mut db, url, input("A", 3));
        assert!(Arc::ptr_eq(
            &second[0],
            &export(&db, b, Some(RiffcatMode::Passes))[0]
        ));
        assert_ne!(
            first[0].post,
            export(&db, a, Some(RiffcatMode::Passes))[0].post
        );
        assert_ne!(
            first[0].mir,
            export(&db, a, Some(RiffcatMode::Passes))[0].mir
        );
        assert_eq!(EXECUTIONS.get(), 4);
        assert_eq!(FRONTENDS.get(), 3);
    }
}
