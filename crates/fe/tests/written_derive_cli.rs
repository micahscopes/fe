//! CLI parity tests for written derive across fmt, check, build, test, doc, lsif, and scip.

use std::{fs, path::Path, process::Command};

use tempfile::tempdir;

fn fe_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fe")
}

fn run_fe(args: &[&str]) -> std::process::Output {
    Command::new(fe_bin())
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .unwrap_or_else(|err| panic!("failed to spawn fe {args:?}: {err}"))
}

fn run_fe_paths(args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(fe_bin())
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .unwrap_or_else(|err| panic!("failed to spawn fe {args:?}: {err}"))
}

fn assert_ok(label: &str, out: &std::process::Output) {
    assert!(
        out.status.success(),
        "{label} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

fn write_package(dir: &Path, name: &str, deps: &[(&str, &str)], files: &[(&str, &str)]) {
    fs::create_dir_all(dir.join("src")).expect("create src dir");
    let mut toml = format!("[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
    if !deps.is_empty() {
        toml.push_str("\n[dependencies]\n");
        for (dep_name, dep_path) in deps {
            toml.push_str(&format!("{dep_name} = {{ path = \"{dep_path}\" }}\n"));
        }
    }
    fs::write(dir.join("fe.toml"), toml).expect("write fe.toml");
    for (rel, content) in files {
        let full = dir.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(full, content).expect("write source");
    }
}

#[test]
fn cli_fmt_check_test_and_error_reporting_on_standalone_derive() {
    let temp = tempdir().expect("tempdir");
    let ok_path = temp.path().join("standalone_derive.fe");
    let source = r#"use core::derive::Derive
use core::meta::{Code, Expr, Item, Type, field, field_count}

pub trait Sum {
    const fn sum(self) -> u256
}

impl Sum for u256 {
    const fn sum(self) -> u256 {
        self
    }
}

pub struct SumDerive {}

impl Derive<trait Sum> for SumDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        var expr: Code<Expr> = quote { 0 }
        var i: usize = 0
        while i < field_count(ty) {
            let f = field(ty, i)
            expr = quote { ${expr} + self.${f}.sum() }
            i = i + 1
        }
        quote {
            const fn sum(self) -> u256 {
                ${expr}
            }
        }
    }
}

pub struct Pair {
    pub a: u256,
    pub b: u256,
}

impl Sum for Pair with (SumDerive)

#[test]
fn test_derived_sum() {
    let p = Pair { a: 19, b: 23 }
    assert(p.sum() == 42)
}
"#;
    fs::write(&ok_path, source).expect("write standalone derive");

    let fmt_out = run_fe_paths(&["fmt".as_ref(), ok_path.as_os_str()]);
    assert_ok("fe fmt standalone", &fmt_out);
    let fmt_check = run_fe_paths(&["fmt".as_ref(), "--check".as_ref(), ok_path.as_os_str()]);
    assert_ok("fe fmt --check standalone", &fmt_check);

    let check_out = run_fe_paths(&["check".as_ref(), ok_path.as_os_str()]);
    assert_ok("fe check standalone", &check_out);

    let test_out = run_fe_paths(&["test".as_ref(), ok_path.as_os_str()]);
    assert_ok("fe test standalone", &test_out);

    // Bumper error reports a located diagnostic on CLI.
    let bad_path = temp.path().join("requires_bumper.fe");
    let bad_source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, Where, empty}

pub trait Tag {
    const fn tag() -> u256
}

pub struct Prov {}

impl Derive<trait Tag> for Prov {
    const fn requires(_ ty: Type) -> Code<Where> {
        empty<Where>()
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            const fn tag() -> u256 {
                1
            }
        }
    }
}

pub struct Target {}

impl Tag for Target with (Prov)
"#;
    fs::write(&bad_path, bad_source).expect("write bumper fixture");
    let bad_out = run_fe_paths(&["check".as_ref(), bad_path.as_os_str()]);
    assert!(
        !bad_out.status.success(),
        "requires override must fail fe check"
    );
    let bad_stderr = String::from_utf8_lossy(&bad_out.stderr);
    assert!(
        bad_stderr.contains("requires") && bad_stderr.contains("where"),
        "expected located requires/where refusal on stderr:\n{bad_stderr}"
    );
}

#[test]
fn cli_check_build_test_doc_lsif_and_scip_on_cross_package_derive() {
    let temp = tempdir().expect("tempdir");
    let root = temp.path();

    write_package(
        &root.join("provider"),
        "provider",
        &[],
        &[(
            "src/lib.fe",
            r#"use core::derive::Derive
use core::meta::{Code, Expr, Item, Type, field, field_count}

pub trait Sum {
    const fn sum(self) -> u256
}

impl Sum for u256 {
    const fn sum(self) -> u256 {
        self
    }
}

pub struct SumDerive {}

impl Derive<trait Sum> for SumDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        var expr: Code<Expr> = quote { 0 }
        var i: usize = 0
        while i < field_count(ty) {
            let f = field(ty, i)
            expr = quote { ${expr} + self.${f}.sum() }
            i = i + 1
        }
        quote {
            const fn sum(self) -> u256 {
                ${expr}
            }
        }
    }
}
"#,
        )],
    );

    let app_dir = root.join("app");
    write_package(
        &app_dir,
        "app",
        &[("provider", "../provider")],
        &[(
            "src/lib.fe",
            r#"use provider::{Sum, SumDerive}

pub struct Pair {
    pub a: u256,
    pub b: u256,
}

impl Sum for Pair with (SumDerive)

msg SumMsg {
    #[selector = sol("get()")]
    Get {} -> u256,
}

pub contract SumBox {
    recv SumMsg {
        Get {} -> u256 {
            let p = Pair { a: 14, b: 28 }
            p.sum()
        }
    }
}

#[test]
fn test_cross_package_sum() {
    let p = Pair { a: 14, b: 28 }
    assert(p.sum() == 42)
}
"#,
        )],
    );

    let app_str = app_dir.to_str().expect("utf-8 app dir");
    let out_dir = root.join("build_out");
    let doc_dir = root.join("doc_out");
    let lsif_out = root.join("index.lsif");
    let scip_out = root.join("index.scip");

    assert_ok("fe check package", &run_fe(&["check", app_str]));
    assert_ok("fe test package", &run_fe(&["test", app_str]));
    assert_ok(
        "fe build package",
        &run_fe(&[
            "build",
            "--out-dir",
            out_dir.to_str().expect("utf-8"),
            app_str,
        ]),
    );
    assert_ok(
        "fe doc json package",
        &run_fe(&[
            "doc",
            app_str,
            "--output",
            doc_dir.to_str().expect("utf-8"),
            "json",
        ]),
    );
    assert!(
        doc_dir.join("docs.json").exists(),
        "docs.json should be created"
    );
    assert_ok(
        "fe lsif package",
        &run_fe(&[
            "lsif",
            app_str,
            "--output",
            lsif_out.to_str().expect("utf-8"),
        ]),
    );
    assert!(lsif_out.exists(), "lsif index should be created");
    assert_ok(
        "fe scip package",
        &run_fe(&[
            "scip",
            app_str,
            "--output",
            scip_out.to_str().expect("utf-8"),
        ]),
    );
    assert!(scip_out.exists(), "scip index should be created");
}

#[test]
fn cli_reports_the_broken_provider_alias_declaration_in_its_dependency() {
    let temp = tempdir().expect("tempdir");
    let dependency = temp.path().join("dependency");
    let client = temp.path().join("client");
    write_package(
        &dependency,
        "dependency",
        &[],
        &[("src/lib.fe", "pub type Broken = MissingAliasBody\n")],
    );
    write_package(
        &client,
        "client",
        &[("dependency", "../dependency")],
        &[(
            "src/lib.fe",
            "trait Family {}\nstruct Subject {}\ntype Local = dependency::Broken\nimpl Family for Subject with (Local)\n",
        )],
    );

    let client = client.to_str().unwrap();
    let trace = temp.path().join("trace.jsonl");
    let index = temp.path().join("index");
    let docs = temp.path().join("docs");
    let trace = trace.to_str().unwrap();
    let index = index.to_str().unwrap();
    let docs = docs.to_str().unwrap();
    for (args, should_succeed) in [
        (&["check", client][..], false),
        (&["build", client][..], false),
        (&["test", client][..], false),
        (&["doc", client, "--output", docs, "json"][..], true),
        (&["lsif", client, "--output", index][..], false),
        (&["scip", client, "--output", index][..], false),
        (&["dev", "trace", "emit", client, "--out", trace][..], false),
    ] {
        let result = run_fe(args);
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            result.status.success(),
            should_succeed,
            "{args:?}: {report}"
        );
        assert_eq!(
            report
                .matches("error[2-0002]: `MissingAliasBody` is not found")
                .count(),
            1,
            "{args:?} must report the broken declaration once: {report}"
        );
        assert!(!report.contains("invalid derive provider type"), "{report}");
    }
}

#[test]
fn cli_reports_the_broken_provider_default_in_its_dependency() {
    let temp = tempdir().expect("tempdir");
    let dependency = temp.path().join("dependency");
    let client = temp.path().join("client");
    write_package(
        &dependency,
        "dependency",
        &[],
        &[(
            "src/lib.fe",
            "struct Box<T> {}\npub struct Provider<T, U = Box<String<u8>>> {}\n",
        )],
    );
    for (argument, independent) in [("u8", false), ("MissingArgument", true), ("u8, u8", false)] {
        let source = format!(
            "trait Family {{}}\nstruct Subject {{}}\nimpl Family for Subject with (dependency::Provider<{argument}>)\n"
        );
        write_package(
            &client,
            "client",
            &[("dependency", "../dependency")],
            &[("src/lib.fe", &source)],
        );
        for command in ["check", "build"] {
            let result = run_fe_paths(&[command.as_ref(), client.as_os_str()]);
            let report = String::from_utf8_lossy(&result.stderr);
            assert_eq!(result.status.code(), Some(1), "{report}");
            assert_eq!(
                report
                    .lines()
                    .filter(|line| line.starts_with("error[3-0012]"))
                    .count(),
                1,
                "{report}"
            );
            assert_eq!(
                report
                    .lines()
                    .filter(|line| line.starts_with("error[2-0002]: `MissingArgument` is not found"))
                    .count(),
                usize::from(independent),
                "{report}"
            );
            assert!(!report.contains("invalid derive provider type"), "{report}");
            assert!(
                !report.contains("provider application not admitted"),
                "{report}"
            );
        }
    }
}

#[test]
fn cli_distinguishes_failed_evaluations_of_one_provider() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("fe.toml"),
        "[workspace]\nmembers = [\"provider\", \"first\", \"second\"]\n",
    )
    .unwrap();
    write_package(
        &root.join("provider"),
        "provider",
        &[],
        &[(
            "src/lib.fe",
            r#"use core::derive::Derive
use core::meta::{Code, Item, Type}
pub trait Value { fn get() -> u256 }
pub struct Provider {}
impl Derive<trait Value> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let number: u256 = 1 / 0
        quote { fn get() -> u256 { ${number} } }
    }
}
"#,
        )],
    );
    let request = "use provider::{Value, Provider}\nstruct Subject {}\nimpl Value for Subject with (Provider)\n";
    let first = format!("{request}fn unrelated() -> u256 {{ false }}\n");
    for (name, text) in [("first", first.as_str()), ("second", request)] {
        write_package(
            &root.join(name),
            name,
            &[("provider", "../provider")],
            &[("src/lib.fe", text)],
        );
    }

    let archive = root.join("report.tar.gz");
    let output = run_fe_paths(&[
        "check".as_ref(),
        "--report".as_ref(),
        "--report-out".as_ref(),
        archive.as_os_str(),
        root.as_os_str(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let listing = Command::new("tar")
        .arg("-tzf")
        .arg(&archive)
        .output()
        .unwrap();
    assert_ok("list check report", &listing);
    let listing = String::from_utf8(listing.stdout).unwrap();
    let diagnostics = listing
        .lines()
        .find(|path| path.ends_with("/errors/diagnostics.txt"))
        .unwrap();
    let saved = Command::new("tar")
        .arg("-xOzf")
        .arg(&archive)
        .arg(diagnostics)
        .output()
        .unwrap();
    assert_ok("read check diagnostics", &saved);
    let saved = String::from_utf8(saved.stdout).unwrap();
    for diagnostics in [report.as_str(), saved.as_str()] {
        assert_eq!(
            diagnostics
                .matches("error[19-0000]: division by zero in const context")
                .count(),
            2,
            "{diagnostics}"
        );
        assert_eq!(
            diagnostics.matches("let number: u256 = 1 / 0").count(),
            2,
            "{diagnostics}"
        );
        assert_eq!(
            diagnostics.matches("error[8-0000]: type mismatch").count(),
            1,
            "{diagnostics}"
        );
        assert!(
            !diagnostics.lines().any(|line| line.starts_with("Error: ")),
            "{diagnostics}"
        );
        for requester in ["first", "second"] {
            assert!(
                diagnostics.lines().any(|line| {
                    line.contains("for the derive requested at")
                        && line.contains(&format!("/{requester}/src/lib.fe:3:"))
                }),
                "missing {requester} request in {diagnostics}"
            );
        }
    }
}
