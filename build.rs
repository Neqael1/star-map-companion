//! Writes the list of hull models in `web/models` for `src/ship_models.rs`, so that a new model needs no line of code.
use std::{env, fs, path::Path};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=web/models");
    let root = env::var("CARGO_MANIFEST_DIR").expect("Cargo gives the package folder");
    let mut files: Vec<String> = fs::read_dir(Path::new(&root).join("web/models"))
        .expect("read web/models")
        .map(|entry| entry.expect("read web/models").file_name())
        .map(|name| name.into_string().expect("a plain file name"))
        .filter(|name| name.ends_with(".glb"))
        .collect();
    files.sort();
    let entries: String = files
        .iter()
        .map(|name| {
            format!("    ({name:?}, include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/web/models/\", {name:?}))),\n")
        })
        .collect();
    let list = Path::new(&env::var("OUT_DIR").expect("Cargo gives the output folder"))
        .join("ship_models.rs");
    fs::write(list, format!("&[\n{entries}]\n")).expect("write the list of models");
}
