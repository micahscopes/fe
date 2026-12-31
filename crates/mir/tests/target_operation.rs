use common::{
    InputDb, compilation::Target, dependencies::WorkspaceMemberRecord, diagnostics::Severity,
    file::File,
};
use driver::DriverDataBase;
use fe_mir::{
    LowerError, RExpr, RStmt, RTerminator, RuntimeBody, RuntimeBuiltin, RuntimeInstanceKey,
    instance::{RuntimeInstanceSource, get_or_build_runtime_instance},
    runtime::lower::lower_to_rmir,
};
use hir::{
    analysis::{
        semantic::{SemanticInstance, root_semantic_instance_key},
        ty::{
            corelib::{MemoryAccessKind, external_call_state_access, runtime_builtin_func_kind},
            target_operation::{
                BoundOperation, Operand, TargetExit, TargetInstruction, TargetOperation,
                TargetOperationIssue, target_operation,
            },
            ty_check::BodyOwner,
        },
    },
    hir_def::Func,
};
use salsa::Setter;
use url::Url;

const OPS: &str = include_str!("../../../ingots/std/src/evm/ops.fe");

#[test]
fn target_operands_keep_their_roles_and_order() {
    use Operand::{Bytes, StorageSlot, Word};

    let call = TargetOperation::EvmCall;
    assert_eq!(
        call.operands(),
        [Word, Word, Word, Bytes, Word, Bytes, Word]
    );
    let values = [80, 11, 7, 4, 32, 8, 64];
    assert!(call.bind(&values[..6]).is_none());
    let Some(BoundOperation::Instruction(mut inst)) = call.bind(&values) else {
        panic!("expected a returning call")
    };
    assert_eq!(inst.operation(), call);
    assert_eq!(inst.values(), values.iter().collect::<Vec<_>>());
    // Gas, destination and payment are all words. A permutation preserves
    // their classes, so check each name after traversal and substitution.
    *inst.values_mut()[2] = 23;
    let mapped = inst.try_map(|v| u8::try_from(*v)).unwrap();
    assert_eq!(
        mapped,
        TargetInstruction::EvmCall {
            gas: 80,
            addr: 11,
            value: 23,
            args_offset: 4,
            args_len: 32,
            ret_offset: 8,
            ret_len: 64,
        }
    );
    assert_eq!(TargetOperation::EvmSstore.operands(), [StorageSlot, Word]);
    assert!(TargetOperation::EvmSstore.has_effect());
    assert!(TargetOperation::EvmStaticcallPrecompile.has_effect());
    assert!(!TargetOperation::EvmCallvalue.has_effect());
    assert!(matches!(
        TargetOperation::EvmReturncode.bind(&[4, 32]),
        Some(BoundOperation::Exit(TargetExit::EvmReturncode {
            offset: 4,
            len: 32
        }))
    ));
}

#[test]
fn renamed_operations_keep_their_types_effects_and_exits() {
    const PROBE: &str = r#"
extern {
    #[target_op(evm_staticcall, reenter_read)]
    pub(ingot) unsafe fn inspect(_: u256, _: u256, _: *u8, _: u256, _: *u8, _: u256) -> u256
    #[target_op(evm_staticcall_precompile, write_memory)]
    pub(ingot) unsafe fn local(_: u256, _: u256, _: *u8, _: u256, _: *u8, _: u256) -> u256
    #[target_op(evm_stop, commit)]
    pub(ingot) fn finish() -> !
    #[target_op(portable_revert_empty, abort)]
    pub(ingot) const fn cancel() -> !
}
"#;
    let mut db = DriverDataBase::default();
    let file = touch(&mut db, "builtin-std:/src/renamed.fe", PROBE);
    assert_clean(&db, file);
    let operation = |name| {
        target_operation(&db, find_func(&db, file, name))
            .unwrap()
            .unwrap()
    };
    let state = |name| external_call_state_access(&db, find_func(&db, file, name), None);
    assert_eq!(state("inspect"), Some(MemoryAccessKind::Read));
    assert_eq!(state("local"), None);
    assert!(operation("finish").is_nonreturning());
    assert!(operation("finish").is_successful_halt());
    assert!(operation("cancel").is_nonreturning());
    assert!(!operation("cancel").is_successful_halt());
    assert!(!operation("finish").is_available(Target::Native));
    assert!(operation("cancel").is_available(Target::Native));

    // Successive edits in the same database must not inherit a previous
    // declaration's signature or its permission to call back into the host.
    let cases = [
        (
            "reenter_read",
            "reenter_write",
            "inspect",
            TargetOperationIssue::InvalidAttribute,
        ),
        (
            "evm_stop, commit",
            "evm_stop, abort",
            "finish",
            TargetOperationIssue::InvalidAttribute,
        ),
        (
            "_: *u8",
            "_: u256",
            "inspect",
            TargetOperationIssue::InvalidSignature(TargetOperation::EvmStaticcall),
        ),
        (
            "unsafe fn inspect",
            "fn inspect",
            "inspect",
            TargetOperationIssue::InvalidSignature(TargetOperation::EvmStaticcall),
        ),
        (
            "const fn cancel",
            "fn cancel",
            "cancel",
            TargetOperationIssue::InvalidSignature(TargetOperation::PortableRevertEmpty),
        ),
        (
            "pub(ingot) fn finish",
            "pub fn finish",
            "finish",
            TargetOperationIssue::InvalidSignature(TargetOperation::EvmStop),
        ),
    ];
    for (before, after, name, issue) in cases {
        let changed = PROBE.replacen(before, after, 1);
        let file = touch(&mut db, "builtin-std:/src/renamed.fe", &changed);
        let func = find_func(&db, file, name);
        assert_eq!(target_operation(&db, func), Some(Err(issue)), "{changed}");
        assert_eq!(runtime_builtin_func_kind(&db, func), None);
    }
    let file = touch(&mut db, "builtin-std:/src/renamed.fe", PROBE);
    assert_clean(&db, file);
}

#[test]
fn malformed_binding_cannot_silently_use_a_path_builtin() {
    let mut db = DriverDataBase::default();
    let attribute = "#[target_op<u256>(evm_callvalue)]";
    let source = OPS.replace("#[target_op(evm_address)]", attribute);
    assert_ne!(OPS, source);
    let file = touch(&mut db, "builtin-std:/src/evm/ops.fe", &source);
    let address = find_func(&db, file, "address");
    assert_eq!(
        target_operation(&db, address),
        Some(Err(TargetOperationIssue::InvalidAttribute)),
        "malformed binding left path builtin {:?}",
        runtime_builtin_func_kind(&db, address),
    );
    assert_eq!(runtime_builtin_func_kind(&db, address), None);
    assert_rejected(&db, file, "invalid target operation attribute", attribute);
}

#[test]
fn operation_attributes_require_an_unqualified_name_and_a_function() {
    for attr in [
        "#[target_op<>(evm_callvalue)]",
        "#[target_op::other(evm_callvalue)]",
        "#[target_op(evm_callvalue<>)]",
        "#[target_op(evm_callvalue, another)]",
    ] {
        assert_source_rejected(
            &format!("extern {{\n    {attr}\n    fn malformed() -> u256\n}}"),
            "invalid target operation attribute",
            attr,
        );
    }

    let attr = "#[target_op(evm_callvalue)]";
    assert_source_rejected(
        &format!("{attr}\nextern {{\n    fn misplaced() -> u256\n}}"),
        "unsupported `#[target_op]` attribute on extern",
        attr,
    );
    assert_source_rejected(
        &format!("{attr}\nstruct Wrong {{}}"),
        "unsupported `#[target_op]` attribute on struct `Wrong`",
        attr,
    );
    assert_source_rejected(
        &format!(
            "extern {{\n    /// Binding after a doc comment.\n    {attr}\n    #[target_op(evm_missing)]\n    fn duplicate() -> u256\n}}"
        ),
        "duplicate target operation attribute",
        "#[target_op(evm_missing)]",
    );
}

#[test]
fn invalid_forms_cannot_become_checked_operations() {
    let mut db = DriverDataBase::default();
    let attr = "#[unsafe(target_op(evm_callvalue))]";
    let file = touch(
        &mut db,
        "builtin-std:/src/target_operation_probe.fe",
        &format!("extern {{\n    {attr}\n    fn read() -> u256\n}}"),
    );
    let selected = target_operation(&db, find_func(&db, file, "read"));
    assert!(matches!(selected, Some(Err(_))), "binding was {selected:?}");
    assert_rejected(
        &db,
        file,
        "invalid `#[target_op]` attribute form on item",
        attr,
    );
}

#[test]
fn a_bad_first_attribute_is_reported_before_a_later_binding() {
    assert_source_rejected(
        "extern {\n    #[target_op()]\n    #[target_op(evm_callvalue)]\n    fn read() -> u256\n}",
        "invalid target operation attribute",
        "#[target_op()]",
    );
}

#[test]
fn a_qualified_attribute_on_a_receiver_gets_one_placement_error() {
    let attr = "#[target_op::other(evm_callvalue)]";
    let source = format!(
        r#"
msg ReadMsg {{
    #[selector = 0x12345678]
    Read -> u256,
}}
pub contract Reads {{
    {attr}
    recv ReadMsg {{
        Read -> u256 {{ 0 }}
    }}
}}
"#
    );
    assert_source_rejected(
        &source,
        "unsupported `#[target_op]` attribute on recv block",
        attr,
    );
}

#[test]
fn a_derived_signature_cannot_lose_its_target_attribute() {
    let source = r#"
use core::derive::Derive
use core::meta::{Code, Item}
use core::reflect::Reflect

trait Value { fn value(self) -> u256 }

struct Provider {}
impl Derive<trait Value> for Provider {
    fn interface(_ subject: Type) -> Code<Item> uses (Reflect) {
        quote {
            #[target_op(evm_callvalue)]
            fn value(self) -> u256
        }
    }

    fn derive(_ subject: Type) -> Code<Item> uses (Reflect) {
        quote { fn value(self) -> u256 { 7 } }
    }
}

struct S {}
impl Value for S with (Provider)
static_assert(S {}.value() == 7)
"#;
    assert_placement(source, "fn `value`");
}

#[test]
fn spliced_associated_members_check_their_own_attributes() {
    for (member, target, container) in [
        ("const VALUE: u256 = 7", "const `VALUE`", "impl S"),
        ("type Word = u256", "type `Word`", "impl HasWord for S"),
    ] {
        let source = format!(
            r#"
use core::meta::{{Code, Generate, Item}}
use core::reflect::Reflect
struct Provider {{}}
impl Generate for Provider {{
    fn generate() -> Code<Item> uses (Reflect) {{
        let members: Code<Item> = quote {{
            #[target_op(evm_callvalue)]
            {member}
        }}
        quote {{
            trait HasWord {{ type Word }}
            struct S {{}}
            {container} {{ ${{..members}} }}
        }}
    }}
}}
mod generated with (Provider)
"#
        );
        assert_placement(&source, target);
    }
}

#[test]
fn operation_bindings_do_not_belong_to_event_or_error_fields() {
    for (kind, field) in [("event", "event field"), ("error", "error field")] {
        let record = format!(
            "#[{kind}]\nstruct Payment {{\n    #[target_op(evm_callvalue)]\n    amount: u256,\n}}"
        );
        let target = format!("{field} `amount`");
        assert_placement(&record, &target);
        let generated = format!(
            r#"
use core::meta::{{Code, Generate, Item}}
use core::reflect::Reflect
struct Factory {{}}
impl Generate for Factory {{
    fn generate() -> Code<Item> uses (Reflect) {{
        quote {{ {record} }}
    }}
}}
mod generated with (Factory)
"#
        );
        assert_placement(&generated, &target);
    }
}

#[test]
fn placement_follows_a_quoted_attribute_name() {
    let template = r#"
use core::meta::{Code, Generate, Ident, Item, ident_of}
use core::reflect::Reflect

struct Factory {}
impl Generate for Factory {
    fn generate() -> Code<Item> uses (Reflect) {
        // "target_op"
        let attr: Ident = ident_of([116, 97, 114, 103, 101, 116, 95, 111, 112])
        quote {
            #[${attr}(evm_callvalue)]
            MEMBER
        }
    }
}
mod generated with (Factory)
"#;
    for (member, target) in [
        ("pub fn value() -> u256 { 7 }", "fn `value`"),
        ("pub struct S {}", "struct `S`"),
    ] {
        let source = template.replace("MEMBER", member);
        let url = "file:///placement.fe";
        let mut db = DriverDataBase::default();
        // Change just the spelling while retaining the same quote and splice.
        let unrelated = source.replace("116, 97,", "117, 97,");
        let file = touch(&mut db, url, &unrelated);
        assert_clean(&db, file);
        let file = touch(&mut db, url, &source);
        assert_rejected(
            &db,
            file,
            &format!("unsupported `#[target_op]` attribute on {target}"),
            "#[${attr}(evm_callvalue)]",
        );
        let file = touch(&mut db, url, &unrelated);
        assert_clean(&db, file);
    }
}

fn assert_placement(source: &str, target: &str) {
    let attr = "#[target_op(evm_callvalue)]";
    let mut db = DriverDataBase::default();
    let url = "file:///placement.fe";
    let file = touch(&mut db, url, &source.replace(attr, ""));
    assert_clean(&db, file);
    let file = touch(&mut db, url, source);
    assert_rejected(
        &db,
        file,
        &format!("unsupported `#[target_op]` attribute on {target}"),
        attr,
    );
}

const GENERATED: &str = r#"
use core::meta::{Code, Generate, Item}
use core::reflect::Reflect

struct Generator {}
impl Generate for Generator {
    uses E = ()
    fn generate() -> Code<Item> uses (Reflect) {
        quote {
            extern {
                #[target_op(evm_callvalue)]
                fn generated_operation() -> u256
            }
        }
    }
}
mod generated with (Generator)
"#;

#[test]
fn an_unsafe_wrapper_in_a_quote_points_at_the_authored_attribute() {
    let wrapped = "#[unsafe(target_op(evm_callvalue))]";
    let source = GENERATED.replace("#[target_op(evm_callvalue)]", wrapped);
    assert_source_rejected(
        &source,
        "invalid `#[target_op]` attribute form on item",
        wrapped,
    );
}

#[test]
fn quoted_binding_errors_follow_the_inner_spread() {
    let good = "#[target_op(evm_callvalue)]";
    let bad = "#[target_op(evm::callvalue)]";
    let other = "#[target_op(evm_missing)]";
    let source = GENERATED
        .replace("quote {", "let items: Code<Item> = quote {")
        .replace(
            "        }\n    }",
            "        }\n        quote { mod nested { ${..items} } }\n    }",
        );
    for (attributes, message, site) in [
        (
            format!("{bad}\n{good}"),
            "invalid target operation attribute",
            bad,
        ),
        (
            format!("{good}\n{other}"),
            "duplicate target operation attribute",
            other,
        ),
        (other.to_owned(), "unknown target operation", "evm_missing"),
    ] {
        assert_source_rejected(&source.replace(good, &attributes), message, site);
    }
}

#[test]
fn a_qualified_argument_is_invalid_before_duplicate_detection() {
    assert_source_rejected(
        "extern {\n    #[target_op(evm::callvalue)]\n    #[target_op(evm_callvalue)]\n    fn read() -> u256\n}",
        "invalid target operation attribute",
        "#[target_op(evm::callvalue)]",
    );
}

#[test]
fn returning_a_code_region_is_a_checked_terminal_call() {
    let mut db = DriverDataBase::default();
    let file = touch(
        &mut db,
        "builtin-std:/src/target_operation_probe.fe",
        r#"
extern {
    #[target_op(evm_returncode, commit)]
    fn publish_region(_ offset: u256, _ len: u256) -> !
}

fn install() -> ! {
    publish_region(13, 37)
}
"#,
    );
    assert_clean(&db, file);
    let body = lower(&db, find_func(&db, file, "install")).unwrap();
    assert!(body.blocks.iter().any(|block| matches!(
        block.terminator, RTerminator::ReturnCode { offset, len } if offset != len
    )));

    for signature in [
        "(_: u256) -> !",
        "(_: u256, _: bool) -> !",
        "(_: u256, _: u256) -> u256",
    ] {
        assert_source_rejected(
            &format!(
                "extern {{\n    #[target_op(evm_returncode, commit)]\n    fn broken{signature}\n}}"
            ),
            "invalid signature for EVM RETURNCODE",
            "broken",
        );
    }
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Native);
    let Err(LowerError::Analysis(diag)) = lower(&db, find_func(&db, file, "install")) else {
        panic!("expected an unavailable operation");
    };
    assert_eq!(
        diag.message,
        "EVM RETURNCODE is unavailable for this compilation target"
    );
}

#[test]
fn target_operation_contract() {
    let mut db = DriverDataBase::default();
    let ops = Url::parse("builtin-std:/src/evm/ops.fe").unwrap();

    // Only the wrapper changes. Its target declaration remains handwritten.
    let (definitions, _) = OPS.split_once("struct CallValueBinding {}").unwrap();
    let manual = format!(
        "{definitions}#[inline(always)]\npub(ingot) fn callvalue() -> u256 {{ read_call_value() }}\n"
    );
    let renamed = OPS.replace("read_call_value", "renamed_value");
    assert_ne!(OPS, renamed, "the private rename must change the input");
    for source in [OPS.to_owned(), manual.clone(), renamed] {
        let file = db.workspace().update(&mut db, ops.clone(), source);
        assert_clean(&db, file);

        let wrapper = find_func(&db, file, "callvalue");
        assert_eq!(runtime_builtin_func_kind(&db, wrapper), None);
        let body = lower(&db, wrapper).expect("checked wrapper lowers");
        assert_eq!(
            body.blocks
                .iter()
                .flat_map(|block| &block.stmts)
                .filter(|stmt| matches!(
                    stmt,
                    RStmt::Assign {
                        expr: RExpr::Builtin(RuntimeBuiltin::Target(
                            TargetInstruction::EvmCallvalue {}
                        )),
                        ..
                    }
                ))
                .count(),
            1
        );
    }

    let invalid_signatures = [
        ("invalid_word", "() -> bool"),
        ("invalid_exit", "() -> !"),
        ("invalid_input", "(_ input: u256) -> u256"),
        ("invalid_effect", "() -> u256 uses (Environment)"),
    ];
    for (name, signature) in invalid_signatures {
        assert_source_rejected(
            &format!(
                "struct Environment {{}}\nextern {{\n    #[target_op(evm_callvalue)]\n    fn {name}{signature}\n}}"
            ),
            "invalid signature for EVM CALLVALUE",
            name,
        );
    }

    assert_source_rejected(
        "extern {\n    #[target_op(evm_missing)]\n    fn unknown_operation() -> u256\n}",
        "unknown target operation",
        "evm_missing",
    );

    let mut forged = DriverDataBase::default();
    touch(
        &mut forged,
        "file:///pretend-std/fe.toml",
        "[ingot]\nname = \"std\"\nversion = \"0.1.0\"\n",
    );
    let file = touch(
        &mut forged,
        "file:///pretend-std/src/lib.fe",
        "extern {\n    #[target_op(evm_callvalue)]\n    fn forged() -> u256\n}",
    );
    assert_rejected(
        &forged,
        file,
        "target operation declarations require the authorized standard library",
        "forged",
    );

    assert_source_rejected(
        GENERATED,
        "a target operation declaration must be handwritten",
        "mod generated with (Generator)",
    );

    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Native);
    for (source, caller) in [
        (manual, "read_call_value()"),
        (
            OPS.to_owned(),
            "mod call_value_binding with (CallValueBinding)",
        ),
    ] {
        let file = db.workspace().update(&mut db, ops.clone(), source);
        assert_clean(&db, file);
        let Err(LowerError::Analysis(diag)) = lower(&db, find_func(&db, file, "callvalue")) else {
            panic!("expected an unavailable target diagnostic for a reached call");
        };
        assert_eq!(
            diag.message,
            "EVM CALLVALUE is unavailable for this compilation target"
        );
        let span = diag.primary_span().expect("call span");
        assert_eq!(span.file, file);
        assert_eq!(
            &file.text(&db)[std::ops::Range::<usize>::from(span.range)],
            caller
        );
    }

    let workspace = Url::parse("file:///source-workspace/").unwrap();
    let std = workspace.join("std/").unwrap();
    touch(
        &mut db,
        std.join("fe.toml").unwrap().as_str(),
        "[ingot]\nname = \"std\"\nversion = \"0.1.0\"\n",
    );
    let file = touch(
        &mut db,
        std.join("src/lib.fe").unwrap().as_str(),
        "extern {\n    #[target_op(evm_callvalue)]\n    fn source_binding() -> u256\n}",
    );
    let graph = db.dependency_graph();
    graph.register_workspace_member(
        &mut db,
        &workspace,
        WorkspaceMemberRecord {
            name: "std".into(),
            version: None,
            path: "std".into(),
            url: std.clone(),
        },
    );
    graph.register_root_ingot(&mut db, &std);
    assert_clean(&db, file);
    assert_eq!(
        target_operation(&db, find_func(&db, file, "source_binding")),
        Some(Ok(TargetOperation::EvmCallvalue))
    );
}

fn touch(db: &mut DriverDataBase, url: &str, source: &str) -> File {
    db.workspace()
        .update(db, Url::parse(url).unwrap(), source.to_owned())
}

fn assert_clean(db: &DriverDataBase, file: File) {
    let diags = db.run_on_top_mod(db.top_mod(file));
    assert!(!diags.has_errors(db), "{}", diags.format_diags(db));
}

fn assert_source_rejected(source: &str, message: &str, site: &str) {
    let mut db = DriverDataBase::default();
    let file = touch(
        &mut db,
        "builtin-std:/src/target_operation_probe.fe",
        source,
    );
    assert_rejected(&db, file, message, site);
}

fn assert_rejected(db: &DriverDataBase, file: File, message: &str, site: &str) {
    let diags = db.run_on_top_mod(db.top_mod(file));
    let errors: Vec<_> = diags
        .finalize(db)
        .into_iter()
        .filter(|diag| diag.severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{}", diags.format_diags(db));
    assert_eq!(errors[0].message, message);
    let span = errors[0].primary_span().expect("declaration span");
    assert_eq!(span.file, file);
    assert_eq!(
        &file.text(db)[std::ops::Range::<usize>::from(span.range)],
        site
    );
}

fn find_func<'db>(db: &'db DriverDataBase, file: File, name: &str) -> Func<'db> {
    db.top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .find(|func| func.name(db).to_opt().is_some_and(|id| id.data(db) == name))
        .unwrap_or_else(|| panic!("missing function {name}"))
}

fn lower<'db>(db: &'db DriverDataBase, func: Func<'db>) -> Result<RuntimeBody<'db>, LowerError> {
    let key = root_semantic_instance_key(db, BodyOwner::Func(func, None)).unwrap();
    let semantic = SemanticInstance::new(db, key);
    let key = RuntimeInstanceKey::new(db, RuntimeInstanceSource::Semantic(semantic), vec![], false);
    lower_to_rmir(db, get_or_build_runtime_instance(db, key))
}
