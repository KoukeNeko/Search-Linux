//! A Chrome extension's package, as the Chrome Web Store serves it: CRX3, checked against
//! the extension's id before anything is unpacked (the Mac app's `Crx.swift`).
//!
//! A CRX3 file is `Cr24`, the version (3), the header's length, the header (a protobuf
//! `CrxFileHeader`) and a ZIP. The header holds the signed data, whose `crx_id` is the
//! extension's id, and one proof per key: a public key and its signature over
//! `"CRX3 SignedData\0"`, the signed data's length and the signed data, then the ZIP.
//! The developer's key is the one whose SHA-256 begins with the id, and its signature
//! must hold; a package any other key signed is refused.

use rsa::{pkcs1v15::Signature, pkcs1v15::VerifyingKey, pkcs8::DecodePublicKey, signature::Verifier, RsaPublicKey};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

/// The Chrome version Search says it is when it asks the Web Store for a package.
pub const CHROME_VERSION: &str = "156.0.0.0";

/// Where the Web Store hands out an extension's newest package.
pub fn download_url(id: &str) -> String {
    format!("https://clients2.google.com/service/update2/crx?response=redirect&prodversion={CHROME_VERSION}&acceptformat=crx3&x=id%3D{id}%26installsource%3Dondemand%26uc")
}

/// Where the Web Store says whether there is a newer version than `version`.
pub fn update_url(id: &str, version: &str) -> String {
    let x = format!("id%3D{id}%26v%3D{version}%26installsource%3Dondemand%26installedby%3Dinternal%26uc");
    format!("https://clients2.google.com/service/update2/crx?response=updatecheck&os=linux&arch=x64&os_arch=x86_64&nacl_arch=x86-64&prod=chromecrx&prodchannel=&prodversion={CHROME_VERSION}&acceptformat=crx3&x={x}")
}

/// The version the Web Store's update answer offers, when it is newer than nothing.
pub fn offered_version(answer: &str) -> Option<String> {
    let check = answer.split("<updatecheck").nth(1)?.split('>').next()?;
    let attribute = |name: &str| check.split(&format!("{name}=\"")).nth(1).and_then(|rest| rest.split('"').next());
    (attribute("status") == Some("ok")).then(|| attribute("version").map(String::from)).flatten()
}

/// An extension's id from a Web Store address, or the id itself.
pub fn store_id(text: &str) -> Option<String> {
    let text = text.trim();
    let candidate = |part: &str| (part.len() == 32 && part.bytes().all(|b| (b'a'..=b'p').contains(&b))).then(|| part.to_string());
    if let Some(id) = candidate(text) {
        return Some(id);
    }
    let host_ok = ["chromewebstore.google.com/", "chrome.google.com/webstore/"].iter().any(|h| text.contains(h));
    if !host_ok {
        return None;
    }
    let path = text.split(['?', '#']).next().unwrap_or(text);
    path.split('/').rev().find_map(candidate)
}

/// The id Chrome gives a key: the first 16 bytes of its SHA-256, each nibble a letter a–p.
pub fn id_of_key(key: &[u8]) -> String {
    letters(&Sha256::digest(key)[..16])
}

fn letters(bytes: &[u8]) -> String {
    bytes.iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

/// A protobuf field: its number, and its bytes when it is length-delimited.
fn fields(mut data: &[u8]) -> Result<Vec<(u64, &[u8])>, String> {
    fn varint(data: &mut &[u8]) -> Result<u64, String> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = data.split_first().ok_or("the header ends early")?;
            *data = rest;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("a number in the header is too long".into())
    }
    let mut found = Vec::new();
    while !data.is_empty() {
        let key = varint(&mut data)?;
        match key & 7 {
            0 => drop(varint(&mut data)?),
            2 => {
                let len = usize::try_from(varint(&mut data)?).map_err(|_| "a field is too long")?;
                if len > data.len() {
                    return Err("a field runs past the header".into());
                }
                let (value, rest) = data.split_at(len);
                found.push((key >> 3, value));
                data = rest;
            }
            5 => data = data.get(4..).ok_or("the header ends early")?,
            1 => data = data.get(8..).ok_or("the header ends early")?,
            _ => return Err("the header is not a CRX3 header".into()),
        }
    }
    Ok(found)
}

/// The id a CRX3 package is signed for, and its ZIP, once its developer's signature holds.
/// `expected`, when given, is the id it must be.
pub fn open<'a>(data: &'a [u8], expected: Option<&str>) -> Result<(String, &'a [u8]), String> {
    let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    if data.get(..4) != Some(b"Cr24") {
        return Err("this is not a Chrome extension package".into());
    }
    if word(4) != Some(3) {
        return Err("only CRX3 packages are accepted".into());
    }
    let header_len = word(8).ok_or("the package ends early")?;
    let header = data.get(12..12 + header_len).ok_or("the package ends early")?;
    let archive = &data[12 + header_len..];
    let header_fields = fields(header)?;
    let signed = header_fields.iter().find(|f| f.0 == 10000).map(|f| f.1).ok_or("the package is not signed")?;
    let crx_id = fields(signed)?.into_iter().find(|f| f.0 == 1).map(|f| f.1).filter(|id| id.len() == 16).ok_or("the package names no id")?;
    let id = letters(crx_id);
    if expected.is_some_and(|e| e != id) {
        return Err(format!("the package is for {id}, not the extension asked for"));
    }
    let mut message = b"CRX3 SignedData\0".to_vec();
    message.extend_from_slice(&(signed.len() as u32).to_le_bytes());
    message.extend_from_slice(signed);
    message.extend_from_slice(archive);
    // The developer's RSA key: its hash begins with the id.
    for (_, proof) in header_fields.iter().filter(|f| f.0 == 2) {
        let parts = fields(proof)?;
        let (Some(key), Some(signature)) = (parts.iter().find(|p| p.0 == 1).map(|p| p.1), parts.iter().find(|p| p.0 == 2).map(|p| p.1)) else { continue };
        if Sha256::digest(key)[..16] != *crx_id {
            continue;
        }
        let key = RsaPublicKey::from_public_key_der(key).map_err(|e| format!("the developer's key does not read: {e}"))?;
        let signature = Signature::try_from(signature).map_err(|e| format!("the signature does not read: {e}"))?;
        VerifyingKey::<Sha256>::new(key).verify(&message, &signature).map_err(|_| "the developer's signature does not match the package".to_string())?;
        return Ok((id, archive));
    }
    Err("the package carries no signature by its developer".into())
}

/// Unpacks a ZIP into `dir`, which must not exist yet. A name that would leave the folder is refused.
pub fn unzip(archive: &[u8], dir: &Path) -> Result<(), String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|e| format!("the package does not open: {e}"))?;
    let part = dir.with_extension("part");
    let _ = std::fs::remove_dir_all(&part);
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(|e| e.to_string())?;
        if file.is_symlink() {
            return Err(format!("{} is a link, which a package may not hold", file.name()));
        }
        let Some(name) = file.enclosed_name() else { return Err(format!("{} would be unpacked outside the extension's folder", file.name())) };
        let target = part.join(name);
        if file.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut bytes = Vec::with_capacity(file.size() as usize);
        file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        std::fs::write(&target, bytes).map_err(|e| e.to_string())?;
    }
    if !part.join("manifest.json").is_file() {
        let _ = std::fs::remove_dir_all(&part);
        return Err("the package has no manifest.json".into());
    }
    let _ = std::fs::remove_dir_all(dir);
    std::fs::rename(&part, dir).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_from_store_addresses() {
        let id = "cjpalhdlnbpafiamejdnhcphjbkeiagm";
        assert_eq!(store_id(&format!("https://chromewebstore.google.com/detail/ublock-origin/{id}")).as_deref(), Some(id));
        assert_eq!(store_id(&format!("https://chrome.google.com/webstore/detail/x/{id}?hl=en")).as_deref(), Some(id));
        assert_eq!(store_id(id).as_deref(), Some(id));
        assert_eq!(store_id("https://example.com/cjpalhdlnbpafiamejdnhcphjbkeiagm"), None);
        assert_eq!(store_id("hello"), None);
    }

    #[test]
    fn update_answers() {
        let answer = r#"<response><app appid="x" status="ok"><updatecheck codebase="https://x/y.crx" status="ok" version="1.2.3"/></app></response>"#;
        assert_eq!(offered_version(answer).as_deref(), Some("1.2.3"));
        assert_eq!(offered_version(r#"<app><updatecheck status="noupdate"/></app>"#), None);
        assert_eq!(offered_version("nonsense"), None);
    }

    #[test]
    fn key_ids_are_letters() {
        let id = id_of_key(b"key");
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| (b'a'..=b'p').contains(&b)));
    }

    #[test]
    fn refuses_what_is_not_crx3() {
        assert!(open(b"PK\x03\x04", None).is_err());
        assert!(open(b"Cr24\x02\0\0\0", None).is_err());
        let mut fake = b"Cr24\x03\0\0\0\x02\0\0\0".to_vec();
        fake.extend_from_slice(&[0x08, 0x01]);
        assert!(open(&fake, None).is_err());
    }
}
