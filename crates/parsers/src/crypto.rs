//! Password decryption for the four Office encryption schemes (#130).
//!
//! Schemes, in the order the ticket asked for them:
//!
//! 1. **BIFF `.xls` `FILEPASS`** (MS-XLS 2.5.12) — RC4 legacy (`wEncryption=1`,
//!    vMajor=1) and RC4 CryptoAPI (`wEncryption=2` after the (vMajor, vMinor)
//!    pair, keyBits 40/128). The whole `Workbook` stream is RC4-encrypted
//!    record-payload-wise with a re-key every 1024 bytes; the decrypted stream
//!    is handed back wrapped in a fresh CFB so calamine can parse it.
//! 2. **OOXML `EncryptedPackage`** (MS-OFFCRYPTO) — Standard (AES-ECB, 50 000
//!    SHA-1 iterations) and Agile (AES-CBC per 4096-byte segment, SHA-512,
//!    `spinCount` iterations). The decrypted bytes are the OOXML zip.
//!
//! Only the password path is implemented: certificate key encryptors (Agile),
//! secret-key reuse and the data-integrity HMAC are accepted but not verified
//! — the verifier check is what distinguishes right from wrong passwords, and
//! the verifier is bound to the password, not the payload.
//!
//! Algorithms follow the reference implementation `msoffcrypto-tool`
//! (`method/rc4.py`, `method/rc4_cryptoapi.py`, `method/ecma376_standard.py`,
//! `method/ecma376_agile.py`); the known-answer tests below pin its doctest
//! vectors, so a spec deviation fails loudly here instead of in front of a
//! user with a locked file.

use std::io::{Cursor, Read, Write};

use aes::cipher::{Block, BlockCipherDecrypt, KeyInit};
use base64::Engine;
use md5::Md5;
use sha1::Sha1;
use sha2::{Digest as _, Sha256, Sha384, Sha512};

/// Everything the unlock path can fail with. `WrongPassword` is the ticket's
/// dedicated semantic — it must never surface as a parse failure, and the
/// scanner leaves the file's recorded state untouched on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CryptoError {
    /// The password did not verify against the container's verifier.
    WrongPassword,
    /// Encrypted, but with a scheme this build does not implement (XOR
    /// obfuscation, extensible encryption, certificate key encryptor, RC4
    /// standard encryption).
    Unsupported(String),
    /// The encryption metadata itself is malformed.
    Format(String),
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CryptoError::WrongPassword => write!(f, "wrong password"),
            CryptoError::Unsupported(s) => write!(f, "unsupported encryption: {s}"),
            CryptoError::Format(m) => write!(f, "encryption metadata: {m}"),
        }
    }
}

// ---- primitives -----------------------------------------------------------

fn le32(n: u32) -> [u8; 4] {
    n.to_le_bytes()
}

fn utf16le(password: &str) -> Vec<u8> {
    password.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// RC4 with one key over one buffer (RC4 is symmetric; encrypt == decrypt).
fn rc4_apply(key: &[u8], data: &mut [u8]) -> Result<(), CryptoError> {
    use aes::cipher::StreamCipher;
    let mut cipher = rc4::Rc4::new_from_slice(key)
        .map_err(|e| CryptoError::Format(format!("rc4 key: {e}")))?;
    cipher.apply_keystream(data);
    Ok(())
}

/// AES-ECB decrypt in place; `data.len()` must be a multiple of 16.
fn aes_ecb_decrypt(key: &[u8], data: &mut [u8]) -> Result<(), CryptoError> {
    if !data.len().is_multiple_of(16) {
        return Err(CryptoError::Format(format!(
            "aes payload {len} not a 16-byte multiple",
            len = data.len()
        )));
    }
    macro_rules! run {
        ($t:ty) => {{
            let cipher =
                <$t as KeyInit>::new_from_slice(key).map_err(|e| CryptoError::Format(format!("aes key: {e}")))?;
            for chunk in data.chunks_exact_mut(16) {
                let b: &mut Block<$t> = chunk
                    .try_into()
                    .expect("16-byte chunk guaranteed by chunks_exact_mut");
                cipher.decrypt_block(b);
            }
        }};
    }
    match key.len() {
        16 => run!(aes::Aes128),
        24 => run!(aes::Aes192),
        32 => run!(aes::Aes256),
        n => return Err(CryptoError::Format(format!("aes key size {n}"))),
    }
    Ok(())
}

/// AES-CBC decrypt (no padding removal — callers truncate themselves).
fn aes_cbc_decrypt(key: &[u8], iv: &[u8], data: &mut [u8]) -> Result<(), CryptoError> {
    if !data.len().is_multiple_of(16) || iv.len() < 16 {
        return Err(CryptoError::Format("cbc payload/iv size".into()));
    }
    macro_rules! run {
        ($t:ty) => {{
            let cipher =
                <$t as KeyInit>::new_from_slice(key).map_err(|e| CryptoError::Format(format!("aes key: {e}")))?;
            let mut prev: Block<$t> = *<&Block<$t>>::try_from(&iv[..16])
                .expect("iv checked to be >= 16 bytes");
            for chunk in data.chunks_exact_mut(16) {
                let cipher_block = *<&Block<$t>>::try_from(&*chunk)
                    .expect("16-byte chunk guaranteed by chunks_exact_mut");
                let mut plain = cipher_block;
                cipher.decrypt_block(&mut plain);
                for (out, (p, iv_b)) in chunk.iter_mut().zip(plain.iter().zip(prev.iter())) {
                    *out = p ^ iv_b;
                }
                prev = cipher_block;
            }
        }};
    }
    match key.len() {
        16 => run!(aes::Aes128),
        24 => run!(aes::Aes192),
        32 => run!(aes::Aes256),
        n => return Err(CryptoError::Format(format!("aes key size {n}"))),
    }
    Ok(())
}

fn sha1(data: &[&[u8]]) -> Vec<u8> {
    let mut h = Sha1::new();
    for part in data {
        h.update(part);
    }
    h.finalize().to_vec()
}

fn md5(data: &[&[u8]]) -> Vec<u8> {
    let mut h = Md5::new();
    for part in data {
        h.update(part);
    }
    h.finalize().to_vec()
}

// ---- BIFF RC4 legacy (MS-XLS, Office 97/2000) ------------------------------

/// Key schedule for `wEncryption=1`, vMajor=1: MD5-based ([MS-XLS] 2.3.1).
pub(crate) fn biff_rc4_legacy_key(password: &str, salt: &[u8], block: u32) -> Vec<u8> {
    let pw = utf16le(password);
    let h0 = md5(&[&pw]);
    let mut buf = Vec::with_capacity(16 * 21);
    for _ in 0..16 {
        buf.extend_from_slice(&h0[..5]);
        buf.extend_from_slice(salt);
    }
    let h1 = md5(&[&buf]);
    md5(&[&h1[..5], &le32(block)])
}

// ---- RC4 CryptoAPI (MS-XLS / MS-OFFCRYPTO shared derivation) ---------------

/// SHA-1 based key derivation used by RC4 CryptoAPI ([MS-OFFCRYPTO] 2.3.4.10's
/// binary twin). 40-bit keys are padded with 11 zero bytes.
pub(crate) fn rc4_cryptoapi_key(password: &str, salt: &[u8], key_bits: u32, block: u32) -> Vec<u8> {
    let pw = utf16le(password);
    let h0 = sha1(&[salt, &pw]);
    let hfinal = sha1(&[&h0, &le32(block)]);
    if key_bits == 40 {
        let mut key = hfinal[..5].to_vec();
        key.extend_from_slice(&[0u8; 11]);
        key
    } else {
        hfinal[..(key_bits / 8) as usize].to_vec()
    }
}

/// RC4 stream with a fresh key per `blocksize` chunk (the re-key every 1024
/// bytes the Office binary formats use; the last short chunk gets its own key).
fn rc4_stream_decrypt<F>(make_key: F, data: &[u8], blocksize: usize) -> Result<Vec<u8>, CryptoError>
where
    F: Fn(u32) -> Result<Vec<u8>, CryptoError>,
{
    let mut out = Vec::with_capacity(data.len());
    for (i, chunk) in data.chunks(blocksize).enumerate() {
        let key = make_key(i as u32)?;
        let mut buf = chunk.to_vec();
        rc4_apply(&key, &mut buf)?;
        out.extend_from_slice(&buf);
    }
    Ok(out)
}

/// Verify a password against an RC4 verifier pair. `hash_of` selects the
/// verifier hash algorithm (MD5 for legacy RC4, SHA-1 for CryptoAPI).
fn verify_rc4(
    key: &[u8],
    encrypted_verifier: &[u8],
    encrypted_hash: &[u8],
    hash_of: fn(&[&[u8]]) -> Vec<u8>,
) -> Result<(), CryptoError> {
    let mut buf = encrypted_verifier.to_vec();
    buf.extend_from_slice(encrypted_hash);
    rc4_apply(key, &mut buf)?;
    let (verifier, hash) = buf.split_at(encrypted_verifier.len());
    let expected = hash_of(&[verifier]);
    if expected.as_slice() == hash {
        Ok(())
    } else {
        Err(CryptoError::WrongPassword)
    }
}

// ---- BIFF FILEPASS decryption ----------------------------------------------

/// BIFF record ids involved in decryption.
const REC_BOF: u16 = 0x0809;
const REC_FILEPASS: u16 = 0x002F;
const REC_INTERFACE_HDR: u16 = 0x00E1;
const REC_RRD_HEAD: u16 = 0x00E2;
const REC_RRD_INFO: u16 = 0x00E3;
const REC_USR_EXCL: u16 = 0x0153;
const REC_FILE_LOCK: u16 = 0x0195;
const REC_BOUND_SHEET8: u16 = 0x0085;

/// Records whose payload stays plaintext inside an encrypted workbook
/// (MS-XLS 2.4.x "MUST NOT be obfuscated or encrypted" list).
fn is_plaintext_record(id: u16) -> bool {
    matches!(
        id,
        REC_BOF | REC_FILEPASS | REC_USR_EXCL | REC_FILE_LOCK | REC_INTERFACE_HDR | REC_RRD_INFO
            | REC_RRD_HEAD
    )
}

/// Decrypt the `Workbook` stream of a BIFF-encrypted `.xls` and return a
/// standalone CFB holding the decrypted stream (calamine parses CFBs, not raw
/// BIFF streams). The output stream keeps the encrypted stream's exact record
/// layout — the `FILEPASS` record is zeroed in place, which preserves the
/// `BoundSheet8.lbPlyPos` offsets calamine navigates by.
pub(crate) fn decrypt_biff_workbook(cfb_bytes: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> {
    let mut comp = cfb::CompoundFile::open(Cursor::new(cfb_bytes))
        .map_err(|e| CryptoError::Format(format!("cfb: {e}")))?;
    let stream_name = ["Workbook", "Book"]
        .into_iter()
        .find(|n| comp.exists(n))
        .ok_or_else(|| CryptoError::Format("no Workbook stream".into()))?;
    let mut stream = Vec::new();
    comp.open_stream(stream_name)
        .map_err(|e| CryptoError::Format(format!("cfb stream: {e}")))?
        .read_to_end(&mut stream)
        .map_err(|e| CryptoError::Format(format!("cfb read: {e}")))?;
    drop(comp);

    // The RC4 keystream is aligned to the *stream* offsets: each record's
    // 4-byte header consumes keystream too (msoffcrypto feeds zeros for it).
    // Build the encrypted image + a plain template side by side, decrypt the
    // image, then fill the template's placeholders from the plain bytes.
    let mut encrypted_image: Vec<u8> = Vec::with_capacity(stream.len());
    // (record header, plaintext payload prefix or None for "from decrypted")
    // The template is reconstructed positionally below, so only the
    // encrypted_image needs bookkeeping here.
    let mut records: Vec<(u16, usize)> = Vec::new();
    {
        let mut pos = 0usize;
        while pos + 4 <= stream.len() {
            let id = u16::from_le_bytes([stream[pos], stream[pos + 1]]);
            let len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
            let payload_end = pos + 4 + len;
            if payload_end > stream.len() {
                return Err(CryptoError::Format(format!(
                    "record 0x{id:04X} overruns the Workbook stream"
                )));
            }
            records.push((id, len));
            if is_plaintext_record(id) {
                encrypted_image.extend(std::iter::repeat_n(0u8, 4 + len));
            } else if id == REC_BOUND_SHEET8 {
                // header + the plain 4-byte lbPlyPos both consume zeros
                encrypted_image.extend(std::iter::repeat_n(0u8, 8));
                encrypted_image.extend_from_slice(&stream[pos + 8..payload_end]);
            } else {
                encrypted_image.extend(std::iter::repeat_n(0u8, 4));
                encrypted_image.extend_from_slice(&stream[pos + 4..payload_end]);
            }
            pos = payload_end;
        }
    }

    // Password verification + key schedule for the stream.
    let filepass = find_filepass(&stream)?.ok_or_else(|| {
        // The caller only routes encrypted containers here; a missing record
        // is a metadata defect, not a password failure.
        CryptoError::Format("FILEPASS record not found".into())
    })?;
    let make_key: Box<dyn Fn(u32) -> Result<Vec<u8>, CryptoError>> = {
        let (payload_off, payload_len) = filepass;
        let payload = &stream[payload_off..payload_off + payload_len];
        if payload.len() < 6 {
            return Err(CryptoError::Format("FILEPASS payload too short".into()));
        }
        let w_encryption = u16::from_le_bytes([payload[0], payload[1]]);
        let pw = password.to_string();
        match w_encryption {
            0 => return Err(CryptoError::Unsupported("XOR obfuscation".into())),
            1 => {
                let v_major = u16::from_le_bytes([payload[2], payload[3]]);
                let v_minor = u16::from_le_bytes([payload[4], payload[5]]);
                match (v_major, v_minor) {
                    (1, 1) => {
                        // legacy RC4: salt(16) verifier(16) hash(16)
                        if payload.len() < 54 {
                            return Err(CryptoError::Format("RC4 FILEPASS too short".into()));
                        }
                        let (salt, rest) = payload[6..].split_at(16);
                        let (verifier, hash) = rest.split_at(16);
                        verify_rc4(&biff_rc4_legacy_key(password, salt, 0), verifier, hash, md5)?;
                        let salt = salt.to_vec();
                        Box::new(move |block| Ok(biff_rc4_legacy_key(&pw, &salt, block)))
                    }
                    (2..=4, 2) => {
                        let parsed = parse_cryptoapi_filepass(&payload[6..])?;
                        let key = rc4_cryptoapi_key(password, &parsed.salt, parsed.key_bits, 0);
                        verify_rc4(&key, &parsed.encrypted_verifier, &parsed.encrypted_hash, sha1)?;
                        let salt = parsed.salt;
                        let key_bits = parsed.key_bits;
                        Box::new(move |block| Ok(rc4_cryptoapi_key(&pw, &salt, key_bits, block)))
                    }
                    (v, w) => {
                        return Err(CryptoError::Unsupported(format!(
                            "FILEPASS version {v}.{w}"
                        )))
                    }
                }
            }
            other => {
                return Err(CryptoError::Unsupported(format!(
                    "FILEPASS type {other:#06x}"
                )))
            }
        }
    };

    let plain_image = rc4_stream_decrypt(&make_key, &encrypted_image, 1024)?;

    // Reassemble: same record layout as the encrypted stream, payloads (and
    // the FILEPASS record, zeroed) replaced from the plain image.
    let mut plain_stream = Vec::with_capacity(stream.len());
    let mut image_pos = 0usize;
    let mut pos = 0usize;
    for &(id, len) in &records {
        let payload_end = pos + 4 + len;
        if id == REC_FILEPASS {
            // msoffcrypto's layout: id zeroed, length preserved, payload
            // zeros — a no-op record calamine skips, with the stream size
            // (and the BoundSheet8.lbPlyPos offsets) kept intact.
            plain_stream.extend_from_slice(&[0u8, 0u8]);
            plain_stream.extend_from_slice(&(len as u16).to_le_bytes());
            plain_stream.extend(std::iter::repeat_n(0u8, len));
        } else if is_plaintext_record(id) {
            plain_stream.extend_from_slice(&stream[pos..payload_end]);
        } else if id == REC_BOUND_SHEET8 {
            plain_stream.extend_from_slice(&stream[pos..pos + 8]); // header + lbPlyPos
            plain_stream.extend_from_slice(&plain_image[image_pos + 8..image_pos + 4 + len]);
        } else {
            plain_stream.extend_from_slice(&stream[pos..pos + 4]); // header
            plain_stream.extend_from_slice(&plain_image[image_pos + 4..image_pos + 4 + len]);
        }
        image_pos += 4 + len;
        pos = payload_end;
    }

    // Wrap the decrypted stream in a fresh CFB so calamine can parse it.
    // Version 3 (512-byte sectors) on purpose: calamine's CFB reader rejects
    // a V4 file whose root entry has no mini-stream chain (cfb's V4 default).
    let mut out = cfb::CompoundFile::create_with_version(cfb::Version::V3, Cursor::new(Vec::new()))
        .map_err(|e| CryptoError::Format(format!("cfb create: {e}")))?;
    out.create_stream("Workbook")
        .map_err(|e| CryptoError::Format(format!("cfb stream create: {e}")))?
        .write_all(&plain_stream)
        .map_err(|e| CryptoError::Format(format!("cfb write: {e}")))?;
    out.flush().map_err(|e| CryptoError::Format(format!("cfb flush: {e}")))?;
    Ok(out.into_inner().into_inner())
}

/// Locate the FILEPASS record in the globals substream; returns its payload
/// offset + length. Mirrors `sheet.rs::scan_for_filepass`'s guards (stops at
/// EOF / nested BOF, zero length means unencrypted).
fn find_filepass(stream: &[u8]) -> Result<Option<(usize, usize)>, CryptoError> {
    if stream.len() < 4 {
        return Err(CryptoError::Format("empty Workbook stream".into()));
    }
    let mut pos = 0usize;
    while pos + 4 <= stream.len() {
        let id = u16::from_le_bytes([stream[pos], stream[pos + 1]]);
        let len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
        if id == REC_FILEPASS {
            return if len == 0 {
                Ok(None)
            } else {
                Ok(Some((pos + 4, len)))
            };
        }
        if id == 0x000A /* EOF */ || (id == REC_BOF && pos > 0) {
            return Ok(None);
        }
        pos += 4 + len;
    }
    Ok(None)
}

/// RC4 CryptoAPI EncryptionHeader + EncryptionVerifier inside a FILEPASS
/// payload: a headerSize-led header (keySize inside), then
/// saltSize/salt/verifier/hash. Returns the salt, the effective keyBits
/// (header 0 → 40) and the encrypted verifier pair.
struct CryptoApiVerifier {
    salt: Vec<u8>,
    key_bits: u32,
    encrypted_verifier: Vec<u8>,
    encrypted_hash: Vec<u8>,
}

fn parse_cryptoapi_filepass(body: &[u8]) -> Result<CryptoApiVerifier, CryptoError> {
    if body.len() < 8 {
        return Err(CryptoError::Format("CryptoAPI header truncated".into()));
    }
    let header_size = u32::from_le_bytes([body[4], body[5], body[6], body[7]]) as usize;
    if body.len() < 8 + header_size {
        return Err(CryptoError::Format("CryptoAPI header overruns".into()));
    }
    let header = &body[8..8 + header_size];
    if header.len() < 24 {
        return Err(CryptoError::Format("CryptoAPI header too small".into()));
    }
    // header: Flags(4) SizeExtra(4) AlgID(4) AlgIDHash(4) KeySize(4)
    // ProviderType(4) Reserved1(4) Reserved2(4) [CSPName…]
    let key_size = u32::from_le_bytes([header[16], header[17], header[18], header[19]]);
    let key_bits = if key_size == 0 { 0x28 } else { key_size };
    if key_bits != 40 && key_bits != 128 {
        return Err(CryptoError::Unsupported(format!(
            "RC4 CryptoAPI keyBits {key_bits}"
        )));
    }
    let verifier = &body[8 + header_size..];
    // saltSize(4) salt(16) encryptedVerifier(16) hashSize(4) encryptedHash(20)
    if verifier.len() < 4 + 16 + 16 + 4 + 20 {
        return Err(CryptoError::Format("CryptoAPI verifier truncated".into()));
    }
    Ok(CryptoApiVerifier {
        salt: verifier[4..20].to_vec(),
        key_bits,
        encrypted_verifier: verifier[20..36].to_vec(),
        encrypted_hash: verifier[40..60].to_vec(),
    })
}

// ---- OOXML Standard / Agile decryption -------------------------------------

/// Binary EncryptionHeader fields we need ([MS-OFFCRYPTO] 2.3.4.5-2.3.4.7).
struct StandardInfo {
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
struct AgileParams {
    salt: Vec<u8>,
    block_size: usize,
    key_bits: usize,
    hash: AgileHash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgileHash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl AgileHash {
    fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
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

    fn parse(name: &str) -> Result<Self, CryptoError> {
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
const BK_VERIFIER_HASH_INPUT: [u8; 8] = [0xFE, 0xA7, 0xD2, 0x76, 0x3B, 0x4B, 0x9E, 0x79];
const BK_VERIFIER_HASH_VALUE: [u8; 8] = [0xD7, 0xAA, 0x0F, 0x6D, 0x30, 0x61, 0x34, 0x4E];
const BK_KEY_VALUE: [u8; 8] = [0x14, 0x6E, 0x0B, 0xE7, 0xAB, 0xAC, 0xD0, 0xD6];

#[derive(Debug)]
struct AgileInfo {
    spin_count: u32,
    key_encryptor: AgileParams,
    encrypted_verifier_hash_input: Vec<u8>,
    encrypted_verifier_hash_value: Vec<u8>,
    encrypted_key_value: Vec<u8>,
    /// `<keyData>` parameters (payload segments).
    key_data: AgileParams,
}

fn b64(s: &str) -> Result<Vec<u8>, CryptoError> {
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
const MAX_AGILE_SPIN_COUNT: u32 = 1_000_000;

/// AES block sizes the IV normalisation can serve (bytes). Only the first 16
/// are ever used; the ceiling stops a file-declared `blockSize` from asking
/// `normalize_iv` for a multi-gigabyte buffer.
const AGILE_BLOCK_SIZES: std::ops::RangeInclusive<usize> = 16..=32;

/// AES key sizes the Agile layer implements (bits) — the three `aes_cbc_decrypt`
/// accepts, and the three the derived hash is sliced down to.
const AGILE_KEY_BITS: [usize; 3] = [128, 192, 256];

/// Parse the Agile EncryptionInfo XML descriptor with quick-xml.
fn parse_agile_info(xml: &[u8]) -> Result<AgileInfo, CryptoError> {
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

fn agile_params(e: &quick_xml::events::BytesStart<'_>) -> Result<AgileParams, CryptoError> {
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
fn agile_iterated_hash(password: &str, salt: &[u8], hash: AgileHash, spin: u32) -> Vec<u8> {
    let pw = utf16le(password);
    let mut cur = hash.digest(&[salt, &pw]);
    for i in 0..spin {
        cur = hash.digest(&[&le32(i), &cur]);
    }
    cur
}

/// IV: the salt itself normalized to the block size with 0x36 (per spec for
/// the verifier/keyValue parts).
fn normalize_iv(salt: &[u8], block_size: usize) -> Vec<u8> {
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

fn decrypt_standard(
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

fn decrypt_agile(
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

// ---- tests -----------------------------------------------------------------

#[cfg(any(test, feature = "test-support"))]
#[allow(dead_code)]
pub mod sample_builders {
    //! In-test constructors of *real* encrypted samples: the repo's #129
    //! fixtures carry random payloads (they only prove detection), so the
    //! unlock path needs samples that actually decrypt. Built with the same
    //! algorithms this module implements — round-trips, plus the known-answer
    //! vectors above to keep the algorithms honest.

    use std::io::Write;

    use super::*;

    /// Build a V3 CFB with the named streams (calamine only reads V3).
    pub fn cfb_with(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut comp = cfb::CompoundFile::create_with_version(
            cfb::Version::V3,
            std::io::Cursor::new(Vec::new()),
        )
        .unwrap();
        for (name, data) in streams {
            comp.create_stream(name).unwrap().write_all(data).unwrap();
        }
        comp.flush().unwrap();
        comp.into_inner().into_inner()
    }

    /// RC4-with-rekey applied in the *encryption* direction — identical to
    /// `rc4_stream_decrypt` because RC4 is symmetric.
    fn rc4_stream_encrypt<F>(make_key: F, data: &[u8], blocksize: usize) -> Vec<u8>
    where
        F: Fn(u32) -> Vec<u8>,
    {
        let mut out = Vec::with_capacity(data.len());
        for (i, chunk) in data.chunks(blocksize).enumerate() {
            let key = make_key(i as u32);
            let mut buf = chunk.to_vec();
            rc4_apply(&key, &mut buf).unwrap();
            out.extend_from_slice(&buf);
        }
        out
    }

    /// Encrypt a plain BIFF `Workbook` stream and wrap it in a CFB with a
    /// `FILEPASS` record of the requested kind. `kind`: (1,1) legacy RC4,
    /// (2,2) RC4 CryptoAPI with the given keyBits.
    /// Encrypt a plain BIFF `Workbook` stream and wrap it in a CFB with a
    /// `FILEPASS` record of the requested kind. Returns the CFB bytes, the
    /// total size (header + payload) of the inserted FILEPASS record, and the
    /// **adjusted** plain stream the encryption started from — FILEPASS is
    /// inserted after the BOF, so every `BoundSheet8.lbPlyPos` shifts by that
    /// size (real Office-encrypted workbooks carry the with-FILEPASS offsets).
    /// The decryptor zero-fills FILEPASS preserving stream size, so the
    /// decrypted stream is exactly this adjusted stream with the record
    /// zeroed — that is what tests compare against.
    ///
    /// `cryptoapi`: `None` = legacy RC4 (wEnc=1, vMajor=1), `Some(bits)` =
    /// RC4 CryptoAPI (wEnc=1, vMajor=2, vMinor=2).
    pub fn build_encrypted_xls(
        plain_stream: &[u8],
        password: &str,
        salt: &[u8; 16],
        cryptoapi: Option<u32>,
    ) -> (Vec<u8>, usize, Vec<u8>) {
        let bof_len =
            u16::from_le_bytes([plain_stream[2], plain_stream[3]]) as usize;
        assert_eq!(
            u16::from_le_bytes([plain_stream[0], plain_stream[1]]),
            0x0809,
            "fixture must start with BOF"
        );

        // FILEPASS record payload (plaintext in the encrypted file)
        let filepass_payload: Vec<u8> = match cryptoapi {
            None => {
                let verifier = [0x5Au8; 16];
                let hash = md5(&[&verifier]);
                // verifier + hash are RC4-encrypted as ONE stream
                let mut pair = verifier.to_vec();
                pair.extend_from_slice(&hash);
                let key = biff_rc4_legacy_key(password, salt, 0);
                rc4_apply(&key, &mut pair).unwrap();
                let mut p = vec![1u8, 0, 1, 0, 1, 0]; // wEnc=1, vMajor=1, vMinor=1
                p.extend_from_slice(salt);
                p.extend_from_slice(&pair);
                p
            }
            Some(key_bits) => {
                let verifier = [0x5Au8; 16];
                let hash = sha1(&[&verifier]); // 20 bytes stored
                let key = rc4_cryptoapi_key(password, salt, key_bits, 0);
                let mut pair = verifier.to_vec();
                pair.extend_from_slice(&hash);
                rc4_apply(&key, &mut pair).unwrap();
                // EncryptionHeader per MS-OFFCRYPTO 2.3.5.1: outer Flags(4),
                // HeaderSize(4), then the 2.3.2 EncryptionHeader (Flags,
                // SizeExtra, AlgID, AlgIDHash, KeySize, ProviderType,
                // Reserved1/2 — CSPName omitted, the parser ignores it).
                let mut blob = Vec::new();
                blob.extend_from_slice(&0x00000024u32.to_le_bytes()); // inner Flags
                blob.extend_from_slice(&0u32.to_le_bytes()); // SizeExtra
                blob.extend_from_slice(&0x00006801u32.to_le_bytes()); // RC4
                blob.extend_from_slice(&0x00008004u32.to_le_bytes()); // SHA-1
                blob.extend_from_slice(&key_bits.to_le_bytes()); // KeySize
                blob.extend_from_slice(&1u32.to_le_bytes()); // ProviderType
                blob.extend_from_slice(&[0u8; 8]); // Reserved1/2
                assert_eq!(blob.len(), 32);
                let mut p = vec![1u8, 0, 2, 0, 2, 0]; // wEnc=1, vMajor=2, vMinor=2
                p.extend_from_slice(&0x00000024u32.to_le_bytes()); // outer Flags
                p.extend_from_slice(&(blob.len() as u32).to_le_bytes()); // HeaderSize
                p.extend_from_slice(&blob);
                p.extend_from_slice(&16u32.to_le_bytes()); // SaltSize
                p.extend_from_slice(salt);
                p.extend_from_slice(&pair[..16]); // EncryptedVerifier
                p.extend_from_slice(&20u32.to_le_bytes()); // VerifierHashSize
                p.extend_from_slice(&pair[16..]); // EncryptedVerifierHash
                p
            }
        };
        let filepass_len = filepass_payload.len();
        let fp_size = 4 + filepass_len;

        // shift every BoundSheet8.lbPlyPos by the inserted record's size
        let mut adjusted = plain_stream.to_vec();
        {
            let mut pos = 4 + bof_len;
            while pos + 4 <= adjusted.len() {
                let id = u16::from_le_bytes([adjusted[pos], adjusted[pos + 1]]);
                let len = u16::from_le_bytes([adjusted[pos + 2], adjusted[pos + 3]]) as usize;
                let payload_end = pos + 4 + len;
                assert!(payload_end <= adjusted.len(), "fixture stream overrun");
                if id == REC_BOUND_SHEET8 {
                    let lb = u32::from_le_bytes([
                        adjusted[pos + 4],
                        adjusted[pos + 5],
                        adjusted[pos + 6],
                        adjusted[pos + 7],
                    ]);
                    let shifted = lb + fp_size as u32;
                    adjusted[pos + 4..pos + 8].copy_from_slice(&shifted.to_le_bytes());
                }
                pos = payload_end;
            }
        }

        let make_key = |block: u32| -> Vec<u8> {
            match cryptoapi {
                None => biff_rc4_legacy_key(password, salt, block),
                Some(bits) => rc4_cryptoapi_key(password, salt, bits, block),
            }
        };
        // RC4 image: zeros for the BOF/FILEPASS slots, record headers and the
        // plain lbPlyPos; real payload bytes everywhere else. One keystream
        // pass in stream order — the exact inverse of the decryptor's walk.
        let image = rc4_stream_encrypt(
            make_key,
            &build_plain_image(&adjusted, bof_len, filepass_len),
            1024,
        );
        let encrypted = rebuild_encrypted_stream(
            &adjusted,
            &image,
            bof_len,
            filepass_len,
            &filepass_payload,
        );
        (cfb_with(&[("Workbook", encrypted)]), fp_size, adjusted)
    }

    /// The RC4 input image for the whole stream: zeros for plain record
    /// slots (BOF, FILEPASS), zeros for record headers and lbPlyPos, real
    /// payload bytes elsewhere.
    fn build_plain_image(stream: &[u8], bof_len: usize, filepass_len: usize) -> Vec<u8> {
        let mut image = Vec::new();
        image.extend(std::iter::repeat_n(0u8, 4 + bof_len));
        image.extend(std::iter::repeat_n(0u8, 4 + filepass_len));
        let mut pos = 4 + bof_len;
        while pos + 4 <= stream.len() {
            let id = u16::from_le_bytes([stream[pos], stream[pos + 1]]);
            let len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
            let payload_end = pos + 4 + len;
            if is_plaintext_record(id) {
                image.extend(std::iter::repeat_n(0u8, 4 + len));
            } else if id == REC_BOUND_SHEET8 {
                image.extend(std::iter::repeat_n(0u8, 8));
                image.extend_from_slice(&stream[pos + 8..payload_end]);
            } else {
                image.extend(std::iter::repeat_n(0u8, 4));
                image.extend_from_slice(&stream[pos + 4..payload_end]);
            }
            pos = payload_end;
        }
        image
    }

    /// Encrypted Workbook stream = plain BOF + plain FILEPASS + per record:
    /// plain header (+ plain lbPlyPos) + the ciphertext from `image`.
    fn rebuild_encrypted_stream(
        stream: &[u8],
        image: &[u8],
        bof_len: usize,
        filepass_len: usize,
        filepass_payload: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&stream[..4 + bof_len]);
        out.extend_from_slice(&0x002Fu16.to_le_bytes());
        out.extend_from_slice(&(filepass_len as u16).to_le_bytes());
        out.extend_from_slice(filepass_payload);
        let mut image_pos = (4 + bof_len) + (4 + filepass_len);
        let mut pos = 4 + bof_len;
        while pos + 4 <= stream.len() {
            let id = u16::from_le_bytes([stream[pos], stream[pos + 1]]);
            let len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
            let payload_end = pos + 4 + len;
            out.extend_from_slice(&stream[pos..pos + 4]);
            if is_plaintext_record(id) {
                out.extend_from_slice(&stream[pos + 4..payload_end]);
            } else if id == REC_BOUND_SHEET8 {
                out.extend_from_slice(&stream[pos + 4..pos + 8]); // lbPlyPos plain
                out.extend_from_slice(&image[image_pos + 8..image_pos + 4 + len]);
            } else {
                out.extend_from_slice(&image[image_pos + 4..image_pos + 4 + len]);
            }
            image_pos += 4 + len;
            pos = payload_end;
        }
        out
    }

    /// Encrypt `zip` as an Agile-encrypted OOXML package, wrapped in a CFB.
    ///
    /// `derive_spin` is what the fixture's key is actually derived with;
    /// `declared_spin` is what the descriptor tells the reader to use. They
    /// are separate so a hostile descriptor can be built without paying its
    /// cost here (#149): the reader must reject it on the declared value
    /// alone.
    pub fn build_encrypted_ooxml_agile(
        zip: &[u8],
        password: &str,
        derive_spin: u32,
        declared_spin: u32,
    ) -> Vec<u8> {
        let hash = AgileHash::Sha512;
        let enc_salt: [u8; 16] = core::array::from_fn(|i| i as u8 + 1);
        let data_salt: [u8; 16] = core::array::from_fn(|i| (i as u8).wrapping_mul(17).wrapping_add(3));
        let key_bits = 256usize;

        let h = agile_iterated_hash(password, &enc_salt, hash, derive_spin);
        let derive = |bk: &[u8]| hash.digest(&[&h, bk])[..key_bits / 8].to_vec();

        let verifier_input: Vec<u8> = (0..16u8).collect();
        let verifier_hash = hash.digest(&[&verifier_input]);

        let mut enc_input = verifier_input.clone();
        let mut enc_hash_value = verifier_hash.clone();
        let secret = (32u8..64u8).collect::<Vec<u8>>(); // the payload's secret key
        let mut enc_key_value = secret.clone();
        aes_cbc_encrypt(&derive(&BK_VERIFIER_HASH_INPUT), &enc_salt, &mut enc_input);
        // hash is 64 bytes — already a multiple of the block size
        aes_cbc_encrypt(&derive(&BK_VERIFIER_HASH_VALUE), &enc_salt, &mut enc_hash_value);
        aes_cbc_encrypt(&derive(&BK_KEY_VALUE), &enc_salt, &mut enc_key_value);

        // payload: LE64 size + 4096-byte AES-CBC segments
        let mut package: Vec<u8> = (zip.len() as u64).to_le_bytes().to_vec();
        for (i, chunk) in zip.chunks(4096).enumerate() {
            let iv = {
                let mut v = hash.digest(&[&data_salt, &le32(i as u32)]);
                v.truncate(16);
                v
            };
            let mut buf = chunk.to_vec();
            if buf.len() % 16 != 0 {
                buf.resize(buf.len() + (16 - buf.len() % 16), 0x36);
            }
            aes_cbc_encrypt(&secret, &iv, &mut buf);
            package.extend_from_slice(&buf);
        }

        let enc_input_b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
             <encryption xmlns=\"http://schemas.microsoft.com/office/2006/encryption\" \
             xmlns:p=\"http://schemas.microsoft.com/office/2006/keyEncryptor/password\">\
             <keyData saltSize=\"16\" blockSize=\"16\" keyBits=\"{key_bits}\" hashSize=\"64\" \
             cipherAlgorithm=\"AES\" cipherChaining=\"ChainingModeCBC\" hashAlgorithm=\"SHA512\" \
             saltValue=\"{ks}\"/>\
             <keyEncryptors><keyEncryptor uri=\"http://schemas.microsoft.com/office/2006/keyEncryptor/password\">\
             <p:encryptedKey spinCount=\"{declared_spin}\" saltSize=\"16\" blockSize=\"16\" \
             keyBits=\"{key_bits}\" hashSize=\"64\" cipherAlgorithm=\"AES\" \
             cipherChaining=\"ChainingModeCBC\" hashAlgorithm=\"SHA512\" saltValue=\"{es}\" \
             encryptedVerifierHashInput=\"{ei}\" encryptedVerifierHashValue=\"{ev}\" \
             encryptedKeyValue=\"{ek}\"/>\
             </keyEncryptor></keyEncryptors></encryption>",
            ks = enc_input_b64(&data_salt),
            es = enc_input_b64(&enc_salt),
            ei = enc_input_b64(&enc_input),
            ev = enc_input_b64(&enc_hash_value),
            ek = enc_input_b64(&enc_key_value),
        );
        let mut info: Vec<u8> = vec![4, 0, 4, 0, 0x40, 0, 0, 0];
        info.extend_from_slice(xml.as_bytes());
        cfb_with(&[("EncryptionInfo", info), ("EncryptedPackage", package)])
    }

    /// Encrypt `zip` as ECMA-376 Standard-encrypted OOXML (AES-ECB).
    pub fn build_encrypted_ooxml_standard(zip: &[u8], password: &str) -> Vec<u8> {
        let salt: [u8; 16] = core::array::from_fn(|i| i as u8 ^ 0x5A);
        let key_bits = 128u32;
        let key = standard_key(password, &salt, key_bits);

        let verifier: Vec<u8> = (0..16u8).collect();
        let mut verifier_hash = sha1(&[&verifier]);
        verifier_hash.extend_from_slice(&[0u8; 12]); // 32 bytes total

        let mut enc_verifier = verifier.clone();
        let mut enc_hash = verifier_hash.clone();
        aes_ecb_encrypt(&key, &mut enc_verifier);
        aes_ecb_encrypt(&key, &mut enc_hash);

        let mut payload = zip.to_vec();
        if !payload.len().is_multiple_of(16) {
            payload.resize(payload.len() + (16 - payload.len() % 16), 0);
        }
        aes_ecb_encrypt(&key, &mut payload);
        let mut package: Vec<u8> = (zip.len() as u64).to_le_bytes().to_vec();
        package.extend_from_slice(&payload);

        // EncryptionInfo: version(4,2) flags headerSize header...
        let mut header = Vec::new();
        header.extend_from_slice(&[0u8; 4]); // flags
        header.extend_from_slice(&[0u8; 4]); // sizeExtra
        header.extend_from_slice(&0x0000660Eu32.to_le_bytes()); // AES-128
        header.extend_from_slice(&0x00008004u32.to_le_bytes()); // algIdHash
        header.extend_from_slice(&key_bits.to_le_bytes());
        header.extend_from_slice(&[0u8; 12]); // providerType, reserved
        let mut info: Vec<u8> = vec![4, 0, 2, 0]; // major=4 minor=2
        info.extend_from_slice(&[0u8; 4]); // flags
        info.extend_from_slice(&(header.len() as u32).to_le_bytes());
        info.extend_from_slice(&header);
        info.extend_from_slice(&16u32.to_le_bytes()); // saltSize
        info.extend_from_slice(&salt);
        info.extend_from_slice(&enc_verifier);
        info.extend_from_slice(&32u32.to_le_bytes()); // hashSize
        info.extend_from_slice(&enc_hash);
        cfb_with(&[("EncryptionInfo", info), ("EncryptedPackage", package)])
    }

    /// AES-ECB encrypt (tests only).
    fn aes_ecb_encrypt(key: &[u8], data: &mut [u8]) {
        use aes::cipher::BlockCipherEncrypt;
        assert_eq!(data.len() % 16, 0);
        macro_rules! run {
            ($t:ty) => {{
                let cipher = <$t as KeyInit>::new_from_slice(key).unwrap();
                for chunk in data.chunks_exact_mut(16) {
                    let b: &mut Block<$t> = chunk.try_into().unwrap();
                    cipher.encrypt_block(b);
                }
            }};
        }
        match key.len() {
            16 => run!(aes::Aes128),
            24 => run!(aes::Aes192),
            32 => run!(aes::Aes256),
            _ => panic!("bad key"),
        }
    }

    /// AES-CBC encrypt (tests only); `data.len()` must be a 16-multiple.
    fn aes_cbc_encrypt(key: &[u8], iv: &[u8], data: &mut [u8]) {
        use aes::cipher::BlockCipherEncrypt;
        assert_eq!(data.len() % 16, 0);
        macro_rules! run {
            ($t:ty) => {{
                let cipher = <$t as KeyInit>::new_from_slice(key).unwrap();
                let mut prev: Block<$t> = *<&Block<$t>>::try_from(&iv[..16]).unwrap();
                for chunk in data.chunks_exact_mut(16) {
                    for (b, p) in chunk.iter_mut().zip(prev.iter()) {
                        *b ^= p;
                    }
                    let b: &mut Block<$t> = chunk.try_into().unwrap();
                    cipher.encrypt_block(b);
                    prev = *b;
                }
            }};
        }
        match key.len() {
            16 => run!(aes::Aes128),
            24 => run!(aes::Aes192),
            32 => run!(aes::Aes256),
            _ => panic!("bad key"),
        }
    }
}

/// #130: decryption failure → extraction failure. A wrong password is its own
/// variant (the unlock UI keys off it); an unsupported scheme stays `Encrypted`
/// so the file never leaves the 加密 group; broken metadata is a `Parse`.
pub(crate) fn to_extract_error(e: CryptoError) -> crate::ExtractError {
    match e {
        CryptoError::WrongPassword => crate::ExtractError::WrongPassword,
        CryptoError::Unsupported(_) => crate::ExtractError::Encrypted,
        CryptoError::Format(m) => crate::ExtractError::Parse(m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PW: &str = "Password1234_";

    #[test]
    fn rc4_legacy_makekey_matches_the_reference_vector() {
        // msoffcrypto method/rc4.py doctest
        let salt: [u8; 16] = [
            0xe8, 0x77, 0x2c, 0x1d, 0x91, 0xc5, 0x6a, 0x37, 0x96, 0x47, 0x61, 0xb2, 0x80, 0x18,
            0x32, 0x17,
        ];
        let key = biff_rc4_legacy_key("password1", &salt, 0);
        assert_eq!(
            key,
            vec![
                0x20, 0xbf, 0x32, 0xdd, 0xf5, 0x40, 0x85, 0x8c, 0x51, 0x37, 0x44, 0xaf, 0x0f,
                0x24, 0xe0, 0x3c
            ]
        );
    }

    #[test]
    fn rc4_legacy_verifier_accepts_the_reference_vector_and_rejects_others() {
        let salt: [u8; 16] = [
            0xe8, 0x77, 0x2c, 0x1d, 0x91, 0xc5, 0x6a, 0x37, 0x96, 0x47, 0x61, 0xb2, 0x80, 0x18,
            0x32, 0x17,
        ];
        let verifier: [u8; 16] = [
            0xc9, 0xe9, 0x97, 0xd4, 0x54, 0x97, 0x3d, 0x31, 0x0b, 0xb1, 0xba, 0x70, 0x14, 0x26,
            0x83, 0x7e,
        ];
        let hash: [u8; 16] = [
            0xb1, 0xde, 0x17, 0x8f, 0x07, 0xe9, 0x89, 0xc4, 0x4d, 0xae, 0x5e, 0x4c, 0xf9, 0x6a,
            0xc4, 0x07,
        ];
        let key = biff_rc4_legacy_key("password1", &salt, 0);
        assert_eq!(verify_rc4(&key, &verifier, &hash, md5), Ok(()));
        assert!(matches!(
            verify_rc4(&biff_rc4_legacy_key("wrong", &salt, 0), &verifier, &hash, md5),
            Err(CryptoError::WrongPassword)
        ));
    }

    #[test]
    fn standard_makekey_matches_the_reference_vector() {
        // msoffcrypto method/ecma376_standard.py doctest
        let salt: [u8; 16] = [
            0xe8, 0x82, 0x66, 0x49, 0x0c, 0x5b, 0xd1, 0xee, 0xbd, 0x2b, 0x43, 0x94, 0xe3, 0xf8,
            0x30, 0xef,
        ];
        let key = standard_key(PW, &salt, 128);
        assert_eq!(
            key,
            vec![
                0x40, 0xb1, 0x3a, 0x71, 0xf9, 0x0b, 0x96, 0x6e, 0x37, 0x54, 0x08, 0xf2, 0xd1,
                0x81, 0xa1, 0xaa
            ]
        );
    }

    #[test]
    fn standard_verifier_accepts_the_reference_vector_and_rejects_others() {
        let verifier: [u8; 16] = [
            0x51, 0x6f, 0x73, 0x2e, 0x96, 0x6f, 0xac, 0x17, 0xb1, 0xc5, 0xd7, 0xd8, 0xcc, 0x36,
            0xc9, 0x28,
        ];
        let hash: [u8; 32] = [
            0x2b, 0x61, 0x68, 0xda, 0xbe, 0x29, 0x11, 0xad, 0x2b, 0xd3, 0x7c, 0x17, 0x46, 0x74,
            0x5c, 0x14, 0xd3, 0xcf, 0x1b, 0xb1, 0x40, 0xa4, 0x8f, 0x4e, 0x6f, 0x3d, 0x23, 0x88,
            0x08, 0x72, 0xb1, 0x6a,
        ];
        // verify via AES-ECB exactly like decrypt_standard does
        let key = vec![
            0x40, 0xb1, 0x3a, 0x71, 0xf9, 0x0b, 0x96, 0x6e, 0x37, 0x54, 0x08, 0xf2, 0xd1, 0x81,
            0xa1, 0xaa,
        ];
        let mut dec_verifier = verifier.to_vec();
        let mut dec_hash = hash.to_vec();
        aes_ecb_decrypt(&key, &mut dec_verifier).unwrap();
        aes_ecb_decrypt(&key, &mut dec_hash).unwrap();
        assert_eq!(sha1(&[&dec_verifier]), dec_hash[..20], "right password verifies");
        // wrong password → different key → mismatch
        let wrong = standard_key("nope", &[0u8; 16], 128);
        let mut v = verifier.to_vec();
        let mut h = hash.to_vec();
        aes_ecb_decrypt(&wrong, &mut v).unwrap();
        aes_ecb_decrypt(&wrong, &mut h).unwrap();
        assert_ne!(sha1(&[&v]), h[..20]);
    }

    #[test]
    fn agile_password_and_verifier_match_the_reference_vectors() {
        // msoffcrypto method/ecma376_agile.py doctests (SHA512, spin 100000)
        let salt: [u8; 16] = [
            0xcb, 0xca, 0x1c, 0x99, 0x93, 0x43, 0xfb, 0xad, 0x92, 0x07, 0x56, 0x34, 0x15, 0x00,
            0x34, 0xb0,
        ];
        let hash_input: [u8; 16] = [
            0x39, 0xee, 0xa5, 0x4e, 0x26, 0xe5, 0x14, 0x79, 0x8c, 0x28, 0x4b, 0xc7, 0x71, 0x4d,
            0x38, 0xac,
        ];
        let hash_value: [u8; 64] = [
            0x14, 0x37, 0x6d, 0x6d, 0x81, 0x73, 0x34, 0xe6, 0xb0, 0xff, 0x4f, 0xd8, 0x22, 0x1a,
            0x7c, 0x67, 0x8e, 0x5d, 0x8a, 0x78, 0x4e, 0x8f, 0x99, 0x9f, 0x4c, 0x18, 0x89, 0x30,
            0xc3, 0x6a, 0x4b, 0x29, 0xc5, 0xb3, 0x33, 0x60, 0x5b, 0x5c, 0xd4, 0x03, 0xb0, 0x50,
            0x03, 0xad, 0xcf, 0x18, 0xcc, 0xa8, 0xcb, 0xab, 0x8d, 0xeb, 0xe3, 0x73, 0xc6, 0x56,
            0x04, 0xa0, 0xbe, 0xcf, 0xae, 0x5c, 0x0a, 0xd0,
        ];
        let h = agile_iterated_hash(PW, &salt, AgileHash::Sha512, 100_000);
        let derive = |bk: &[u8]| AgileHash::Sha512.digest(&[&h, bk])[..32].to_vec();
        let iv = normalize_iv(&salt, 16);

        let mut input = hash_input.to_vec();
        let mut value = hash_value.to_vec();
        aes_cbc_decrypt(&derive(&BK_VERIFIER_HASH_INPUT), &iv, &mut input).unwrap();
        aes_cbc_decrypt(&derive(&BK_VERIFIER_HASH_VALUE), &iv, &mut value).unwrap();
        assert_eq!(
            AgileHash::Sha512.digest(&[&input]),
            value,
            "the reference verifier pair must accept Password1234_"
        );

        // makekey_from_password vector
        let key_salt: [u8; 16] = [
            0x4c, 0x72, 0x5d, 0x45, 0xdc, 0x61, 0x0f, 0x93, 0x94, 0x12, 0xa0, 0x4d, 0xa7, 0x91,
            0x04, 0x66,
        ];
        let encrypted_key_value: [u8; 32] = [
            0xa1, 0x6c, 0xd5, 0x16, 0x5a, 0x7a, 0xb9, 0xd2, 0x71, 0x11, 0x3e, 0xd3, 0x86, 0xa7,
            0x8c, 0xf4, 0x96, 0x92, 0xe8, 0xe5, 0x27, 0xb0, 0xc5, 0xfc, 0x00, 0x55, 0xed, 0x08,
            0x0b, 0x7c, 0xb9, 0x4b,
        ];
        let h2 = agile_iterated_hash(PW, &key_salt, AgileHash::Sha512, 100_000);
        let k3 = AgileHash::Sha512.digest(&[&h2, &BK_KEY_VALUE])[..32].to_vec();
        let mut kv = encrypted_key_value.to_vec();
        aes_cbc_decrypt(&k3, &normalize_iv(&key_salt, 16), &mut kv).unwrap();
        assert_eq!(
            kv,
            vec![
                0x40, 0x20, 0x66, 0x09, 0xd9, 0xfa, 0xad, 0xf2, 0x4b, 0x07, 0x6a, 0xeb, 0xf2,
                0xc4, 0x35, 0xb7, 0x42, 0x92, 0xc8, 0xb8, 0xa7, 0xaa, 0x81, 0xbc, 0x67, 0x9b,
                0xe8, 0x97, 0x11, 0xb0, 0x2a, 0xc2
            ]
        );
    }

    #[test]
    fn biff_legacy_roundtrip_through_the_real_decryptor() {
        let plain = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/corpus/office/xls/cjk_small.xls"),
        )
        .unwrap();
        let mut comp = cfb::CompoundFile::open(Cursor::new(&plain[..])).unwrap();
        let mut stream = Vec::new();
        comp.open_stream("Workbook").unwrap().read_to_end(&mut stream).unwrap();

        let salt: [u8; 16] = core::array::from_fn(|i| i as u8 * 7 + 1);
        let (encrypted, fp_size, adjusted) =
            sample_builders::build_encrypted_xls(&stream, "pw123", &salt, None);
        let out = decrypt_biff_workbook(&encrypted, "pw123").expect("correct password unlocks");
        let mut comp2 = cfb::CompoundFile::open(Cursor::new(&out[..])).unwrap();
        let mut stream2 = Vec::new();
        comp2.open_stream("Workbook").unwrap().read_to_end(&mut stream2).unwrap();
        // decrypted stream == the adjusted plain stream (lbPlyPos shifted for
        // the inserted record) with FILEPASS zeroed in place — msoffcrypto's
        // size-preserving layout, so the sheet offsets stay valid
        let bof_len = u16::from_le_bytes([adjusted[2], adjusted[3]]) as usize;
        let fp_off = 4 + bof_len;
        let mut expected = adjusted[..fp_off].to_vec();
        // the zeroed FILEPASS record: id 0x0000, original length, zero payload
        expected.extend_from_slice(&[0u8, 0u8]);
        expected.extend_from_slice(&((fp_size - 4) as u16).to_le_bytes());
        expected.extend(std::iter::repeat_n(0u8, fp_size - 4));
        expected.extend_from_slice(&adjusted[fp_off..]);
        assert_eq!(stream2, expected, "payloads must decrypt back byte-for-byte");
        assert!(matches!(decrypt_biff_workbook(&encrypted, "nope"), Err(CryptoError::WrongPassword)));
    }

    #[test]
    fn biff_cryptoapi_roundtrip_40_and_128_bit() {
        let plain = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/corpus/office/xls/cjk_small.xls"),
        )
        .unwrap();
        let mut comp = cfb::CompoundFile::open(Cursor::new(&plain[..])).unwrap();
        let mut stream = Vec::new();
        comp.open_stream("Workbook").unwrap().read_to_end(&mut stream).unwrap();

        for bits in [40u32, 128] {
            let salt: [u8; 16] = core::array::from_fn(|i| i as u8 + bits as u8);
            let (encrypted, fp_size, adjusted) =
                sample_builders::build_encrypted_xls(&stream, "pw123", &salt, Some(bits));
            let out = decrypt_biff_workbook(&encrypted, "pw123")
                .unwrap_or_else(|e| panic!("{bits}-bit unlock failed: {e}"));
            let mut comp2 = cfb::CompoundFile::open(Cursor::new(&out[..])).unwrap();
            let mut stream2 = Vec::new();
            comp2.open_stream("Workbook").unwrap().read_to_end(&mut stream2).unwrap();
            let bof_len = u16::from_le_bytes([adjusted[2], adjusted[3]]) as usize;
            let fp_off = 4 + bof_len;
            let mut expected = adjusted[..fp_off].to_vec();
            expected.extend_from_slice(&[0u8, 0u8]);
            expected.extend_from_slice(&((fp_size - 4) as u16).to_le_bytes());
            expected.extend(std::iter::repeat_n(0u8, fp_size - 4));
            expected.extend_from_slice(&adjusted[fp_off..]);
            assert_eq!(stream2, expected, "{bits}-bit payloads must decrypt back");
            assert!(matches!(
                decrypt_biff_workbook(&encrypted, "badpw"),
                Err(CryptoError::WrongPassword)
            ));
        }
    }

    #[test]
    fn ooxml_agile_roundtrip() {
        let zip = b"PK\x03\x04 fake zip bytes for the crypto layer test, 16+ bytes long";
        let encrypted = sample_builders::build_encrypted_ooxml_agile(zip, "pw123", 50, 50);
        let out = decrypt_ooxml_package(&encrypted, "pw123").expect("agile unlock");
        assert_eq!(out, zip);
        assert!(matches!(
            decrypt_ooxml_package(&encrypted, "wrong"),
            Err(CryptoError::WrongPassword)
        ));
    }

    // ---- #149: the KDF numbers come from the file and are bounded ----

    /// A minimal Agile descriptor with the three file-declared numbers set.
    /// Nothing is encrypted for it: the bounds live in `parse_agile_info`, so
    /// the descriptor alone answers the question.
    fn agile_descriptor(block_size: u32, key_bits: u32, spin: u32) -> Vec<u8> {
        let salt = "AAECAwQFBgcICQoLDA0ODw=="; // 16 bytes
        format!(
            "<encryption><keyData saltSize=\"16\" blockSize=\"16\" keyBits=\"256\" \
             hashSize=\"64\" cipherAlgorithm=\"AES\" cipherChaining=\"ChainingModeCBC\" \
             hashAlgorithm=\"SHA512\" saltValue=\"{salt}\"/>\
             <keyEncryptors><keyEncryptor><p:encryptedKey spinCount=\"{spin}\" \
             saltSize=\"16\" blockSize=\"{block_size}\" keyBits=\"{key_bits}\" \
             hashSize=\"64\" cipherAlgorithm=\"AES\" cipherChaining=\"ChainingModeCBC\" \
             hashAlgorithm=\"SHA512\" saltValue=\"{salt}\" \
             encryptedVerifierHashInput=\"{salt}\" encryptedVerifierHashValue=\"{salt}\" \
             encryptedKeyValue=\"{salt}\"/></keyEncryptor></keyEncryptors></encryption>"
        )
        .into_bytes()
    }

    #[test]
    fn agile_spin_count_above_the_cap_is_a_format_error() {
        let err = parse_agile_info(&agile_descriptor(16, 256, 1_000_001)).unwrap_err();
        assert!(
            matches!(&err, CryptoError::Format(m) if m.contains("spinCount")),
            "over-cap spinCount must be Format, got {err:?}"
        );
        // The cap is the ceiling, not an exclusion.
        assert!(parse_agile_info(&agile_descriptor(16, 256, 1_000_000)).is_ok());
    }

    #[test]
    fn agile_block_size_and_key_bits_are_bounded() {
        let err = parse_agile_info(&agile_descriptor(4096, 256, 50)).unwrap_err();
        assert!(
            matches!(&err, CryptoError::Format(m) if m.contains("blockSize")),
            "an oversized blockSize must be Format (it would buy a multi-GiB IV), got {err:?}"
        );
        let err = parse_agile_info(&agile_descriptor(16, 4096, 50)).unwrap_err();
        assert!(
            matches!(&err, CryptoError::Format(m) if m.contains("keyBits")),
            "an oversized keyBits must be Format (it would slice-panic), got {err:?}"
        );
    }

    #[test]
    fn hostile_spin_count_is_rejected_without_deriving() {
        // Derived with 20 iterations, but the descriptor claims `u32::MAX`: the
        // reader must refuse on the declared number alone. Before the cap this
        // call burned ~9 h of a debug build on a thread nobody can kill.
        let zip = b"PK\x03\x04 hostile-spin fixture, longer than one AES block";
        let encrypted = sample_builders::build_encrypted_ooxml_agile(zip, "pw123", 20, u32::MAX);

        let started = std::time::Instant::now();
        let err = decrypt_ooxml_package(&encrypted, "pw123").unwrap_err();
        let elapsed = started.elapsed();

        assert!(
            matches!(&err, CryptoError::Format(m) if m.contains("spinCount")),
            "declared u32::MAX must be Format, got {err:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "the rejection must not derive, took {elapsed:?}"
        );
    }

    #[test]
    fn ooxml_standard_roundtrip() {
        let zip = vec![0x50u8, 0x4b, 0x03, 0x04, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20];
        let encrypted = sample_builders::build_encrypted_ooxml_standard(&zip, "pw123");
        let out = decrypt_ooxml_package(&encrypted, "pw123").expect("standard unlock");
        assert_eq!(out, zip);
        assert!(matches!(
            decrypt_ooxml_package(&encrypted, "wrong"),
            Err(CryptoError::WrongPassword)
        ));
    }
}
