//! OOXML EncryptedPackage decryption: Standard and Agile schemes.

use std::io::{Cursor, Read};

use base64::Engine;
use sha2::{Digest as _, Sha256, Sha384, Sha512};

use super::primitives::*;
use super::CryptoError;

// ---- OOXML Standard / Agile decryption -------------------------------------

/// Binary EncryptionHeader fields we need ([MS-OFFCRYPTO] 2.3.4.5-2.3.4.7).
pub(super) struct StandardInfo {
    key_bits: u32,
    salt: Vec<u8>,
    encrypted_verifier: Vec<u8>,
    encrypted_verifier_hash: Vec<u8>,
}

/// ECMA-376 Standard Encryption key derivation: 50 000 SHA-1 iterations with
/// the iterator *prepended*, then an HMAC-style 0x36/0x5c expansion.
pub(crate) fn standard_key(password: &str, salt: &[u8], key_bits: u32) -> Vec<u8> {
    let pw = utf16le(password);
    let mut h = sha1(&[salt, &pw]);
    for i in 0..50_000u32 {
        h = sha1(&[&le32(i), &h]);
    }
    let hfinal = sha1(&[&h, &le32(0)]);
    let xor_pad = |pad: u8| {
        let mut buf = vec![pad; 64];
        for (b, h) in buf.iter_mut().zip(hfinal.iter()) {
            *b ^= h;
        }
        buf
    };
    let x1 = sha1(&[&xor_pad(0x36)]);
    let x2 = sha1(&[&xor_pad(0x5c)]);
    let mut x3 = x1;
    x3.extend_from_slice(&x2);
    x3[..(key_bits / 8) as usize].to_vec()
}

/// Agile cipher parameters, from one XML node's attributes.
#[derive(Debug, Clone)]
pub(super) struct AgileParams {
    salt: Vec<u8>,
    block_size: usize,
    key_bits: usize,
    hash: AgileHash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AgileHash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl AgileHash {
    pub(super) fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        match self {
            AgileHash::Sha1 => sha1(parts),
            AgileHash::Sha256 => {
                let mut h = Sha256::new();
                for p in parts {
                    h.update(p);
                }
                h.finalize().to_vec()
            }
            AgileHash::Sha384 => {
                let mut h = Sha384::new();
                for p in parts {
                    h.update(p);
                }
                h.finalize().to_vec()
            }
            AgileHash::Sha512 => {
                let mut h = Sha512::new();
                for p in parts {
                    h.update(p);
                }
                h.finalize().to_vec()
            }
        }
    }

    pub(super) fn parse(name: &str) -> Result<Self, CryptoError> {
        match name {
            "SHA1" => Ok(AgileHash::Sha1),
            "SHA256" => Ok(AgileHash::Sha256),
            "SHA384" => Ok(AgileHash::Sha384),
            "SHA512" => Ok(AgileHash::Sha512),
            other => Err(CryptoError::Unsupported(format!("hash {other}"))),
        }
    }
}

/// The Agile block keys ([MS-OFFCRYPTO] 2.3.4.11.3). The data-integrity ones
/// are intentionally absent: this build does not verify the payload HMAC.
pub(super) const BK_VERIFIER_HASH_INPUT: [u8; 8] = [0xFE, 0xA7, 0xD2, 0x76, 0x3B, 0x4B, 0x9E, 0x79];
pub(super) const BK_VERIFIER_HASH_VALUE: [u8; 8] = [0xD7, 0xAA, 0x0F, 0x6D, 0x30, 0x61, 0x34, 0x4E];
pub(super) const BK_KEY_VALUE: [u8; 8] = [0x14, 0x6E, 0x0B, 0xE7, 0xAB, 0xAC, 0xD0, 0xD6];

#[derive(Debug)]
pub(super) struct AgileInfo {
    spin_count: u32,
    key_encryptor: AgileParams,
    encrypted_verifier_hash_input: Vec<u8>,
    encrypted_verifier_hash_value: Vec<u8>,
    encrypted_key_value: Vec<u8>,
    /// `<keyData>` parameters (payload segments).
    key_data: AgileParams,
}

pub(super) fn b64(s: &str) -> Result<Vec<u8>, CryptoError> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .map_err(|e| CryptoError::Format(format!("base64: {e}")))
}

/// Ceiling on the Agile KDF iteration count.
///
/// `spinCount` comes from the file, so a hostile descriptor can ask for
/// `u32::MAX` iterations — measured at ~8 µs each in a debug build, that is
/// ~9 hours of a core, and the thread cannot be killed (#149). Ten times
/// Word's 100 000 default leaves room for real producers while keeping the
/// derivation well inside the extractor budgets (1 M ≈ 8 s debug / <0.5 s
/// release).
pub(super) const MAX_AGILE_SPIN_COUNT: u32 = 1_000_000;

/// AES block sizes the IV normalisation can serve (bytes). Only the first 16
/// are ever used; the ceiling stops a file-declared `blockSize` from asking
/// `normalize_iv` for a multi-gigabyte buffer.
pub(super) const AGILE_BLOCK_SIZES: std::ops::RangeInclusive<usize> = 16..=32;

/// AES key sizes the Agile layer implements (bits) — the three `aes_cbc_decrypt`
/// accepts, and the three the derived hash is sliced down to.
pub(super) const AGILE_KEY_BITS: [usize; 3] = [128, 192, 256];

/// Parse the Agile EncryptionInfo XML descriptor with quick-xml.
pub(super) fn parse_agile_info(xml: &[u8]) -> Result<AgileInfo, CryptoError> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_reader(Cursor::new(xml));
    reader.config_mut().trim_text(true);

    let mut key_data: Option<AgileParams> = None;
    let mut encrypted_key: Option<AgileParams> = None;
    let mut spin_count: Option<u32> = None;
    let mut hash_input: Option<Vec<u8>> = None;
    let mut hash_value: Option<Vec<u8>> = None;
    let mut key_value: Option<Vec<u8>> = None;

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let name = e.local_name();
                match name.as_ref() {
                    b"keyData" => key_data = Some(agile_params(e)?),
                    b"encryptedKey" => {
                        let params = agile_params(e)?;
                        for a in e.attributes().with_checks(false) {
                            let a = a.map_err(|err| CryptoError::Format(format!("xml attr: {err}")))?;
                            match a.key.local_name().as_ref() {
                                b"spinCount" => {
                                    spin_count = Some(
                                        std::str::from_utf8(&a.value)
                                            .map_err(|e| CryptoError::Format(e.to_string()))?
                                            .parse()
                                            .map_err(|_| {
                                                CryptoError::Format("bad spinCount".into())
                                            })?,
                                    )
                                }
                                b"encryptedVerifierHashInput" => {
                                    hash_input = Some(b64(std::str::from_utf8(&a.value).map_err(
                                        |e| CryptoError::Format(e.to_string()),
                                    )?)?)
                                }
                                b"encryptedVerifierHashValue" => {
                                    hash_value = Some(b64(std::str::from_utf8(&a.value).map_err(
                                        |e| CryptoError::Format(e.to_string()),
                                    )?)?)
                                }
                                b"encryptedKeyValue" => {
                                    key_value = Some(b64(std::str::from_utf8(&a.value).map_err(
                                        |e| CryptoError::Format(e.to_string()),
                                    )?)?)
                                }
                                _ => {}
                            }
                        }
                        encrypted_key = Some(params);
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(CryptoError::Format(format!("xml: {e}"))),
            _ => {}
        }
        buf.clear();
    }

    if let Some(spin_count) = spin_count {
        if spin_count > MAX_AGILE_SPIN_COUNT {
            return Err(CryptoError::Format(format!(
                "agile spinCount {spin_count} exceeds cap {MAX_AGILE_SPIN_COUNT}"
            )));
        }
    }

    match (key_data, encrypted_key, spin_count, hash_input, hash_value, key_value) {
        (
            Some(key_data),
            Some(key_encryptor),
            Some(spin_count),
            Some(encrypted_verifier_hash_input),
            Some(encrypted_verifier_hash_value),
            Some(encrypted_key_value),
        ) => Ok(AgileInfo {
            spin_count,
            key_encryptor,
            encrypted_verifier_hash_input,
            encrypted_verifier_hash_value,
            encrypted_key_value,
            key_data,
        }),
        _ => Err(CryptoError::Format(
            "agile descriptor missing keyData/encryptedKey fields".into(),
        )),
    }
}

pub(super) fn agile_params(e: &quick_xml::events::BytesStart<'_>) -> Result<AgileParams, CryptoError> {
    let mut salt = None;
    let mut block_size = None;
    let mut key_bits = None;
    let mut hash = None;
    let mut cipher_ok = false;
    let mut chaining_ok = false;
    for a in e.attributes().with_checks(false) {
        let a = a.map_err(|err| CryptoError::Format(format!("xml attr: {err}")))?;
        let raw = std::str::from_utf8(&a.value).map_err(|e| CryptoError::Format(e.to_string()))?;
        match a.key.local_name().as_ref() {
            b"saltValue" => salt = Some(b64(raw)?),
            b"blockSize" => block_size = Some(raw.parse().map_err(|_| CryptoError::Format("bad blockSize".into()))?),
            b"keyBits" => key_bits = Some(raw.parse().map_err(|_| CryptoError::Format("bad keyBits".into()))?),
            b"hashAlgorithm" => hash = Some(AgileHash::parse(raw)?),
            b"cipherAlgorithm" => cipher_ok = raw == "AES",
            b"cipherChaining" => chaining_ok = raw == "ChainingModeCBC",
            _ => {}
        }
    }
    if !cipher_ok {
        return Err(CryptoError::Unsupported("agile cipherAlgorithm != AES".into()));
    }
    if !chaining_ok {
        return Err(CryptoError::Unsupported("agile cipherChaining != CBC".into()));
    }
    match (salt, block_size, key_bits, hash) {
        (Some(salt), Some(block_size), Some(key_bits), Some(hash)) => {
            // Both numbers are declared by the file (#149): `block_size` sizes
            // the IV buffer, `key_bits` indexes the derived hash. Bound them at
            // the untrusted-input boundary so `decrypt_agile` can trust them —
            // otherwise a hostile descriptor buys a multi-GiB `resize` or a
            // slice panic.
            if !AGILE_BLOCK_SIZES.contains(&block_size) {
                return Err(CryptoError::Format(format!(
                    "agile blockSize {block_size} outside {}..={}",
                    AGILE_BLOCK_SIZES.start(),
                    AGILE_BLOCK_SIZES.end()
                )));
            }
            if !AGILE_KEY_BITS.contains(&key_bits) {
                return Err(CryptoError::Format(format!(
                    "agile keyBits {key_bits} not one of {AGILE_KEY_BITS:?}"
                )));
            }
            Ok(AgileParams {
                salt,
                block_size,
                key_bits,
                hash,
            })
        }
        _ => Err(CryptoError::Format("agile params incomplete".into())),
    }
}

/// Agile iterated hash: H0 = H(salt ‖ pw), Hn = H(LE32(n) ‖ Hn-1).
pub(super) fn agile_iterated_hash(password: &str, salt: &[u8], hash: AgileHash, spin: u32) -> Vec<u8> {
    let pw = utf16le(password);
    let mut cur = hash.digest(&[salt, &pw]);
    for i in 0..spin {
        cur = hash.digest(&[&le32(i), &cur]);
    }
    cur
}

/// IV: the salt itself normalized to the block size with 0x36 (per spec for
/// the verifier/keyValue parts).
pub(super) fn normalize_iv(salt: &[u8], block_size: usize) -> Vec<u8> {
    let mut iv = salt.to_vec();
    iv.resize(block_size.max(1), 0x36);
    iv
}

/// Decrypt an OOXML `EncryptedPackage` CFB (a password-protected
/// `.docx`/`.xlsx`/`.pptx`) and return the OOXML zip bytes.
pub(crate) fn decrypt_ooxml_package(cfb_bytes: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> {
    let mut comp = cfb::CompoundFile::open(Cursor::new(cfb_bytes))
        .map_err(|e| CryptoError::Format(format!("cfb: {e}")))?;
    let mut info_stream = Vec::new();
    comp.open_stream("EncryptionInfo")
        .map_err(|_| CryptoError::Format("no EncryptionInfo stream".into()))?
        .read_to_end(&mut info_stream)
        .map_err(|e| CryptoError::Format(format!("read EncryptionInfo: {e}")))?;
    let mut package = Vec::new();
    comp.open_stream("EncryptedPackage")
        .map_err(|_| CryptoError::Format("no EncryptedPackage stream".into()))?
        .read_to_end(&mut package)
        .map_err(|e| CryptoError::Format(format!("read EncryptedPackage: {e}")))?;
    drop(comp);

    if info_stream.len() < 4 {
        return Err(CryptoError::Format("EncryptionInfo too short".into()));
    }
    let major = u16::from_le_bytes([info_stream[0], info_stream[1]]);
    let minor = u16::from_le_bytes([info_stream[2], info_stream[3]]);
    if package.len() < 8 {
        return Err(CryptoError::Format("EncryptedPackage too short".into()));
    }
    let total_size = u64::from_le_bytes(package[..8].try_into().expect("8 bytes")) as usize;

    match (major, minor) {
        (4, 4) => decrypt_agile(&info_stream[8..], &package[8..], total_size, password),
        (2..=4, 2) => decrypt_standard(&info_stream[4..], &package[8..], total_size, password),
        (3..=4, 3) => Err(CryptoError::Unsupported("extensible encryption".into())),
        (v, w) => Err(CryptoError::Unsupported(format!(
            "EncryptionInfo version {v}.{w}"
        ))),
    }
}

pub(super) fn decrypt_standard(
    body: &[u8],
    payload: &[u8],
    total_size: usize,
    password: &str,
) -> Result<Vec<u8>, CryptoError> {
    // body: flags(4) headerSize(4) header(headerSize) verifier(...)
    if body.len() < 8 {
        return Err(CryptoError::Format("standard info truncated".into()));
    }
    let header_size =
        u32::from_le_bytes([body[4], body[5], body[6], body[7]]) as usize;
    if body.len() < 8 + header_size {
        return Err(CryptoError::Format("standard header overruns".into()));
    }
    let header = &body[8..8 + header_size];
    if header.len() < 24 {
        return Err(CryptoError::Format("standard header too small".into()));
    }
    let alg_id = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let key_size = u32::from_le_bytes([header[16], header[17], header[18], header[19]]);
    if alg_id & 0xFF00 != 0x6600 {
        return Err(CryptoError::Unsupported("standard encryption with RC4".into()));
    }
    if !matches!(key_size, 128 | 192 | 256) {
        return Err(CryptoError::Unsupported(format!("keyBits {key_size}")));
    }
    let verifier = &body[8 + header_size..];
    // saltSize(4) salt(16) encVerifier(16) hashSize(4) encHash(32)
    if verifier.len() < 4 + 16 + 16 + 4 + 32 {
        return Err(CryptoError::Format("standard verifier truncated".into()));
    }
    let info = StandardInfo {
        key_bits: key_size,
        salt: verifier[4..20].to_vec(),
        encrypted_verifier: verifier[20..36].to_vec(),
        encrypted_verifier_hash: verifier[40..72].to_vec(),
    };

    let key = standard_key(password, &info.salt, info.key_bits);
    let mut verifier_plain = info.encrypted_verifier.clone();
    let mut hash_plain = info.encrypted_verifier_hash.clone();
    aes_ecb_decrypt(&key, &mut verifier_plain)?;
    aes_ecb_decrypt(&key, &mut hash_plain)?;
    if sha1(&[&verifier_plain]) != hash_plain[..20] {
        return Err(CryptoError::WrongPassword);
    }

    let mut plain = payload.to_vec();
    aes_ecb_decrypt(&key, &mut plain)?;
    if total_size > plain.len() {
        return Err(CryptoError::Format("package size overruns payload".into()));
    }
    plain.truncate(total_size);
    Ok(plain)
}

pub(super) fn decrypt_agile(
    xml: &[u8],
    payload: &[u8],
    total_size: usize,
    password: &str,
) -> Result<Vec<u8>, CryptoError> {
    let info = parse_agile_info(xml)?;
    let enc = &info.key_encryptor;
    if enc.block_size < 16 {
        return Err(CryptoError::Format("agile blockSize < 16".into()));
    }
    let iv = normalize_iv(&enc.salt, enc.block_size);

    let h = agile_iterated_hash(password, &enc.salt, enc.hash, info.spin_count);
    let derive = |block_key: &[u8]| -> Vec<u8> {
        enc.hash
            .digest(&[&h, block_key])[..enc.key_bits / 8]
            .to_vec()
    };

    // verifier: hash(hashInput) must equal the decrypted hashValue
    let mut hash_input = info.encrypted_verifier_hash_input.clone();
    let mut hash_value = info.encrypted_verifier_hash_value.clone();
    aes_cbc_decrypt(&derive(&BK_VERIFIER_HASH_INPUT), &iv, &mut hash_input)?;
    aes_cbc_decrypt(&derive(&BK_VERIFIER_HASH_VALUE), &iv, &mut hash_value)?;
    let actual = enc.hash.digest(&[&hash_input]);
    if !hash_value.starts_with(&actual) {
        return Err(CryptoError::WrongPassword);
    }

    // secret key: decrypt encryptedKeyValue
    let mut key_value = info.encrypted_key_value.clone();
    aes_cbc_decrypt(&derive(&BK_KEY_VALUE), &iv, &mut key_value)?;
    let secret = &key_value[..enc.key_bits / 8];

    // payload: 4096-byte segments, IV = H(keyDataSalt ‖ LE32(i)) truncated
    let salt = &info.key_data.salt;
    let hash = info.key_data.hash;
    let mut plain = Vec::with_capacity(payload.len());
    for (i, chunk) in payload.chunks(4096).enumerate() {
        let iv = {
            let mut v = hash.digest(&[salt, &le32(i as u32)]);
            v.truncate(16);
            v
        };
        let mut buf = chunk.to_vec();
        aes_cbc_decrypt(secret, &iv, &mut buf)?;
        plain.extend_from_slice(&buf);
    }
    if total_size > plain.len() {
        return Err(CryptoError::Format("package size overruns payload".into()));
    }
    plain.truncate(total_size);
    Ok(plain)
}
