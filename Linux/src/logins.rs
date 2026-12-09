//! Other browsers' saved passwords, unwrapped (the Mac's Import.swift): a Chromium browser's
//! `Login Data`, and a Firefox-family browser's `logins.json` with its key in `key4.db`.

use aes::cipher::{Block, BlockDecrypt, KeyInit};
use gtk::glib;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::path::Path;

/// (site, user, password), the site as `secrets::origin` gives it.
pub type Login = (String, String, String);

pub fn unhex(text: &str) -> Option<Vec<u8>> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

fn hmac<D: Digest>(key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let short = D::digest(key);
        k[..short.len()].copy_from_slice(&short);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = D::new().chain_update(k.map(|b| b ^ 0x36));
    for part in parts {
        inner.update(part);
    }
    D::new().chain_update(k.map(|b| b ^ 0x5c)).chain_update(inner.finalize()).finalize().to_vec()
}

/// CBC, then PKCS#7 taken off; None when the key isn't the one (the padding doesn't hold).
fn cbc<C: BlockDecrypt + KeyInit>(key: &[u8], iv: &[u8], body: &[u8]) -> Option<Vec<u8>> {
    let cipher = C::new_from_slice(key).ok()?;
    let n = C::block_size();
    if body.is_empty() || !body.len().is_multiple_of(n) || iv.len() != n {
        return None;
    }
    let (mut before, mut out) = (iv, Vec::with_capacity(body.len()));
    for chunk in body.chunks(n) {
        let mut block = Block::<C>::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        out.extend(block.iter().zip(before).map(|(a, b)| a ^ b));
        before = chunk;
    }
    let pad = *out.last()? as usize;
    if !(1..=n).contains(&pad) || out[out.len() - pad..].iter().any(|&b| b as usize != pad) {
        return None;
    }
    out.truncate(out.len() - pad);
    Some(out)
}

// Chromium

/// Chromium's key on Linux: PBKDF2-HMAC-SHA1 of its secret, salt "saltysalt", one round, 16
/// bytes, which is the first 16 bytes of one HMAC of the salt and block number 1.
fn chromium_key(secret: &[u8]) -> Vec<u8> {
    hmac::<Sha1>(secret, &[b"saltysalt", &[0, 0, 0, 1]])[..16].to_vec()
}

/// "v10" or "v11", then AES-128-CBC with an IV of sixteen spaces; newer builds put a hash of the
/// site, 32 bytes, before the password.
fn chromium_unwrap(blob: &[u8], key: &[u8]) -> Option<String> {
    let body = blob.strip_prefix(b"v10").or_else(|| blob.strip_prefix(b"v11"))?;
    match String::from_utf8(cbc::<aes::Aes128>(key, &[b' '; 16], body)?) {
        Ok(text) => Some(text),
        Err(e) => String::from_utf8(e.into_bytes().get(32..)?.to_vec()).ok(),
    }
}

/// A profile's `Login Data`: web sites only, never-save rows left out, each password still wrapped.
pub fn chromium_rows(file: &Path) -> Vec<(String, String, Vec<u8>)> {
    const SQL: &str = "SELECT origin_url, username_value, hex(password_value) FROM logins WHERE blacklisted_by_user = 0 AND length(password_value) > 0";
    crate::sqlite::read(file, SQL)
        .into_iter()
        .filter_map(|row| {
            let [site, user, blob] = &row[..] else { return None };
            Some((crate::secrets::origin(site)?, user.clone(), unhex(blob)?))
        })
        .collect()
}

/// Unwrapped with Chromium's fixed key ("peanuts") or one of the Safe Storage secrets; the
/// count is of those none of them opened.
pub fn chromium(rows: Vec<(String, String, Vec<u8>)>, secrets: &[String]) -> (Vec<Login>, usize) {
    let keys: Vec<Vec<u8>> = std::iter::once("peanuts").chain(secrets.iter().map(String::as_str)).map(|s| chromium_key(s.as_bytes())).collect();
    let total = rows.len();
    let found: Vec<Login> = rows.into_iter().filter_map(|(site, user, blob)| keys.iter().find_map(|k| chromium_unwrap(&blob, k)).filter(|p| !p.is_empty()).map(|p| (site, user, p))).collect();
    let missed = total - found.len();
    (found, missed)
}

// Firefox

/// One DER element: its tag, its content, and what follows it.
fn tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = b.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let mut len = first as usize;
    if first & 0x80 != 0 {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        len = rest[..n].iter().fold(0, |l, &b| (l << 8) | b as usize);
        rest = &rest[n..];
    }
    (rest.len() >= len).then(|| (tag, &rest[..len], &rest[len..]))
}

/// The contents of a constructed element (a SEQUENCE), in order.
fn items(mut b: &[u8]) -> Vec<&[u8]> {
    let mut out = vec![];
    while let Some((_, body, rest)) = tlv(b) {
        out.push(body);
        b = rest;
    }
    out
}

fn body(b: &[u8]) -> &[u8] {
    tlv(b).map_or(&[], |(_, body, _)| body)
}

fn oid(b: &[u8]) -> String {
    let Some((&first, rest)) = b.split_first() else { return String::new() };
    let mut parts = vec![(first / 40) as u64, (first % 40) as u64];
    let mut value = 0u64;
    for &byte in rest {
        value = (value << 7) | (byte & 0x7f) as u64;
        if byte & 0x80 == 0 {
            parts.push(value);
            value = 0;
        }
    }
    parts.iter().map(u64::to_string).collect::<Vec<_>>().join(".")
}

/// A key4.db entry (the password check, or the wrapped key) opened with the empty primary
/// password: PBES2 (PBKDF2-HMAC-SHA256, then AES-256-CBC) as Firefox writes it now, or
/// PBE-SHA1-3DES as it did before 75.
fn nss_unwrap(blob: &[u8], salt: &[u8]) -> Option<Vec<u8>> {
    let top = items(body(blob));
    let [algo, sealed] = top[..] else { return None };
    let algo = items(algo);
    let [name, params] = algo[..] else { return None };
    match oid(name).as_str() {
        "1.2.840.113549.1.5.13" => {
            let params = items(params);
            let [kdf, enc] = params[..] else { return None };
            let kdf = items(kdf);
            let kp = items(kdf.get(1)?);
            let (entry, rounds) = (kp.first()?, kp.get(1)?);
            // A corrupt file's count could be anything; NSS writes 10,000.
            let rounds = if rounds.len() <= 4 { rounds.iter().fold(0u32, |n, &b| (n << 8) | b as u32) } else { 0 };
            if !(1..=10_000_000).contains(&rounds) || entry.is_empty() {
                return None;
            }
            // NSS gives PBKDF2 the SHA-256 of the global salt and the password; one block is 32 bytes.
            let password = Sha256::digest(salt);
            let mut u = hmac::<Sha256>(&password, &[entry, &[0, 0, 0, 1]]);
            let mut key = u.clone();
            for _ in 1..rounds {
                u = hmac::<Sha256>(&password, &[&u]);
                key.iter_mut().zip(&u).for_each(|(k, x)| *k ^= x);
            }
            // The IV kept is fourteen bytes, behind the DER header NSS took for part of it.
            let iv = [&[0x04u8, 0x0e][..], items(enc).get(1)?].concat();
            cbc::<aes::Aes256>(&key, &iv, sealed)
        }
        "1.2.840.113549.1.12.5.1.3" => {
            let entry = *items(params).first()?;
            let chp = Sha1::digest([Sha1::digest(salt).as_slice(), entry].concat());
            let mut pes = entry.to_vec();
            pes.resize(20, 0);
            let k1 = hmac::<Sha1>(&chp, &[&pes, entry]);
            let tk = hmac::<Sha1>(&chp, &[&pes]);
            let k2 = hmac::<Sha1>(&chp, &[&tk, entry]);
            let k = [k1, k2].concat();
            cbc::<des::TdesEde3>(&k[..24], &k[32..], sealed)
        }
        _ => None,
    }
}

/// The key the logins are locked with, from key4.db's rows: Err(true) when a primary password
/// is set, so the empty one doesn't pass the browser's own check.
fn firefox_key(salt: &[u8], check: &[u8], wrapped: &[u8]) -> Result<Vec<u8>, bool> {
    if !nss_unwrap(check, salt).is_some_and(|c| c.starts_with(b"password-check")) {
        return Err(true);
    }
    nss_unwrap(wrapped, salt).ok_or(false)
}

/// One field of logins.json: base64 DER around the key's id, the cipher and its IV, and the
/// ciphertext; AES-256-CBC in newer profiles, 3DES-CBC in older ones.
fn firefox_field(b64: &str, key: &[u8]) -> Option<String> {
    let der = glib::base64_decode(b64);
    let parts = items(body(&der));
    let [_, cipher, sealed] = parts[..] else { return None };
    let cipher = items(cipher);
    let [name, iv] = cipher[..] else { return None };
    let plain = if oid(name) == "2.16.840.1.101.3.4.1.42" {
        let iv = if iv.len() == 14 { [&[0x04u8, 0x0e][..], iv].concat() } else { iv.to_vec() };
        cbc::<aes::Aes256>(key, &iv, sealed)?
    } else {
        cbc::<des::TdesEde3>(key.get(..24)?, iv, sealed)?
    };
    String::from_utf8(plain).ok()
}

/// A Firefox profile's saved passwords, its logins.json opened with the key in the key4.db
/// beside it, and how many didn't open. Err(true) when a primary password locks them.
// shortcut: a primary password isn't asked for; the toast says to export a CSV instead, as the Mac does.
pub fn firefox(store: &Path) -> Result<(Vec<Login>, usize), bool> {
    let key4 = store.with_file_name("key4.db");
    let meta = crate::sqlite::read(&key4, "SELECT hex(item1), hex(item2) FROM metaData WHERE id = 'password'");
    let [salt, check] = meta.first().map(|r| &r[..]).ok_or(false)? else { return Err(false) };
    let (salt, check) = (unhex(salt).ok_or(false)?, unhex(check).ok_or(false)?);
    // The wrapped key, in the row NSS marks with a fixed id.
    let wrapped = crate::sqlite::read(&key4, "SELECT hex(a11) FROM nssPrivate WHERE hex(a102) = 'F8000000000000000000000000000001'");
    let wrapped = wrapped.first().and_then(|r| unhex(r.first()?)).ok_or(false)?;
    let key = firefox_key(&salt, &check, &wrapped)?;
    let text = std::fs::read_to_string(store).map_err(|_| false)?;
    let doc: serde_json::Value = serde_json::from_str(&text).map_err(|_| false)?;
    let (mut found, mut missed) = (vec![], 0);
    for entry in doc["logins"].as_array().into_iter().flatten() {
        let Some(site) = entry["hostname"].as_str().and_then(crate::secrets::origin) else { continue };
        let (Some(user), Some(password)) = (entry["encryptedUsername"].as_str(), entry["encryptedPassword"].as_str()) else { continue };
        match (firefox_field(user, &key), firefox_field(password, &key)) {
            (Some(user), Some(password)) if !password.is_empty() => found.push((site, user, password)),
            (Some(_), Some(_)) => {}
            _ => missed += 1,
        }
    }
    Ok((found, missed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_passwords() {
        // Made with Python's pbkdf2_hmac and openssl enc -aes-128-cbc.
        assert_eq!(chromium_key(b"peanuts"), unhex("fd621fe5a2b402539dfa147ca9272778").unwrap());
        let key = chromium_key(b"peanuts");
        let v10 = [&b"v10"[..], &unhex("58186cf88abd515a1cd36afe2d4d93ca").unwrap()].concat();
        assert_eq!(chromium_unwrap(&v10, &key).as_deref(), Some("hunter2"));
        // A site's hash before the password, under a keyring's secret; the wrong key reads nothing.
        let v11 = [&b"v11"[..], &unhex("61bda1d60045cf44b340eb0c1b6850b8200bc4b1ecea1151e7c1ed332bf0396b4e111d064dcc5c737703359d81442038").unwrap()].concat();
        assert_eq!(chromium_unwrap(&v11, &chromium_key(b"c2VjcmV0LWtleQ==")).as_deref(), Some("pässwörd"));
        assert_eq!(chromium_unwrap(&v11, &key), None);
        assert_eq!(chromium_unwrap(b"hunter2", &key), None);
        let (found, missed) = chromium(vec![("https://a".into(), "u".into(), v11), ("https://b".into(), "v".into(), v10)], &[]);
        assert_eq!((found, missed), (vec![("https://b".into(), "v".into(), "hunter2".into())], 1));
    }

    #[test]
    fn firefox_passwords() {
        // Laid out as NSS does, with Python's hashlib and openssl enc.
        let h = |s: &str| unhex(s).unwrap();
        let salt = h("92ba3090af5cb210571fbc1352c65ee867106367");
        let check = h("308184307006092a864886f70d01050d3063304406092a864886f70d01050c3037042043dbe9f53a5965473eb79f5d1aa9edca966fa3f7a150528015afd5b859118f3702022710020120300c06082a864886f70d02090500301b060960864801650304012a040e7844041857a4c412b7a2af68f7090410873538929e2bfbf76aa18e732cd01daf");
        let wrapped = h("3081a4307006092a864886f70d01050d3063304406092a864886f70d01050c30370420f2e078138731d757c47c84bebea25f22557798566e5be56e9b367393111a9d5702022710020120300c06082a864886f70d02090500301b060960864801650304012a040e00f34a0a608f768e80bcb8c36a910430043d1d4c1a90ef0f185464ab81cdd7ac20315ae6545e4d8161c9b4acf23c04024620423d3d57a28768b4a97a7461ce41");
        let master = firefox_key(&salt, &check, &wrapped).unwrap();
        assert_eq!(master, h("0580f839dbe1b5637da2477baa9e7cb99e5ed7d6f576eb30b7678a9c95e996d5"));
        // Another salt is another primary password.
        assert_eq!(firefox_key(&h("00"), &check, &wrapped), Err(true));
        assert_eq!(firefox_field("MEMEEPgAAAAAAAAAAAAAAAAAAAEwHQYJYIZIAWUDBAEqBBDbh+y9yutfAaUgMJJY8dkZBBAvQqekrXDXqgS9VVxA1bSG", &master).as_deref(), Some("fox"));
        assert_eq!(firefox_field("MDIEEPgAAAAAAAAAAAAAAAAAAAEwFAYIKoZIhvcNAwcECOuPaKDKBHCBBAggVT1nIeq3zg==", &master).as_deref(), Some("old"));
        // Before Firefox 75: PBE-SHA1-3DES.
        let old = nss_unwrap(&h("303c3028060b2a864886f70d010c05010330190414da68efed92465137f17b46ad71373315e3c1294b020101041093c307b57da91f92454ac9a2ee198278"), &h("8e221b11fe91f8812e7579e731dc35d116b692df"));
        assert_eq!(old.as_deref(), Some(&b"password-check"[..]));
    }
}
