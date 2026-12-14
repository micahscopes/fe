use common::{
    InputDb,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use url::Url;

#[test]
fn module_type_fragment_error_points_to_its_writer() {
    let source = include_str!("fixtures/module_fragment_origin.fe");
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}");

    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let url = Url::parse("file:///module_fragment_origin.fe").unwrap();
    let file = db.workspace().update(&mut db, url, source.into());
    assert!(prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db))));

    let diagnostics = db.run_on_ingot(db.top_mod(file).ingot(&db));
    let report = diagnostics.format_diags(&db);
    assert_eq!(report.matches("error[").count(), 1, "{report}");
    assert!(
        report.contains("error[6-0003]: trait bound is not satisfied"),
        "{report}"
    );
    assert!(
        report.contains("`bool` doesn't implement `Name`"),
        "{report}"
    );
    assert!(
        report.contains("module_fragment_origin.fe:7:18"),
        "{report}"
    );
    assert!(
        report.contains("the fragment is spliced at file:///module_fragment_origin.fe:18:30"),
        "{report}"
    );
    assert!(
        report.contains("22 │ pub mod made with (Provider)"),
        "{report}"
    );
    assert_eq!(
        report.matches("module requested here").count(),
        1,
        "{report}"
    );
}
