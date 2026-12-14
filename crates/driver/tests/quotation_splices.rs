use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

fn load(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{name}: {errors:?}");
    let url = Url::parse(&format!("file:///quotation-splices/{name}.fe")).unwrap();
    db.workspace().touch(db, url, Some(source.into()))
}

fn diagnostics(db: &DriverDataBase, file: File) -> String {
    let ingot = db.top_mod(file).ingot(db);
    let hir = db.run_on_ingot(ingot);
    if hir.has_errors(db) {
        return hir.format_diags(db);
    }
    let semantic = db.mir_diagnostics_for_ingot(ingot);
    assert!(
        semantic
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{}",
        db.format_complete_diagnostics(&semantic),
    );
    String::new()
}

fn assert_site(diagnostics: &str, name: &str, source: &str, splice: usize) {
    let operand = splice + "${".len();
    let prefix = &source[..operand];
    let line = prefix.lines().count();
    let column = operand - prefix.rfind('\n').unwrap();
    assert!(
        diagnostics.contains(&format!("{name}.fe:{line}:{column}")),
        "{diagnostics}"
    );
}

#[test]
fn quotation_splices_check_own_operand_categories() {
    let nominal = r#"
use core::meta::{Code, Expr, Item}

struct Value {}

const fn unused(_ value: Value) {
    let scalar: u256 = 7
    let declarations: Code<Item> = quote { fn generated() {} }
    let _fragment: Code<Expr> = quote { ${EXPRESSION} }
    let _items: Code<Item> = quote { ${ITEMS} }
}

"#;
    let selector = r#"
use core::derive::Derive
use core::meta::{Code, Expr, Item, Type, field, field_binding, type_of, type_pat, variant, variant_field, variant_pat}

trait Read { const fn read() -> u256 }
struct Subject {}
struct Other { value: bool }
enum Choice { Payload(u256) }
struct Provider {}

const fn expression<T>(_ input: own T) -> Code<Expr> {
    quote { ${input} }
}

impl Derive<trait Read> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let projected = field(type_of<Other>(), 0)
        let other = Other { value: true }
        let _unused: Code<Expr> = CHECK
        let shape = type_pat(type_of<Other>(), 0)
        let bound = field_binding(projected, 0)
        let position = field(type_of<(u256, bool)>(), 0)
        let variant_handle = variant(type_of<Choice>(), 0)
        let variant_pattern = variant_pat(variant_handle, 1)
        let variant_bound = field_binding(variant_field(variant_handle, 0), 1)
        let fragment: Code<Expr> = FRAGMENT
        quote {
            const fn read() -> u256 {
                let value: u256 = 29
                ${fragment}
            }
        }
    }
}
impl Read for Subject with (Provider)

const fn answer() -> u256 { <Subject as Read>::read() }
"#;

    let structural = r#"quote {
        let record = Other { ${projected}: true }
        let Other { ${projected}: named } = record
        let ${shape} = record
        let tuple = (29 as u256, false)
        let payload = Choice::Payload(tuple.${position})
        if record.${projected} && named && ${bound} {
            match payload { ${variant_pattern} => ${variant_bound} }
        } else { 0 }
    }"#;

    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();

    for (name, expr, items) in [
        ("both", "value", "value"),
        ("expression", "value", "declarations"),
        ("items", "scalar", "value"),
        ("repaired", "scalar", "declarations"),
    ] {
        let source = nominal.replace("EXPRESSION", expr).replace("ITEMS", items);
        let file = load(&mut db, name, &source);
        let diags = diagnostics(&db, file);
        let expected_count = usize::from(expr == "value") + usize::from(items == "value");
        assert_eq!(diags.matches("error[").count(), expected_count, "{diags}");
        assert_eq!(
            diags.matches("error[8-0165]").count(),
            expected_count,
            "{diags}"
        );
        for (position, operand) in [("_fragment", expr), ("_items", items)] {
            if operand == "value" {
                let start = source.find(position).unwrap();
                let splice = start + source[start..].find("${value}").unwrap();
                assert_site(&diags, name, &source, splice);
            }
        }
    }

    let missing = nominal
        .replace("EXPRESSION", "missing")
        .replace("ITEMS", "value");
    let file = load(&mut db, "failed_operand", &missing);
    let diags = diagnostics(&db, file);
    assert_eq!(diags.matches("error[").count(), 2, "{diags}");
    assert_eq!(diags.matches("error[8-0165]").count(), 1, "{diags}");
    assert_eq!(diags.matches("error[8-0012]").count(), 1, "{diags}");
    assert_site(
        &diags,
        "failed_operand",
        &missing,
        missing.find("${value}").unwrap(),
    );

    for (name, fragment, extra, expected) in [
        ("bare_and_nominal", "quote { ${projected} }", true, None),
        ("nominal_only", "quote(value) { value + 0 }", true, None),
        ("bare", "quote { ${projected} }", false, None),
        ("writer", "quote { value + 0 }", false, None),
        ("open", "quote(value) { value + 0 }", false, Some("29")),
        ("scalar", "quote { ${13 as u256} }", false, Some("13")),
        ("generic", "expression<u256>(13)", false, Some("13")),
        ("structural", structural, false, Some("29")),
        (
            "generic_nominal",
            "expression<Subject>(Subject {})",
            false,
            None,
        ),
    ] {
        let source = selector.replace("FRAGMENT", fragment).replace(
            "CHECK",
            if extra {
                "quote { ${other} }"
            } else {
                "quote { 0 }"
            },
        );
        let file = load(&mut db, name, &source);
        let bare = fragment == "quote { ${projected} }";
        if bare || extra {
            let diags = prepare_file(&mut db, file).unwrap_err().located(&db);
            assert_eq!(
                diags.matches("error[8-0165]").count(),
                usize::from(bare) + usize::from(extra),
                "{diags}"
            );
            if bare {
                assert!(
                    diags.contains("a reflected field needs a projection"),
                    "{diags}"
                );
                assert_site(&diags, name, &source, source.find("${projected}").unwrap());
            }
            if extra {
                assert_site(&diags, name, &source, source.find("${other}").unwrap());
            }
            continue;
        }
        if name == "generic_nominal" {
            let diags = prepare_file(&mut db, file).unwrap_err().located(&db);
            assert!(
                diags.contains("expression quotation hole requires"),
                "{diags}"
            );
            assert!(
                !diags.contains("normalized body verification failed"),
                "{diags}"
            );
            assert_site(&diags, name, &source, source.find("${input}").unwrap());
            continue;
        }
        let prepared = prepare_file(&mut db, file).unwrap();
        assert!(prepared);
        let diags = diagnostics(&db, file);
        if let Some(expected) = expected {
            assert!(diags.is_empty(), "{diags}");
            let func = db
                .top_mod(file)
                .all_funcs(&db)
                .iter()
                .copied()
                .find(|func| {
                    func.name(&db)
                        .to_opt()
                        .is_some_and(|name| name.data(&db) == "answer")
                })
                .unwrap();
            let owner = BodyOwner::Func(func, None);
            let outcome = eval_body_owner_const_with_args(
                &db,
                owner,
                GenericSubst::for_body_owner(&db, owner, Vec::new()),
                Vec::new(),
            )
            .outcome;
            let EvalOutcome::Ready(value) = outcome else {
                panic!("{outcome:?}");
            };
            assert_eq!(value.pretty_print(&db), expected);
        } else {
            assert_eq!(diags.matches("error[").count(), 1, "{diags}");
            assert_eq!(diags.matches("error[8-0012]").count(), 1, "{diags}");
        }
    }
}
