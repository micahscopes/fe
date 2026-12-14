use common::{
    InputDb,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use url::Url;

#[test]
fn module_type_fragment_error_points_to_its_writer() {
    let source = r#"use core::meta::{Code, Generate, Item, Ty}

const fn inner<T>() -> Code<Ty> {
    quote type { T }
}
const fn outer<T>() -> Code<Ty> {
    let fragment = inner<T>()
    quote type { ${fragment} }
}

struct Provider {}
impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let t = outer<u8>()
        quote { pub type S = ${t} }
    }
}

pub mod made with (Provider)
"#;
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
    assert!(report.contains("error[2-0002]"), "{report}");
    assert!(
        report.contains("module_fragment_origin.fe:4:18"),
        "{report}"
    );
    assert!(
        report.contains("the fragment is spliced at file:///module_fragment_origin.fe:15:30"),
        "{report}"
    );
    assert!(report.contains("module requested here"), "{report}");
}
