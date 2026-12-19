//! BIFF (.xls) FILEPASS decryption: RC4 legacy and RC4 CryptoAPI.

use std::io::{Cursor, Read, Write};


use super::primitives::*;
use super::CryptoError;

// ---- BIFF FILEPASS decryption ----------------------------------------------

/// BIFF record ids involved in decryption.
pub(super) const REC_BOF: u16 = 0x0809;
pub(super) const REC_FILEPASS: u16 = 0x002F;
pub(super) const REC_INTERFACE_HDR: u16 = 0x00E1;
pub(super) const REC_RRD_HEAD: u16 = 0x00E2;
pub(super) const REC_RRD_INFO: u16 = 0x00E3;
pub(super) const REC_USR_EXCL: u16 = 0x0153;
pub(super) const REC_FILE_LOCK: u16 = 0x0195;
pub(super) const REC_BOUND_SHEET8: u16 = 0x0085;

/// Records whose payload stays plaintext inside an encrypted workbook
/// (MS-XLS 2.4.x "MUST NOT be obfuscated or encrypted" list).
pub(super) fn is_plaintext_record(id: u16) -> bool {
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
pub(super) fn find_filepass(stream: &[u8]) -> Result<Option<(usize, usize)>, CryptoError> {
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
pub(super) struct CryptoApiVerifier {
    salt: Vec<u8>,
    key_bits: u32,
    encrypted_verifier: Vec<u8>,
    encrypted_hash: Vec<u8>,
}

pub(super) fn parse_cryptoapi_filepass(body: &[u8]) -> Result<CryptoApiVerifier, CryptoError> {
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
