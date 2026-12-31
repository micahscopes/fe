use common::compilation::Target;
use cranelift_entity::EntityRef;
use hir::analysis::semantic::{
    FieldIndex, SemOrigin, SemanticInstance, contract_entry_check_key, contract_host_ty,
    contract_install_key, dispatch_methods,
};
use hir::analysis::ty::AddressSpace;
use hir::{
    analysis::ty::{
        trait_resolution::PredicateListId,
        ty_check::LocalBinding,
        ty_def::{InvalidCause, TyId},
    },
    hir_def::{
        Contract,
        expr::{ArithBinOp, BinOp},
    },
};

use crate::runtime::package::{
    contract_host_binding, generated_call_error, runtime_instance_for_semantic, shared_entry_check,
};
use crate::{
    db::MirDb,
    instance::{
        RuntimeInstance, RuntimeInstanceKey, RuntimeInstanceSource, get_or_build_runtime_instance,
    },
    runtime::{
        BorrowAccess, ConstScalar, ContractFieldSlot, ContractInitAbiPlan, ContractRecvAbiPlan,
        DispatchDefault, EntryEffectArgPlan, EntrySemanticArgsPlan, InitArgsPlan, LowerError,
        PlaceRoot, RBlock, RBlockId, RExpr, RLocal, RLocalId, RStmt, RTerminator, RuntimeBody,
        RuntimeBoundarySpec, RuntimeBuiltin, RuntimeCarrier, RuntimeClass, RuntimeExitBehavior,
        RuntimeInputPlan, RuntimeInterfaceSignature, RuntimeLocalRoot, RuntimeMemoryLayout,
        RuntimeParam, RuntimeParamPlan, RuntimePlace, RuntimeSyntheticSpec, ScalarClass,
        ScalarRepr, ScalarRole, TargetRootProviderBinding, TargetRootProviderMaterialization,
        TrapKind, VariantId,
        lower::{
            abi::runtime_declaration_signature,
            boundary::{RuntimeValueAddress, RuntimeValueSource},
            classify::semantic_return_ty,
            conversion::{RuntimeConversionEmitter, emit_runtime_coercion},
            inline::inline_projections,
            interface::runtime_visible_binding_plans,
            realize::{
                RuntimeValueArgSelectionCx, RuntimeValueArgSelector, RuntimeValueUseEmitter,
                SelectedRuntimeValueArg, emit_selected_runtime_value_args,
            },
            tuple::{
                RuntimeTupleFieldEmitter, extract_runtime_tuple_fields, memory_fallback_class,
            },
            type_info::{
                RuntimeTypeEnv, address_int_class, memory_int_const, pointer_class,
                top_level_class_for_ty_in_env,
            },
        },
    },
};

pub(crate) fn runtime_synthetic_exit_behavior<'db>(
    spec: RuntimeSyntheticSpec<'db>,
) -> RuntimeExitBehavior {
    match spec {
        RuntimeSyntheticSpec::ContractInitAbi { .. } | RuntimeSyntheticSpec::ExportRoot { .. } => {
            RuntimeExitBehavior::MayReturn
        }
        RuntimeSyntheticSpec::MainRoot { .. }
        | RuntimeSyntheticSpec::TestRoot { .. }
        | RuntimeSyntheticSpec::TestSuiteRoot { .. }
        | RuntimeSyntheticSpec::ManualContractRoot { .. }
        | RuntimeSyntheticSpec::ContractRecvAbi { .. }
        | RuntimeSyntheticSpec::ContractInitRoot { .. }
        | RuntimeSyntheticSpec::ContractRuntimeRoot { .. } => RuntimeExitBehavior::NeverReturns,
    }
}

pub(crate) fn runtime_synthetic_interface_signature<'db>(
    db: &'db dyn MirDb,
    spec: RuntimeSyntheticSpec<'db>,
) -> RuntimeInterfaceSignature<'db> {
    if let RuntimeSyntheticSpec::ContractInitAbi { plan } = &spec {
        return RuntimeInterfaceSignature {
            params: Vec::new(),
            ret: (plan.contract.code_address_space_slot_count(db) > 0)
                .then(|| RuntimeClass::Scalar(pointer_class(db, AddressSpace::Memory))),
        };
    }
    let RuntimeSyntheticSpec::ExportRoot { callee, entry_args } = spec else {
        return RuntimeInterfaceSignature {
            params: Vec::new(),
            ret: None,
        };
    };
    // The callee takes its own parameters, then its effects.
    let callee = runtime_declaration_signature(db, callee.key(db));
    let own = callee.params.len() - entry_args.effects.len();
    RuntimeInterfaceSignature {
        params: callee.params[..own]
            .iter()
            .enumerate()
            .map(|(idx, param)| RuntimeParam {
                local: RLocalId::from_u32(idx as u32),
                class: param.class.clone(),
            })
            .collect(),
        ret: callee.ret,
    }
}

pub(crate) fn lower_synthetic_runtime_body<'db>(
    db: &'db dyn MirDb,
    instance: RuntimeInstance<'db>,
    spec: RuntimeSyntheticSpec<'db>,
) -> Result<RuntimeBody<'db>, LowerError> {
    let target = db.compilation_settings().target(db);
    if target != Target::Evm
        && !matches!(
            spec,
            RuntimeSyntheticSpec::MainRoot { .. }
                | RuntimeSyntheticSpec::TestRoot { .. }
                | RuntimeSyntheticSpec::ExportRoot { .. }
        )
    {
        return Err(LowerError::Unsupported(format!(
            "contract code needs the Evm compilation target, not {target:?}"
        )));
    }
    let projects = matches!(&spec, RuntimeSyntheticSpec::ContractRecvAbi { plan }
        if plan.input.projects_fields());
    let mut builder = SyntheticBodyBuilder::new(db, instance);
    match spec {
        RuntimeSyntheticSpec::MainRoot { callee, entry_args }
        | RuntimeSyntheticSpec::TestRoot {
            callee, entry_args, ..
        }
        | RuntimeSyntheticSpec::ManualContractRoot {
            callee, entry_args, ..
        } => builder.build_entry_root(callee, &entry_args)?,
        RuntimeSyntheticSpec::ExportRoot { callee, entry_args } => {
            builder.build_export_root(callee, &entry_args)?
        }
        RuntimeSyntheticSpec::ContractInitAbi { plan } => builder.build_contract_init_abi(plan)?,
        RuntimeSyntheticSpec::ContractRecvAbi { plan } => builder.build_contract_recv_abi(*plan)?,
        RuntimeSyntheticSpec::ContractInitRoot {
            contract,
            init_abi,
            runtime_region,
            ..
        } => builder.build_contract_init_root(contract, init_abi, runtime_region)?,
        RuntimeSyntheticSpec::ContractRuntimeRoot {
            contract,
            dispatch,
            default,
        } => {
            if let Some(payable) = shared_entry_check(db, contract) {
                builder.emit_entry_check(contract, payable)?;
            }
            builder.build_dispatch_root(contract.scope(), &dispatch, default)?;
        }
        RuntimeSyntheticSpec::TestSuiteRoot { top_mod, dispatch } => {
            builder.build_dispatch_root(top_mod.scope(), &dispatch, DispatchDefault::Abort)?;
        }
    }
    let mut body = builder.finish();
    if projects {
        inline_projections(db, &mut body)?;
    }
    Ok(body)
}

struct SyntheticBodyBuilder<'db> {
    db: &'db dyn MirDb,
    instance: RuntimeInstance<'db>,
    locals: Vec<RLocal<'db>>,
    blocks: Vec<RBlock<'db>>,
}

impl<'db> RuntimeConversionEmitter<'db> for SyntheticBodyBuilder<'db> {
    fn alloc_conversion_temp(
        &mut self,
        semantic_ty: TyId<'db>,
        class: RuntimeClass<'db>,
    ) -> RLocalId {
        self.push_local(
            semantic_ty,
            RuntimeCarrier::Value(class),
            RuntimeLocalRoot::None,
        )
    }

    fn push_conversion_stmt(&mut self, bb: RBlockId, stmt: RStmt<'db>) {
        self.push_stmt(bb, stmt);
    }
}

impl<'db> RuntimeValueUseEmitter<'db> for SyntheticBodyBuilder<'db> {
    fn value_class_for_use(&self, value: RLocalId) -> Option<RuntimeClass<'db>> {
        self.locals
            .get(value.index())?
            .carrier
            .value_class()
            .cloned()
    }

    fn coerce_value_for_use(
        &mut self,
        bb: RBlockId,
        src: RLocalId,
        target: &RuntimeClass<'db>,
        semantic_ty: TyId<'db>,
    ) -> RLocalId {
        self.coerce_runtime_value(bb, src, target, semantic_ty)
    }

    fn emit_addr_of_place_for_use(
        &mut self,
        bb: RBlockId,
        place: RuntimePlace<'db>,
        class: RuntimeClass<'db>,
        semantic_ty: TyId<'db>,
    ) -> RLocalId {
        let dst = self.push_local(
            semantic_ty,
            RuntimeCarrier::Value(class.clone()),
            RuntimeLocalRoot::None,
        );
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::AddrOf { place },
            },
        );
        dst
    }

    fn alloc_value_slot(&mut self, semantic_ty: TyId<'db>, class: RuntimeClass<'db>) -> RLocalId {
        self.push_local(
            semantic_ty,
            RuntimeCarrier::Value(class.clone()),
            RuntimeLocalRoot::Slot(class),
        )
    }

    fn push_value_use(&mut self, bb: RBlockId, dst: RLocalId, src: RLocalId) {
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::Use(src),
            },
        );
    }
}

impl<'db> RuntimeTupleFieldEmitter<'db> for SyntheticBodyBuilder<'db> {
    fn db(&self) -> &'db dyn MirDb {
        self.db
    }

    fn tuple_value_class(&self, tuple: RLocalId) -> Option<RuntimeClass<'db>> {
        self.locals
            .get(tuple.index())?
            .carrier
            .value_class()
            .cloned()
    }

    fn tuple_local_root(&self, tuple: RLocalId) -> RuntimeLocalRoot<'db> {
        self.locals[tuple.index()].root.clone()
    }

    fn alloc_tuple_temp(
        &mut self,
        semantic_ty: TyId<'db>,
        carrier: RuntimeCarrier<'db>,
    ) -> RLocalId {
        self.push_local(semantic_ty, carrier, RuntimeLocalRoot::None)
    }

    fn push_tuple_stmt(&mut self, bb: RBlockId, stmt: RStmt<'db>) {
        self.push_stmt(bb, stmt);
    }
}

impl<'db> RuntimeValueArgSelectionCx<'db> for SyntheticBodyBuilder<'db> {
    fn db(&self) -> &'db dyn MirDb {
        self.db
    }

    fn runtime_value_class(&self, value: RLocalId) -> Option<RuntimeClass<'db>> {
        self.locals
            .get(value.index())?
            .carrier
            .value_class()
            .cloned()
    }

    fn runtime_value_source(&self, value: RLocalId) -> Option<RuntimeValueSource<'db>> {
        Some(RuntimeValueSource {
            value: self.runtime_value_class(value)?,
            address: self.runtime_value_address(value),
        })
    }

    fn promote_runtime_value_address(
        &mut self,
        value: RLocalId,
        boundary: &RuntimeBoundarySpec<'db>,
    ) -> Option<RuntimeValueAddress<'db>> {
        if matches!(
            boundary,
            RuntimeBoundarySpec::BorrowLike {
                access: BorrowAccess::ReadWrite,
                allow,
                ..
            } if allow.allow_object
        ) {
            return self.promote_runtime_aggregate_local_place(value);
        }
        None
    }
}

impl<'db> SyntheticBodyBuilder<'db> {
    fn new(db: &'db dyn MirDb, instance: RuntimeInstance<'db>) -> Self {
        Self {
            db,
            instance,
            locals: Vec::new(),
            blocks: vec![RBlock {
                stmts: Vec::new(),
                terminator: RTerminator::Stop,
                unroll_hint: None,
            }],
        }
    }

    fn finish(self) -> RuntimeBody<'db> {
        let signature = self.instance.interface_signature(self.db).clone();
        RuntimeBody {
            owner: self.instance,
            key: self.instance.key(self.db),
            signature,
            provider_bindings: Vec::new(),
            locals: self.locals,
            stmt_origins: self
                .blocks
                .iter()
                .map(|block| vec![SemOrigin::Synthetic; block.stmts.len()])
                .collect(),
            terminator_origins: vec![SemOrigin::Synthetic; self.blocks.len()],
            blocks: self.blocks,
        }
    }

    fn runtime_interface_signature(
        &self,
        callee: RuntimeInstance<'db>,
    ) -> RuntimeInterfaceSignature<'db> {
        callee.interface_signature(self.db).clone()
    }

    fn build_entry_root(
        &mut self,
        callee: RuntimeInstance<'db>,
        entry_args: &EntrySemanticArgsPlan<'db>,
    ) -> Result<(), LowerError> {
        let mut args = Vec::new();
        args.extend(self.owner_call_args(RBlockId::from_u32(0), callee, 0, entry_args)?);
        self.build_root_call(callee, args);
        Ok(())
    }

    /// Passes the export's parameters on to `callee` with its effects, and
    /// returns its result.
    fn build_export_root(
        &mut self,
        callee: RuntimeInstance<'db>,
        entry_args: &EntrySemanticArgsPlan<'db>,
    ) -> Result<(), LowerError> {
        let bb = RBlockId::from_u32(0);
        let signature = self.instance.interface_signature(self.db).clone();
        let callee_signature = runtime_declaration_signature(self.db, callee.key(self.db));
        let callee_body = callee.body(self.db);
        let mut args = Vec::new();
        for (param, callee_param) in signature.params.iter().zip(&callee_signature.params) {
            let semantic_ty = callee_body
                .local(callee_param.local)
                .expect("callee parameter local")
                .semantic_ty;
            let local = self.push_local(
                semantic_ty,
                RuntimeCarrier::Value(param.class.clone()),
                RuntimeLocalRoot::None,
            );
            debug_assert_eq!(local, param.local);
            args.push(local);
        }
        args.extend(self.owner_call_args(bb, callee, args.len(), entry_args)?);
        let semantic = callee.key(self.db).semantic(self.db);
        let dst = match signature.ret.clone() {
            Some(class) => self.push_local(
                semantic
                    .map(|semantic| semantic_return_ty(self.db, semantic))
                    .unwrap_or_else(|| TyId::invalid(self.db, InvalidCause::Other)),
                RuntimeCarrier::Value(class),
                RuntimeLocalRoot::None,
            ),
            None => self.push_erased_local(TyId::unit(self.db)),
        };
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::Call {
                    callee,
                    args: args.into_boxed_slice(),
                },
            },
        );
        self.blocks[0].terminator = RTerminator::Return(signature.ret.is_some().then_some(dst));
        Ok(())
    }

    fn build_root_call(&mut self, callee: RuntimeInstance<'db>, args: Vec<RLocalId>) {
        let signature = self.runtime_interface_signature(callee);
        assert_eq!(
            args.len(),
            signature.params.len(),
            "synthetic root arg count mismatch for {callee:?}"
        );
        let semantic = callee.key(self.db).semantic(self.db);
        if let RuntimeInstanceSource::Synthetic(synthetic) = callee.key(self.db).source(self.db)
            && runtime_synthetic_exit_behavior(synthetic.spec(self.db).clone())
                == RuntimeExitBehavior::NeverReturns
        {
            self.blocks[0].terminator = RTerminator::TerminalCall {
                callee,
                args: args.into_boxed_slice(),
            };
            return;
        }

        if let Some(class) = signature.ret.clone() {
            let dst = self.push_local(
                semantic
                    .map(|semantic| semantic_return_ty(self.db, semantic))
                    .unwrap_or_else(|| TyId::invalid(self.db, InvalidCause::Other)),
                RuntimeCarrier::Value(class),
                RuntimeLocalRoot::None,
            );
            self.push_stmt(
                RBlockId::from_u32(0),
                RStmt::Assign {
                    dst,
                    expr: RExpr::Call {
                        callee,
                        args: args.into_boxed_slice(),
                    },
                },
            );
        } else {
            let dst = self.push_erased_local(TyId::unit(self.db));
            self.push_stmt(
                RBlockId::from_u32(0),
                RStmt::Assign {
                    dst,
                    expr: RExpr::Call {
                        callee,
                        args: args.into_boxed_slice(),
                    },
                },
            );
        }
        self.blocks[0].terminator = RTerminator::Stop;
    }

    fn build_contract_init_abi(
        &mut self,
        plan: ContractInitAbiPlan<'db>,
    ) -> Result<(), LowerError> {
        let cont_bb = RBlockId::from_u32(0);
        let host = self.emit_entry_check(plan.contract, plan.payable)?;

        let mut call_args = Vec::new();
        if let InitArgsPlan::DecodeInitTail {
            tuple_ty,
            decode_fn,
            projected_fields,
        } = plan.init_args
        {
            let self_len = self.push_builtin_value(
                cont_bb,
                TyId::u256(self.db),
                RuntimeClass::Scalar(word_scalar_class()),
                RuntimeBuiltin::CurrentCodeRegionLen,
            );
            let args = self.host_call_args(cont_bb, decode_fn, &host, &[self_len])?;
            if let Some(decoded) = self.push_call(cont_bb, decode_fn, args) {
                call_args.extend(self.extract_selected_tuple_fields(
                    cont_bb,
                    decoded,
                    tuple_ty,
                    plan.contract.scope(),
                    &projected_fields,
                ));
            }
        }

        // If the contract has code-backed (immutable) fields, allocate a contiguous buffer for
        // their init-time values; the contract init root appends it to the returned runtime
        // bytecode.
        let bytes = plan.contract.code_address_space_byte_len(self.db);
        let immut_ptr = if bytes == 0 {
            None
        } else {
            let immut_len = self.push_size(cont_bb, bytes);
            let immut_ptr = self.push_malloc_bytes(cont_bb, immut_len);
            // Zero the entire immutable buffer so unwritten padding or narrow-field
            // tail bytes never expose dirty heap memory in deployed bytecode.
            self.push_side_effect_builtin(
                cont_bb,
                RuntimeBuiltin::ZeroMem {
                    dst: immut_ptr,
                    len: immut_len,
                },
            );
            Some(immut_ptr)
        };

        if let Some(user_init) = plan.user_init {
            let effects =
                self.owner_call_args(cont_bb, user_init, call_args.len(), &plan.entry_args)?;
            call_args.extend(effects.iter().copied());
            let _ = self.push_ignored_call(cont_bb, user_init, call_args);
            if let Some(immut_ptr) = immut_ptr {
                self.serialize_init_immutables_into_buffer(
                    cont_bb,
                    immut_ptr,
                    &plan.entry_args.effects,
                    &effects,
                );
            }
        }

        self.blocks[cont_bb.index()].terminator = RTerminator::Return(immut_ptr);
        Ok(())
    }

    fn build_contract_recv_abi(
        &mut self,
        plan: ContractRecvAbiPlan<'db>,
    ) -> Result<(), LowerError> {
        let cont_bb = RBlockId::from_u32(0);
        if shared_entry_check(self.db, plan.contract).is_none() {
            self.emit_entry_check(plan.contract, plan.payable)?;
        }

        let mut call_args = Vec::new();
        let mut sessions = Vec::new();
        if let RuntimeInputPlan::DecodeHostPayload {
            fields,
            msg_ty,
            host,
            decode_args_fn,
            projected_fields,
        } = plan.input
        {
            let host = self.emit_target_root_provider(cont_bb, &host)?;
            if let Some(decoded) = self.push_call(cont_bb, decode_args_fn, vec![host]) {
                if fields.is_empty() {
                    call_args.extend(self.extract_selected_tuple_fields(
                        cont_bb,
                        decoded,
                        msg_ty,
                        plan.contract.scope(),
                        &projected_fields,
                    ));
                } else {
                    // The checked input is shared by all fields. A projection stays
                    // open through the handler, even when later fields are owned.
                    let mut offset = self.push_const_word(cont_bb, 0);
                    let mut values = Vec::with_capacity(fields.len());
                    for field in fields {
                        let value = self.push_call(cont_bb, field.decode, vec![decoded, offset]);
                        if field
                            .decode
                            .key(self.db)
                            .semantic(self.db)
                            .is_some_and(|f| f.is_projection(self.db))
                            && let Some(session) = value
                        {
                            sessions.push(session);
                        }
                        values.push(value);
                        if let Some(advance) = field.advance {
                            offset = self
                                .push_call(cont_bb, advance, vec![offset])
                                .expect("field offset");
                        }
                    }
                    call_args.extend(
                        projected_fields
                            .iter()
                            .map(|&index| values[index as usize].expect("visible recv field")),
                    );
                }
            }
        }
        call_args.extend(self.owner_call_args(
            cont_bb,
            plan.user_recv,
            call_args.len(),
            &plan.entry_args,
        )?);

        let ret = self.push_call(cont_bb, plan.user_recv, call_args);
        for session in sessions.into_iter().rev() {
            self.push_stmt(cont_bb, RStmt::End { session });
        }
        self.terminate_host_call(cont_bb, plan.ret.callee, &plan.ret.host, ret.as_slice())
    }

    fn terminate_host_call(
        &mut self,
        bb: RBlockId,
        callee: RuntimeInstance<'db>,
        host: &TargetRootProviderBinding<'db>,
        values: &[RLocalId],
    ) -> Result<(), LowerError> {
        let args = self.host_call_args(bb, callee, host, values)?;
        let (callee, _, args) = self.prepare_call(bb, callee, args);
        if callee.exit_behavior(self.db) != RuntimeExitBehavior::NeverReturns {
            return Err(LowerError::Unsupported(
                "contract host exit must diverge".into(),
            ));
        }
        self.blocks[bb.index()].terminator = RTerminator::TerminalCall {
            callee,
            args: args.into_boxed_slice(),
        };
        Ok(())
    }

    fn build_contract_init_root(
        &mut self,
        contract: Contract<'db>,
        init_abi: RuntimeInstance<'db>,
        runtime_region: crate::runtime::RuntimeCodeRegion<'db>,
    ) -> Result<(), LowerError> {
        let entry = RBlockId::from_u32(0);
        let data = self.push_call(entry, init_abi, Vec::new());
        let runtime_offset = self.push_builtin_value(
            entry,
            TyId::u256(self.db),
            RuntimeClass::Scalar(word_scalar_class()),
            RuntimeBuiltin::CodeRegionOffset {
                region: runtime_region,
            },
        );
        let runtime_len = self.push_builtin_value(
            entry,
            TyId::u256(self.db),
            RuntimeClass::Scalar(word_scalar_class()),
            RuntimeBuiltin::CodeRegionLen {
                region: runtime_region,
            },
        );

        let mut args = vec![runtime_offset, runtime_len];
        if let Some(data) = data {
            let bytes = contract.code_address_space_byte_len(self.db);
            args.push(data);
            args.push(self.push_size(entry, bytes));
        }
        let db = self.db;
        let host_ty =
            contract_host_ty(db, contract).map_err(|error| generated_call_error(db, error))?;
        let host = contract_host_binding(db, contract.scope(), host_ty)?;
        let install =
            contract_install_key(db, contract).map_err(|error| generated_call_error(db, error))?;
        let callee = runtime_instance_for_semantic(db, SemanticInstance::new(db, install));
        self.terminate_host_call(entry, callee, &host, &args)
    }

    fn serialize_init_immutables_into_buffer(
        &mut self,
        bb: RBlockId,
        buffer_ptr: RLocalId,
        bindings: &[EntryEffectArgPlan<'db>],
        args: &[RLocalId],
    ) {
        debug_assert_eq!(
            bindings.len(),
            args.len(),
            "entry effect args should be in one-to-one correspondence with binding plans"
        );
        let thirty_two = self.push_const_word(bb, 32);
        for (binding, arg) in bindings.iter().zip(args.iter().copied()) {
            let EntryEffectArgPlan::ContractField(binding) = binding else {
                continue;
            };
            if !binding.init_immutable {
                continue;
            }
            let Some(pointee_class) = binding.class.deref_target(self.db) else {
                continue;
            };

            let src_place = RuntimePlace {
                root: PlaceRoot::Ref(arg),
                path: Box::default(),
            };
            let value = self.push_local(
                binding.declared_ty,
                RuntimeCarrier::Value(pointee_class.clone()),
                RuntimeLocalRoot::None,
            );
            self.push_stmt(
                bb,
                RStmt::Assign {
                    dst: value,
                    expr: RExpr::Load { place: src_place },
                },
            );

            let ContractFieldSlot::Words(slot_words) = binding.slot else {
                panic!("init-time immutable field binding should carry a word slot offset");
            };
            let slot_words = usize::try_from(slot_words)
                .expect("a code field's word offset is within the code-space layout");
            let slot_words = self.push_const_word(bb, slot_words);
            let slot_bytes = self.push_binary_word(bb, ArithBinOp::Mul, slot_words, thirty_two);
            let dst_addr = self.push_ptr_offset_bytes(bb, buffer_ptr, slot_bytes);
            let dst_raw_class =
                RuntimeClass::raw_addr(self.db, AddressSpace::Memory, pointee_class.clone());
            let dst_raw_addr = self.push_local(
                TyId::u256(self.db),
                RuntimeCarrier::Value(dst_raw_class),
                RuntimeLocalRoot::None,
            );
            self.push_stmt(
                bb,
                RStmt::Assign {
                    dst: dst_raw_addr,
                    expr: RExpr::WordToRawAddr {
                        value: dst_addr,
                        space: AddressSpace::Memory,
                    },
                },
            );
            let dst_place = RuntimePlace {
                root: PlaceRoot::Ptr {
                    addr: dst_raw_addr,
                    space: AddressSpace::Memory,
                    class: pointee_class,
                },
                path: Box::default(),
            };
            self.push_stmt(
                bb,
                RStmt::CopyInto {
                    dst: dst_place,
                    src: value,
                },
            );
        }
    }

    /// The host returns an optional selector. Missing and unknown selectors
    /// both take the fallback, independently of how a target reads its input.
    fn build_dispatch_root(
        &mut self,
        scope: hir::hir_def::scope_graph::ScopeId<'db>,
        dispatch: &[crate::runtime::DispatchArm<'db>],
        default: DispatchDefault<'db>,
    ) -> Result<(), LowerError> {
        let db = self.db;
        let entry = RBlockId::from_u32(0);
        let methods = dispatch_methods(db, scope).map_err(|e| generated_call_error(db, e))?;
        let host = contract_host_binding(db, scope, methods.host)?;
        let callee = |key| runtime_instance_for_semantic(db, SemanticInstance::new(db, key));
        let read = callee(methods.selector);
        let args = self.host_call_args(entry, read, &host, &[])?;
        let missing =
            || LowerError::Unsupported("expected a host selector of type Option<u32>".into());
        let value = self.push_call(entry, read, args).ok_or_else(missing)?;
        let local = &self.locals[value.index()];
        let variant = present_variant(db, local).ok_or_else(missing)?;
        let [ty] = local.semantic_ty.generic_args(db) else {
            return Err(missing());
        };
        let selector_bb = self.new_block();
        let default_bb = self.new_block();
        let present = self.push_local(
            TyId::bool(db),
            RuntimeCarrier::Value(RuntimeClass::Scalar(bool_scalar_class())),
            RuntimeLocalRoot::None,
        );
        self.push_stmt(
            entry,
            RStmt::Assign {
                dst: present,
                expr: RExpr::EnumIsVariant { value, variant },
            },
        );
        self.blocks[entry.index()].terminator = RTerminator::Branch {
            cond: present,
            then_bb: selector_bb,
            else_bb: default_bb,
        };
        let selector = self.push_local(
            *ty,
            RuntimeCarrier::Value(RuntimeClass::Scalar(selector_scalar_class())),
            RuntimeLocalRoot::None,
        );
        self.push_stmt(selector_bb, RStmt::EnumAssertVariant { value, variant });
        self.push_stmt(
            selector_bb,
            RStmt::Assign {
                dst: selector,
                expr: RExpr::EnumExtract {
                    value,
                    variant,
                    field: FieldIndex(0),
                },
            },
        );
        let mut cases = Vec::with_capacity(dispatch.len());
        for arm in dispatch {
            let block = self.new_block();
            cases.push((uint_scalar(32, arm.selector.into()), block));
            self.blocks[block.index()].terminator = RTerminator::TerminalCall {
                callee: arm.wrapper,
                args: Box::default(),
            };
        }
        match default {
            DispatchDefault::Abort => {
                self.terminate_host_call(default_bb, callee(methods.abort), &host, &[])?
            }
            DispatchDefault::Call { wrapper } => {
                self.blocks[default_bb.index()].terminator = RTerminator::TerminalCall {
                    callee: wrapper,
                    args: Box::default(),
                };
            }
        }
        self.blocks[selector_bb.index()].terminator = RTerminator::SwitchScalar {
            discr: selector,
            cases: cases.into_boxed_slice(),
            default: default_bb,
        };
        Ok(())
    }

    // The host can be erased. Follow the same argument plan as a normal
    // Fe call for entry checks, constructor decoding and returning a value.
    fn host_call_args(
        &mut self,
        bb: RBlockId,
        callee: RuntimeInstance<'db>,
        host: &TargetRootProviderBinding<'db>,
        values: &[RLocalId],
    ) -> Result<Vec<RLocalId>, LowerError> {
        let semantic = callee.key(self.db).semantic(self.db).expect("host method");
        runtime_visible_binding_plans(self.db, semantic)
            .iter()
            .map(|entry| match entry.binding {
                LocalBinding::Param { idx: 0, .. } => self.emit_target_root_provider(bb, host),
                LocalBinding::Param { idx, .. } => values.get(idx - 1).copied().ok_or_else(|| {
                    LowerError::Unsupported("missing contract host argument".into())
                }),
                _ => Err(LowerError::Unsupported(
                    "unexpected contract host parameter".into(),
                )),
            })
            .collect()
    }

    fn emit_entry_check(
        &mut self,
        contract: Contract<'db>,
        payable: bool,
    ) -> Result<TargetRootProviderBinding<'db>, LowerError> {
        let entry = RBlockId::from_u32(0);
        let key = contract_entry_check_key(self.db, contract)
            .map_err(|error| generated_call_error(self.db, error))?;
        let callee = runtime_instance_for_semantic(self.db, SemanticInstance::new(self.db, key));
        let host_ty = contract_host_ty(self.db, contract)
            .map_err(|error| generated_call_error(self.db, error))?;
        let host = contract_host_binding(self.db, contract.scope(), host_ty)?;
        let flag = self.push_const_scalar(entry, ConstScalar::Bool(payable));
        let args = self.host_call_args(entry, callee, &host, &[flag])?;
        self.push_ignored_call(entry, callee, args);
        Ok(host)
    }

    fn emit_entry_effect_args(
        &mut self,
        bb: RBlockId,
        bindings: &[EntryEffectArgPlan<'db>],
    ) -> Result<Vec<RLocalId>, LowerError> {
        bindings
            .iter()
            .map(|binding| match binding {
                EntryEffectArgPlan::ContractField(binding) => Ok(self.push_builtin_value(
                    bb,
                    binding.declared_ty,
                    binding.class.clone(),
                    RuntimeBuiltin::MakeContractFieldRef {
                        slot: binding.slot,
                        class: binding.class.clone(),
                        kind: binding.kind.clone(),
                    },
                )),
                EntryEffectArgPlan::TargetRootProvider(binding) => {
                    self.emit_target_root_provider(bb, binding)
                }
            })
            .collect()
    }

    fn emit_target_root_provider(
        &mut self,
        bb: RBlockId,
        binding: &TargetRootProviderBinding<'db>,
    ) -> Result<RLocalId, LowerError> {
        let root = match binding.materialization {
            TargetRootProviderMaterialization::MemoryObject { layout } => {
                self.push_zero_sized_object_ref(bb, binding.declared_ty, layout)?
            }
            TargetRootProviderMaterialization::MemoryRawAddr { layout } => {
                self.push_zero_sized_raw_root(bb, binding.declared_ty, layout)?
            }
        };
        Ok(
            if self.locals[root.index()].carrier.value_class() == Some(&binding.class) {
                root
            } else {
                self.coerce_runtime_value(bb, root, &binding.class, binding.declared_ty)
            },
        )
    }

    fn owner_call_args(
        &mut self,
        bb: RBlockId,
        callee: RuntimeInstance<'db>,
        provided_prefix: usize,
        plan: &EntrySemanticArgsPlan<'db>,
    ) -> Result<Vec<RLocalId>, LowerError> {
        let needed = runtime_declaration_signature(self.db, callee.key(self.db))
            .params
            .len();
        assert!(
            provided_prefix <= needed,
            "synthetic call provided more explicit arguments than the callee accepts"
        );
        let needed = needed - provided_prefix;
        let effects = self.emit_entry_effect_args(bb, &plan.effects)?;
        assert_eq!(
            effects.len(),
            needed,
            "synthetic owner-effect arg count mismatch for {callee:?}"
        );
        Ok(effects)
    }

    fn runtime_type_env(
        &self,
        scope: hir::hir_def::scope_graph::ScopeId<'db>,
    ) -> RuntimeTypeEnv<'db> {
        RuntimeTypeEnv::new(Some(scope), PredicateListId::empty_list(self.db))
    }

    fn extract_selected_tuple_fields(
        &mut self,
        bb: RBlockId,
        tuple: RLocalId,
        tuple_ty: TyId<'db>,
        scope: hir::hir_def::scope_graph::ScopeId<'db>,
        field_indices: &[u32],
    ) -> Vec<RLocalId> {
        let env = self.runtime_type_env(scope);
        let field_indices = field_indices.iter().map(|idx| *idx as usize);
        extract_runtime_tuple_fields(
            self,
            bb,
            tuple,
            tuple_ty,
            field_indices,
            |emitter, field_ty| {
                top_level_class_for_ty_in_env(emitter.db, env, field_ty, AddressSpace::Memory)
                    .unwrap_or_else(memory_fallback_class)
            },
        )
    }

    fn push_call(
        &mut self,
        bb: RBlockId,
        callee: RuntimeInstance<'db>,
        args: Vec<RLocalId>,
    ) -> Option<RLocalId> {
        let (callee, sig, args) = self.prepare_call(bb, callee, args);
        // Even an erased projection has a session local. Its End runs
        // the decoder's cleanup after the receiver finishes.
        let semantic = callee.key(self.db).semantic(self.db);
        let returns = sig.ret.is_some() || semantic.is_some_and(|f| f.is_projection(self.db));
        let dst = if let Some(class) = sig.ret {
            let semantic_ty = match callee.key(self.db).source(self.db) {
                RuntimeInstanceSource::Semantic(f) => semantic_return_ty(self.db, f),
                RuntimeInstanceSource::Synthetic(f) => match f.spec(self.db) {
                    RuntimeSyntheticSpec::ContractInitAbi { .. } => {
                        TyId::ptr_to(self.db, TyId::u8(self.db))
                    }
                    _ => unreachable!("only the initializer returns a value to a synthetic caller"),
                },
            };
            self.push_local(
                semantic_ty,
                RuntimeCarrier::Value(class),
                RuntimeLocalRoot::None,
            )
        } else {
            self.push_erased_local(TyId::unit(self.db))
        };
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::Call {
                    callee,
                    args: args.into_boxed_slice(),
                },
            },
        );
        returns.then_some(dst)
    }

    fn push_ignored_call(
        &mut self,
        bb: RBlockId,
        callee: RuntimeInstance<'db>,
        args: Vec<RLocalId>,
    ) -> RLocalId {
        let (callee, _, args) = self.prepare_call(bb, callee, args);
        let dst = self.push_erased_local(TyId::unit(self.db));
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::Call {
                    callee,
                    args: args.into_boxed_slice(),
                },
            },
        );
        dst
    }

    fn prepare_call(
        &mut self,
        bb: RBlockId,
        callee: RuntimeInstance<'db>,
        args: Vec<RLocalId>,
    ) -> (
        RuntimeInstance<'db>,
        RuntimeInterfaceSignature<'db>,
        Vec<RLocalId>,
    ) {
        assert_eq!(
            args.len(),
            runtime_declaration_signature(self.db, callee.key(self.db))
                .params
                .len(),
            "synthetic call arg count mismatch for {callee:?}"
        );
        let selected = self.select_call_args(callee, &args);
        let callee = self.specialize_callee_for_selected_args(callee, &selected);
        let signature = runtime_declaration_signature(self.db, callee.key(self.db));
        self.assert_selected_args_match_params(callee, &selected, &signature.params);
        let args = self.lower_selected_call_args(bb, &selected);
        (callee, signature, args)
    }

    fn select_call_args(
        &mut self,
        callee: RuntimeInstance<'db>,
        args: &[RLocalId],
    ) -> Vec<SelectedRuntimeValueArg<'db>> {
        let params = runtime_declaration_signature(self.db, callee.key(self.db)).params;
        if args.is_empty() && params.is_empty() {
            return Vec::new();
        }
        let param_entries = callee
            .key(self.db)
            .semantic(self.db)
            .map(|semantic| runtime_visible_binding_plans(self.db, semantic));
        if let Some(entries) = param_entries {
            assert_eq!(
                entries.len(),
                params.len(),
                "synthetic semantic/runtime param metadata mismatch for {callee:?}"
            );
        }
        assert_eq!(
            args.len(),
            params.len(),
            "synthetic visible call arg count mismatch for {callee:?}"
        );
        let arg_plans = args
            .iter()
            .zip(params.iter().enumerate())
            .map(|(arg, (idx, param))| {
                let (semantic_ty, plan) = param_entries
                    .and_then(|entries| entries.get(idx))
                    .map(|entry| (entry.semantic_ty, entry.plan.clone()))
                    .unwrap_or_else(|| {
                        (
                            self.locals[arg.index()].semantic_ty,
                            RuntimeParamPlan::Boundary(RuntimeBoundarySpec::ExactTransport(
                                param.class.clone(),
                            )),
                        )
                    });
                (*arg, semantic_ty, plan)
            })
            .collect::<Vec<_>>();
        let mut selector = RuntimeValueArgSelector::new(self);
        arg_plans
            .into_iter()
            .map(|(arg, semantic_ty, plan)| {
                selector.selected_arg_for_param_plan(arg, &plan, semantic_ty)
            })
            .collect()
    }

    fn specialize_callee_for_selected_args(
        &mut self,
        callee: RuntimeInstance<'db>,
        args: &[SelectedRuntimeValueArg<'db>],
    ) -> RuntimeInstance<'db> {
        if args.is_empty() {
            return callee;
        }
        let RuntimeInstanceSource::Semantic(semantic) = callee.key(self.db).source(self.db) else {
            return callee;
        };
        let param_entries = runtime_visible_binding_plans(self.db, semantic);
        assert_eq!(
            param_entries.len(),
            runtime_declaration_signature(self.db, callee.key(self.db))
                .params
                .len(),
            "synthetic specialized callee metadata mismatch for {callee:?}"
        );
        let params: Vec<RuntimeClass<'db>> = args.iter().map(|arg| arg.class.clone()).collect();
        let key = RuntimeInstanceKey::new(
            self.db,
            RuntimeInstanceSource::Semantic(semantic),
            params,
            false,
        );
        if key == callee.key(self.db) {
            callee
        } else {
            get_or_build_runtime_instance(self.db, key)
        }
    }

    fn assert_selected_args_match_params(
        &self,
        callee: RuntimeInstance<'db>,
        selected: &[SelectedRuntimeValueArg<'db>],
        params: &[crate::runtime::RuntimeParam<'db>],
    ) {
        assert_eq!(
            selected.len(),
            params.len(),
            "synthetic selected arg count mismatch for {callee:?}"
        );
        for (idx, (selected, param)) in selected.iter().zip(params.iter()).enumerate() {
            assert_eq!(
                selected.class, param.class,
                "synthetic selected arg class mismatch for {callee:?} param {idx}"
            );
        }
    }

    fn lower_selected_call_args(
        &mut self,
        bb: RBlockId,
        selected: &[SelectedRuntimeValueArg<'db>],
    ) -> Vec<RLocalId> {
        emit_selected_runtime_value_args(self, bb, selected)
    }

    fn runtime_value_address(&self, source: RLocalId) -> Option<RuntimeValueAddress<'db>> {
        Some(RuntimeValueAddress {
            place: self.runtime_place_for_local(source)?,
            class: self.runtime_place_addr_class(source)?,
        })
    }

    fn promote_runtime_aggregate_local_place(
        &mut self,
        local: RLocalId,
    ) -> Option<RuntimeValueAddress<'db>> {
        let class = self
            .locals
            .get(local.index())?
            .carrier
            .value_class()?
            .clone();
        let RuntimeClass::AggregateValue { .. } = class else {
            return None;
        };
        match &self.locals[local.index()].root {
            RuntimeLocalRoot::None => {
                self.locals[local.index()].root = RuntimeLocalRoot::Slot(class.clone());
            }
            RuntimeLocalRoot::Slot(_) => {}
            RuntimeLocalRoot::Ref(_) | RuntimeLocalRoot::Ptr { .. } => return None,
        }
        let place = self
            .runtime_place_for_local(local)
            .expect("promoted aggregate local should have a place root");
        let addr_class = self
            .runtime_place_addr_class(local)
            .expect("promoted aggregate local should have a place address class");
        Some(RuntimeValueAddress {
            place,
            class: addr_class,
        })
    }

    fn runtime_place_for_local(&self, local: RLocalId) -> Option<RuntimePlace<'db>> {
        let root = match self.locals.get(local.index())?.root.clone() {
            RuntimeLocalRoot::None => return None,
            RuntimeLocalRoot::Slot(_) => PlaceRoot::Slot(local),
            RuntimeLocalRoot::Ref(_) => PlaceRoot::Ref(local),
            RuntimeLocalRoot::Ptr { space, class } => PlaceRoot::Ptr {
                addr: local,
                space,
                class,
            },
        };
        Some(RuntimePlace {
            root,
            path: Box::default(),
        })
    }

    fn runtime_place_addr_class(&self, local: RLocalId) -> Option<RuntimeClass<'db>> {
        let place = self.runtime_place_for_local(local)?;
        let value_class = self
            .locals
            .get(local.index())?
            .carrier
            .value_class()?
            .clone();
        let (root_class, root_space, force_raw) = match &place.root {
            PlaceRoot::Slot(_) => (
                match &self.locals.get(local.index())?.root {
                    RuntimeLocalRoot::Slot(class) => class.clone(),
                    RuntimeLocalRoot::None
                    | RuntimeLocalRoot::Ref(_)
                    | RuntimeLocalRoot::Ptr { .. } => unreachable!(),
                },
                AddressSpace::Memory,
                false,
            ),
            PlaceRoot::Ref(_) => (
                match &self.locals.get(local.index())?.root {
                    RuntimeLocalRoot::Ref(class) => class.clone(),
                    RuntimeLocalRoot::None
                    | RuntimeLocalRoot::Slot(_)
                    | RuntimeLocalRoot::Ptr { .. } => unreachable!(),
                },
                AddressSpace::Memory,
                false,
            ),
            PlaceRoot::Ptr { space, class, .. } => (
                RuntimeClass::raw_addr(self.db, *space, class.clone()),
                *space,
                true,
            ),
            PlaceRoot::Provider(_) => {
                unreachable!("synthetic runtime locals do not use provider roots")
            }
        };
        Some(crate::runtime::place::ref_class_for_place_result(
            self.db,
            &root_class,
            &value_class,
            root_class.address_space().unwrap_or(root_space),
            force_raw,
        ))
    }

    fn coerce_runtime_value(
        &mut self,
        bb: RBlockId,
        src: RLocalId,
        target: &RuntimeClass<'db>,
        semantic_ty: TyId<'db>,
    ) -> RLocalId {
        let source = self.locals[src.index()]
            .carrier
            .value_class()
            .cloned()
            .unwrap_or_else(|| panic!("cannot coerce erased runtime value {src:?} to {target:?}"));
        let db = self.db;
        emit_runtime_coercion(self, db, bb, src, source, target, semantic_ty)
            .unwrap_or_else(|err| panic!("unsupported synthetic runtime coercion: {err:?}"))
    }

    fn push_builtin_value(
        &mut self,
        bb: RBlockId,
        semantic_ty: TyId<'db>,
        class: RuntimeClass<'db>,
        builtin: RuntimeBuiltin<'db>,
    ) -> RLocalId {
        let dst = self.push_local(
            semantic_ty,
            RuntimeCarrier::Value(class),
            RuntimeLocalRoot::None,
        );
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::Builtin(builtin),
            },
        );
        dst
    }

    fn push_malloc_bytes(&mut self, bb: RBlockId, size: RLocalId) -> RLocalId {
        self.push_builtin_value(
            bb,
            TyId::ptr_to(self.db, TyId::u8(self.db)),
            RuntimeClass::Scalar(pointer_class(self.db, AddressSpace::Memory)),
            RuntimeBuiltin::Malloc { size },
        )
    }

    fn push_ptr_offset_bytes(&mut self, bb: RBlockId, ptr: RLocalId, offset: RLocalId) -> RLocalId {
        self.push_builtin_value(
            bb,
            TyId::ptr_to(self.db, TyId::u8(self.db)),
            RuntimeClass::Scalar(pointer_class(self.db, AddressSpace::Memory)),
            RuntimeBuiltin::PtrOffsetBytes { ptr, offset },
        )
    }

    fn push_side_effect_builtin(&mut self, bb: RBlockId, builtin: RuntimeBuiltin<'db>) -> RLocalId {
        let dst = self.push_erased_local(TyId::unit(self.db));
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::Builtin(builtin),
            },
        );
        dst
    }

    fn push_size(&mut self, bb: RBlockId, size: u64) -> RLocalId {
        let dst = self.push_local(
            TyId::usize(self.db),
            RuntimeCarrier::Value(RuntimeClass::Scalar(address_int_class(
                self.db,
                AddressSpace::Memory,
            ))),
            RuntimeLocalRoot::None,
        );
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::ConstScalar(memory_int_const(self.db, size)),
            },
        );
        dst
    }

    fn push_const_word(&mut self, bb: RBlockId, value: usize) -> RLocalId {
        self.push_const_scalar(
            bb,
            ConstScalar::Int {
                bits: 256,
                signed: false,
                words: if value == 0 {
                    Vec::new()
                } else {
                    value
                        .to_be_bytes()
                        .into_iter()
                        .skip_while(|byte| *byte == 0)
                        .collect()
                },
            },
        )
    }

    fn push_const_scalar(&mut self, bb: RBlockId, value: ConstScalar) -> RLocalId {
        let (ty, class) = match value {
            ConstScalar::Bool(_) => (TyId::bool(self.db), bool_scalar_class()),
            _ => (TyId::u256(self.db), word_scalar_class()),
        };
        let dst = self.push_local(
            ty,
            RuntimeCarrier::Value(RuntimeClass::Scalar(class)),
            RuntimeLocalRoot::None,
        );
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::ConstScalar(value),
            },
        );
        dst
    }

    /// The root of a zero-sized memory `TargetRootProvider` as a raw
    /// address. Every root provider is zero-sized, so no byte of it needs
    /// initializing.
    fn push_zero_sized_raw_root(
        &mut self,
        bb: RBlockId,
        semantic_ty: TyId<'db>,
        layout: crate::LayoutId<'db>,
    ) -> Result<RLocalId, LowerError> {
        let size = RuntimeMemoryLayout::raw(self.db).layout_size(layout)?;
        if size != 0 {
            return Err(LowerError::Unsupported(format!(
                "target root provider `{}` is not zero-sized",
                semantic_ty.pretty_print(self.db)
            )));
        }
        let size_local = self.push_size(bb, size);
        let addr = self.push_malloc_bytes(bb, size_local);
        let raw_class = RuntimeClass::raw_addr(
            self.db,
            AddressSpace::Memory,
            RuntimeClass::AggregateValue { layout },
        );
        Ok(self.coerce_runtime_value(bb, addr, &raw_class, semantic_ty))
    }

    /// The root of a zero-sized memory `TargetRootProvider` as an object
    /// reference; see `push_zero_sized_raw_root`.
    fn push_zero_sized_object_ref(
        &mut self,
        bb: RBlockId,
        semantic_ty: TyId<'db>,
        layout: crate::LayoutId<'db>,
    ) -> Result<RLocalId, LowerError> {
        if !(RuntimeClass::AggregateValue { layout }).is_runtime_zst(self.db) {
            return Err(LowerError::Unsupported(format!(
                "target root provider `{}` is not zero-sized",
                semantic_ty.pretty_print(self.db)
            )));
        }
        let dst = self.push_local(
            semantic_ty,
            RuntimeCarrier::Value(RuntimeClass::object_ref(layout)),
            RuntimeLocalRoot::None,
        );
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::AllocObject { layout },
            },
        );
        Ok(dst)
    }

    fn push_binary_word(
        &mut self,
        bb: RBlockId,
        op: ArithBinOp,
        lhs: RLocalId,
        rhs: RLocalId,
    ) -> RLocalId {
        let dst = self.push_local(
            TyId::u256(self.db),
            RuntimeCarrier::Value(RuntimeClass::Scalar(word_scalar_class())),
            RuntimeLocalRoot::None,
        );
        self.push_stmt(
            bb,
            RStmt::Assign {
                dst,
                expr: RExpr::Binary {
                    op: BinOp::Arith(op),
                    lhs,
                    rhs,
                },
            },
        );
        dst
    }

    fn push_local(
        &mut self,
        semantic_ty: TyId<'db>,
        carrier: RuntimeCarrier<'db>,
        root: RuntimeLocalRoot<'db>,
    ) -> RLocalId {
        let id = RLocalId::from_u32(self.locals.len() as u32);
        self.locals.push(RLocal {
            semantic_ty,
            carrier,
            root,
        });
        id
    }

    fn push_erased_local(&mut self, semantic_ty: TyId<'db>) -> RLocalId {
        self.push_local(semantic_ty, RuntimeCarrier::Erased, RuntimeLocalRoot::None)
    }

    fn push_stmt(&mut self, bb: RBlockId, stmt: RStmt<'db>) {
        self.blocks[bb.index()].stmts.push(stmt);
    }

    fn new_block(&mut self) -> RBlockId {
        let id = RBlockId::from_u32(self.blocks.len() as u32);
        self.blocks.push(RBlock {
            stmts: Vec::new(),
            terminator: RTerminator::Trap(TrapKind::Unreachable),
            unroll_hint: None,
        });
        id
    }
}

fn bool_scalar_class<'db>() -> ScalarClass<'db> {
    ScalarClass {
        repr: ScalarRepr::Bool,
        role: ScalarRole::Plain,
    }
}

pub(crate) fn word_scalar_class<'db>() -> ScalarClass<'db> {
    ScalarClass {
        repr: ScalarRepr::Int {
            bits: 256,
            signed: false,
        },
        role: ScalarRole::Plain,
    }
}

/// Find the payload variant of the library's Option by declaration, so
/// reordering the variants cannot change which branch has a selector.
pub(crate) fn present_variant<'db>(
    db: &'db dyn MirDb,
    local: &RLocal<'db>,
) -> Option<VariantId<'db>> {
    let enum_layout = local.carrier.value_class()?.aggregate_layout()?;
    let option = local.semantic_ty.as_enum(db)?;
    let index = option
        .variants(db)
        .position(|v| v.name(db).is_some_and(|n| n.data(db) == "Some"))?;
    let variant = VariantId {
        enum_layout,
        index: index.try_into().ok()?,
    };
    let layout = variant.layout(db)?;
    (layout.variants.get(index)?.fields.as_ref() == [RuntimeClass::Scalar(selector_scalar_class())])
        .then_some(variant)
}

fn selector_scalar_class<'db>() -> ScalarClass<'db> {
    ScalarClass {
        repr: ScalarRepr::Int {
            bits: 32,
            signed: false,
        },
        role: ScalarRole::Plain,
    }
}

pub(crate) fn uint_scalar(bits: u16, value: u64) -> ConstScalar {
    ConstScalar::Int {
        bits,
        signed: false,
        words: value
            .to_be_bytes()
            .into_iter()
            .skip_while(|byte| *byte == 0)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::InputDb;
    use driver::DriverDataBase;
    use hir::analysis::ty::ty_check::BodyOwner;
    use url::Url;

    use crate::{
        build_runtime_package, build_test_runtime_package,
        runtime::{RuntimeBuiltin, RuntimeFunctionOwner, RuntimeSyntheticSpec},
    };

    #[test]
    fn contract_recv_abi_returns_the_declared_type_through_the_host() {
        let mut db = DriverDataBase::default();
        let file_url = Url::parse("file:///contract_recv_abi_declared_return_type.fe").unwrap();
        let file = db.workspace().touch(
            &mut db,
            file_url,
            Some(
                r#"
use std::abi::sol

msg ReturnMsg {
    #[selector = sol("symbol()")]
    Symbol -> String<8>,
}

pub contract ReturnContract {
    recv ReturnMsg {
        Symbol -> String<8> { "COOL" }
    }
}
"#
                .to_string(),
            ),
        );
        let top_mod = db.top_mod(file);
        let package = build_runtime_package(&db, top_mod).expect("runtime package should build");
        let wrapper = package
            .functions(&db)
            .iter()
            .find(|function| {
                matches!(
                    function.owner(&db),
                    RuntimeFunctionOwner::Synthetic(RuntimeSyntheticSpec::ContractRecvAbi { .. })
                )
            })
            .expect("missing contract recv wrapper");
        let RuntimeFunctionOwner::Synthetic(RuntimeSyntheticSpec::ContractRecvAbi { plan }) =
            wrapper.owner(&db)
        else {
            unreachable!()
        };
        let declared_ty = plan.ret.ty.expect("recv wrapper should return a value");
        let return_value_semantic = plan
            .ret
            .callee
            .key(&db)
            .semantic(&db)
            .expect("ContractHost::return_value should be semantic");
        let return_value_key = return_value_semantic.key(&db);
        let BodyOwner::Func(return_value_func, _) = return_value_key.owner(&db) else {
            panic!("ContractHost::return_value should be a function")
        };
        assert_eq!(
            return_value_func
                .name(&db)
                .to_opt()
                .expect("ContractHost::return_value should be named")
                .data(&db),
            "return_value"
        );
        let encoded_ty = return_value_key
            .subst(&db)
            .generic_args(&db)
            .last()
            .copied()
            .expect("ContractHost::return_value should have a value type argument");

        let body = wrapper.instance(&db).body(&db);
        let terminal_callee = body
            .blocks
            .iter()
            .find_map(|block| match block.terminator {
                RTerminator::TerminalCall { callee, .. } => Some(callee),
                _ => None,
            })
            .expect("recv wrapper should terminal-call ContractHost::return_value");

        assert_eq!(encoded_ty, declared_ty);
        assert_eq!(
            terminal_callee.key(&db).semantic(&db),
            Some(return_value_semantic),
            "recv wrapper should terminate through the selected ContractHost::return_value"
        );
        assert_ne!(
            encoded_ty.pretty_print(&db),
            "String<4>",
            "the literal's narrower inferred type must not replace the declared ABI type"
        );
    }

    #[test]
    fn test_roots_erase_inert_raw_storage_root_providers() {
        let mut db = DriverDataBase::default();
        let file_url = Url::from_file_path(
            std::env::temp_dir().join("synthetic_target_root_provider_test_root.fe"),
        )
        .expect("fixture path should be absolute");
        db.workspace().touch(
            &mut db,
            file_url.clone(),
            Some(
                r#"
use std::evm::RawStorage

#[test]
fn test_raw_storage_root() uses (storage: mut RawStorage) {
    unsafe { storage.sstore(slot: 1, value: 1) }
}
"#
                .to_string(),
            ),
        );
        let file = db
            .workspace()
            .get(&db, &file_url)
            .expect("file should be loaded");
        let top_mod = db.top_mod(file);
        let package = build_test_runtime_package(&db, &[top_mod], Some("test_raw_storage_root"))
            .expect("test runtime package should build");
        let functions = package.functions(&db);
        let root = functions
            .iter()
            .find(|function| {
                matches!(
                    function.owner(&db),
                    RuntimeFunctionOwner::Synthetic(RuntimeSyntheticSpec::TestRoot { name, .. })
                        if name == "test_raw_storage_root"
                )
            })
            .expect("expected synthetic test root");
        let body = root.instance(&db).body(&db);
        assert!(
            !body.blocks[0].stmts.iter().any(|stmt| matches!(
                stmt,
                RStmt::Assign {
                    expr: RExpr::Builtin(RuntimeBuiltin::Malloc { .. }) | RExpr::AllocObject { .. },
                    ..
                }
            )),
            "inert synthetic RawStorage roots should erase instead of materializing empty providers: {body:#?}"
        );
        assert!(
            !body.blocks[0].stmts.iter().any(|stmt| matches!(
                stmt,
                RStmt::Assign {
                    expr: RExpr::Placeholder {
                        class: RuntimeClass::RawAddr {
                            space: AddressSpace::Memory,
                            pointee: Some(_),
                        }
                    },
                    ..
                }
            )),
            "synthetic test root should not seed aggregate memory effect params with a null raw pointer: {body:#?}"
        );
    }

    #[test]
    fn contract_init_abi_zeroes_immutable_buffer() {
        let mut db = DriverDataBase::default();
        let file_url = Url::parse("file:///contract_init_abi_zeroes_immutable_buffer.fe").unwrap();
        let file = db.workspace().touch(
            &mut db,
            file_url,
            Some(
                r#"
msg Query {
    #[selector = 1]
    Read -> u8,
}

pub contract NarrowImmutable {
    val: u8,

    init(v: u8) uses (mut val) {
        val = v
    }

    recv Query {
        Read -> u8 uses (val) { val }
    }
}
"#
                .to_string(),
            ),
        );
        let top_mod = db.top_mod(file);
        let package = build_runtime_package(&db, top_mod).expect("runtime package should build");
        let init_abi = package
            .functions(&db)
            .iter()
            .find(|function| {
                matches!(
                    function.owner(&db),
                    RuntimeFunctionOwner::Synthetic(RuntimeSyntheticSpec::ContractInitAbi { .. })
                )
            })
            .expect("missing contract init abi wrapper");
        let body = init_abi.instance(&db).body(&db);
        let mut malloc_dst = None;
        let mut zeroed_immut = false;
        for block in &body.blocks {
            for stmt in &block.stmts {
                match stmt {
                    RStmt::Assign {
                        dst,
                        expr: RExpr::Builtin(RuntimeBuiltin::Malloc { .. }),
                    } => {
                        malloc_dst = Some(*dst);
                    }
                    RStmt::Assign {
                        expr: RExpr::Builtin(RuntimeBuiltin::ZeroMem { dst, .. }),
                        ..
                    } if Some(*dst) == malloc_dst => {
                        zeroed_immut = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(
            zeroed_immut,
            "contract init ABI must zero-initialize the immutable buffer right after malloc: {body:#?}"
        );
        assert_eq!(body.blocks[0].terminator, RTerminator::Return(malloc_dst));
        let root = package
            .functions(&db)
            .iter()
            .find(|function| {
                matches!(
                    function.owner(&db),
                    RuntimeFunctionOwner::Synthetic(RuntimeSyntheticSpec::ContractInitRoot { .. })
                )
            })
            .unwrap()
            .instance(&db)
            .body(&db);
        let entry = &root.blocks[0];
        let RStmt::Assign {
            dst: data,
            expr: RExpr::Call { callee, .. },
        } = &entry.stmts[0]
        else {
            panic!("deployment must call the initializer")
        };
        assert_eq!(*callee, init_abi.instance(&db));
        let RTerminator::TerminalCall { args, .. } = &entry.terminator else {
            panic!("expected a call to the Fe installer")
        };
        assert_eq!(args[2], *data);
        assert_eq!(
            root.locals[data.index()].semantic_ty,
            TyId::ptr_to(&db, TyId::u8(&db))
        );
        assert_eq!(root.locals[args[3].index()].semantic_ty, TyId::usize(&db));
        assert!(!entry.stmts.iter().any(|statement| matches!(
            statement,
            RStmt::Assign {
                expr: RExpr::Builtin(RuntimeBuiltin::Target(_)),
                ..
            }
        )));
    }

    #[test]
    fn contract_init_abi_reads_arguments_from_code() {
        let mut db = DriverDataBase::default();
        let file_url =
            Url::parse("file:///contract_init_abi_reads_arguments_from_code.fe").unwrap();
        let file = db.workspace().touch(
            &mut db,
            file_url,
            Some(
                r#"
pub contract Store {
    mut stored: u256

    init(initial: u256) uses (mut stored) {
        stored = initial
    }
}
"#
                .to_string(),
            ),
        );
        let top_mod = db.top_mod(file);
        let package = build_runtime_package(&db, top_mod).expect("runtime package should build");
        let init_abi = package
            .functions(&db)
            .iter()
            .find(|function| {
                matches!(
                    function.owner(&db),
                    RuntimeFunctionOwner::Synthetic(RuntimeSyntheticSpec::ContractInitAbi { .. })
                )
            })
            .expect("missing contract init abi wrapper");
        let body = init_abi.instance(&db).body(&db);
        let mut calls = 0;
        for stmt in body.blocks.iter().flat_map(|block| &block.stmts) {
            let RStmt::Assign { expr, .. } = stmt else {
                continue;
            };
            match expr {
                RExpr::Builtin(RuntimeBuiltin::Malloc { .. } | RuntimeBuiltin::Target(_)) => {
                    panic!("the wrapper must leave creation input to the target: {stmt:#?}")
                }
                RExpr::Call { callee, args } => {
                    let Some(semantic) = callee.key(&db).semantic(&db) else {
                        continue;
                    };
                    if let BodyOwner::Func(func, _) = semantic.key(&db).owner(&db)
                        && func
                            .name(&db)
                            .to_opt()
                            .is_some_and(|name| name.data(&db) == "decode_init_args")
                    {
                        calls += 1;
                        assert_eq!(args.len(), 1);
                    }
                }
                _ => {}
            }
        }
        assert_eq!(calls, 1, "expected one call to the selected Fe decoder");
    }
}
