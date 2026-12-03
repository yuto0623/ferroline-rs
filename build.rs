fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/ferroline.rc");
        println!("cargo:rerun-if-changed=assets/ferroline.ico");
        embed_resource::compile_for(
            "assets/ferroline.rc",
            ["ferroline"],
            embed_resource::ParamsIncludeDirs(["assets"]),
        )
        .manifest_required()
        .expect("failed to embed the Ferroline icon");
    }
}
