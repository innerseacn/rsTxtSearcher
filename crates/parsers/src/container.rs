//! Office container admission: sniff → encryption → decrypt-or-`Encrypted` →
//! same-family routing → pure bytes to a family parser.
//!
//! Every decision made *before* bytes reach a format parser lives here, so the
//! Office extractors no longer carry four near-copies of the same prelude
//! (#142). Three questions, one order:
//!
//! 1. **What container is this?** [`sniff`] answers: CFB, ZIP, or neither.
//! 2. **Is the container locked, and can a key open it?** The encryption table
//!    below decides. Its verdicts are [`ExtractError::Encrypted`] (no key yet)
//!    or [`ExtractError::WrongPassword`] (a key that does not verify) — never
//!    `Parse`, because the format is supported and the bytes are sound; only
//!    the password is missing (#129/#130).
//! 3. **Which parser of the declared family actually owns the bytes?** A lying
//!    extension *inside* a family is a parser swap, not an error (#127/#150 —
//!    both directions now); anything outside the family reads as the shared
//!    "declared X, actual Y" [`ExtractError::Parse`] message instead of an
//!    unexplained parser error.
//!
//! # Encryption table — four markers, two decryptable, two terminal
//!
//! | marker | lives in | verdict |
//! |---|---|---|
//! | `EncryptionInfo` + `EncryptedPackage` pair (MS-OFFCRYPTO) | CFB | decryptable → [`crypto::decrypt_ooxml_package`] |
//! | BIFF `FILEPASS` (0x002F) with a non-empty payload | `Workbook` | decryptable → [`crypto::decrypt_biff_workbook`] |
//! | `EncryptedSummary` | CFB | **terminal** — `crypto` has no decryptor |
//! | `FibBase.fEncrypted` / `fCrypto` | `WordDocument` | **terminal** — see below |
//!
//! The last row is not answerable here: the flag sits inside the
//! `WordDocument` stream, which only the Word parser opens, so that parser
//! judges it ([`crate::ole`]). It stays a terminal marker all the same —
//! `crypto` implements no Word-binary decryptor, so no key could ever be
//! honoured.
//!
//! The two decryptable markers honour a password only where the entry point has
//! one: the workbook, `.docx` and `.pptx` entry points accept one (#130), while
//! the legacy `.doc`/`.ppt` entry points do not — there the pair is an
//! `Encrypted` verdict like any other locked container.
//!
//! A marker is only consulted when the **declared kind's** family looks for it
//! ([`Declared::markers`]) and only on a CFB — a real OOXML package is a ZIP and
//! never reaches the table. That keeps a CFB behind `.docx` from becoming
//! `Encrypted` because of a BIFF record it happens to carry, and a `.xlsx` from
//! being judged by PowerPoint's summary stream. #150 makes `.pptx` list
//! `EncryptedSummary` too, so an encrypted legacy `.ppt` renamed to `.pptx`
//! answers `Encrypted` instead of falling into the reverse ppt parser.
//!
//! # Routing table — same family, both directions (#150)
//!
//! | declared | CFB | ZIP | neither |
//! |---|---|---|---|
//! | `xlsx` | `xls` (sibling) | `xlsx` | `Foreign` |
//! | `xls` / `et` | `xls` | `xlsx` (sibling) | `Foreign` |
//! | `doc` / `wps` | `doc` | `docx` (sibling) | `Foreign` |
//! | `docx` | `doc` (sibling) | `docx` | `Foreign` |
//! | `ppt` | `ppt` | `pptx` (sibling) | `Foreign` |
//! | `pptx` | `ppt` (sibling) | `pptx` | `Foreign` |
//!
//! #127 added the forward substitutions; #150 completes the three families by
//! adding the reverse (`.docx` behind a CFB, `.ppt` behind a ZIP, …) and the
//! `Foreign` arm for the three kinds that lacked one. Every family now has two
//! sibling swaps and two `Foreign` arms; `Foreign` is the one shared exception —
//! bytes that are neither CFB nor ZIP — and always surfaces as "declared …,
//! actual magic …". A sibling `note` prefixes that parser's parse failure so a
//! substitution is never silent. Budgets stay with the *declared* kind: a
//! `.docx` holding a CFB is still capped at the OOXML 64 MiB / 15 s even though
//! a real `.doc` would get 128 MiB / 120 s — an accepted consequence of #150.
//!
//! # Budgets stay with the extractors — admission runs inside them
//!
//! Admission starts no thread and applies no budget of its own, but it must
//! run *inside* the caller's budget: it can decrypt, and the KDF cost is
//! file-controlled, so a family that admits before starting its worker lets a
//! hostile descriptor outlive every timeout (#149). Every family now admits
//! inside its own worker: the workbook path on the worker that parses it, the
//! OOXML and legacy paths inside their `run_with_timeout` closure. `.doc` and
//! `.ppt` are the decrypt-free case — no password ever reaches them, so
//! `unlock` can only answer `Encrypted` — but their admission is budgeted all
//! the same. A routed parse is called as a pure byte parser, so it never nests
//! a second worker or a second budget (#142, third ruling).

use std::borrow::Cow;
use std::io::{Cursor, Read};

use rstxt_core::category::{SheetFormat, SlidesFormat, WordFormat};

use crate::sniff::{self, Container};
use crate::{crypto, ExtractError};

/// CFB stream PowerPoint 97–2003 writes when the presentation is encrypted.
const ENCRYPTED_SUMMARY_STREAM: &str = "EncryptedSummary";
/// CFB stream carrying the BIFF records of a workbook.
const WORKBOOK_STREAM: &str = "Workbook";
/// BIFF8 `BOF` — a workbook stream always opens with it.
const REC_BOF: u16 = 0x0809;
/// BIFF8 `EOF` — ends the globals substream.
const REC_EOF: u16 = 0x000A;
/// BIFF8 `FILEPASS` (MS-XLS 2.4.126): the workbook is XOR/RC4-encrypted. A
/// zero length means "no password", which is why only a non-empty payload
/// counts as a marker.
const REC_FILEPASS: u16 = 0x002F;

// ---- encryption markers ---------------------------------------------------

/// A decrypt routine: the encrypted CFB in, the plaintext container out.
type Decrypt = fn(&[u8], &str) -> Result<Vec<u8>, crypto::CryptoError>;

/// A lock marker the container layer can see before any format parser runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Marker {
    /// An MS-OFFCRYPTO `EncryptionInfo` + `EncryptedPackage` pair: an OOXML
    /// package encrypted and wrapped in a CFB.
    OoxmlPackage,
    /// A BIFF `FILEPASS` record with a non-empty payload.
    BiffFilepass,
    /// PowerPoint 97–2003's `EncryptedSummary` stream.
    EncryptedSummary,
}

impl Marker {
    /// The unlock routine and the container its plaintext is, or `None` for a
    /// terminal marker (no implementation in [`crypto`], so no password could
    /// ever be honoured).
    ///
    /// The container comes from the marker rather than from sniffing the
    /// decrypted payload: the marker already said what the payload is, and a
    /// truncated package must still reach the parser that can name the damage.
    fn decryptor(self) -> Option<(Decrypt, Container)> {
        match self {
            Marker::OoxmlPackage => Some((crypto::decrypt_ooxml_package, Container::Zip)),
            Marker::BiffFilepass => Some((crypto::decrypt_biff_workbook, Container::Cfb)),
            Marker::EncryptedSummary => None,
        }
    }

    /// Does `bytes` carry this marker? Every marker is a CFB feature, so a
    /// slice that is not a readable CFB carries none of them.
    fn present_in(self, bytes: &[u8]) -> bool {
        match self {
            Marker::OoxmlPackage => sniff::is_encrypted_package(bytes),
            Marker::BiffFilepass => biff_has_filepass(bytes),
            Marker::EncryptedSummary => cfb_has_stream(bytes, ENCRYPTED_SUMMARY_STREAM),
        }
    }
}

/// The first marker `markers` lists that `bytes` carry.
fn marker(bytes: &[u8], markers: &[Marker]) -> Option<Marker> {
    markers.iter().copied().find(|m| m.present_in(bytes))
}

/// Decrypt-or-`Encrypted`: the one place a marker becomes plaintext or a
/// verdict. A terminal marker and a missing password are the same verdict from
/// the caller's side — neither leaves us a key we could use.
fn unlock(
    bytes: &[u8],
    marker: Marker,
    password: Option<&str>,
) -> Result<(Vec<u8>, Container), ExtractError> {
    let (Some((decrypt, plain_container)), Some(password)) = (marker.decryptor(), password) else {
        return Err(ExtractError::Encrypted);
    };
    let plain = decrypt(bytes, password).map_err(crypto::to_extract_error)?;
    Ok((plain, plain_container))
}

/// Does this CFB carry `stream`? `false` for anything that is not a readable
/// CFB — the caller's parser reports that, with its own diagnostic.
fn cfb_has_stream(bytes: &[u8], stream: &str) -> bool {
    cfb::CompoundFile::open(Cursor::new(bytes)).is_ok_and(|comp| comp.exists(stream))
}

/// Walk the `Workbook` stream's globals substream looking for `FILEPASS`.
///
/// Reads the CFB itself (rather than the whole file through calamine) so the
/// verdict is available before the parser runs and stays independent of it.
/// The scan stops at the first `EOF`/nested `BOF`: `FILEPASS` belongs to the
/// globals substream, and walking past it would risk reading a cell payload as
/// a record header on a damaged stream.
fn biff_has_filepass(bytes: &[u8]) -> bool {
    let Ok(mut comp) = cfb::CompoundFile::open(Cursor::new(bytes)) else {
        return false;
    };
    if !comp.exists(WORKBOOK_STREAM) {
        return false;
    }
    let mut stream = Vec::new();
    let Ok(mut handle) = comp.open_stream(WORKBOOK_STREAM) else {
        return false;
    };
    if handle.read_to_end(&mut stream).is_err() {
        return false;
    }
    scan_for_filepass(&stream)
}

fn scan_for_filepass(stream: &[u8]) -> bool {
    let rec_id = |at: usize| u16::from_le_bytes([stream[at], stream[at + 1]]);
    if stream.len() < 4 || rec_id(0) != REC_BOF {
        return false;
    }
    let mut pos = 0usize;
    while pos + 4 <= stream.len() {
        let id = rec_id(pos);
        let len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
        if id == REC_FILEPASS {
            // length 0 = "unencrypted" per MS-XLS; only a real key set counts
            return len != 0;
        }
        if id == REC_EOF || (id == REC_BOF && pos > 0) {
            return false; // left the globals substream without meeting FILEPASS
        }
        pos += 4 + len;
    }
    false
}

// ---- declared kinds and their routing tables ------------------------------

/// One declared Office extension: the encryption markers its family consults
/// and the parser routing its container may take.
pub(crate) trait Declared: Copy {
    /// Markers this family looks for, in table order. A marker absent here is
    /// never consulted for this extension — that is how the same bytes get a
    /// different verdict from a different declared kind.
    fn markers(self) -> &'static [Marker];

    /// The parser that actually owns `container`-shaped bytes.
    fn route(self, container: Container) -> Route<Self>;
}

/// Where the container magic sends a declared kind.
#[derive(Debug)]
pub(crate) enum Route<K> {
    /// The declared parser owns these bytes.
    Declared(K),
    /// A sibling parser of the same family owns them — a lying extension the
    /// family can still read. `note`, when set, prefixes the sibling's own
    /// parse failure so the substitution is never silent.
    Sibling { kind: K, note: Option<&'static str> },
    /// No parser in the family reads this container. The payload is the
    /// declared claim, spelled for "declared …, actual magic …".
    Foreign(&'static str),
}

impl Declared for SheetFormat {
    fn markers(self) -> &'static [Marker] {
        // Both are CFB features, so a plain OOXML package answers neither; an
        // encrypted OOXML workbook is checked first because it is a CFB with
        // no `Workbook` stream at all (#129).
        &[Marker::OoxmlPackage, Marker::BiffFilepass]
    }

    fn route(self, container: Container) -> Route<Self> {
        match (self, container) {
            (SheetFormat::Xlsx, Container::Cfb) => Route::Sibling {
                kind: SheetFormat::Xls,
                note: None,
            },
            (SheetFormat::Xls, Container::Zip) => Route::Sibling {
                kind: SheetFormat::Xlsx,
                note: None,
            },
            (SheetFormat::Xlsx, Container::Other) => Route::Foreign("an xlsx workbook"),
            (SheetFormat::Xls, Container::Other) => Route::Foreign("an xls workbook"),
            (declared, _) => Route::Declared(declared),
        }
    }
}

impl Declared for WordFormat {
    fn markers(self) -> &'static [Marker] {
        // A `.docx` whose own encrypt-with-password produced the pair, or an
        // encrypted OOXML package renamed to `.doc` (#129). The Word binary
        // flag (`FibBase.fEncrypted`) is terminal and judged by the parser.
        &[Marker::OoxmlPackage]
    }

    fn route(self, container: Container) -> Route<Self> {
        match (self, container) {
            (WordFormat::Doc, Container::Zip) => Route::Sibling {
                kind: WordFormat::Docx,
                note: Some("declared a CFB .doc, actual ZIP package"),
            },
            (WordFormat::Doc, Container::Other) => Route::Foreign("a CFB .doc"),
            (WordFormat::Docx, Container::Cfb) => Route::Sibling {
                kind: WordFormat::Doc,
                note: Some("declared an OOXML .docx, actual CFB .doc"),
            },
            (WordFormat::Docx, Container::Other) => Route::Foreign("an OOXML .docx"),
            (declared, _) => Route::Declared(declared),
        }
    }
}

impl Declared for SlidesFormat {
    fn markers(self) -> &'static [Marker] {
        match self {
            // A real `.pptx` is a ZIP and never reaches the table. #150: an
            // encrypted package renamed to `.pptx` (the pair), or an encrypted
            // legacy `.ppt` renamed to `.pptx` (the summary stream), must both
            // answer `Encrypted` before the reverse ppt parser sees them.
            SlidesFormat::Pptx => &[Marker::OoxmlPackage, Marker::EncryptedSummary],
            // Legacy `.ppt` marks its password with a stream, never a record.
            SlidesFormat::Ppt => &[Marker::EncryptedSummary, Marker::OoxmlPackage],
        }
    }

    fn route(self, container: Container) -> Route<Self> {
        match (self, container) {
            (SlidesFormat::Ppt, Container::Zip) => Route::Sibling {
                kind: SlidesFormat::Pptx,
                note: Some("declared a CFB .ppt, actual ZIP package"),
            },
            (SlidesFormat::Ppt, Container::Other) => Route::Foreign("a CFB .ppt"),
            (SlidesFormat::Pptx, Container::Cfb) => Route::Sibling {
                kind: SlidesFormat::Ppt,
                note: Some("declared an OOXML .pptx, actual CFB presentation"),
            },
            (SlidesFormat::Pptx, Container::Other) => Route::Foreign("an OOXML .pptx"),
            (declared, _) => Route::Declared(declared),
        }
    }
}

// ---- admission ------------------------------------------------------------

/// What the container layer decided about one byte slice.
#[derive(Debug)]
pub(crate) struct Admission<'a, K> {
    /// The parser that actually owns the bytes.
    pub(crate) kind: K,
    /// The bytes to parse: the decrypted package when a password unlocked the
    /// container, otherwise the caller's own slice (no copy in the common
    /// case).
    pub(crate) plain: Cow<'a, [u8]>,
    /// Set when the magic substituted a sibling parser; see
    /// [`Admission::explain`].
    note: Option<&'static str>,
}

impl<K> Admission<'_, K> {
    /// The bytes to hand the family parser.
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.plain
    }

    /// Attach the declared-vs-actual note to a substituted parser's parse
    /// failure, so a lying extension never surfaces as an unexplained error.
    /// Other verdicts — and the errors of a parser the extension asked for —
    /// pass through untouched.
    pub(crate) fn explain(&self, err: ExtractError) -> ExtractError {
        match (self.note, err) {
            (Some(note), ExtractError::Parse(msg)) => ExtractError::Parse(format!("{note}: {msg}")),
            (_, err) => err,
        }
    }
}

/// Admit `bytes` for the family `declared` names: sniff, unlock, route.
///
/// A container that carries one of the declared kind's markers either unlocks
/// or answers `Encrypted`/`WrongPassword`. The decrypted bytes are routed with
/// the container the *marker* names (an OOXML package is a zip, a BIFF
/// workbook is a CFB), not with a fresh sniff — a truncated payload still
/// reaches the parser that can name the damage. Everything else is routed as
/// it stands.
pub(crate) fn admit<'a, K: Declared>(
    bytes: &'a [u8],
    declared: K,
    password: Option<&str>,
) -> Result<Admission<'a, K>, ExtractError> {
    let container = sniff::container(bytes);
    if container == Container::Cfb {
        if let Some(marker) = marker(bytes, declared.markers()) {
            let (plain, plain_container) = unlock(bytes, marker, password)?;
            let (kind, note) = route(declared, plain_container, &plain)?;
            return Ok(Admission {
                kind,
                plain: Cow::Owned(plain),
                note,
            });
        }
    }
    let (kind, note) = route(declared, container, bytes)?;
    Ok(Admission {
        kind,
        plain: Cow::Borrowed(bytes),
        note,
    })
}

/// Apply the declared kind's routing table, turning `Foreign` into the shared
/// declared-vs-actual diagnostic.
fn route<K: Declared>(
    declared: K,
    container: Container,
    bytes: &[u8],
) -> Result<(K, Option<&'static str>), ExtractError> {
    Ok(match declared.route(container) {
        Route::Declared(kind) => (kind, None),
        Route::Sibling { kind, note } => (kind, note),
        Route::Foreign(claimed) => {
            return Err(ExtractError::Parse(format!(
                "declared {claimed}, actual magic {}",
                sniff::magic_label(bytes)
            )))
        }
    })
}

// ---- tests ---------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::sample_builders;
    use std::io::Write;

    /// A CFB with the named streams — test-only, so adversarial containers
    /// never need committed bytes.
    fn cfb_with(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut comp = cfb::OpenOptions::default()
            .create_with(Cursor::new(Vec::new()))
            .unwrap();
        for (name, data) in streams {
            comp.create_stream(name).unwrap().write_all(data).unwrap();
        }
        comp.flush().unwrap();
        comp.into_inner().into_inner()
    }

    fn record(id: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    /// A BIFF globals substream: `BOF`, the given records, `EOF`.
    fn biff_stream(records: &[Vec<u8>]) -> Vec<u8> {
        let mut out = record(REC_BOF, &[]);
        for r in records {
            out.extend_from_slice(r);
        }
        out.extend_from_slice(&record(REC_EOF, &[]));
        out
    }

    /// A plain CFB workbook: a readable `Workbook` stream without `FILEPASS`.
    fn plain_cfb() -> Vec<u8> {
        cfb_with(&[("Workbook", biff_stream(&[]))])
    }

    /// An OOXML package encrypted and wrapped in a CFB (MS-OFFCRYPTO pair).
    fn ooxml_package_cfb() -> Vec<u8> {
        cfb_with(&[
            ("EncryptionInfo", vec![0x04, 0x00, 0x04, 0x00]),
            ("EncryptedPackage", vec![0u8; 64]),
        ])
    }

    /// A CFB workbook whose globals substream carries `FILEPASS`.
    fn filepass_cfb() -> Vec<u8> {
        let records = [record(REC_FILEPASS, &[1, 2, 3, 4])];
        cfb_with(&[("Workbook", biff_stream(&records))])
    }

    fn summary_cfb() -> Vec<u8> {
        cfb_with(&[("EncryptedSummary", vec![0u8; 16])])
    }

    fn zip() -> &'static [u8] {
        b"PK\x03\x04zip body"
    }

    /// The verdict as one comparable word, so the table below reads as a table.
    fn verdict<K: Declared + std::fmt::Debug>(
        bytes: &[u8],
        declared: K,
        password: Option<&str>,
    ) -> String {
        match admit(bytes, declared, password) {
            Ok(a) => format!("ok:{:?}", a.kind),
            Err(ExtractError::Encrypted) => "encrypted".into(),
            Err(ExtractError::WrongPassword) => "wrong-password".into(),
            Err(ExtractError::Parse(m)) => format!("parse: {m}"),
            Err(other) => format!("other: {other}"),
        }
    }

    // -- the table: bytes × declared kind × password → verdict --------------

    #[test]
    fn encryption_table_is_2_decryptable_plus_2_terminal() {
        // An MS-OFFCRYPTO pair is decryptable for every kind that consults it.
        let package = ooxml_package_cfb();
        for v in [
            verdict(&package, SheetFormat::Xlsx, None),
            verdict(&package, SheetFormat::Xls, None),
            verdict(&package, WordFormat::Docx, None),
            verdict(&package, WordFormat::Doc, None),
            verdict(&package, SlidesFormat::Pptx, None),
            verdict(&package, SlidesFormat::Ppt, None),
        ] {
            assert_eq!(v, "encrypted", "an encrypted package is 加密, not 解析失败");
        }

        // A BIFF FILEPASS is decryptable for the workbook family only.
        let filepass = filepass_cfb();
        assert_eq!(verdict(&filepass, SheetFormat::Xlsx, None), "encrypted");
        assert_eq!(verdict(&filepass, SheetFormat::Xls, None), "encrypted");
        // A Word extension never consults the BIFF marker: neither answers
        // Encrypted. #150: a CFB behind `.docx` routes to the legacy `.doc`
        // sibling, so both land on the Word-binary parser (`ok:Doc`).
        assert_eq!(verdict(&filepass, WordFormat::Docx, None), "ok:Doc");
        assert_eq!(verdict(&filepass, WordFormat::Doc, None), "ok:Doc");
        // Slides never consult the BIFF marker either. #150: a CFB behind
        // `.pptx` routes to the legacy `.ppt` sibling, so both stay readable
        // (`ok`) rather than `Encrypted` — only the owning kind changes.
        assert_eq!(verdict(&filepass, SlidesFormat::Pptx, None), "ok:Ppt");
        assert_eq!(verdict(&filepass, SlidesFormat::Ppt, None), "ok:Ppt");

        // EncryptedSummary is terminal. #150 also makes `.pptx` consult it,
        // so an encrypted legacy `.ppt` renamed to `.pptx` answers Encrypted
        // rather than reaching the reverse ppt parser.
        let summary = summary_cfb();
        assert_eq!(verdict(&summary, SlidesFormat::Ppt, None), "encrypted");
        assert_eq!(
            verdict(&summary, SlidesFormat::Ppt, Some("pw")),
            "encrypted",
            "terminal: no password can unlock a marker without a decryptor"
        );
        assert_eq!(verdict(&summary, SlidesFormat::Pptx, None), "encrypted");
        assert_eq!(verdict(&summary, SheetFormat::Xlsx, None), "ok:Xls");
        assert_eq!(verdict(&summary, WordFormat::Doc, None), "ok:Doc");

        // A zero-length FILEPASS means "no password" (MS-XLS): not a marker.
        let zero = cfb_with(&[("Workbook", biff_stream(&[record(REC_FILEPASS, &[])]))]);
        assert_eq!(verdict(&zero, SheetFormat::Xlsx, None), "ok:Xls");
    }

    #[test]
    fn decryptable_markers_unlock_with_the_right_password() {
        // OOXML package: the decrypted bytes are the zip, routed like any
        // other plain container (a declared xls zip is the sibling xlsx).
        let plain_zip: &[u8] = b"PK\x03\x04payload";
        let package = sample_builders::build_encrypted_ooxml_agile(plain_zip, "pw", 20, 20);
        for declared in [SheetFormat::Xlsx, SheetFormat::Xls] {
            let admitted = admit(&package, declared, Some("pw")).expect("unlock");
            assert_eq!(
                admitted.bytes(),
                plain_zip,
                "the decrypted package is the zip"
            );
            assert_eq!(admitted.kind, SheetFormat::Xlsx, "a zip is the xlsx parser");
            assert_eq!(
                verdict(&package, declared, Some("nope")),
                "wrong-password",
                "a key that does not verify is its own verdict"
            );
        }
        // A package that decrypts to something that is not a zip still routes
        // by the marker, so the declared family's parser names the damage
        // instead of admission calling it foreign magic.
        let junk = sample_builders::build_encrypted_ooxml_agile(b"junk payload", "pw", 20, 20);
        assert_eq!(verdict(&junk, SheetFormat::Xlsx, Some("pw")), "ok:Xlsx");

        let docx = admit(&package, WordFormat::Docx, Some("pw")).expect("docx unlock");
        assert_eq!(docx.kind, WordFormat::Docx);
        assert_eq!(docx.bytes(), plain_zip);

        // BIFF: the decryptor hands back a CFB whose Workbook stream is the
        // plain stream (FILEPASS zero-filled), so the routed parser is xls.
        let stream = biff_stream(&[]);
        let salt: [u8; 16] = core::array::from_fn(|i| i as u8 + 7);
        let (encrypted, fp_size, _adjusted) =
            sample_builders::build_encrypted_xls(&stream, "pw", &salt, None);
        assert_eq!(verdict(&encrypted, SheetFormat::Xlsx, None), "encrypted");
        let admitted = admit(&encrypted, SheetFormat::Xlsx, Some("pw")).expect("biff unlock");
        assert_ne!(
            admitted.bytes(),
            encrypted.as_slice(),
            "the container was rewritten"
        );
        let mut comp =
            cfb::CompoundFile::open(Cursor::new(admitted.bytes())).expect("decrypted CFB");
        let mut decrypted_stream = Vec::new();
        comp.open_stream(WORKBOOK_STREAM)
            .expect("Workbook")
            .read_to_end(&mut decrypted_stream)
            .expect("read");
        assert_eq!(&decrypted_stream[..4], &stream[..4], "the BOF survives");
        assert_eq!(
            decrypted_stream.len(),
            stream.len() + fp_size,
            "the FILEPASS slot is kept (zero-filled), so offsets still line up"
        );
        assert!(
            !scan_for_filepass(&decrypted_stream),
            "the decrypted stream carries no marker"
        );
        assert_eq!(admitted.kind, SheetFormat::Xls, "a CFB is the xls parser");
        assert_eq!(
            verdict(&encrypted, SheetFormat::Xls, Some("nope")),
            "wrong-password"
        );
    }

    // -- routing ------------------------------------------------------------

    #[test]
    fn routing_swaps_only_inside_the_family() {
        let cfb = plain_cfb();
        // Sheet: both directions of the #127 swap.
        assert_eq!(
            verdict(&cfb, SheetFormat::Xlsx, None),
            "ok:Xls",
            "#127 swap"
        );
        assert_eq!(verdict(&cfb, SheetFormat::Xls, None), "ok:Xls");
        assert_eq!(
            verdict(zip(), SheetFormat::Xls, None),
            "ok:Xlsx",
            "#127 swap"
        );
        assert_eq!(verdict(zip(), SheetFormat::Xlsx, None), "ok:Xlsx");
        // Word: #127 forward (.doc → docx) and #150 reverse (.docx → doc).
        assert_eq!(verdict(zip(), WordFormat::Doc, None), "ok:Docx");
        assert_eq!(verdict(&cfb, WordFormat::Doc, None), "ok:Doc");
        assert_eq!(
            verdict(&cfb, WordFormat::Docx, None),
            "ok:Doc",
            "#150 reverse"
        );
        assert_eq!(verdict(zip(), WordFormat::Docx, None), "ok:Docx");
        // Slides: #150 adds both directions — none existed before.
        assert_eq!(
            verdict(zip(), SlidesFormat::Ppt, None),
            "ok:Pptx",
            "#150 reverse"
        );
        assert_eq!(verdict(&cfb, SlidesFormat::Ppt, None), "ok:Ppt");
        assert_eq!(
            verdict(&cfb, SlidesFormat::Pptx, None),
            "ok:Ppt",
            "#150 reverse"
        );
        assert_eq!(verdict(zip(), SlidesFormat::Pptx, None), "ok:Pptx");
    }

    #[test]
    fn foreign_container_names_declared_and_actual() {
        // One message shape for every family that can say it.
        let err = admit(b"not an xlsx at all", SheetFormat::Xlsx, None).unwrap_err();
        assert_eq!(
            err,
            ExtractError::Parse(
                "declared an xlsx workbook, actual magic 6E 6F 74 20 61 6E 20 78".into()
            )
        );
        let err = admit(b"nope", SheetFormat::Xls, None).unwrap_err();
        let ExtractError::Parse(msg) = err else {
            panic!("expected Parse, got {err:?}")
        };
        assert!(
            msg.starts_with("declared an xls workbook, actual magic 6E 6F"),
            "{msg}"
        );

        let err = admit(b"This is not a CFB", WordFormat::Doc, None).unwrap_err();
        let ExtractError::Parse(msg) = err else {
            panic!("expected Parse, got {err:?}")
        };
        assert!(
            msg.starts_with("declared a CFB .doc, actual magic 54 68 69 73"),
            "{msg}"
        );

        // #150: the three kinds that lacked a `Foreign` arm now use the same
        // declared-vs-actual message as the rest, instead of a parser-internal
        // error leaking out for bytes that are neither CFB nor ZIP.
        let err = admit(b"nope", WordFormat::Docx, None).unwrap_err();
        let ExtractError::Parse(msg) = err else {
            panic!("expected Parse, got {err:?}")
        };
        assert!(msg.starts_with("declared an OOXML .docx, actual magic"), "{msg}");
        let err = admit(b"nope", SlidesFormat::Ppt, None).unwrap_err();
        let ExtractError::Parse(msg) = err else {
            panic!("expected Parse, got {err:?}")
        };
        assert!(msg.starts_with("declared a CFB .ppt, actual magic"), "{msg}");
        let err = admit(b"nope", SlidesFormat::Pptx, None).unwrap_err();
        let ExtractError::Parse(msg) = err else {
            panic!("expected Parse, got {err:?}")
        };
        assert!(msg.starts_with("declared an OOXML .pptx, actual magic"), "{msg}");
    }

    #[test]
    fn explain_prefixes_only_the_substituted_parser_parse_failure() {
        let admitted = admit(zip(), WordFormat::Doc, None).expect("a zip behind .doc is readable");
        assert_eq!(admitted.kind, WordFormat::Docx);
        assert_eq!(
            admitted.explain(ExtractError::Parse("invalid Zip archive".into())),
            ExtractError::Parse(
                "declared a CFB .doc, actual ZIP package: invalid Zip archive".into()
            )
        );
        assert_eq!(
            admitted.explain(ExtractError::Encrypted),
            ExtractError::Encrypted
        );
        assert_eq!(
            admitted.explain(ExtractError::TooLarge),
            ExtractError::TooLarge
        );
        assert_eq!(
            admitted.explain(ExtractError::Timeout),
            ExtractError::Timeout
        );

        // A parser the extension actually asked for is not decorated: the
        // xlsx↔xls swap speaks for itself (calamine's own diagnostic).
        let cfb = plain_cfb();
        let admitted = admit(&cfb, SheetFormat::Xlsx, None).expect("cfb");
        assert_eq!(
            admitted.explain(ExtractError::Parse("calamine: bad".into())),
            ExtractError::Parse("calamine: bad".into())
        );
    }

    #[test]
    fn reverse_substitutions_carry_a_declared_vs_actual_note() {
        // #150: each reverse arm substitutes a sibling with a note, so the
        // sibling parser's own Parse failure is prefixed, never silent.
        let cfb = plain_cfb();
        let admitted = admit(&cfb, WordFormat::Docx, None).expect("cfb behind .docx");
        assert_eq!(admitted.kind, WordFormat::Doc);
        assert_eq!(
            admitted.explain(ExtractError::Parse("WordDocument stream: bad".into())),
            ExtractError::Parse(
                "declared an OOXML .docx, actual CFB .doc: WordDocument stream: bad".into()
            )
        );
        let admitted = admit(&cfb, SlidesFormat::Pptx, None).expect("cfb behind .pptx");
        assert_eq!(admitted.kind, SlidesFormat::Ppt);
        assert_eq!(
            admitted.explain(ExtractError::Parse("PowerPoint Document stream: bad".into())),
            ExtractError::Parse(
                "declared an OOXML .pptx, actual CFB presentation: PowerPoint Document stream: bad".into()
            )
        );
        let admitted = admit(zip(), SlidesFormat::Ppt, None).expect("zip behind .ppt");
        assert_eq!(admitted.kind, SlidesFormat::Pptx);
        assert_eq!(
            admitted.explain(ExtractError::Parse("invalid Zip archive".into())),
            ExtractError::Parse(
                "declared a CFB .ppt, actual ZIP package: invalid Zip archive".into()
            )
        );
    }

    #[test]
    fn plain_cfb_is_borrowed_and_unlocked_bytes_are_owned() {
        let bytes = plain_cfb();
        let admitted = admit(&bytes, SheetFormat::Xls, None).expect("plain cfb");
        assert!(matches!(admitted.plain, std::borrow::Cow::Borrowed(_)));

        let package = sample_builders::build_encrypted_ooxml_agile(b"PK\x03\x04x", "pw", 20, 20);
        let admitted = admit(&package, SheetFormat::Xlsx, Some("pw")).expect("unlock");
        assert!(matches!(admitted.plain, std::borrow::Cow::Owned(_)));
    }
}
