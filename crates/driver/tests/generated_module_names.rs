use std::path::Path;

use common::{
    InputDb,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{prepare_file, prepare_ingots},
    init_ingot,
};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn check(source: &str, expected: Result<&str, &str>) {
    let parse_errors = parser::parse_source_file(source, parser::RecoveryMode::Recover).1;
    assert!(parse_errors.is_empty(), "{parse_errors:?}\n{source}");
    let mut db = new_db();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated-module-names/input.fe").unwrap(),
        source.into(),
    );
    let diagnostics = match prepare_file(&mut db, file) {
        Ok(_) => diagnostics(&db, file),
        Err(error) => error.located(&db).to_string(),
    };
    assert_result(&db, file, &diagnostics, expected, source);
}

fn diagnostics(db: &DriverDataBase, file: File) -> String {
    db.run_on_ingot(db.top_mod(file).ingot(db)).format_diags(db)
}

fn assert_result(
    db: &DriverDataBase,
    file: File,
    diagnostics: &str,
    expected: Result<&str, &str>,
    source: &str,
) {
    match expected {
        Ok(value) => {
            assert!(diagnostics.is_empty(), "{diagnostics}\n{source}");
            let answer = db
                .top_mod(file)
                .all_funcs(db)
                .iter()
                .copied()
                .find(|func| {
                    func.name(db)
                        .to_opt()
                        .is_some_and(|name| name.data(db) == "answer")
                })
                .unwrap();
            let owner = BodyOwner::Func(answer, None);
            let result = eval_body_owner_const_with_args(
                db,
                owner,
                GenericSubst::for_body_owner(db, owner, Vec::new()),
                Vec::new(),
            );
            match result.outcome {
                EvalOutcome::Ready(actual) => {
                    assert_eq!(actual.pretty_print(db), value, "{source}");
                }
                other => panic!("unexpected evaluation outcome {other:?}\n{source}"),
            }
        }
        Err(message) => assert!(diagnostics.contains(message), "{diagnostics}\n{source}"),
    }
}

fn module_source(support: &str, body: &str, consumer: &str) -> String {
    format!(
        "
use core::meta::{{Code, Generate, Item, empty, ident_of}}
{support}
pub struct Provider {{}}
impl Generate for Provider {{
    const fn generate() -> Code<Item> {{
        {body}
    }}
}}
pub mod numbers with (Provider)
{consumer}
"
    )
}

const WRITER: &str = r#"
pub mod w {
    use core::meta::{Code, Item, ident_of}
    const N: u256 = 3

    pub const fn get_item() -> Code<Item> {
        let n = ident_of([78])
        quote { pub const fn get() -> u256 { REFERENCE } }
    }
}
"#;

fn constant_case(writer_import: &str, neighbor: &str, consumer: &str) -> String {
    module_source(
        &format!("{writer_import}\nconst N: u256 = 40"),
        &format!(
            "let getter = w::get_item()
             quote {{
                 const marker: u8 = 0
                 {neighbor}
                 ${{getter}}
             }}"
        ),
        consumer,
    )
}

#[test]
fn private_constants_retain_their_writer() {
    let literal = WRITER.replace("REFERENCE", "N");
    let computed = WRITER.replace("REFERENCE", "${n}");
    let answer = "const fn answer() -> u256 { numbers::get() }";
    let neighbor = "pub const N: u256 = 9";

    check(&constant_case(&literal, neighbor, answer), Ok("3"));
    check(&constant_case(&literal, "", answer), Ok("3"));
    check(&constant_case(&computed, neighbor, answer), Ok("9"));
    check(
        &constant_case(&computed, "", answer),
        Err("undefined variable `N`"),
    );
    check(
        &constant_case(&literal, neighbor, "const fn answer() -> u256 { w::N }"),
        Err("`N` is not visible"),
    );
    check(
        "const N: u256 = 40\nmod ordinary { const fn get() -> u256 { N } }",
        Err("undefined variable `N`"),
    );
}

fn write_package(directory: &Path, manifest: &str, source: &str) -> Url {
    let src = directory.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(directory.join("fe.toml"), manifest).unwrap();
    std::fs::write(src.join("lib.fe"), source).unwrap();
    Url::from_directory_path(directory.canonicalize().unwrap()).unwrap()
}

#[test]
fn private_constants_retain_their_writer_across_packages() {
    let temp = tempfile::tempdir().unwrap();
    for (index, (reference, consumer, expected)) in [
        ("N", "numbers::get()", Ok("3")),
        ("${n}", "numbers::get()", Ok("9")),
        ("N", "w::N", Err("`N` is not visible")),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = temp.path().join(index.to_string());
        write_package(
            &dir.join("writer"),
            "[ingot]\nname = \"writer\"\nversion = \"0.1.0\"\n",
            &WRITER.replace("REFERENCE", reference),
        );
        let source = constant_case(
            "use writer::w",
            "pub const N: u256 = 9",
            &format!("const fn answer() -> u256 {{ {consumer} }}"),
        );
        let app = write_package(
            &dir.join("app"),
            "[ingot]\nname = \"app\"\nversion = \"0.1.0\"\n\
             [dependencies]\nwriter = { path = \"../writer\" }\n",
            &source,
        );
        let mut db = new_db();
        assert!(!init_ingot(&mut db, &app));
        let file = db
            .workspace()
            .get(&db, &app.join("src/lib.fe").unwrap())
            .unwrap();
        let diagnostics = match prepare_ingots(&mut db, std::slice::from_ref(&app)) {
            Ok(_) => diagnostics(&db, file),
            Err(error) => error.located(&db).to_string(),
        };
        assert_result(&db, file, &diagnostics, expected, &source);
    }
}

const ROW: &str = "pub struct Row { pub n: u8 }";
const MAKE_ROW: &str = "pub const fn mk() -> Row { Row { n: 1 } }";

fn row_answer(row_type: &str) -> String {
    format!(
        "const fn answer() -> u8 {{\n\
             let row: {row_type} = numbers::mk()\n\
             row.n\n\
         }}"
    )
}

#[test]
fn quoted_declarations_bind_only_their_fragment() {
    let joined = format!("quote {{\n{MAKE_ROW}\n{ROW}\n}}");
    let split = format!("let maker = quote {{ {MAKE_ROW} }}\nquote {{\n{ROW}\n${{maker}}\n}}");
    for (body, row_type, expected) in [
        (&joined, "numbers::Row", Ok("1")),
        (&joined, "Row", Err("type mismatch")),
        (&split, "Row", Ok("1")),
        (&split, "numbers::Row", Err("type mismatch")),
    ] {
        check(&module_source(ROW, body, &row_answer(row_type)), expected);
    }
    check(
        &module_source("", &split, &row_answer("numbers::Row")),
        Err("`Row` is not found"),
    );

    let explicit_maker = MAKE_ROW.replace("Row", "${r}");
    let setup = format!(
        "let r = ident_of([82, 111, 119])
         let maker = quote {{ {explicit_maker} }}
         let blank = empty<Item>()"
    );
    for composition in [
        format!("quote {{\n{ROW}\n${{maker}}\n}}"),
        format!("quote {{\n${{maker}}\n${{blank}}\n{ROW}\n}}"),
        format!(
            "let group = quote {{\n{ROW}\n${{blank}}\n}}\nquote {{\nconst marker: u8 = 0\n${{maker}}\n${{group}}\n}}"
        ),
    ] {
        let body = format!("{setup}\n{composition}");
        for writer in ["", ROW] {
            check(
                &module_source(writer, &body, &row_answer("numbers::Row")),
                Ok("1"),
            );
        }
    }

    let nested = format!(
        "quote {{
            {ROW}
            pub mod inner {{
                {MAKE_ROW}
                {ROW}
                pub const fn writer() -> u256 {{ N }}
            }}
            const N: u256 = 9
        }}"
    );
    check(
        &module_source(
            "const N: u256 = 3",
            &nested,
            "const fn answer() -> u256 {
                let row: numbers::inner::Row = numbers::inner::mk()
                row.n as u256 + numbers::inner::writer()
            }",
        ),
        Ok("4"),
    );
}

const PACKET: &str = "pub struct ${p} { pub value: u256 }";
const PACKET_IMPL: &str = "impl ${p} { pub const fn ${read}(self) -> u256 { self.value } }";
const PACKET_NAMES: &str = "
let p = ident_of([80, 97, 99, 107, 101, 116])
let read = ident_of([114, 101, 97, 100])
";

#[test]
fn explicit_paths_use_ordinary_destination_scopes() {
    let helpers = format!(
        "const fn packet() -> Code<Item> {{
             {PACKET_NAMES}
             quote {{ {PACKET} }}
         }}
         const fn methods() -> Code<Item> {{
             {PACKET_NAMES}
             quote {{ {PACKET_IMPL} }}
         }}"
    );
    let direct = "const fn answer() -> u256 { let p = numbers::Packet { value: 19 }\n p.read() }";
    check(
        &module_source(
            "",
            &format!("{PACKET_NAMES}\nquote {{\n{PACKET}\n{PACKET_IMPL}\n}}"),
            direct,
        ),
        Ok("19"),
    );
    let split = "
        let decl = packet()
        let methods = methods()
        let blank = empty<Item>()
    ";
    for fragments in ["${decl}\n${methods}", "${methods}\n${blank}\n${decl}"] {
        let body = format!("{split}\nquote {{\nconst marker: u8 = 0\n{fragments}\n}}");
        check(&module_source(&helpers, &body, direct), Ok("19"));
    }

    let child = "pub mod ops { pub const fn mk() -> PATH { PATH { value: 19 } } }";
    let nested = |module: &str| {
        format!(
            "{PACKET_NAMES}
             {split}
             let child = quote {{ {module} }}
             quote {{
                 const marker: u8 = 0
                 ${{methods}}
                 ${{child}}
                 ${{decl}}
             }}"
        )
    };
    check(
        &module_source(
            &helpers,
            &nested(&child.replace("PATH", "super::${p}")),
            "const fn answer() -> u256 { numbers::ops::mk().read() }",
        ),
        Ok("19"),
    );
    check(
        &module_source(
            &helpers,
            &nested(&format!(
                "pub mod outer {{ {} }}",
                child.replace("PATH", "super::super::${p}")
            )),
            "const fn answer() -> u256 { numbers::outer::ops::mk().read() }",
        ),
        Ok("19"),
    );
    check(
        &module_source(&helpers, &nested(&child.replace("PATH", "${p}")), ""),
        Err("`Packet` is not found"),
    );

    for (visibility, expected) in [("pub", Ok("19")), ("", Err("`value` is not visible"))] {
        let body = format!(
            "let c = ident_of([99, 104, 105, 108, 100])
             quote {{
                 pub mod child {{ {visibility} const value: u256 = 19 }}
                 pub const fn get() -> u256 {{ ${{c}}::value }}
             }}"
        );
        check(
            &module_source("", &body, "const fn answer() -> u256 { numbers::get() }"),
            expected,
        );
    }
}
