fn main() {
    // Client ID Google (opsional) ditanam bila google.json ada di folder ini.
    println!("cargo:rerun-if-changed=google.json");
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("google.json");
    std::fs::write(out, std::fs::read("google.json").unwrap_or_default()).unwrap();
    println!("cargo:rerun-if-changed=assets/velora.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/velora.ico");
    res.set("ProductName", "Velora Browser");
    res.set("FileDescription", "Velora Browser");
    res.compile().expect("gagal menanam ikon ke exe");
}
