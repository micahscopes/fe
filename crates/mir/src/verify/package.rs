use hir::{
    analysis::semantic::{
        FieldIndex, contract_entry_check_key, contract_install_key, dispatch_methods,
    },
    hir_def::{Contract, scope_graph::ScopeId},
};
use rustc_hash::FxHashSet;

use crate::runtime::{
    RuntimeBuiltin,
    lower::type_info::memory_int_const,
    package::shared_entry_check,
    synthetic::{present_variant, uint_scalar},
};
use crate::{
    db::MirDb,
    instance::{RuntimeInstance, runtime::runtime_body_with_lane_holds},
    runtime::{
        ConstScalar, DispatchArm, DispatchDefault, RBlock, RBlockId, RExpr, RStmt, RTerminator,
        ResolvedCodeRegion, RuntimeCodeRegion, RuntimeFunctionOwner, RuntimeInputPlan,
        RuntimeLinkage, RuntimeObject, RuntimePackage, RuntimeProgramView, RuntimeSyntheticSpec,
        code_region::{code_region_runtime_entry, code_region_section_name, code_region_symbol},
    },
    verify::{VerifyError, storage_layout::verify_contract_storage_seam, verify_runtime_body},
};

struct PackageView<'db> {
    db: &'db dyn MirDb,
    package: RuntimePackage<'db>,
}

impl<'db> RuntimeProgramView<'db> for PackageView<'db> {
    fn interface_signature(
        &self,
        id: crate::instance::RuntimeInstance<'db>,
    ) -> crate::runtime::RuntimeInterfaceSignature<'db> {
        id.interface_signature(self.db).clone()
    }

    fn exit_behavior(
        &self,
        id: crate::instance::RuntimeInstance<'db>,
    ) -> crate::runtime::RuntimeExitBehavior {
        id.exit_behavior(self.db)
    }

    fn body(&self, id: crate::instance::RuntimeInstance<'db>) -> crate::runtime::RuntimeBody<'db> {
        id.body(self.db).clone()
    }

    fn layout(&self, id: crate::runtime::LayoutId<'db>) -> crate::runtime::Layout<'db> {
        id.data(self.db)
    }

    fn const_region(
        &self,
        id: crate::runtime::ConstRegionId<'db>,
    ) -> crate::runtime::ConstRegion<'db> {
        id.data(self.db)
    }

    fn code_region(&self, id: RuntimeCodeRegion<'db>) -> Option<ResolvedCodeRegion<'db>> {
        self.package
            .code_regions(self.db)
            .iter()
            .find(|region| region.region(self.db) == id)
            .copied()
    }
}

pub fn verify_runtime_package<'db>(
    db: &'db dyn MirDb,
    package: RuntimePackage<'db>,
) -> Result<(), VerifyError<'db>> {
    let view = PackageView { db, package };
    let functions = package.functions(db);
    let function_instances = functions
        .iter()
        .map(|function| function.instance(db))
        .collect::<FxHashSet<_>>();
    let objects = package.objects(db);
    let object_set = objects.iter().copied().collect::<FxHashSet<_>>();
    let mut seen_object_names = FxHashSet::default();
    for &object in objects {
        if !seen_object_names.insert(object.name(db).clone()) {
            return Err(VerifyError::DuplicateObjectName(object.name(db).clone()));
        }
    }

    let mut seen_symbols = FxHashSet::default();
    for function in functions {
        if !seen_symbols.insert(function.symbol(db).clone()) {
            return Err(VerifyError::DuplicateRuntimeSymbol(
                function.symbol(db).clone(),
            ));
        }
        let owner = function.owner(db);
        verify_contract_storage_seam(db, owner)?;
        if function.linkage(db) == RuntimeLinkage::External {
            continue;
        }
        let body = function.instance(db).body(db);
        verify_runtime_body(db, &view, body)?;
        verify_code_region_refs(&view, body)?;
        verify_synthetic_function(db, owner.clone(), body)?;
    }
    for region in package.code_regions(db) {
        if !seen_symbols.insert(region.symbol(db).clone()) {
            return Err(VerifyError::DuplicateRuntimeSymbol(
                region.symbol(db).clone(),
            ));
        }
        verify_resolved_code_region(db, region, &function_instances, objects)?;
    }
    for &object in objects.iter() {
        verify_object(db, object, &function_instances, objects)?;
    }
    for &object in package.root_objects(db) {
        if !object_set.contains(&object) {
            return Err(VerifyError::InvalidPackageObject(object));
        }
    }
    if let Some(primary) = package.primary_object(db)
        && !package.root_objects(db).contains(&primary)
    {
        return Err(VerifyError::InvalidPackageObject(primary));
    }
    Ok(())
}

fn verify_code_region_refs<'db>(
    view: &PackageView<'db>,
    body: &crate::runtime::RuntimeBody<'db>,
) -> Result<(), VerifyError<'db>> {
    for block in &body.blocks {
        for stmt in &block.stmts {
            let RStmt::Assign { expr, .. } = stmt else {
                continue;
            };
            match expr {
                RExpr::Builtin(RuntimeBuiltin::CurrentCodeRegionLen) => {}
                RExpr::Builtin(
                    RuntimeBuiltin::CodeRegionOffset { region }
                    | RuntimeBuiltin::CodeRegionLen { region },
                ) if view.code_region(*region).is_none() => {
                    return Err(VerifyError::InvalidCodeRegion(*region));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn verify_synthetic_function<'db>(
    db: &'db dyn MirDb,
    owner: RuntimeFunctionOwner<'db>,
    body: &crate::runtime::RuntimeBody<'db>,
) -> Result<(), VerifyError<'db>> {
    match owner {
        RuntimeFunctionOwner::Semantic(_) => Ok(()),
        RuntimeFunctionOwner::Synthetic(spec) => match spec {
            RuntimeSyntheticSpec::ContractRuntimeRoot {
                contract,
                dispatch,
                default,
            } => {
                let shared = shared_entry_check(db, contract);
                if !valid_entry_check(db, body, contract, shared) {
                    return Err(VerifyError::InvalidReturnClass);
                }
                verify_dispatch_root(
                    db,
                    contract.scope(),
                    body,
                    shared.is_some(),
                    &dispatch,
                    default,
                )
            }
            RuntimeSyntheticSpec::TestSuiteRoot { top_mod, dispatch } => verify_dispatch_root(
                db,
                top_mod.scope(),
                body,
                false,
                &dispatch,
                DispatchDefault::Abort,
            ),
            RuntimeSyntheticSpec::ContractInitRoot {
                contract,
                init_abi,
                runtime_region,
            } => {
                let [block] = body.blocks.as_slice() else {
                    return Err(VerifyError::InvalidReturnClass);
                };
                let [
                    RStmt::Assign {
                        dst: data,
                        expr: RExpr::Call { callee, args },
                    },
                    start,
                    length,
                    suffix @ ..,
                ] = block.stmts.as_slice()
                else {
                    return Err(VerifyError::InvalidReturnClass);
                };
                if *callee != init_abi || !args.is_empty() {
                    return Err(VerifyError::InvalidReturnClass);
                }
                let RTerminator::TerminalCall { callee, args } = &block.terminator else {
                    return Err(VerifyError::InvalidReturnClass);
                };
                let [offset, len, tail @ ..] = args.as_ref() else {
                    return Err(VerifyError::InvalidReturnClass);
                };
                // All three lengths and offsets can have the same machine
                // type. Check their sources and order, including the region.
                let expected = contract_install_key(db, contract)
                    .map_err(|_| VerifyError::InvalidReturnClass)?;
                let region = runtime_region;
                let binding = |dst, op| RStmt::Assign {
                    dst,
                    expr: RExpr::Builtin(op),
                };
                if callee.key(db).semantic(db).map(|f| f.key(db)) != Some(expected)
                    || *start != binding(*offset, RuntimeBuiltin::CodeRegionOffset { region })
                    || *length != binding(*len, RuntimeBuiltin::CodeRegionLen { region })
                {
                    return Err(VerifyError::InvalidReturnClass);
                }
                match (contract.code_address_space_byte_len(db), suffix, tail) {
                    (0, [], []) => Ok(()),
                    (
                        n,
                        [
                            RStmt::Assign {
                                dst,
                                expr: RExpr::ConstScalar(size),
                            },
                        ],
                        [buf, len],
                    ) if n > 0 && data == buf && dst == len && *size == memory_int_const(db, n) => {
                        Ok(())
                    }
                    _ => Err(VerifyError::InvalidReturnClass),
                }
            }
            RuntimeSyntheticSpec::ContractRecvAbi { plan } => {
                // The payment guard precedes every decoder. Inlining a borrowed
                // field projection can introduce branches before and after the
                // handler. Check every reachable exit, comparing calls by
                // semantic instance since their carriers may be specialized.
                let semantic = |callee: RuntimeInstance<'db>| callee.key(db).semantic(db);
                let handler_calls = |block: &RBlock<'db>| {
                    block
                        .stmts
                        .iter()
                        .filter(|stmt| {
                            matches!(stmt, RStmt::Assign { expr: RExpr::Call { callee, .. }, .. }
                                if semantic(*callee) == semantic(plan.user_recv))
                        })
                        .count()
                };
                let expected = match shared_entry_check(db, plan.contract) {
                    Some(flag) if flag == plan.payable => None,
                    Some(_) => return Err(VerifyError::InvalidRecvAbiWrapper),
                    None => Some(plan.payable),
                };
                if !valid_entry_check(db, body, plan.contract, expected) {
                    return Err(VerifyError::InvalidRecvAbiWrapper);
                }
                let start = RBlockId::from_u32(0);
                // A projection may reject its input through a diverging call
                // (e.g. Sol::decode_error). Only accept terminal callees
                // actually present in an inlined decoder, never an arbitrary
                // replacement for the planned return helper.
                let mut decoder_exits = FxHashSet::default();
                let mut expects_return = true;
                if let RuntimeInputPlan::DecodeHostPayload { fields, .. } = &plan.input {
                    for field in fields {
                        if !semantic(field.decode).is_some_and(|f| f.is_projection(db)) {
                            continue;
                        }
                        let decoder = runtime_body_with_lane_holds(db, field.decode)
                            .as_ref()
                            .map_err(|_| VerifyError::InvalidRecvAbiWrapper)?;
                        // Inlining prunes unreachable blocks. A projection that
                        // never yields or always diverges on resume has no
                        // reachable Return to continue to the ABI exit.
                        expects_return &= decoder
                            .blocks
                            .iter()
                            .any(|block| matches!(block.terminator, RTerminator::Return(_)));
                        for block in &decoder.blocks {
                            if let RTerminator::TerminalCall { callee, .. } = block.terminator
                                && let Some(exit) = semantic(callee)
                            {
                                decoder_exits.insert(exit);
                            }
                        }
                    }
                }
                let mut work = vec![(start, false)];
                let mut seen = FxHashSet::default();
                let mut returned = false;
                while let Some((id, called)) = work.pop() {
                    if !seen.insert((id, called)) {
                        continue;
                    }
                    let block = body.block(id).ok_or(VerifyError::MissingRuntimeBlock(id))?;
                    let called = match (called, handler_calls(block)) {
                        (called, 0) => called,
                        (false, 1) => true,
                        _ => return Err(VerifyError::InvalidRecvAbiWrapper),
                    };
                    let successors = block.terminator.successors();
                    if !successors.is_empty() {
                        if !plan.input.projects_fields() {
                            return Err(VerifyError::InvalidRecvAbiWrapper);
                        }
                        work.extend(successors.into_iter().map(|&next| (next, called)));
                        continue;
                    }
                    let returns = match &block.terminator {
                        RTerminator::RevertEmpty
                        | RTerminator::Revert { .. }
                        | RTerminator::Trap(_)
                        | RTerminator::Panic { .. } => continue,
                        RTerminator::TerminalCall { callee, .. }
                            if semantic(*callee)
                                .is_some_and(|exit| decoder_exits.contains(&exit)) =>
                        {
                            continue;
                        }
                        RTerminator::TerminalCall { callee, .. } => {
                            semantic(*callee) == semantic(plan.ret.callee)
                        }
                        _ => false,
                    };
                    if !called || !returns {
                        return Err(VerifyError::InvalidRecvAbiWrapper);
                    }
                    returned = true;
                }
                (returned == expects_return)
                    .then_some(())
                    .ok_or(VerifyError::InvalidRecvAbiWrapper)
            }
            RuntimeSyntheticSpec::ContractInitAbi { plan } => {
                valid_entry_check(db, body, plan.contract, Some(plan.payable))
                    .then_some(())
                    .ok_or(VerifyError::InvalidReturnClass)
            }
            RuntimeSyntheticSpec::MainRoot { .. }
            | RuntimeSyntheticSpec::TestRoot { .. }
            | RuntimeSyntheticSpec::ExportRoot { .. }
            | RuntimeSyntheticSpec::ManualContractRoot { .. } => Ok(()),
        },
    }
}

/// The host is zero-sized. Only the declared flag may precede the call to
/// its entry policy. Check the selected semantic method, not its spelling.
fn valid_entry_check<'db>(
    db: &'db dyn MirDb,
    body: &crate::runtime::RuntimeBody<'db>,
    contract: Contract<'db>,
    expected: Option<bool>,
) -> bool {
    let Ok(key) = contract_entry_check_key(db, contract) else {
        return false;
    };
    let checks = |stmt: &RStmt<'db>| {
        matches!(stmt, RStmt::Assign { expr: RExpr::Call { callee, .. }, .. }
            if callee.key(db).semantic(db).is_some_and(|f| f.key(db) == key))
    };
    let count = body
        .blocks
        .iter()
        .flat_map(|block| &block.stmts)
        .filter(|s| checks(s))
        .count();
    let Some(payable) = expected else {
        return count == 0;
    };
    let Some(entry) = body.blocks.first() else {
        return false;
    };
    let [
        RStmt::Assign {
            dst: flag,
            expr: RExpr::ConstScalar(ConstScalar::Bool(value)),
        },
        call @ RStmt::Assign {
            expr: RExpr::Call { args, .. },
            ..
        },
        ..,
    ] = entry.stmts.as_slice()
    else {
        return false;
    };
    count == 1 && checks(call) && *value == payable && args.as_ref() == [*flag]
}

/// Verify that the selected host reads the key, only a present key reaches
/// the switch, and both ways to miss reach the same fallback.
fn verify_dispatch_root<'db>(
    db: &'db dyn MirDb,
    scope: ScopeId<'db>,
    body: &crate::runtime::RuntimeBody<'db>,
    checked_entry: bool,
    dispatch: &[DispatchArm<'db>],
    default: DispatchDefault<'db>,
) -> Result<(), VerifyError<'db>> {
    let invalid = || VerifyError::InvalidReturnClass;
    let methods = dispatch_methods(db, scope).map_err(|_| invalid())?;
    let entry = body.blocks.first().ok_or_else(invalid)?;
    let [
        RStmt::Assign {
            dst: value,
            expr: RExpr::Call { callee, args },
        },
        RStmt::Assign {
            dst: present,
            expr:
                RExpr::EnumIsVariant {
                    value: tested,
                    variant,
                },
        },
    ] = entry
        .stmts
        .get(if checked_entry { 2.. } else { 0.. })
        .ok_or_else(invalid)?
    else {
        return Err(invalid());
    };
    let RTerminator::Branch {
        cond,
        then_bb,
        else_bb,
    } = entry.terminator
    else {
        return Err(invalid());
    };
    if callee.key(db).semantic(db).map(|f| f.key(db)) != Some(methods.selector)
        || !args.is_empty()
        || tested != value
        || cond != *present
        || body
            .local(*value)
            .and_then(|local| present_variant(db, local))
            != Some(*variant)
    {
        return Err(invalid());
    }
    let branch = body
        .block(then_bb)
        .ok_or(VerifyError::MissingRuntimeBlock(then_bb))?;
    let [
        RStmt::EnumAssertVariant {
            value: proved,
            variant: proof,
        },
        RStmt::Assign {
            dst: key,
            expr:
                RExpr::EnumExtract {
                    value: source,
                    variant: extracted,
                    field: FieldIndex(0),
                },
        },
    ] = branch.stmts.as_slice()
    else {
        return Err(invalid());
    };
    let RTerminator::SwitchScalar {
        discr,
        cases,
        default: default_bb,
    } = &branch.terminator
    else {
        return Err(invalid());
    };
    if proved != value
        || proof != variant
        || source != value
        || extracted != variant
        || key != discr
        || else_bb != *default_bb
        || cases.len() != dispatch.len()
    {
        return Err(invalid());
    }
    for ((selector, block), arm) in cases.iter().zip(dispatch.iter()) {
        if *selector != uint_scalar(32, arm.selector.into()) {
            return Err(VerifyError::InvalidReturnClass);
        }
        let Some(target) = body.block(*block) else {
            return Err(VerifyError::MissingRuntimeBlock(*block));
        };
        let RTerminator::TerminalCall { callee, args } = &target.terminator else {
            return Err(VerifyError::InvalidReturnClass);
        };
        if !target.stmts.is_empty() || *callee != arm.wrapper || !args.is_empty() {
            return Err(VerifyError::InvalidReturnClass);
        }
    }

    let Some(default_target) = body.block(*default_bb) else {
        return Err(VerifyError::MissingRuntimeBlock(*default_bb));
    };
    if !default_target.stmts.is_empty() {
        return Err(invalid());
    }
    match (default, &default_target.terminator) {
        (DispatchDefault::Abort, RTerminator::TerminalCall { callee, args })
            if callee.key(db).semantic(db).map(|f| f.key(db)) == Some(methods.abort)
                && args.is_empty() => {}
        (DispatchDefault::Call { wrapper }, RTerminator::TerminalCall { callee, args })
            if *callee == wrapper && args.is_empty() => {}
        _ => return Err(VerifyError::InvalidReturnClass),
    }
    Ok(())
}

fn verify_object<'db>(
    db: &'db dyn MirDb,
    object: RuntimeObject<'db>,
    function_instances: &FxHashSet<crate::instance::RuntimeInstance<'db>>,
    objects: &[RuntimeObject<'db>],
) -> Result<(), VerifyError<'db>> {
    for section in object.sections(db) {
        if !function_instances.contains(&section.entry.instance(db)) {
            return Err(VerifyError::InvalidPackageFunction(
                section.entry.instance(db),
            ));
        }
        for embed in &section.embeds {
            let source_object_name = embed.source.object();
            let source_section = embed.source.section();
            let Some(source_object) = resolve_package_object(db, objects, source_object_name)
            else {
                return Err(VerifyError::UnknownPackageObject(
                    source_object_name.to_string(),
                ));
            };
            if !source_object
                .sections(db)
                .iter()
                .any(|candidate| candidate.name == *source_section)
            {
                return Err(VerifyError::InvalidPackageSection(
                    source_object,
                    source_section.clone(),
                ));
            }
            if matches!(
                &embed.source,
                crate::runtime::RuntimeSectionRef::Local { .. }
            ) && source_object_name == object.name(db)
                && *source_section == section.name
            {
                return Err(VerifyError::InvalidPackageSection(
                    object,
                    section.name.clone(),
                ));
            }
        }
    }
    Ok(())
}

fn verify_resolved_code_region<'db>(
    db: &'db dyn MirDb,
    region: &ResolvedCodeRegion<'db>,
    function_instances: &FxHashSet<crate::instance::RuntimeInstance<'db>>,
    objects: &[RuntimeObject<'db>],
) -> Result<(), VerifyError<'db>> {
    if !function_instances.contains(&region.root(db).instance(db)) {
        return Err(VerifyError::InvalidPackageFunction(
            region.root(db).instance(db),
        ));
    }
    let source = region.source(db);
    let Some(object) = resolve_package_object(db, objects, source.object()) else {
        return Err(VerifyError::UnknownPackageObject(
            source.object().to_string(),
        ));
    };
    if !object
        .sections(db)
        .iter()
        .any(|candidate| candidate.name == *source.section())
    {
        return Err(VerifyError::InvalidPackageSection(
            object,
            source.section().clone(),
        ));
    }
    if matches!(
        region.region(db).key(db),
        crate::runtime::RuntimeCodeRegionKey::ManualContractRoot { .. }
    ) {
        let expected_entry = code_region_runtime_entry(db, region.region(db))
            .ok_or_else(|| VerifyError::InvalidCodeRegion(region.region(db)))?;
        if region.root(db).instance(db) != expected_entry {
            return Err(VerifyError::InvalidCodeRegion(region.region(db)));
        }
        let expected_symbol = code_region_symbol(db, region.region(db), source.object());
        if *region.symbol(db) != expected_symbol {
            return Err(VerifyError::InvalidCodeRegion(region.region(db)));
        }
        let expected_section = code_region_section_name(db, region.region(db))
            .ok_or_else(|| VerifyError::InvalidCodeRegion(region.region(db)))?;
        if *source.section() != expected_section {
            return Err(VerifyError::InvalidCodeRegion(region.region(db)));
        }
    }
    Ok(())
}

fn resolve_package_object<'db>(
    db: &'db dyn MirDb,
    objects: &[RuntimeObject<'db>],
    name: &str,
) -> Option<RuntimeObject<'db>> {
    objects
        .iter()
        .find(|candidate| candidate.name(db) == name)
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{
        ContractRecvAbiPlan, RLocalId, RuntimeBody, synthetic::lower_synthetic_runtime_body,
    };
    use common::InputDb;
    use driver::DriverDataBase;
    use url::Url;

    const SOURCE_URL: &str = "file:///recv_wrapper_verifier.fe";

    fn recv_test_db() -> DriverDataBase {
        let mut db = DriverDataBase::default();
        db.workspace().touch(
            &mut db,
            Url::parse(SOURCE_URL).unwrap(),
            Some(
                r#"
use std::abi::{Bytes, Sol, sol}
use std::evm::CallData
use core::abi::{Abi, ByteSource, DecodeView}

#[abi]
pub struct Flag { pub flag: bool }

#[view]
pub struct Checked {}

impl DecodeView<Sol, CallData> for Flag {
    type View = Checked

    fn decode_view_from_prechecked_head(_ input: CallData, _ pos: u256, _ input_len: u256) -> ref Checked {
        if input.word_at(pos) > 1 { Sol::decode_error() }
        let checked = Checked {}
        ref checked
    }
}

msg M {
    #[selector = sol("read((bool),bytes)")]
    Read { flag: Flag, data: Bytes } -> String<8>,
    #[selector = sol("send(bytes)")]
    Send { data: Bytes },
    #[selector = sol("wide()")]
    Wide -> String<8>,
    #[selector = sol("narrow()")]
    Narrow -> String<4>,
    #[selector = sol("paid()")]
    Paid -> String<8>,
    #[selector = sol("ping()")]
    Ping,
    #[selector = sol("tip()")]
    Tip,
}
pub contract C {
    recv M {
        Read { ref flag, ref data } -> String<8> {
            assert!(data.is_empty())
            "COOL"
        }
        #[payable]
        Send { ref data } { assert!(data.is_empty()) }
        Wide -> String<8> { "COOL" }
        Narrow -> String<4> { "COOL" }
        #[payable]
        Paid -> String<8> { "COOL" }
        Ping {}
        #[payable]
        Tip {}
    }
}
"#
                .to_string(),
            ),
        );
        db
    }

    type RecvWrapper<'db> = (
        RuntimeFunctionOwner<'db>,
        ContractRecvAbiPlan<'db>,
        RuntimeBody<'db>,
    );

    fn recv_wrappers(db: &DriverDataBase) -> (RuntimePackage<'_>, Vec<RecvWrapper<'_>>) {
        let file = db
            .workspace()
            .get(db, &Url::parse(SOURCE_URL).unwrap())
            .unwrap();
        let package = crate::build_runtime_package(db, db.top_mod(file)).unwrap();
        let wrappers =
            package
                .functions(db)
                .iter()
                .filter_map(|function| {
                    let owner = function.owner(db);
                    let RuntimeFunctionOwner::Synthetic(RuntimeSyntheticSpec::ContractRecvAbi {
                        plan,
                    }) = &owner
                    else {
                        return None;
                    };
                    let plan = (**plan).clone();
                    Some((owner.clone(), plan, function.instance(db).body(db).clone()))
                })
                .collect();
        (package, wrappers)
    }

    #[test]
    fn recv_wrappers_exit_through_the_planned_return() {
        let db = recv_test_db();
        let (package, wrappers) = recv_wrappers(&db);
        let view = PackageView { db: &db, package };
        let root = package
            .functions(&db)
            .iter()
            .find(|function| {
                matches!(
                    function.owner(&db),
                    RuntimeFunctionOwner::Synthetic(
                        RuntimeSyntheticSpec::ContractRuntimeRoot { .. }
                    )
                )
            })
            .unwrap()
            .instance(&db);
        let helpers: Vec<_> = wrappers
            .iter()
            .filter_map(|(_, plan, _)| plan.ret.ty.map(|_| plan.ret.callee))
            .collect();
        let (mut units, mut values) = (false, false);
        for (owner, plan, original) in &wrappers {
            assert_eq!(
                verify_synthetic_function(&db, owner.clone(), original),
                Ok(())
            );
            let exit = original
                .blocks
                .iter()
                .position(|block| {
                    matches!(&block.terminator,
                    RTerminator::TerminalCall { callee, .. }
                    if plan.ret.callee.key(&db).semantic(&db) == callee.key(&db).semantic(&db))
                })
                .unwrap();
            let mut wrong = vec![
                RTerminator::Stop,
                RTerminator::Return(None),
                RTerminator::RevertEmpty,
                RTerminator::Goto(RBlockId::from_u32(exit as u32)),
            ];
            match (plan.ret.ty, &original.blocks[exit].terminator) {
                (None, RTerminator::TerminalCall { .. }) => {
                    units = true;
                    wrong.extend(helpers.iter().map(|&callee| RTerminator::TerminalCall {
                        callee,
                        args: Box::default(),
                    }));
                    // A structurally valid non-empty return reveals memory
                    // instead of the unit arm's empty return data.
                    let mut body = original.clone();
                    use crate::runtime::{
                        RLocal, RuntimeCarrier, RuntimeClass, RuntimeLocalRoot,
                        synthetic::word_scalar_class,
                    };
                    let size = RLocalId::from_u32(body.locals.len() as u32);
                    body.locals.push(RLocal {
                        semantic_ty: hir::analysis::ty::ty_def::TyId::u256(&db),
                        carrier: RuntimeCarrier::Value(RuntimeClass::Scalar(word_scalar_class())),
                        root: RuntimeLocalRoot::None,
                    });
                    body.blocks[exit].stmts.push(RStmt::Assign {
                        dst: size,
                        expr: RExpr::ConstScalar(uint_scalar(256, 32)),
                    });
                    body.blocks[exit].terminator = RTerminator::ReturnData {
                        offset: size,
                        len: size,
                    };
                    assert_eq!(verify_runtime_body(&db, &view, &body), Ok(()));
                    assert_eq!(
                        verify_synthetic_function(&db, owner.clone(), &body),
                        Err(VerifyError::InvalidRecvAbiWrapper)
                    );
                }
                (Some(_), RTerminator::TerminalCall { callee, args }) => {
                    values = true;
                    wrong.push(RTerminator::ReturnData {
                        offset: RLocalId::from_u32(0),
                        len: RLocalId::from_u32(0),
                    });
                    let other = helpers
                        .iter()
                        .copied()
                        .find(|other| other.key(&db).semantic(&db) != callee.key(&db).semantic(&db))
                        .unwrap();
                    for (callee, args) in [(root, Box::default()), (other, args.clone())] {
                        // These calls are structurally valid; only the wrapper's
                        // return plan reveals the wrong helper or specialization.
                        let mut body = original.clone();
                        body.blocks[exit].terminator = RTerminator::TerminalCall { callee, args };
                        assert_eq!(verify_runtime_body(&db, &view, &body), Ok(()));
                        wrong.push(body.blocks[exit].terminator.clone());
                    }
                }
                _ => panic!("recv wrapper should exit through its planned return"),
            }
            for terminator in wrong {
                // A dead copy of the planned exit must not conceal a wrong
                // reachable one.
                let mut body = original.clone();
                body.blocks.push(body.blocks[exit].clone());
                body.blocks[exit].terminator = terminator;
                assert_eq!(
                    verify_synthetic_function(&db, owner.clone(), &body),
                    Err(VerifyError::InvalidRecvAbiWrapper)
                );
            }
        }
        assert!(units && values);
    }

    #[test]
    fn a_decoder_exit_cannot_call_an_unrelated_terminal_helper() {
        let db = recv_test_db();
        let (package, wrappers) = recv_wrappers(&db);
        let root = package
            .functions(&db)
            .iter()
            .find(|function| {
                matches!(
                    function.owner(&db),
                    RuntimeFunctionOwner::Synthetic(
                        RuntimeSyntheticSpec::ContractRuntimeRoot { .. }
                    )
                )
            })
            .unwrap()
            .instance(&db);
        for (owner, plan, mut body) in wrappers {
            let return_value = plan.ret.callee;
            if let Some(block) = body.blocks.iter_mut().find(|block| {
                matches!(
                    block.terminator, RTerminator::TerminalCall { callee, .. }
                    if callee.key(&db).semantic(&db) != return_value.key(&db).semantic(&db)
                )
            }) {
                block.terminator = RTerminator::TerminalCall {
                    callee: root,
                    args: Box::default(),
                };
                assert_eq!(
                    verify_synthetic_function(&db, owner, &body),
                    Err(VerifyError::InvalidRecvAbiWrapper)
                );
                return;
            }
        }
        panic!("expected the custom decoder's rejection path");
    }

    #[test]
    fn installation_binds_the_code_region_and_initializer_result_in_order() {
        let mut db = DriverDataBase::default();
        let file = db.workspace().touch(
            &mut db,
            Url::parse(SOURCE_URL).unwrap(),
            Some(
                r#"
pub contract Empty {}
pub contract WithData {
    x: u256,
    init() uses (mut x) { x = 3 }
}
"#
                .to_string(),
            ),
        );
        let package = crate::build_runtime_package(&db, db.top_mod(file)).unwrap();
        let mut arities = Vec::new();
        for root in package.functions(&db) {
            let owner = root.owner(&db);
            if !matches!(
                owner,
                RuntimeFunctionOwner::Synthetic(RuntimeSyntheticSpec::ContractInitRoot { .. })
            ) {
                continue;
            }
            let original = root.instance(&db).body(&db);
            assert_eq!(
                verify_synthetic_function(&db, owner.clone(), original),
                Ok(())
            );
            let RTerminator::TerminalCall { args, .. } = &original.blocks[0].terminator else {
                panic!("expected the Fe installer")
            };
            arities.push(args.len());
            let mut swapped = original.clone();
            let RTerminator::TerminalCall { args, .. } = &mut swapped.blocks[0].terminator else {
                unreachable!()
            };
            args.swap(0, 1);
            let mut malformed = vec![swapped];
            if original.blocks[0].stmts.len() == 4 {
                let mut wrong_size = original.clone();
                let RStmt::Assign {
                    expr: RExpr::ConstScalar(size),
                    ..
                } = &mut wrong_size.blocks[0].stmts[3]
                else {
                    unreachable!()
                };
                *size = memory_int_const(&db, 1);
                malformed.push(wrong_size);
            }
            for bad in malformed {
                assert_eq!(
                    verify_synthetic_function(&db, owner.clone(), &bad),
                    Err(VerifyError::InvalidReturnClass)
                );
            }
        }
        arities.sort_unstable();
        assert_eq!(arities, [2, 4]);
    }

    #[test]
    fn dispatch_checks_the_selector_paired_with_each_wrapper() {
        let db = recv_test_db();
        let (package, _) = recv_wrappers(&db);
        let root = package
            .functions(&db)
            .iter()
            .find(|function| {
                matches!(
                    function.owner(&db),
                    RuntimeFunctionOwner::Synthetic(
                        RuntimeSyntheticSpec::ContractRuntimeRoot { .. }
                    )
                )
            })
            .unwrap();
        let owner = root.owner(&db);
        let mut body = root.instance(&db).body(&db).clone();
        assert_eq!(verify_synthetic_function(&db, owner.clone(), &body), Ok(()));
        let cases = body
            .blocks
            .iter_mut()
            .find_map(|block| match &mut block.terminator {
                RTerminator::SwitchScalar { cases, .. } => Some(cases),
                _ => None,
            })
            .unwrap();
        let [first, second, ..] = &mut cases[..] else {
            panic!("expected two selectors")
        };
        std::mem::swap(&mut first.0, &mut second.0);
        assert_eq!(
            verify_synthetic_function(&db, owner.clone(), &body),
            Err(VerifyError::InvalidReturnClass)
        );
    }

    #[test]
    fn payment_guard_covers_the_selector_and_fallback_together() {
        for (attribute, shared) in [("", true), ("#[payable]", false)] {
            let mut db = DriverDataBase::default();
            db.workspace().touch(
                &mut db,
                Url::parse(SOURCE_URL).unwrap(),
                Some(format!(
                    r#"
msg M {{
    #[selector = 0x11223300]
    Ping,
}}
pub contract C {{
    recv {{
        M::Ping {{}}
        {attribute}
        _ {{}}
    }}
}}
"#
                )),
            );
            let (package, wrappers) = recv_wrappers(&db);
            let root = package
                .functions(&db)
                .iter()
                .find(|f| {
                    matches!(
                        f.owner(&db),
                        RuntimeFunctionOwner::Synthetic(
                            RuntimeSyntheticSpec::ContractRuntimeRoot { .. }
                        )
                    )
                })
                .unwrap();
            let body = root.instance(&db).body(&db);
            let contract = wrappers[0].1.contract;
            assert!(valid_entry_check(
                &db,
                body,
                contract,
                shared.then_some(false)
            ));
            assert_eq!(wrappers.len(), 2);
            for (_, plan, wrapper) in wrappers {
                assert!(valid_entry_check(
                    &db,
                    &wrapper,
                    contract,
                    (!shared).then_some(plan.payable)
                ));
            }
            if shared {
                // Removing the check still leaves a valid short-input branch.
                let mut broken = body.clone();
                broken.blocks[0].stmts.remove(1);
                assert_eq!(
                    verify_synthetic_function(&db, root.owner(&db).clone(), &broken),
                    Err(VerifyError::InvalidReturnClass)
                );
            }
        }
    }

    #[test]
    fn recv_wrappers_enforce_the_planned_payment_policy() {
        let db = recv_test_db();
        let (package, wrappers) = recv_wrappers(&db);
        let view = PackageView { db: &db, package };
        let (mut payable, mut nonpayable) = (false, false);
        for (owner, plan, original) in &wrappers {
            // A well-formed wrapper built with the opposite payment policy.
            let mut mutated = vec![
                lower_synthetic_runtime_body(
                    &db,
                    original.owner,
                    RuntimeSyntheticSpec::ContractRecvAbi {
                        plan: Box::new(ContractRecvAbiPlan {
                            payable: !plan.payable,
                            ..plan.clone()
                        }),
                    },
                )
                .unwrap(),
            ];
            payable |= plan.payable;
            nonpayable |= !plan.payable;
            // A missing, repeated or late check cannot implement the entry.
            let mut omitted = original.clone();
            let call = omitted.blocks[0].stmts.remove(1);
            assert!(matches!(
                call,
                RStmt::Assign {
                    expr: RExpr::Call { .. },
                    ..
                }
            ));
            mutated.push(omitted.clone());
            let mut repeated = original.clone();
            repeated.blocks[0].stmts.insert(1, call.clone());
            mutated.push(repeated);
            omitted.blocks[0].stmts.push(call);
            mutated.push(omitted);
            for body in mutated {
                assert_eq!(verify_runtime_body(&db, &view, &body), Ok(()));
                assert_eq!(
                    verify_synthetic_function(&db, owner.clone(), &body),
                    Err(VerifyError::InvalidRecvAbiWrapper)
                );
            }
        }
        assert!(payable && nonpayable);
    }

    #[test]
    fn recv_wrappers_call_their_handler_once_after_the_payment_guard() {
        let db = recv_test_db();
        let (_, wrappers) = recv_wrappers(&db);
        for (owner, plan, original) in &wrappers {
            let handler = plan.user_recv.key(&db).semantic(&db);
            let (block, stmt) = original
                .blocks
                .iter()
                .enumerate()
                .find_map(|(block, data)| {
                    data.stmts
                        .iter()
                        .position(|stmt| {
                            matches!(stmt, RStmt::Assign { expr: RExpr::Call { callee, .. }, .. }
                                if callee.key(&db).semantic(&db) == handler)
                        })
                        .map(|stmt| (block, stmt))
                })
                .expect("recv wrapper should call its handler");
            let call = original.blocks[block].stmts[stmt].clone();
            let mut omitted = original.clone();
            omitted.blocks[block].stmts.remove(stmt);
            let mut repeated = original.clone();
            repeated.blocks[block].stmts.insert(stmt, call.clone());
            let mut mutated = vec![omitted.clone(), repeated];
            if !plan.payable {
                let mut early = omitted;
                early.blocks[0].stmts.insert(0, call);
                mutated.push(early);
            }
            for body in mutated {
                assert_eq!(
                    verify_synthetic_function(&db, owner.clone(), &body),
                    Err(VerifyError::InvalidRecvAbiWrapper)
                );
            }
        }
    }
}
