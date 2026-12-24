fn main() {
    println!("cargo:rerun-if-changed=../assets/velora.ico");
    println!("cargo:rerun-if-changed=../dist/Velora.exe");
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../assets/velora.ico");
    res.set("ProductName", "Velora Browser");
    res.set("FileDescription", "Velora Browser Setup");
    // Tanpa manifest ini Windows menebak "setup" butuh hak admin; Velora dipasang per pengguna.
    res.set_manifest(
        r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
<requestedExecutionLevel level="asInvoker" uiAccess="false"/>
</requestedPrivileges></security></trustInfo></assembly>"#,
    );
    res.compile().expect("gagal menanam ikon ke exe");
}
