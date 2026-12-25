//! Puts the distribution into the program, so that the installer carries the
//! root that it verifies everything with.

use std::path::{Path, PathBuf};
use std::{env, fs};

use embed_manifest::manifest::ExecutionLevel;
use embed_manifest::{embed_manifest, new_manifest};

const VARIABLE: &str = "CRUSTLINE_DISTRIBUTION";
const FILES: [&str; 2] = ["distribution.toml", "1.root.json"];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed={VARIABLE}");
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let constant = match env::var_os(VARIABLE).filter(|directory| !directory.is_empty()) {
        Some(directory) => {
            for name in FILES {
                let source = Path::new(&directory).join(name);
                println!("cargo::rerun-if-changed={}", source.display());
                fs::copy(&source, output.join(name))
                    .unwrap_or_else(|error| panic!("cannot copy {}: {error}", source.display()));
            }
            format!(
                "Some((include_str!({:?}), include_bytes!({:?})))",
                output.join(FILES[0]),
                output.join(FILES[1])
            )
        }
        None => "None".to_owned(),
    };
    fs::write(output.join("embedded.rs"), constant).expect("OUT_DIR is writable");

    if env::var_os("CARGO_CFG_WINDOWS").is_some() {
        // Asks an administrator for elevation. The service runs the same
        // program without administrator rights, so they cannot be required.
        let manifest = new_manifest("Crustline.Setup")
            .requested_execution_level(ExecutionLevel::HighestAvailable);
        embed_manifest(manifest).expect("the manifest can be embedded");
    }
}
