fn main() {
    // the icon of the program, its windows and the tray
    embed_resource::compile("assets/app.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
