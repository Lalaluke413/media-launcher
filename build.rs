use std::{env, fs, path::PathBuf};

fn main() {
    // Topcoat's asset declaration records the runtime script's source path in
    // the build executable. Embed that script into the launcher for deployment.
    let id = topcoat::runtime::SCRIPT.id();
    let executable = fs::read(env::current_exe().unwrap()).unwrap();
    let script = topcoat::asset::RawAsset::find_in_binary(&executable)
        .into_iter()
        .find(|asset| asset.id() == id)
        .expect("Topcoat browser runtime asset");
    let dest = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("topcoat.js");
    fs::copy(script.path(), dest).expect("copy Topcoat browser runtime");
    println!("cargo:rerun-if-changed={}", script.path());
    println!("cargo:rerun-if-changed=build.rs");
}
