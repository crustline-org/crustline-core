//! Names the library inside the file, so that a program linked with it finds it
//! beside itself or in its library path.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let system = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let argument = match system.as_str() {
        "windows" => return,
        "macos" => "-Wl,-install_name,@rpath/libcrustline_sdk.dylib",
        _ => "-Wl,-soname,libcrustline_sdk.so",
    };
    println!("cargo::rustc-cdylib-link-arg={argument}");
}
