fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/zim.rc");
        println!("cargo:rerun-if-changed=assets/zim.ico");
        embed_resource::compile("assets/zim.rc", embed_resource::NONE)
            .manifest_required()
            .expect("could not embed Zim icon/version resource");
    }
}
