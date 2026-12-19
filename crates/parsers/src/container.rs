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
mod tests;
