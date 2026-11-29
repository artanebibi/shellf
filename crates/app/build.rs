//! Embeds shellf's application icon (decision 143) and Windows manifest (decision 040): per-monitor DPI awareness
//! (sharp text on scaled displays), Windows 10/11 compatibility, normal user rights and
//! Common Controls 6. Uses `rc.exe` on Windows and `llvm-rc` when cross-compiling.

fn main() {
    println!("cargo:rerun-if-changed=resources/shellf.rc");
    println!("cargo:rerun-if-changed=resources/shellf.manifest");
    println!("cargo:rerun-if-changed=resources/shellf.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("resources/shellf.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap_or_else(|err| panic!("cannot embed the Windows manifest: {err}"));
    }
}
