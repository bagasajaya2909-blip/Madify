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
    let pe_body = b"MZISI INSTALLER";
    let good: String = sha256(pe_body).iter().map(|b| format!("{b:02X}")).collect();
    let bad_pe: String = sha256(b"BUKAN PE").iter().map(|b| format!("{b:02x}")).collect();
    let json = |sha: &str, host: &str| {
        format!(r#"{{"tag_name":"v9.1.0","assets":[{{"name":"Velora-Setup.exe","browser_download_url":"{host}setup","digest":"sha256:{sha}"}}]}}"#)
    };
    let json_path = |sha: &str, host: &str, path: &str| {
        format!(r#"{{"tag_name":"v9.1.0","assets":[{{"name":"Velora-Setup.exe","browser_download_url":"{host}{path}","digest":"sha256:{sha}"}}]}}"#)
    };
    let pages = [
        json(&good, &base),
        json(&"0".repeat(64), &base),
        json(&good, "http://lain.test/"),
        json("abcd", &base),
        json(&"z".repeat(64), &base),
        json_path(&bad_pe, &base, "nonpe"),
    ];
    std::thread::spawn(move || {
        for c in srv.incoming() {
            let mut c = c.unwrap();
            let mut b = [0u8; 2048];
            let n = c.read(&mut b).unwrap();
            let req = String::from_utf8_lossy(&b[..n]).into_owned();
            let body = match req.split(' ').nth(1).unwrap() {
                "/setup" => "MZISI INSTALLER",
                "/nonpe" => "BUKAN PE",
                p => &pages[p[1..].parse::<usize>().unwrap()],
            };
            write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let dir = std::env::temp_dir().join(format!("velora-uji-update-{}", std::process::id()));
    let n = check(&format!("{base}0"), &base).unwrap();
    assert_eq!(n.version, "9.1.0");
    let (f, sha) = fetch(&n, &dir).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), pe_body);
    assert_eq!(sha.len(), 64);
    std::fs::remove_file(&f).unwrap();
    assert!(fetch(&check(&format!("{base}1"), &base).unwrap(), &dir).is_err());
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    assert!(check(&format!("{base}2"), &base).is_none());
    // Digest malformed (<64 hex / non-hex) ditolak.
    assert!(check(&format!("{base}3"), &base).is_none());
    assert!(check(&format!("{base}4"), &base).is_none());
    // Payload non-PE ditolak walau SHA-256 cocok.
    assert!(fetch(&check(&format!("{base}5"), &base).unwrap(), &dir).is_err());
    let _ = std::fs::remove_dir(&dir);
}

#[test]
fn validasi_digest_dan_pe_negatif() {
    let dir = std::env::temp_dir().join(format!("velora-uji-upd-neg-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    assert!(!valid_sha256(""));
    assert!(!valid_sha256(&"a".repeat(63)));
    assert!(!valid_sha256(&"a".repeat(65)));
    assert!(!valid_sha256(&"g".repeat(64)));
    assert!(valid_sha256(&"aB01".repeat(16)));
    assert!(ct_eq_hex(&"aB".repeat(32), &"Ab".repeat(32)));
    assert!(!ct_eq_hex(&"a".repeat(64), &"b".repeat(64)));
    assert!(!is_pe(b""));
    assert!(!is_pe(b"ELF"));
    assert!(is_pe(b"MZ\x90\x00"));
    let nonpe = dir.join("fake.exe");
    std::fs::write(&nonpe, b"NOT A PE").unwrap();
    let nonpe_sha: String = sha256(b"NOT A PE").iter().map(|b| format!("{b:02x}")).collect();
    assert!(launch_verified(&nonpe, &nonpe_sha, &nonpe).is_err());
    let pe = dir.join("real.exe");
    std::fs::write(&pe, b"MZTEST").unwrap();
    assert!(launch_verified(&pe, &"0".repeat(64), &pe).is_err());
    assert!(launch_verified(&pe, "short", &pe).is_err());
    assert!(!authenticode_ok(&pe));
    let _ = std::fs::remove_dir_all(&dir);
}
