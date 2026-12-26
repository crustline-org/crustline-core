//! Gives the program its manifest: the present look of buttons, sharp text on
//! dense screens, and no wish for more rights than it is started with.

use embed_manifest::manifest::{DpiAwareness, ExecutionLevel};
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let manifest = new_manifest("Crustline.Chip")
            .requested_execution_level(ExecutionLevel::AsInvoker)
            .dpi_awareness(DpiAwareness::System);
        embed_manifest(manifest).expect("the manifest can be embedded");
    }
}
