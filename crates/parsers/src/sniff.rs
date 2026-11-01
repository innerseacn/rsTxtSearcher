//! Container magic sniffing shared by the Office-family extractors.
//!
//! Dispatch never reads a file (see [`crate::dispatch`]); this module is only
//! consulted *after* an extractor has already decided to read the bytes, so a
//! file whose extension lies can be routed to the sibling container of the same
//! family (#127). Classification is by magic alone: no filename, no content
//! inspection, no cross-family guess.

/// The container families the Office extractors can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Container {
    /// OLE2 / compound file binary: Word 97–2003 `.doc`, BIFF8 `.xls`.
    Cfb,
    /// ZIP: OOXML packages (`.docx`, `.xlsx`, …).
    Zip,
    /// Neither signature — a lying extension we cannot rescue.
    Other,
}

/// MS-CFB 2.6.1 compound-file header signature.
const CFB_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
/// Local file header of a ZIP archive (`PK\x03\x04`).
const ZIP_MAGIC: [u8; 4] = [0x50, 0x4B, 0x03, 0x04];

/// Streams an *encrypted* OOXML package carries (MS-OFFCRYPTO §2.1.3). A
/// password-protected `.docx`/`.xlsx`/`.pptx` is a CFB holding exactly these
/// plus `EncryptedPackage` — it is **not** a ZIP and has no `WordDocument` /
/// `Workbook` / `PowerPoint Document` stream, which is why #129 detects it at
/// the container layer before any format-specific reader runs.
pub(crate) const OOXML_ENCRYPTION_STREAMS: [&str; 2] = ["EncryptionInfo", "EncryptedPackage"];

/// Which container these bytes are.
pub(crate) fn container(bytes: &[u8]) -> Container {
    if bytes.starts_with(&CFB_MAGIC) {
        Container::Cfb
    } else if bytes.starts_with(&ZIP_MAGIC) {
        Container::Zip
    } else {
        Container::Other
    }
}

/// Is this CFB an encrypted OOXML package? `false` for anything that is not a
/// readable CFB (the caller's own parser reports that).
pub(crate) fn is_encrypted_package(bytes: &[u8]) -> bool {
    let Ok(comp) = cfb::CompoundFile::open(std::io::Cursor::new(bytes)) else {
        return false;
    };
    OOXML_ENCRYPTION_STREAMS.iter().any(|name| comp.exists(name))
}

/// The leading bytes as uppercase hex, for "declared X, found Y" diagnostics.
pub(crate) fn magic_label(bytes: &[u8]) -> String {
    let head = &bytes[..bytes.len().min(8)];
    if head.is_empty() {
        return "empty file".to_string();
    }
    head.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfb_and_zip_magics_are_recognised() {
        assert_eq!(container(&CFB_MAGIC), Container::Cfb);
        assert_eq!(container(b"PK\x03\x04rest"), Container::Zip);
        assert_eq!(container(b"PK\x05\x06"), Container::Other, "empty archive");
        assert_eq!(container(b"not a container"), Container::Other);
        assert_eq!(container(b""), Container::Other);
        assert_eq!(container(&CFB_MAGIC[..4]), Container::Other, "truncated magic");
    }

    #[test]
    fn magic_label_is_hex_and_never_panics() {
        assert_eq!(magic_label(&CFB_MAGIC), "D0 CF 11 E0 A1 B1 1A E1");
        assert_eq!(magic_label(b"PK\x03\x04"), "50 4B 03 04");
        assert_eq!(magic_label(b""), "empty file");
        assert_eq!(magic_label(b"0123456789"), "30 31 32 33 34 35 36 37");
    }

    #[test]
    fn encrypted_package_detection_uses_the_ms_offcrypto_streams() {
        // Not a CFB at all, an empty CFB, and a CFB with unrelated streams:
        // none of them is an encrypted package.
        assert!(!is_encrypted_package(b"PK\x03\x04nope"));
        assert!(!is_encrypted_package(b""));
        let plain = cfb_with(&[("Workbook", vec![0u8; 512])]);
        assert!(!is_encrypted_package(&plain), "a plain workbook is not encrypted");
        // Either half of the pair is enough: a truncated package that still
        // carries `EncryptionInfo` is encrypted, not broken.
        let info_only = cfb_with(&[("EncryptionInfo", vec![0u8; 512])]);
        assert!(is_encrypted_package(&info_only));
        let package_only = cfb_with(&[("EncryptedPackage", vec![0u8; 512])]);
        assert!(is_encrypted_package(&package_only));
        let both = cfb_with(&[
            ("EncryptionInfo", vec![0u8; 512]),
            ("EncryptedPackage", vec![0u8; 512]),
        ]);
        assert!(is_encrypted_package(&both));
    }

    fn cfb_with(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
        use std::io::Write;
        let mut comp = cfb::OpenOptions::default()
            .create_with(std::io::Cursor::new(Vec::new()))
            .unwrap();
        for (name, data) in streams {
            comp.create_stream(name).unwrap().write_all(data).unwrap();
        }
        comp.flush().unwrap();
        comp.into_inner().into_inner()
    }
}
