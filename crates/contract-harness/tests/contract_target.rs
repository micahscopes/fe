use codegen::{OptLevel, emit_module_sonatina_bytecode};
use common::{InputDb, file::File};
use driver::DriverDataBase;
use fe_contract_harness::{
    ExecutionOptions, HarnessError, RevertData, RuntimeInstance, U256, bytes_to_u256,
};
use url::Url;

const COUNTER: &str = r#"
msg Commands {
    #[selector = 1]
    Add -> u32,
    #[selector = 2]
    Read -> u32,
}

pub contract Counter {
    mut count: u32,
    recv Commands {
        #[payable]
        Add -> u32 uses (mut count) {
            count += 1
            count
        }
        Read -> u32 uses (count) { count }
    }
}
"#;

fn deploy(db: &DriverDataBase, source: File) -> RuntimeInstance {
    let module = db.top_mod(source);
    let diagnostics = db.run_on_top_mod(module);
    assert!(diagnostics.is_empty(), "{}", diagnostics.format_diags(db));
    let images = emit_module_sonatina_bytecode(db, module, OptLevel::default(), Some("Counter"))
        .expect("emit the counter");
    RuntimeInstance::deploy(&hex::encode(&images["Counter"].deploy)).expect("deploy the counter")
}

#[test]
fn changing_only_the_fe_entry_rule_changes_the_same_contract() {
    let mut db = DriverDataBase::default();
    let source = db.workspace().touch(
        &mut db,
        Url::parse("file:///counter.fe").unwrap(),
        Some(COUNTER.to_owned()),
    );
    let target = Url::parse("builtin-std:/src/evm/effects.fe").unwrap();
    let host = db.workspace().get(&db, &target).unwrap();
    let original = host.text(&db).to_owned();
    let limited = original.replace(
        "if !payable &&",
        "if (!payable || self.value().as_wei() > 1) &&",
    );
    assert_ne!(original, limited);

    // Reuse the database across both edits. A cached entry must track its
    // Fe implementation even when no client declaration changes.
    for (policy, accepts_two) in [
        (original.as_str(), true),
        (limited.as_str(), false),
        (original.as_str(), true),
    ] {
        db.workspace()
            .update(&mut db, target.clone(), policy.to_owned());
        assert_eq!(host.text(&db), policy);
        let mut counter = deploy(&db, source);
        let options = ExecutionOptions::default();
        counter.fund_account(options.caller, U256::from(100));
        let mut call = |selector: u32, value: u64| {
            let options = ExecutionOptions {
                value: U256::from(value),
                ..options
            };
            match counter.call_raw(&selector.to_be_bytes(), options) {
                Ok(result) => Some(bytes_to_u256(&result.return_data).unwrap()),
                Err(HarnessError::Revert(RevertData(bytes))) if bytes.is_empty() => None,
                Err(error) => panic!("unexpected call result: {error:?}"),
            }
        };
        assert_eq!(call(1, 1), Some(U256::from(1)));
        assert_eq!(call(1, 2), accepts_two.then_some(U256::from(2)));
        assert_eq!(call(2, 1), None);
        assert_eq!(
            call(2, 0),
            Some(U256::from(if accepts_two { 2 } else { 1 }))
        );
    }
}

#[test]
fn the_fe_abi_selects_between_a_method_and_the_fallback() {
    let mut db = DriverDataBase::default();
    let source = db.workspace().touch(
        &mut db,
        Url::parse("file:///counter.fe").unwrap(),
        Some(
            r#"
msg Commands {
    #[selector = 0x12345600]
    Hit -> u32,
}

pub contract Counter {
    recv {
        Commands::Hit {} -> u32 { 17 }
        _ {}
    }
}
"#
            .to_owned(),
        ),
    );

    // Change only how this ABI interprets the prefix. An input too short to
    // contain a selector must still take the fallback rather than be padded.
    let target = Url::parse("builtin-std:/src/abi/sol.fe").unwrap();
    let abi = db.workspace().get(&db, &target).unwrap();
    let original = abi.text(&db).to_owned();
    let flipped = original.replace("(prefix >> 224)", "((prefix >> 224) ^ 1)");
    assert_ne!(original, flipped);

    for (policy, suffix) in [
        (original.as_str(), 0),
        (flipped.as_str(), 1),
        (original.as_str(), 0),
    ] {
        db.workspace()
            .update(&mut db, target.clone(), policy.to_owned());
        let mut counter = deploy(&db, source);
        let mut read = |input: &[u8]| {
            counter
                .call_raw(input, ExecutionOptions::default())
                .expect("call the counter")
                .return_data
        };
        assert!(read(&[0x12, 0x34, 0x56]).is_empty());
        assert!(read(&[0x12, 0x34, 0x56, suffix ^ 1]).is_empty());
        let reply = read(&[0x12, 0x34, 0x56, suffix]);
        assert_eq!(reply.len(), 32);
        assert_eq!(bytes_to_u256(&reply).unwrap(), U256::from(17));
    }
}
