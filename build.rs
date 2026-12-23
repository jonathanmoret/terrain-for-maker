//! Ajoute l'icône et les informations de version au programme Windows.

fn main() {
    println!("cargo:rerun-if-changed=paquets/icone.ico");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    winresource::WindowsResource::new()
        .set_icon("paquets/icone.ico")
        .set("ProductName", "Terrain for Maker")
        .set("FileDescription", "Terrain for Maker")
        .compile()
        .expect("ressources Windows");
}
