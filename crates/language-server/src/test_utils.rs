#[cfg(test)]
use driver::{DriverDataBase, init_ingot};
use std::path::Path;
use url::Url;

/// Load all files from an ingot directory into the database
/// This is similar to what happens during initialization or when a new fe.toml is created
#[allow(clippy::print_stderr)]
#[cfg(test)]
pub fn load_ingot_from_directory(db: &mut DriverDataBase, ingot_dir: &Path) {
    let ingot_url =
        Url::from_directory_path(ingot_dir).expect("Failed to create URL from directory path");

    let had_diagnostics = init_ingot(db, &ingot_url);
    if had_diagnostics {
        panic!("Failed to resolve test ingot at {ingot_dir:?}: init produced diagnostics");
    }
}

#[cfg(test)]
pub struct PreparedCrossFilePackage {
    pub _temp: tempfile::TempDir,
    pub db: DriverDataBase,
    pub alpha_url: Url,
    pub alpha_text: String,
    pub cursor: parser::TextSize,
}

/// Build a two-file package where `provider.fe` generates `generated_item` for a
/// derive header written in `alpha.fe`, with `cursor` pointing at the same byte
/// offset in `alpha.fe` as `generated_item` occupies in `provider.fe`.
#[cfg(test)]
pub fn prepared_package(trait_method_sig: &str, generated_item: &str) -> PreparedCrossFilePackage {
    use common::InputDb;

    let temp = tempfile::tempdir().expect("create temp package dir");
    let root = temp.path().canonicalize().expect("canonicalize temp dir");
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("fe.toml"),
        "[ingot]\nname = \"cross_file_derive\"\nversion = \"0.1.0\"\n",
    )
    .expect("write fe.toml");

    let provider_text = format!(
        "use core::derive::Derive\n\
         use core::meta::{{Code, Item, Type}}\n\n\
         pub trait Out {{\n    {trait_method_sig}\n}}\n\n\
         pub struct Prov {{}}\n\n\
         impl Derive<trait Out> for Prov {{\n    \
             const fn derive(_ ty: Type) -> Code<Item> {{\n        \
                 quote {{\n            {generated_item}\n        }}\n    \
             }}\n\
         }}\n"
    );
    let generated_offset = provider_text
        .find(generated_item)
        .expect("generated item appears in provider source");

    let padding_len = generated_offset + generated_item.len() + 32;
    let comment_line = format!("// {}\n", "x".repeat(padding_len));
    let alpha_text = format!(
        "{comment_line}\n\
         use ingot::provider::{{Out, Prov}}\n\n\
         pub struct Target {{}}\n\n\
         impl Out for Target with (Prov)\n"
    );

    std::fs::write(root.join("src/lib.fe"), "").expect("write lib.fe");
    std::fs::write(root.join("src/provider.fe"), &provider_text).expect("write provider.fe");
    std::fs::write(root.join("src/alpha.fe"), &alpha_text).expect("write alpha.fe");

    let mut db = DriverDataBase::default();
    load_ingot_from_directory(&mut db, &root);
    let ingot_url = Url::from_directory_path(&root).expect("ingot URL");
    driver::generation::prepare_ingots_in_place(&mut db, std::slice::from_ref(&ingot_url))
        .unwrap_or_else(|err| {
            panic!(
                "cross-file package preparation failed: {}",
                err.located(&db)
            )
        });

    let alpha_url = Url::from_file_path(root.join("src/alpha.fe")).expect("alpha URL");
    assert!(
        db.workspace().get(&db, &alpha_url).is_some(),
        "alpha.fe must be indexed"
    );
    PreparedCrossFilePackage {
        _temp: temp,
        db,
        alpha_url,
        alpha_text,
        cursor: parser::TextSize::from((generated_offset + 2) as u32),
    }
}
