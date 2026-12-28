fn main() {
    println!("cargo:rerun-if-changed=assets/brand");
    println!("cargo:rerun-if-changed=tedr.rc");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_resource::compile("tedr.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
