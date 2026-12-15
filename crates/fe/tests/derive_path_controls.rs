use std::{fs, process::Command};

use common::{
    InputDb,
    diagnostics::Severity,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use driver::{DriverDataBase, generation::prepare_file};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

const PATHS: &str = include_str!("derive_path_controls/paths.fe");
const R3: &str = include_str!("derive_path_controls/r3_slot_keying.fe");

fn record(case: &str, outcome: &str) {
    println!("derive-control {case} {outcome:?}");
}

fn outcome(case: &str, imports: &str, prepare: &str, read: &str) -> Result<String, String> {
    let source = PATHS
        .replace(
            "use ingot::Arity",
            &format!("use ingot::Arity\n        {imports}"),
        )
        .replace("PREPARE", prepare)
        .replace("READ", read);
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let url = Url::parse(&format!("file:///derive-path-controls/{case}.fe")).unwrap();
    let file = db.workspace().update(&mut db, url, source);
    match prepare_file(&mut db, file) {
        Ok(true) => {}
        Ok(false) => panic!("{case}: a derive request must be prepared"),
        Err(error) => {
            return Err(format!(
                "preparation: {}\n{}",
                error.cause,
                error.located(&db)
            ));
        }
    }
    let module = db.top_mod(file);
    let ingot = module.ingot(&db);
    let diagnostics = db.run_on_ingot(ingot);
    if diagnostics.has_errors(&db) {
        return Err(format!("HIR: {}", diagnostics.format_diags(&db)));
    }
    let diagnostics = db.mir_diagnostics_for_ingot(ingot);
    if diagnostics
        .iter()
        .any(|item| item.severity == Severity::Error)
    {
        return Err(format!(
            "semantic: {}",
            db.format_complete_diagnostics(&diagnostics)
        ));
    }
    let answer = module
        .all_funcs(&db)
        .iter()
        .copied()
        .find(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "answer")
        })
        .expect("fixture must have an answer");
    let owner = BodyOwner::Func(answer, None);
    let result = eval_body_owner_const_with_args(
        &db,
        owner,
        GenericSubst::for_body_owner(&db, owner, Vec::new()),
        Vec::new(),
    );
    match result.outcome {
        EvalOutcome::Ready(value) => Ok(value.pretty_print(&db)),
        other => panic!("{case}: failed to evaluate answer: {other:?}"),
    }
}

#[test]
fn existing_derive_paths_keep_their_meaning() {
    for (case, read, declarations) in [
        (
            "literal_super",
            "super::N",
            [
                "writer::N",
                "writer::provider::N",
                "destination::N",
                "destination::subject::N",
            ],
        ),
        (
            "literal_self",
            "self::local()",
            [
                "writer::local",
                "writer::provider::local",
                "destination::local",
                "destination::subject::local",
            ],
        ),
    ] {
        match outcome(case, "", "", read) {
            Ok(value) => {
                let name = match value.as_str() {
                    "3" => declarations[0],
                    "5" => declarations[1],
                    "7" => declarations[2],
                    "9" => declarations[3],
                    _ => panic!("{case}: no declaration produces {value}"),
                };
                record(case, &format!("selected {name}, value {value}"));
            }
            Err(diagnostics) => {
                assert!(diagnostics.contains(read), "{case}: {diagnostics}");
                record(case, &diagnostics);
            }
        }
    }

    for (case, imports, prepare, read, expected, selected) in [
        (
            "field_hole",
            "use core::meta::field",
            "let selected = field(ty, 0)",
            "self.${selected}",
            "11",
            "destination::subject::Data::n",
        ),
        (
            "type_hole",
            "use core::meta::type_of",
            "let selected = type_of<ItemType>()",
            "<${selected} as ingot::Value>::value()",
            "5",
            "writer::provider::ItemType",
        ),
    ] {
        let value = outcome(case, imports, prepare, read).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(value, expected, "{case}");
        record(case, &format!("selected {selected}, value {value}"));
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("r3_slot_keying.fe");
    fs::write(&path, R3).unwrap();
    let output = Command::new("timeout")
        .args([
            "120",
            "prlimit",
            "--as=12000000000",
            "--",
            env!("CARGO_BIN_EXE_fe"),
            "test",
        ])
        .arg(&path)
        .env("NO_COLOR", "1")
        .output()
        .expect("run the r3 control");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let transcript = format!("{stdout}\n{stderr}");
    assert!(
        output.status.success()
            && transcript.lines().any(|line| {
                line.starts_with("PASS ")
                    && line.split_whitespace().last() == Some("six_from_two_sites")
            })
            && transcript.contains("test result: ok. 1 passed; 0 failed"),
        "r3 status {:?}\n{stdout}\n{stderr}",
        output.status
    );
    record("r3_slot_keying", "PASS six_from_two_sites, value 6");
}
