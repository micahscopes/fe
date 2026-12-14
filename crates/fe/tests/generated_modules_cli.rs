use std::{fs, path::Path, process::Command};

use fe_web::model::{DocIndex, DocVisibility};
use parser::{RecoveryMode, SyntaxKind, SyntaxNode, parse_source_file};
use protobuf::Message;
use scip::types::{Index, SymbolRole};
use serde_json::Value;
use tempfile::tempdir;

mod generated_modules_support;
use generated_modules_support::{assert_ok, run_fe_command, write_package};

const SOURCE: &str = include_str!("generated_modules_support/arithmetic.fe");
const HEADER: &str = "pub mod numbers with (Arithmetic)\n";
const CONTRACT: &str = r#"
msg AnswerMsg {
    #[selector = sol("get()")]
    Get {} -> u256,
}

pub contract AnswerBox {
    recv AnswerMsg {
        Get {} -> u256 { answer() }
    }
}
"#;

fn run_fe(args: &[&str]) -> std::process::Output {
    let mut command = Command::new("timeout");
    command.args([
        "120",
        "prlimit",
        "--as=12000000000",
        "--",
        env!("CARGO_BIN_EXE_fe"),
    ]);
    run_fe_command(&mut command, args)
}

fn check(path: &str) {
    let out = run_fe(&["check", "--color", "never", path]);
    assert_ok("fe check", &out);
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn test(path: &str) {
    let out = run_fe(&["test", path]);
    assert_ok("fe test", &out);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("test result: ok. 1 passed; 0 failed"),
        "{stdout}"
    );
}

fn source_range(source: &str, pattern: &str, name: &str) -> [i32; 3] {
    let offset = source.find(pattern).unwrap() + pattern.find(name).unwrap();
    let before = &source[..offset];
    let line = before.bytes().filter(|&b| b == b'\n').count() as i32;
    let col = before.rsplit('\n').next().unwrap().len() as i32;
    [line, col, col + name.len() as i32]
}

fn lsif_ranges(entries: &[Value], result: &Value, document: &Value) -> Vec<[i32; 3]> {
    entries
        .iter()
        .filter(|edge| {
            edge["label"] == "item" && edge["outV"] == *result && edge["document"] == *document
        })
        .flat_map(|edge| edge["inVs"].as_array().unwrap())
        .map(|id| {
            let range = entries.iter().find(|entry| entry["id"] == *id).unwrap();
            assert_eq!(range["label"], "range");
            assert_eq!(range["start"]["line"], range["end"]["line"]);
            [
                range["start"]["line"].as_i64().unwrap() as i32,
                range["start"]["character"].as_i64().unwrap() as i32,
                range["end"]["character"].as_i64().unwrap() as i32,
            ]
        })
        .collect()
}

fn lsif_edge(entries: &[Value], label: &str, key: &str, id: &Value) -> Value {
    let edges: Vec<_> = entries
        .iter()
        .filter(|edge| edge["label"] == label && edge[key] == *id)
        .collect();
    assert_eq!(edges.len(), 1, "{label} with {key} {id}: {edges:?}");
    edges[0][if key == "inV" { "outV" } else { "inV" }].clone()
}

fn assert_indexes(package_file: &Path, doc_dir: &Path, lsif: &Path, scip: &Path, source: &str) {
    let docs_json: Value =
        serde_json::from_slice(&fs::read(doc_dir.join("docs.json")).unwrap()).unwrap();
    let docs: DocIndex = serde_json::from_value(docs_json["index"].clone()).unwrap();
    let docs_occurrences = docs_json["scip"]["files"]["src/lib.fe"].as_array().unwrap();
    let entries: Vec<Value> = fs::read_to_string(lsif)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let index = Index::parse_from_bytes(&fs::read(scip).unwrap()).unwrap();
    let doc = index
        .documents
        .iter()
        .find(|doc| doc.relative_path == "src/lib.fe")
        .unwrap();
    let uri = url::Url::from_file_path(package_file.canonicalize().unwrap()).unwrap();
    let lsif_doc = entries
        .iter()
        .find(|entry| entry["label"] == "document" && entry["uri"] == uri.as_str())
        .unwrap();

    for (name, declaration, suffix) in [
        ("twice", "pub const fn twice", "."),
        ("LIMIT", "pub const LIMIT", ":"),
    ] {
        let path = format!("::numbers::{name}");
        let items: Vec<_> = docs
            .items
            .iter()
            .filter(|item| item.path.ends_with(&path))
            .collect();
        assert_eq!(items.len(), 1, "doc must expose one {path}");
        let item = items[0];
        assert_eq!(item.visibility, DocVisibility::Public);
        let origin = item
            .source
            .as_ref()
            .expect("documented member must have a source location");
        assert_eq!(origin.display_file, "lib.fe");
        let [line, ..] = source_range(source, declaration, name);
        assert_eq!(origin.line, line as u32 + 1);
        assert!(
            source.lines().nth(line as usize).unwrap()[origin.column as usize..].contains(name)
        );

        let definition = source_range(source, declaration, name);
        let reference = source_range(source, &format!("numbers::{name}"), name);
        let symbol_tail = format!("/numbers/{name}{suffix}");
        let symbols: Vec<_> = doc
            .symbols
            .iter()
            .filter(|info| info.symbol.ends_with(&symbol_tail) && info.display_name == name)
            .collect();
        assert_eq!(
            symbols.len(),
            1,
            "SCIP must expose one symbol under numbers for {name}"
        );
        let symbol = &symbols[0].symbol;
        for (range, is_definition) in [(definition, true), (reference, false)] {
            assert_eq!(
                doc.occurrences
                    .iter()
                    .filter(|occ| occ.symbol == *symbol
                        && occ.range == range
                        && ((occ.symbol_roles & SymbolRole::Definition as i32 != 0)
                            == is_definition))
                    .count(),
                1,
                "SCIP {symbol} at {range:?}"
            );
            let [line, start, end] = range;
            assert_eq!(
                docs_occurrences
                    .iter()
                    .filter(|occ| {
                        occ["sym"] == symbol.as_str()
                            && occ["line"] == line
                            && occ["cs"] == start
                            && occ["ce"] == end
                            && occ["def"].as_bool().unwrap_or(false) == is_definition
                    })
                    .count(),
                1,
                "docs navigation for {symbol} at {range:?}"
            );
        }

        let monikers: Vec<_> = entries
            .iter()
            .filter(|entry| {
                entry["label"] == "moniker"
                    && entry["identifier"]
                        .as_str()
                        .is_some_and(|id| id.ends_with(&path))
            })
            .collect();
        assert_eq!(monikers.len(), 1, "LSIF must expose one moniker for {path}");
        let result_set = lsif_edge(&entries, "moniker/attach", "inV", &monikers[0]["id"]);
        let def_result = lsif_edge(&entries, "textDocument/definition", "outV", &result_set);
        assert_eq!(
            lsif_ranges(&entries, &def_result, &lsif_doc["id"]),
            [definition]
        );
        let ref_result = lsif_edge(&entries, "textDocument/references", "outV", &result_set);
        let ranges = lsif_ranges(&entries, &ref_result, &lsif_doc["id"]);
        assert_eq!(
            ranges.iter().filter(|&&range| range == reference).count(),
            1,
            "LSIF reference for {path}: {ranges:?}"
        );
    }
}

#[test]
fn module_frontends_agree() {
    let temp = tempdir().unwrap();
    let file = temp.path().join("arithmetic.fe");
    let standalone = file.to_str().unwrap();
    fs::write(&file, SOURCE).unwrap();

    let first = run_fe(&["fmt", standalone]);
    assert_ok("first fe fmt", &first);
    assert!(
        first.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let formatted = fs::read_to_string(&file).unwrap();
    let second = run_fe(&["fmt", standalone]);
    assert_ok("second fe fmt", &second);
    assert!(
        second.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(fs::read(&file).unwrap(), formatted.as_bytes());

    let mut tree_sitter = tree_sitter::Parser::new();
    tree_sitter
        .set_language(&tree_sitter_fe::LANGUAGE.into())
        .unwrap();
    for source in [SOURCE, formatted.as_str()] {
        let (green, errors) = parse_source_file(source, RecoveryMode::Recover);
        assert!(errors.is_empty(), "compiler parse errors: {errors:?}");
        let root = SyntaxNode::new_root(green);
        assert!(
            root.descendants()
                .all(|node| node.kind() != SyntaxKind::Error)
        );
        let tree = tree_sitter.parse(source, None).unwrap();
        assert!(
            !tree.root_node().has_error(),
            "{}",
            tree.root_node().to_sexp()
        );
    }

    check(standalone);
    test(standalone);

    let package = temp.path().join("app");
    let package_file = package.join("src/lib.fe");
    let package_path = package.to_str().unwrap();
    let source = format!("{SOURCE}{CONTRACT}");
    write_package(&package, "app", &[], &[("src/lib.fe", &source)]);
    check(package_path);
    test(package_path);

    let out = temp.path().join("build");
    let docs = temp.path().join("docs");
    let lsif = temp.path().join("index.lsif");
    let scip = temp.path().join("index.scip");
    for args in [
        &["build", "--out-dir", out.to_str().unwrap(), package_path][..],
        &[
            "doc",
            package_path,
            "--output",
            docs.to_str().unwrap(),
            "json",
        ],
        &["lsif", package_path, "--output", lsif.to_str().unwrap()],
        &["scip", package_path, "--output", scip.to_str().unwrap()],
    ] {
        assert_ok(args[0], &run_fe(args));
    }
    assert!(!fs::read(out.join("AnswerBox.bin")).unwrap().is_empty());
    assert_indexes(&package_file, &docs, &lsif, &scip, &source);

    let removed = SOURCE.replace(HEADER, "");
    assert_ne!(removed, SOURCE);
    fs::write(&file, &removed).unwrap();
    let result = run_fe(&["check", "--color", "never", standalone]);
    assert_eq!(result.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&result.stderr);
    let errors: Vec<_> = stderr
        .lines()
        .filter(|line| line.starts_with("error["))
        .collect();
    assert_eq!(
        errors,
        ["error[2-0002]: `numbers` is not found"],
        "{stderr}"
    );
    let [line, col, _] = source_range(&removed, "numbers::twice", "numbers");
    assert!(
        stderr.contains(&format!("arithmetic.fe:{}:{}", line + 1, col + 1)),
        "{stderr}"
    );
}

#[test]
fn handwritten_declaration_lists_format_and_check() {
    let source = r#"
mod fixed {
    pub trait Service {
        const fn zero(self)->u256
        const fn first(self,_ x:u256)->u256
        const fn last(self,_ x:u256,_ y:bool,_ z:u256)->u256
    }
    pub trait NoMembers {}
    pub trait OnlyMember { const fn only(self)->u256 }
    pub struct Empty {}
    pub struct Single { pub x:u256 }
    pub struct Pair { pub x:u256,pub flag:bool }
    pub struct Record { pub x:u256,pub y:bool,pub z:u256 }
    pub enum One { First }
    pub enum Choice { First,Second(u256),Third { pub x:u256 } }
}

use fixed::Service
struct Device {}
impl Service for Device {
    const fn zero(self) -> u256 { 2 }
    const fn first(self, _ x: u256) -> u256 { x + 3 }
    const fn last(self, _ x: u256, _ y: bool, _ z: u256) -> u256 {
        if y { x + z } else { x }
    }
}
const fn result() -> u256 {
    let record = fixed::Record { x: 7, y: true, z: 11 }
    let a = Device {}
    let b = Device {}
    let c = Device {}
    a.zero() + b.first(record.x) + c.last(record.x, record.y, record.z)
}
static_assert(result() == 30)
"#;
    let temp = tempdir().unwrap();
    let file = temp.path().join("handwritten_declaration_lists.fe");
    fs::write(&file, source).unwrap();
    let path = file.to_str().unwrap();

    check(path);
    assert_ok(
        "format handwritten declaration lists",
        &run_fe(&["fmt", path]),
    );
    let formatted = fs::read_to_string(&file).unwrap();
    assert_ne!(formatted, source);
    assert_ok(
        "format handwritten declaration lists again",
        &run_fe(&["fmt", path]),
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), formatted);
    check(path);
}
