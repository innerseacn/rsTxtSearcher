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
}
