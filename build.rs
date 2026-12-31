// Symbol, Manifest und Versionsangabe für Windows. startpult.res entsteht mit: zig rc symbol/startpult.rc
fn main() {
    println!("cargo:rerun-if-changed=symbol/startpult.res");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg-bins={}/symbol/startpult.res", env!("CARGO_MANIFEST_DIR"));
    }
}
