use std::io::{Cursor, Read};


use super::*;
use super::biff::*;
use super::ooxml::*;
use super::primitives::*;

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
