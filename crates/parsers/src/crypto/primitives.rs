//! Crypto primitives shared by the BIFF and OOXML decryptors.


use aes::cipher::{Block, BlockCipherDecrypt, KeyInit};
use md5::Md5;
use sha1::Sha1;
use sha2::Digest as _;

use super::CryptoError;

// ---- primitives -----------------------------------------------------------

pub(super) fn le32(n: u32) -> [u8; 4] {
    n.to_le_bytes()
}

pub(super) fn utf16le(password: &str) -> Vec<u8> {
    password.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// RC4 with one key over one buffer (RC4 is symmetric; encrypt == decrypt).
pub(super) fn rc4_apply(key: &[u8], data: &mut [u8]) -> Result<(), CryptoError> {
    use aes::cipher::StreamCipher;
    let mut cipher = rc4::Rc4::new_from_slice(key)
        .map_err(|e| CryptoError::Format(format!("rc4 key: {e}")))?;
    cipher.apply_keystream(data);
    Ok(())
}

/// AES-ECB decrypt in place; `data.len()` must be a multiple of 16.
pub(super) fn aes_ecb_decrypt(key: &[u8], data: &mut [u8]) -> Result<(), CryptoError> {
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
pub(super) fn aes_cbc_decrypt(key: &[u8], iv: &[u8], data: &mut [u8]) -> Result<(), CryptoError> {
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

pub(super) fn sha1(data: &[&[u8]]) -> Vec<u8> {
    let mut h = Sha1::new();
    for part in data {
        h.update(part);
    }
    h.finalize().to_vec()
}

pub(super) fn md5(data: &[&[u8]]) -> Vec<u8> {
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
pub(super) fn rc4_stream_decrypt<F>(make_key: F, data: &[u8], blocksize: usize) -> Result<Vec<u8>, CryptoError>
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
pub(super) fn verify_rc4(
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
