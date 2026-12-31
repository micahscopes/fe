use std::{env, fmt::Write, fs, path::Path};

use parser::{
    RecoveryMode, SyntaxNode,
    ast::{self, prelude::*},
};

fn main() {
    println!("cargo:rerun-if-changed=test_files");
    let stdlib = Path::new("../../ingots/std/src");
    println!("cargo:rerun-if-changed={}", stdlib.display());

    // Use the Fe distribution that the compiler was built with. An edited
    // library in the compilation database must still match these signatures.
    let mut operations = Operations::default();
    collect_bindings(stdlib, &mut operations);
    let bindings = format!(
        "target_operations! {{\n    instructions {{\n{}    }}\n    exits {{\n{}    }}\n}}\n",
        operations.instructions, operations.exits
    );
    let out = env::var_os("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("target_operations.rs"), bindings).unwrap();
}

#[derive(Default)]
struct Operations {
    instructions: String,
    exits: String,
}

fn collect_bindings(dir: &Path, out: &mut Operations) {
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort_unstable();
    for file in files {
        if file.is_dir() {
            collect_bindings(&file, out);
        } else if file.extension().is_some_and(|ext| ext == "fe") {
            let text = fs::read_to_string(&file).unwrap();
            if !text.contains("target_op") {
                continue;
            }
            let (root, errors) = parser::parse_source_file(&text, RecoveryMode::NoRecover);
            assert!(errors.is_empty(), "{}: {errors:?}", file.display());
            let root = ast::Root::cast(SyntaxNode::new_root(root)).unwrap();
            // Only actual module-level externs contribute operations. A
            // declaration inside a quotation is data, not a backend binding.
            for item in root.items().unwrap() {
                let Some(ast::ItemKind::Extern(block)) = item.kind() else {
                    continue;
                };
                for func in block.extern_block().unwrap() {
                    let Some(attrs) = func.attr_list() else {
                        continue;
                    };
                    for attr in attrs.normal_attrs_named("target_op") {
                        let mut args = attr.args().unwrap().into_iter();
                        let name = args.next().unwrap().key().unwrap().syntax().to_string();
                        let effect = args
                            .next()
                            .map(|arg| arg.key().unwrap().syntax().to_string());
                        assert!(args.next().is_none());
                        write_binding(out, &name, effect.as_deref(), &func);
                    }
                }
            }
        }
    }
}

fn camel_case(name: &str) -> String {
    name.split('_')
        .map(|word| {
            let (head, tail) = word.split_at(1);
            head.to_ascii_uppercase() + tail
        })
        .collect()
}

fn abi_type(ty: ast::Type) -> &'static str {
    match ty.syntax().text().to_string().trim() {
        "u256" => "Word",
        "*u8" => "Bytes",
        "StorageSlot" => "StorageSlot",
        "!" => "Never",
        other => panic!("unsupported target operation type: {other}"),
    }
}

fn write_binding(out: &mut Operations, name: &str, effect: Option<&str>, func: &ast::Func) {
    assert!(
        name.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    );
    let (family, op) = name.split_once('_').unwrap();
    let variant = camel_case(name);
    let (target, label) = if family == "portable" {
        ("None".to_owned(), op.to_owned())
    } else {
        (
            format!("Some(Target::{})", camel_case(family)),
            format!(
                "{} {}",
                family.to_ascii_uppercase(),
                op.to_ascii_uppercase()
            ),
        )
    };
    let vis = match func.vis_restriction() {
        Some(v) if v.ingot_kw().is_some() => "PubIngot",
        Some(_) => panic!("unsupported target operation visibility"),
        None if func.pub_kw().is_some() => "Public",
        None => "Private",
    };
    let is_const = func.const_kw().is_some();
    let is_unsafe = func.unsafe_kw().is_some();
    let sig = func.sig();
    let mut args = Vec::new();
    let mut inputs = Vec::new();
    for param in sig.params().unwrap().iter() {
        let operand = param
            .name()
            .expect("target operation operands must be named");
        let ty = param.ty().unwrap();
        args.push(ty.syntax().to_string());
        inputs.push(format!("{}: {}", operand.syntax(), abi_type(ty)));
    }
    let args = args.join(", ");
    let inputs = inputs.join(", ");
    let ret = sig
        .ret_ty()
        .map_or(String::new(), |ty| format!(" -> {}", ty.syntax()));
    let visibility = match vis {
        "Public" => "pub ",
        "PubIngot" => "pub(ingot) ",
        _ => "",
    };
    let safety = if is_unsafe { "unsafe " } else { "" };
    let constness = if is_const { "const " } else { "" };
    let expected = format!(
        "expected an extern `{visibility}{constness}{safety}fn({args}){ret}` with no effects"
    );
    let output = sig.ret_ty().map(abi_type).unwrap_or("Unit");
    let behavior = effect.map_or_else(|| String::from("Direct"), camel_case);
    let dst = if output == "Never" {
        assert!(
            matches!(effect, Some("commit" | "abort")),
            "missing exit policy for {name}"
        );
        &mut out.exits
    } else {
        assert!(
            !matches!(effect, Some("commit" | "abort")),
            "unexpected exit policy for {name}"
        );
        &mut out.instructions
    };
    writeln!(dst, "        {variant}({inputs}) ({name:?}, {op:?}, {label:?}, {expected:?}, {effect:?}, {behavior}, {target}, {vis}, {is_const}, {is_unsafe}, {output});").unwrap();
}
