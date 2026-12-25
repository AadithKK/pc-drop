//! Packs the folder that `PCDROP_DIST` names into the program. Without it
//! the program builds, but has nothing to install.

use std::io::Write;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=PCDROP_DIST");
    println!("cargo:rerun-if-changed=res");
    let mut files = Vec::new();
    if let Some(dist) = std::env::var_os("PCDROP_DIST") {
        let dist = PathBuf::from(dist);
        println!("cargo:rerun-if-changed={}", dist.display());
        collect(&dist, "", &mut files);
        files.sort();
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("payload");
    let to = std::fs::File::create(out).unwrap();
    let mut z = flate2::write::DeflateEncoder::new(to, flate2::Compression::best());
    // For each file: the name's length, the name, the data's length, the data.
    for (name, path) in &files {
        let data = std::fs::read(path).unwrap();
        z.write_all(&(name.len() as u32).to_le_bytes()).unwrap();
        z.write_all(name.as_bytes()).unwrap();
        z.write_all(&(data.len() as u64).to_le_bytes()).unwrap();
        z.write_all(&data).unwrap();
    }
    z.write_all(&0u32.to_le_bytes()).unwrap();
    z.finish().unwrap();
    embed_resource::compile("res/setup.rc", embed_resource::NONE)
        .manifest_required()
        .expect("the icon and manifest");
}

fn collect(dir: &Path, under: &str, files: &mut Vec<(String, PathBuf)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let name = format!("{under}{}", e.file_name().to_str().unwrap());
        if e.file_type().unwrap().is_dir() {
            collect(&e.path(), &format!("{name}\\"), files);
        } else {
            files.push((name, e.path()));
        }
    }
}
