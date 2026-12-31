//! `cargo xtask bundle [plugin ...]`: builds the plugins in release mode and lays them out for hosts:
//! - target/bundled/<name>.vst3/Contents/x86_64-win/<name>.vst3
//! - target/bundled/<name>.clap
//!
//! With no names it bundles every crate under `plugins/`.

use std::path::{Path, PathBuf};
use std::process::{exit, Command};
use std::{env, fs};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("workspace root").to_path_buf()
}

fn main() {
    let mut args = env::args().skip(1);
    if args.next().as_deref() != Some("bundle") {
        eprintln!("usage: cargo xtask bundle [plugin ...]");
        exit(2);
    }
    let mut names: Vec<String> = args.collect();
    if names.is_empty() {
        names = fs::read_dir(root().join("plugins")).expect("plugins folder").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
    }
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut build = Command::new(cargo);
    build.args(["build", "--locked", "--release", "--lib"]);
    for name in &names {
        build.args(["-p", name]);
    }
    if !build.status().expect("run cargo").success() {
        exit(1);
    }
    let target = env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| root().join("target"));
    let out = target.join("bundled");
    for name in &names {
        let dll = target.join("release").join(format!("{}.dll", name.replace('-', "_")));
        let vst3 = out.join(format!("{name}.vst3/Contents/x86_64-win"));
        fs::create_dir_all(&vst3).expect("create bundle folders");
        copy(&dll, &vst3.join(format!("{name}.vst3")));
        copy(&dll, &out.join(format!("{name}.clap")));
    }
}

fn copy(from: &Path, to: &Path) {
    if let Err(e) = fs::copy(from, to) {
        eprintln!("copy {} -> {}: {e}", from.display(), to.display());
        exit(1);
    }
    println!("{}", to.display());
}
