use super::*;
use std::io::{Read, Write};

#[test]
fn banding_versi() {
    assert!(newer("v1.0.1", "1.0.0") && newer("1.10", "1.9.9") && newer("2", "1.99.99"));
    assert!(!newer("1.0.0", "1.0.0") && !newer("0.9", "1.0.0") && !newer("beta", "1.0.0") && !newer("1.0.0.1", "1.0.0"));
}

#[test]
fn sumber_rilis() {
    let (api, trusted) = source().unwrap();
    assert_eq!(api, "https://api.github.com/repos/bagasajaya2909-blip/Madify/releases/latest");
    assert_eq!(trusted, "https://github.com/bagasajaya2909-blip/Madify/releases/download/");
}

/// Server tiruan menggantikan GitHub: sidik cocok diterima, sidik salah dan alamat asing ditolak.
#[test]
fn unduh_dan_cocokkan_sidik() {
    let srv = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", srv.local_addr().unwrap());
    let good: String = sha256(b"ISI INSTALLER").iter().map(|b| format!("{b:02X}")).collect();
    let json = |sha: &str, host: &str| {
        format!(r#"{{"tag_name":"v9.1.0","assets":[{{"name":"Madify-Setup.exe","browser_download_url":"{host}setup","digest":"sha256:{sha}"}}]}}"#)
    };
    let pages = [json(&good, &base), json(&"0".repeat(64), &base), json(&good, "http://lain.test/")];
    std::thread::spawn(move || {
        for c in srv.incoming() {
            let mut c = c.unwrap();
            let mut b = [0u8; 2048];
            let n = c.read(&mut b).unwrap();
            let req = String::from_utf8_lossy(&b[..n]).into_owned();
            let body = match req.split(' ').nth(1).unwrap() {
                "/setup" => "ISI INSTALLER",
                p => &pages[p[1..].parse::<usize>().unwrap()],
            };
            write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let dir = std::env::temp_dir().join(format!("madify-uji-update-{}", std::process::id()));
    let n = check(&format!("{base}0"), &base).unwrap();
    assert_eq!(n.version, "9.1.0");
    let (f, sha) = fetch(&n, &dir).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"ISI INSTALLER");
    assert_eq!(sha.len(), 64);
    std::fs::remove_file(&f).unwrap();
    assert!(fetch(&check(&format!("{base}1"), &base).unwrap(), &dir).is_err());
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    assert!(check(&format!("{base}2"), &base).is_none());
    let _ = std::fs::remove_dir(&dir);
}
