use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=src/plugins/builtins");
    println!("cargo:rerun-if-env-changed=LUNE_WEB_DIST");
    let dist = if let Some(dir) = env::var_os("LUNE_WEB_DIST") {
        let dir = PathBuf::from(dir);
        println!("cargo:rerun-if-changed={}", dir.display());
        dir
    } else {
        for entry in std::fs::read_dir("web")
            .expect("read web sources")
            .flatten()
        {
            let name = entry.file_name();
            if name != "node_modules"
                && name != "dist"
                && !name.to_string_lossy().starts_with('.')
                && !name.to_string_lossy().ends_with(".tsbuildinfo")
            {
                println!("cargo:rerun-if-changed={}", entry.path().display());
            }
        }
        let cache =
            PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory")).join("npm.lock");
        let lock = std::fs::read("web/package-lock.json").expect("read frontend dependency lock");
        if !Path::new("web/node_modules/.bin/vite").exists()
            || std::fs::read(&cache).ok().as_deref() != Some(&lock)
        {
            npm(&["ci", "--no-audit", "--no-fund"]);
            std::fs::write(cache, lock).expect("record installed frontend dependencies");
        }
        npm(&["run", "build"]);
        PathBuf::from("web/dist")
    };
    assert!(
        dist.join("index.html").is_file(),
        "frontend build must contain index.html"
    );
    let dist = dist.canonicalize().expect("resolve built frontend");
    println!("cargo:rustc-env=LUNE_EMBED_DIR={}", dist.display());
}

fn npm(args: &[&str]) {
    let binary = if cfg!(windows) { "npm.cmd" } else { "npm" };
    let result = Command::new(binary)
        .current_dir("web")
        .args(args)
        .status()
        .expect("install Node.js and npm to build the embedded frontend");
    assert!(result.success(), "npm {args:?} failed: {result}");
}
