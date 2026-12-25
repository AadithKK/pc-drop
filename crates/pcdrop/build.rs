fn main() {
    println!("cargo:rerun-if-changed=res");
    // Everything, since the dialogs don't work without the manifest.
    embed_resource::compile_for_everything("res/pcdrop.rc", embed_resource::NONE)
        .manifest_required()
        .expect("the icon and manifest");
}
