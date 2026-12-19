//! In-test constructors of *real* encrypted samples: the repo's #129
//! fixtures carry random payloads (they only prove detection), so the
//! unlock path needs samples that actually decrypt. Built with the same
//! algorithms this module implements — round-trips, plus the known-answer
//! vectors above to keep the algorithms honest.

use std::io::Write;

use aes::cipher::{Block, KeyInit};
use base64::Engine;

use super::primitives::*;
use super::biff::*;
use super::ooxml::*;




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
