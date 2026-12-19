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

mod biff;
mod ooxml;
mod primitives;
#[cfg(any(test, feature = "test-support"))]
#[allow(dead_code)]
pub mod sample_builders;
#[cfg(test)]
mod tests;

pub(crate) use biff::decrypt_biff_workbook;
pub(crate) use ooxml::decrypt_ooxml_package;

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
