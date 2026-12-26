fn main() {
    // The parser needs about 4 KB for each level of nested code, up to `DEEPEST` in `syntax.rs`.
    if std::env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|name| name == "wasm32") {
        println!("cargo::rustc-link-arg-cdylib=-zstack-size=8388608");
    }
    println!("cargo::rerun-if-changed=build.rs");
}
