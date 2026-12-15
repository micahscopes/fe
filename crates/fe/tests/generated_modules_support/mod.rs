use std::{ffi::OsStr, fs, path::Path, process::Command};

pub fn run_fe_command<S: AsRef<OsStr> + std::fmt::Debug>(
    command: &mut Command,
    args: &[S],
) -> std::process::Output {
    command
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .unwrap_or_else(|err| panic!("failed to spawn fe {args:?}: {err}"))
}

pub fn assert_ok(label: &str, out: &std::process::Output) {
    assert!(
        out.status.success(),
        "{label} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

pub fn write_package(dir: &Path, name: &str, deps: &[(&str, &str)], files: &[(&str, &str)]) {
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
