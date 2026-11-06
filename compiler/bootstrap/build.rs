fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-check-cfg=cfg(foster_bootstrap)");
    println!("cargo:rustc-cfg=foster_bootstrap");
}
