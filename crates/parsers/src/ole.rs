//! Legacy OLE office extractors: Word 97–2003 `.doc` and PowerPoint 97–2003
//! `.ppt`.
//!
//! Both formats live inside a CFB (compound file binary) container — the same
//! container the `.xls` path already reads through `cfb` — but their text is
//! reached by two different routes:
//!
//! - **`.doc`** is read through the *piece table*. The FIB (`FibBase` at the
//!   head of the `WordDocument` stream) names a CLX in the table stream
//!   (`0Table`/`1Table` by `fWhichTblStm`); the CLX carries the (CP, FC) runs
//!   and each run is decoded by its `FcCompressed` bit — UTF-16LE when clear,
//!   CP1252 when set. Control characters are stripped, Word field *results*
//!   are kept while field instructions are dropped, and `\r` paragraph marks
//!   become `\n` so preview line handling and counting stay sane.
//! - **`.ppt`** is read by *linear record scan* over the `PowerPoint Document`
//!   stream. Every record carries an 8-byte header (recVer/recInstance,
//!   recType, recLen); `recVer == 0xF` marks a container to descend into.
//!   Three record types carry text — `TextCharsAtom` (UTF-16LE),
//!   `TextBytesAtom` (CP1252) and `CString` (counted UTF-16LE) — concatenated
//!   in record order. No layout reconstruction.
//!
//! Boundary semantics (#97, #129):
//! - encrypted documents are [`ExtractError::Encrypted`]: the format is
//!   supported and the bytes are sound, only the password is missing, so the
//!   file gets a `files` row in the 加密 group instead of vanishing into the
//!   coverage ledger (#129). The container-level markers (an `EncryptedSummary`
//!   stream, or an MS-OFFCRYPTO pair from an OOXML file encrypted and renamed to
//!   `.doc`/`.ppt`) are judged by [`crate::container`] before either reader
//!   runs; `FibBase.fEncrypted` / `fCrypto` is this module's own marker because
//!   it lives inside the `WordDocument` stream (terminal: no decryptor exists).
//! - damaged structures — wrong magic inside the container, a PPT record
//!   overrunning its container, a piece pointing outside its stream — are
//!   [`ExtractError::Parse`].
//! - a `.doc` whose bytes are an OOXML package is read by the OOXML Word
//!   parser instead (#127): the extension lied, the family did not. The
//!   fallback happens inside the same timeout/budget and never touches the
//!   filesystem again.
//! - Word 6/95 FIB layouts (`nFib < 0xC1`) are [`ExtractError::Unsupported`]:
//!   the FcLcb array that names the piece table does not exist there.
//!
//! Three gates, the same failure-first policy as the OOXML extractors: files
//! over 128 MiB fail with [`ExtractError::TooLarge`] before reading; over 120 s
//! wall clock fails with [`ExtractError::Timeout`] (worker thread abandoned, no
//! partial output ever escapes); the extracted text has no character ceiling.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use cfb::CompoundFile;
use encoding_rs::WINDOWS_1252;
use rstxt_core::category::{SlidesFormat, WordFormat};

use crate::{container, office, run_with_timeout, ExtractError, Extracted};

const OLE_TIMEOUT: Duration = Duration::from_secs(120);
const OLE_MAX_FILE_BYTES: u64 = 128 * 1024 * 1024;

// ---- doc -------------------------------------------------------------------

/// `FibBase.wIdent`: every Word binary document starts with this magic.
const FIB_W_IDENT: u16 = 0xA5EC;
/// Smallest `FibBase.nFib` whose FIB carries the `FibRgFcLcb97` array (Word 97).
const FIB_N_FIB_WORD_97: u16 = 0x00C1;
/// `FibBase.flags` bit 8.
const FLAG_F_ENCRYPTED: u16 = 0x0100;
/// `FibBase.flags` bit 9: piece table lives in `1Table` (else `0Table`).
const FLAG_F_WHICH_TBL_STM: u16 = 0x0200;
/// `FibBase.flags` bit 15: encrypted by CryptoAPI.
const FLAG_F_CRYPTO: u16 = 0x8000;
/// `FibRgFcLcb97[33]` is the (fcClx, lcbClx) pair.
const FIB_CLX_INDEX: usize = 33;
/// `csw` is fixed at this value from Word 97 on.
const FIB_RG_W97_WORDS: usize = 0x000E;
/// `cslw` is fixed at this value from Word 97 on.
const FIB_RG_LW97_WORDS: usize = 0x0016;

/// Public entry point used by `crate::extract`.
pub(crate) fn extract_doc_file(path: &Path) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > OLE_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    extract_doc_bytes(&bytes)
}

/// Public entry point used by `crate::extract_bytes`.
pub(crate) fn extract_doc_bytes(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    if bytes.len() as u64 > OLE_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let owned = bytes.to_vec();
    run_with_timeout(move || doc_bytes_to_text(&owned), OLE_TIMEOUT)
}

/// The `.doc` parse, inside the caller's timeout budget.
///
/// A `.doc` extension is a claim about the container, not a guarantee: this real
/// corpus contains a `.doc` that is actually an OOXML package (#127).
/// [`container::admit`] decides which Word parser owns the bytes — the
/// piece-table reader below for a CFB, the OOXML reader for a ZIP, the shared
/// declared-vs-actual Parse for anything else — and applies the encrypted
/// verdicts (#129) before either runs. The substituted parser is called as a
/// pure byte parser, so it never starts a second worker thread or a second
/// wall-clock budget.
fn doc_bytes_to_text(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    let admitted = container::admit(bytes, WordFormat::Doc, None)?;
    let parsed = match admitted.kind {
        WordFormat::Docx => office::docx_bytes_to_text(admitted.bytes()),
        WordFormat::Doc => doc_cfb_bytes_to_text(admitted.bytes()),
    };
    parsed.map_err(|e| admitted.explain(e))
}

/// The Word 97–2003 piece-table reader, as a pure byte parser (no admit, no
/// timeout, no size gate). The container level already ran
/// ([`container::admit`]): an encrypted OOXML package renamed to `.doc` was
/// answered there, so this reader only has to judge the Word binary's own
/// terminal marker (`FibBase.fEncrypted`/`fCrypto`).
///
/// `pub(crate)` for the `.docx` reverse fallback (#150): the OOXML entry point
/// already ran admission and its own budget, so it calls this directly rather
/// than an entry that admits a second time.
pub(crate) fn doc_cfb_bytes_to_text(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    let mut comp = CompoundFile::open(std::io::Cursor::new(bytes))
        .map_err(|e| ExtractError::Parse(format!("not a CFB container: {e}")))?;

    // In-memory stream reads cannot fail transiently: an error here is always
    // a damaged structure, so it maps to Parse, never Io (票 #41 semantics).
    let mut word = Vec::new();
    comp.open_stream("WordDocument")
        .map_err(|e| ExtractError::Parse(format!("WordDocument stream: {e}")))?
        .read_to_end(&mut word)
        .map_err(|e| ExtractError::Parse(format!("WordDocument read: {e}")))?;

    let w_ident = le_u16(&word, 0)?;
    if w_ident != FIB_W_IDENT {
        return Err(ExtractError::Parse(format!(
            "not a Word document: magic {w_ident:#06x}"
        )));
    }
    let n_fib = le_u16(&word, 2)?;
    let flags = le_u16(&word, 10)?;
    if flags & (FLAG_F_ENCRYPTED | FLAG_F_CRYPTO) != 0 {
        // #129: the password is the only missing piece — 加密, not 不支持.
        // Terminal in [`crate::container`]'s marker table: only this reader
        // has the opened `WordDocument` stream the flag lives in, and `crypto`
        // implements no Word-binary decryptor, so no key could be honoured.
        return Err(ExtractError::Encrypted);
    }
    if n_fib < FIB_N_FIB_WORD_97 {
        // Word 6/95: no FcLcb array, no piece table of this shape.
        return Err(ExtractError::Unsupported);
    }

    let csw = le_u16(&word, 32)? as usize;
    if csw != FIB_RG_W97_WORDS {
        return Err(ExtractError::Parse(format!("FIB csw is {csw}")));
    }
    let cslw_at = 34 + 2 * csw;
    let cslw = le_u16(&word, cslw_at)? as usize;
    if cslw != FIB_RG_LW97_WORDS {
        return Err(ExtractError::Parse(format!("FIB cslw is {cslw}")));
    }
    let cb_at = cslw_at + 2 + 4 * cslw;
    let cb_rg_fclcb = le_u16(&word, cb_at)? as usize;
    if cb_rg_fclcb <= FIB_CLX_INDEX {
        return Err(ExtractError::Parse(format!(
            "FIB FcLcb array holds {cb_rg_fclcb} pairs"
        )));
    }
    let fc_clx_at = cb_at + 2 + FIB_CLX_INDEX * 8;
    let fc_clx = le_u32(&word, fc_clx_at)? as usize;
    let lcb_clx = le_u32(&word, fc_clx_at + 4)? as usize;
    if lcb_clx == 0 {
        return Err(ExtractError::Parse("empty CLX (no piece table)".into()));
    }

    let table_name = if flags & FLAG_F_WHICH_TBL_STM != 0 {
        "1Table"
    } else {
        "0Table"
    };
    let mut table = Vec::new();
    comp.open_stream(table_name)
        .map_err(|e| ExtractError::Parse(format!("{table_name} stream: {e}")))?
        .read_to_end(&mut table)
        .map_err(|e| ExtractError::Parse(format!("{table_name} read: {e}")))?;

    let clx_end = fc_clx
        .checked_add(lcb_clx)
        .filter(|end| *end <= table.len())
        .ok_or_else(|| ExtractError::Parse("CLX lies outside the table stream".into()))?;
    let pieces = parse_piece_table(&table[fc_clx..clx_end])?;

    let mut raw = String::new();
    for piece in &pieces {
        raw.push_str(&piece_text(&word, piece)?);
    }
    Ok(Extracted {
        text: clean_doc_text(&raw),
        truncated: false,
        no_text_layer: false,
    })
}

/// One (CP range, file offset) run of the Word piece table.
#[derive(Debug)]
struct Piece {
    cp_start: u64,
    cp_end: u64,
    offset: u64,
    compressed: bool,
}

/// Walk the CLX: any `Prc` property modifiers first (`0x01` + length word),
/// then the `Pcdt` (`0x02` + length + PlcPcd). The PlcPcd is the parallel
/// array pair (n+1 CPs, n 8-byte PCDs).
fn parse_piece_table(clx: &[u8]) -> Result<Vec<Piece>, ExtractError> {
    let mut pos = 0usize;
    while clx.get(pos) == Some(&0x01) {
        let cb = le_u16(clx, pos + 1)? as usize;
        pos = pos
            .checked_add(3 + cb)
            .filter(|p| *p <= clx.len())
            .ok_or_else(|| ExtractError::Parse("Prc overruns the CLX".into()))?;
    }
    if clx.get(pos) != Some(&0x02) {
        return Err(ExtractError::Parse("CLX carries no Pcdt".into()));
    }
    let lcb = le_u32(clx, pos + 1)? as usize;
    let plc_start = pos + 5;
    let plc_end = plc_start
        .checked_add(lcb)
        .ok_or_else(|| ExtractError::Parse("Pcdt overruns the CLX".into()))?;
    let plc = clx
        .get(plc_start..plc_end)
        .ok_or_else(|| ExtractError::Parse("Pcdt overruns the CLX".into()))?;
    if lcb < 4 || !(lcb - 4).is_multiple_of(12) {
        return Err(ExtractError::Parse(format!("PlcPcd length {lcb} is not 12n+4")));
    }
    let n = (lcb - 4) / 12;
    let mut pieces = Vec::with_capacity(n);
    let mut cp_start = le_u32(plc, 0)? as u64;
    for i in 0..n {
        let cp_end = le_u32(plc, 4 * (i + 1))? as u64;
        if cp_end < cp_start {
            return Err(ExtractError::Parse("piece CPs run backwards".into()));
        }
        let pcd_at = 4 * (n + 1) + 8 * i;
        let fc_word = le_u32(plc, pcd_at + 2)?;
        let compressed = fc_word & (1 << 30) != 0;
        let fc = u64::from(fc_word & 0x3FFF_FFFF);
        pieces.push(Piece {
            cp_start,
            cp_end,
            offset: if compressed { fc / 2 } else { fc },
            compressed,
        });
        cp_start = cp_end;
    }
    Ok(pieces)
}

/// Decode one piece: `fCompressed` pieces are CP1252 bytes at `fc / 2`;
/// extended pieces are UTF-16LE at `fc`.
fn piece_text(word: &[u8], piece: &Piece) -> Result<String, ExtractError> {
    let range_err = || ExtractError::Parse("piece points outside the WordDocument stream".into());
    let chars = piece.cp_end - piece.cp_start;
    if piece.compressed {
        let end = piece.offset.checked_add(chars).ok_or_else(range_err)?;
        let slice = word
            .get(piece.offset as usize..end as usize)
            .ok_or_else(range_err)?;
        let (text, _, _) = WINDOWS_1252.decode(slice);
        Ok(text.into_owned())
    } else {
        let end = piece
            .offset
            .checked_add(2 * chars)
            .ok_or_else(range_err)?;
        let slice = word
            .get(piece.offset as usize..end as usize)
            .ok_or_else(range_err)?;
        Ok(String::from_utf16_lossy(&utf16le_units(slice)))
    }
}

/// Decode a UTF-16LE byte span, ignoring an odd trailing byte.
fn utf16le_units(bytes: &[u8]) -> Vec<u16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect()
}

/// Strip Word control characters, keep field results, drop field
/// instructions, and map `\r` paragraphs to `\n` (the preview counts lines by
/// `\n`; a `\r`-only body would render as a single line).
///
/// Field structure: `\x13` opens an instruction, `\x14` switches to the
/// result, `\x15` closes. A stack tracks nesting; text is kept outside every
/// field and inside a result, dropped inside an instruction. An unbalanced
/// close just pops nothing — no error, per #97.
fn clean_doc_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut fields: Vec<bool> = Vec::new();
    for c in raw.chars() {
        match c {
            '\u{13}' => fields.push(false),
            '\u{14}' => {
                if let Some(top) = fields.last_mut() {
                    *top = true;
                }
            }
            '\u{15}' => {
                fields.pop();
            }
            '\r' => out.push('\n'),
            '\t' | '\n' => out.push(c),
            c if (c as u32) < 0x20 => {}
            c => {
                if fields.last().copied().unwrap_or(true) {
                    out.push(c);
                }
            }
        }
    }
    out
}

// ---- ppt -------------------------------------------------------------------

const PPT_RECORD_HEADER: usize = 8;
/// `recVer` value marking a container record (payload is nested records).
const PPT_CONTAINER_VER: u16 = 0xF;
/// Real presentations nest a few levels; the cap only exists so a hostile
/// file cannot grow the descent stack without bound.
const PPT_MAX_DEPTH: usize = 256;
/// `TextCharsAtom`: UTF-16LE text.
const REC_TEXT_CHARS: u16 = 0x0FA0;
/// `TextBytesAtom`: ANSI (read as CP1252) text.
const REC_TEXT_BYTES: u16 = 0x0FA8;
/// `CString`: counted UTF-16LE string.
const REC_CSTRING: u16 = 0x0FBA;

/// Public entry point used by `crate::extract`.
pub(crate) fn extract_ppt_file(path: &Path) -> Result<Extracted, ExtractError> {
    if std::fs::metadata(path)?.len() > OLE_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let bytes = std::fs::read(path)?;
    extract_ppt_bytes(&bytes)
}

/// Public entry point used by `crate::extract_bytes`.
pub(crate) fn extract_ppt_bytes(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    if bytes.len() as u64 > OLE_MAX_FILE_BYTES {
        return Err(ExtractError::TooLarge);
    }
    let owned = bytes.to_vec();
    run_with_timeout(move || ppt_bytes_to_text(&owned), OLE_TIMEOUT)
}

/// The `.ppt` entry: admission decides which slides parser owns the bytes,
/// then dispatches to that pure parser. The container level already ran
/// ([`container::admit`]): both password markers a `.ppt` carries
/// (`EncryptedSummary` and an encrypted OOXML package renamed to `.ppt`) are
/// terminal there — no decryptor exists — so a declared `.ppt` only ever sees
/// plain bytes (#129: 加密, not 不支持). #150: a ZIP behind `.ppt` routes to
/// the OOXML `.pptx` sibling instead of this CFB reader.
fn ppt_bytes_to_text(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    let admitted = container::admit(bytes, SlidesFormat::Ppt, None)?;
    let parsed = match admitted.kind {
        SlidesFormat::Pptx => office::pptx_bytes_to_text(admitted.bytes()),
        SlidesFormat::Ppt => ppt_cfb_bytes_to_text(admitted.bytes()),
    };
    parsed.map_err(|e| admitted.explain(e))
}

/// The PowerPoint 97–2003 CFB record scan, as a pure byte parser (no admit,
/// no timeout, no size gate). `pub(crate)` for the `.pptx` reverse fallback
/// (#150): the OOXML entry point already ran admission and its own budget, so
/// it calls this directly — calling `ppt_bytes_to_text` there would admit a
/// second time (outer `.pptx`, inner `.ppt`) and drift both the marker and the
/// budget口径.
pub(crate) fn ppt_cfb_bytes_to_text(bytes: &[u8]) -> Result<Extracted, ExtractError> {
    let mut comp = CompoundFile::open(std::io::Cursor::new(bytes))
        .map_err(|e| ExtractError::Parse(format!("not a CFB container: {e}")))?;
    let mut data = Vec::new();
    comp.open_stream("PowerPoint Document")
        .map_err(|e| ExtractError::Parse(format!("PowerPoint Document stream: {e}")))?
        .read_to_end(&mut data)
        .map_err(|e| ExtractError::Parse(format!("PowerPoint Document read: {e}")))?;
    Ok(Extracted {
        text: scan_ppt_records(&data)?,
        truncated: false,
        no_text_layer: false,
    })
}

/// Walk the record stream depth-first. An explicit stack replaces recursion:
/// a hostile file can nest records as deeply as its size allows, and a
/// recursive walk could overflow the thread stack before the wall-clock gate
/// ever fires.
///
/// A record that reaches past its container's end is structural damage —
/// Parse, per #97. Bytes too short to hold a header at the current level are
/// ignored (a trailing fragment, never text).
fn scan_ppt_records(data: &[u8]) -> Result<String, ExtractError> {
    let mut out = String::new();
    let mut limits: Vec<usize> = vec![data.len()];
    let mut pos = 0usize;
    while let Some(&limit) = limits.last() {
        if pos + PPT_RECORD_HEADER > limit {
            limits.pop();
            continue;
        }
        let ver_inst = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let rec_type = u16::from_le_bytes([data[pos + 2], data[pos + 3]]);
        let rec_len = u32::from_le_bytes([
            data[pos + 4],
            data[pos + 5],
            data[pos + 6],
            data[pos + 7],
        ]) as usize;
        pos += PPT_RECORD_HEADER;
        if pos + rec_len > limit {
            return Err(ExtractError::Parse(format!(
                "record 0x{rec_type:04X} overruns its container"
            )));
        }
        if ver_inst & 0x000F == PPT_CONTAINER_VER {
            if limits.len() >= PPT_MAX_DEPTH {
                return Err(ExtractError::Parse("record nesting is too deep".into()));
            }
            if rec_len > 0 {
                limits.push(pos + rec_len);
            }
            continue;
        }
        let payload = &data[pos..pos + rec_len];
        match rec_type {
            REC_TEXT_CHARS => push_slide_text(&mut out, &utf16le_text(payload)),
            REC_TEXT_BYTES => push_slide_text(&mut out, &cp1252_text(payload)),
            REC_CSTRING => {
                if let Some(text) = cstring_text(payload) {
                    push_slide_text(&mut out, &text);
                }
            }
            _ => {}
        }
        pos += rec_len;
    }
    Ok(out)
}

/// Append one text atom; atoms become separate lines so the tail of one run
/// can never glue onto the head of the next.
fn push_slide_text(out: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(text);
}

fn utf16le_text(payload: &[u8]) -> String {
    normalize_slide_text(&String::from_utf16_lossy(&utf16le_units(payload)))
}

fn cp1252_text(payload: &[u8]) -> String {
    let (text, _, _) = WINDOWS_1252.decode(payload);
    normalize_slide_text(&text)
}

/// `CString` payload: a 32-bit character count followed by a UTF-16LE string.
/// Writers disagree on whether the count includes the terminating NUL, so the
/// text is decoded whole, control characters are stripped (NUL included), and
/// the result is then clamped to the count — both conventions read the same.
fn cstring_text(payload: &[u8]) -> Option<String> {
    let count = le_u32(payload, 0).ok()? as usize;
    let text = normalize_slide_text(&String::from_utf16_lossy(&utf16le_units(payload.get(4..)?)));
    Some(text.chars().take(count).collect())
}

/// Strip C0 controls, map `\r` (paragraph end) and `\x0B` (line end) to `\n`.
fn normalize_slide_text(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\r' | '\u{0B}' => Some('\n'),
            '\t' | '\n' => Some(c),
            c if (c as u32) < 0x20 => None,
            c => Some(c),
        })
        .collect()
}

// ---- little-endian readers -------------------------------------------------

fn le_u16(buf: &[u8], at: usize) -> Result<u16, ExtractError> {
    buf.get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| ExtractError::Parse(format!("truncated: no u16 at {at}")))
}

fn le_u32(buf: &[u8], at: usize) -> Result<u32, ExtractError> {
    buf.get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| ExtractError::Parse(format!("truncated: no u32 at {at}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(rel: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/corpus/office")
            .join(rel);
        std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
    }

    fn extract_doc_within(bytes: &[u8], timeout: Duration) -> Result<Extracted, ExtractError> {
        let owned = bytes.to_vec();
        run_with_timeout(move || doc_bytes_to_text(&owned), timeout)
    }

    fn extract_ppt_within(bytes: &[u8], timeout: Duration) -> Result<Extracted, ExtractError> {
        let owned = bytes.to_vec();
        run_with_timeout(move || ppt_bytes_to_text(&owned), timeout)
    }

    /// Build a CFB container around `streams` with the cfb writer itself —
    /// test-only, so adversarial samples never need committed bytes.
    fn build_cfb(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
        use std::io::Write;
        let mut comp = cfb::OpenOptions::default()
            .create_with(std::io::Cursor::new(Vec::new()))
            .unwrap();
        for (name, data) in streams {
            let mut stream = comp.create_stream(name).unwrap();
            stream.write_all(data).unwrap();
        }
        comp.flush().unwrap();
        comp.into_inner().into_inner()
    }

    /// Minimal Word 97 container around two pieces: an extended UTF-16LE piece
    /// and a compressed CP1252 piece. Mirrors the committed fixture layout.
    fn synthetic_doc(utf16: &str, ansi: &str) -> Vec<u8> {
        let p1: Vec<u8> = utf16
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let p2 = WINDOWS_1252.encode(ansi).0.into_owned();
        let fc1 = 898u64;
        let fc2 = fc1 + p1.len() as u64;
        let cp1 = utf16.encode_utf16().count() as u32;
        let cp2 = p2.len() as u32;

        let mut plcpcd = Vec::new();
        for cp in [0, cp1, cp1 + cp2] {
            plcpcd.extend_from_slice(&cp.to_le_bytes());
        }
        for (fc, compressed) in [(fc1, false), (fc2 * 2, true)] {
            plcpcd.extend_from_slice(&0u16.to_le_bytes());
            let fc_word = (fc as u32) | if compressed { 1 << 30 } else { 0 };
            plcpcd.extend_from_slice(&fc_word.to_le_bytes());
            plcpcd.extend_from_slice(&0u16.to_le_bytes());
        }
        let mut clx = vec![0x02];
        clx.extend_from_slice(&(plcpcd.len() as u32).to_le_bytes());
        clx.extend_from_slice(&plcpcd);

        let mut word = vec![0u8; 4096];
        word[0..2].copy_from_slice(&FIB_W_IDENT.to_le_bytes());
        word[2..4].copy_from_slice(&FIB_N_FIB_WORD_97.to_le_bytes());
        word[10..12].copy_from_slice(&FLAG_F_WHICH_TBL_STM.to_le_bytes());
        word[32..34].copy_from_slice(&(FIB_RG_W97_WORDS as u16).to_le_bytes());
        word[62..64].copy_from_slice(&(FIB_RG_LW97_WORDS as u16).to_le_bytes());
        word[152..154].copy_from_slice(&93u16.to_le_bytes());
        word[418..422].copy_from_slice(&0u32.to_le_bytes()); // fcClx
        word[422..426].copy_from_slice(&(clx.len() as u32).to_le_bytes()); // lcbClx
        word[898..898 + p1.len()].copy_from_slice(&p1);
        let p2_at = 898 + p1.len();
        word[p2_at..p2_at + p2.len()].copy_from_slice(&p2);

        build_cfb(&[("WordDocument", word), ("1Table", clx)])
    }

    /// A `.doc` whose piece table holds `pieces` one-character compressed
    /// pieces — parsing time scales with the count, nothing else.
    fn slow_doc(pieces: u32) -> Vec<u8> {
        let mut plcpcd = Vec::new();
        for cp in 0..=pieces {
            plcpcd.extend_from_slice(&cp.to_le_bytes());
        }
        for _ in 0..pieces {
            plcpcd.extend_from_slice(&0u16.to_le_bytes());
            plcpcd.extend_from_slice(&(1u32 << 30).to_le_bytes()); // offset 0, compressed
            plcpcd.extend_from_slice(&0u16.to_le_bytes());
        }
        let mut clx = vec![0x02];
        clx.extend_from_slice(&(plcpcd.len() as u32).to_le_bytes());
        clx.extend_from_slice(&plcpcd);

        let mut word = vec![0u8; 4096];
        word[0..2].copy_from_slice(&FIB_W_IDENT.to_le_bytes());
        word[2..4].copy_from_slice(&FIB_N_FIB_WORD_97.to_le_bytes());
        word[10..12].copy_from_slice(&FLAG_F_WHICH_TBL_STM.to_le_bytes());
        word[32..34].copy_from_slice(&(FIB_RG_W97_WORDS as u16).to_le_bytes());
        word[62..64].copy_from_slice(&(FIB_RG_LW97_WORDS as u16).to_le_bytes());
        word[152..154].copy_from_slice(&93u16.to_le_bytes());
        word[418..422].copy_from_slice(&0u32.to_le_bytes());
        word[422..426].copy_from_slice(&(clx.len() as u32).to_le_bytes());

        build_cfb(&[("WordDocument", word), ("1Table", clx)])
    }

    fn ppt_record(rec_type: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&0u16.to_le_bytes()); // recVer 0, recInstance 0
        out.extend_from_slice(&rec_type.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn ppt_container(rec_type: u16, children: &[Vec<u8>]) -> Vec<u8> {
        let payload: Vec<u8> = children.concat();
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&(PPT_CONTAINER_VER).to_le_bytes());
        out.extend_from_slice(&rec_type.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn doc_fixture_carries_both_pieces_and_matches_the_textutil_baseline() {
        let out = extract_doc_bytes(&fixture("doc/cjk_doc.doc")).unwrap();
        assert!(!out.truncated);
        assert!(!out.text.contains('\u{FFFD}'), "no replacement chars");

        let baseline = String::from_utf8(fixture("doc/cjk_doc.txt")).unwrap();
        let squeeze = |text: &str| -> String { text.split_whitespace().collect() };
        assert_eq!(
            squeeze(&out.text),
            squeeze(&baseline),
            "extraction must match the textutil ground truth (whitespace-normalised)"
        );
        assert_eq!(
            out.text.chars().filter(|c| *c != '\n').count(),
            baseline.chars().filter(|c| *c != '\n').count(),
            "character counts agree"
        );
    }

    #[test]
    fn doc_both_fcompressed_branches_and_cjk_decode() {
        let out = extract_doc_bytes(&fixture("doc/cjk_doc.doc")).unwrap();
        // Extended (UTF-16LE) piece.
        assert!(
            out.text.contains("办公室文档"),
            "CJK from the UTF-16 piece: {:?}",
            out.text
        );
        // Compressed (CP1252) piece: é, em dash, curly quotes, middle dot all
        // round-trip — a latin-1 misread would garble them.
        assert!(
            out.text.contains("café — “quoted” · 42%"),
            "CP1252 piece must decode byte-exact: {:?}",
            out.text
        );
    }

    #[test]
    fn doc_fields_keep_results_and_drop_instructions() {
        let doc = synthetic_doc(
            "A\u{13} PAGE \\* MERGEFORMAT \u{14}7\u{15}B\rC\u{7}\u{0B}D",
            "tail",
        );
        let out = doc_bytes_to_text(&doc).unwrap();
        assert_eq!(out.text, "A7B\nCDtail");
    }

    #[test]
    fn doc_encrypted_and_legacy_versions_are_unsupported() {
        // #129: `fEncrypted` is 加密 (a `files` row under its own reason), while
        // Word 6/95 stays 不支持 — there is no reader for the old FIB shape at
        // all, password or not, so the user cannot fix it the way they can a
        // locked file.
        assert_eq!(
            extract_doc_bytes(&fixture("doc/encrypted.doc")).unwrap_err(),
            ExtractError::Encrypted
        );
        assert_eq!(
            extract_doc_bytes(&fixture("doc/legacy.doc")).unwrap_err(),
            ExtractError::Unsupported
        );
    }

    #[test]
    fn doc_whose_container_is_an_encrypted_ooxml_package_is_encrypted() {
        // #129 edge case: "encrypt with password" on a .docx produces a CFB with
        // EncryptionInfo/EncryptedPackage and no WordDocument stream. Renamed to
        // `.doc` it must read as 加密 — not Parse ("no WordDocument stream") and
        // not Unsupported (the format is ours, only the key is missing).
        let encrypted = build_cfb(&[
            ("EncryptionInfo", vec![0x04, 0x00, 0x04, 0x00]),
            ("EncryptedPackage", vec![0u8; 64]),
        ]);
        assert_eq!(
            extract_doc_bytes(&encrypted).unwrap_err(),
            ExtractError::Encrypted
        );
        let encrypted_ppt = build_cfb(&[
            ("EncryptionInfo", vec![0x04, 0x00, 0x04, 0x00]),
            ("EncryptedPackage", vec![0u8; 64]),
        ]);
        assert_eq!(
            extract_ppt_bytes(&encrypted_ppt).unwrap_err(),
            ExtractError::Encrypted
        );
    }

    #[test]
    fn doc_garbage_and_truncated_are_parse_failures() {
        let err = extract_doc_bytes(&fixture("doc/garbage.doc")).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");

        let mut cut = fixture("doc/cjk_doc.doc");
        cut.truncate(cut.len() / 2);
        let err = extract_doc_bytes(&cut).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }

    // ---- container sniff fallback (#127) ---------------------------------

    #[test]
    fn liar_doc_extension_is_read_by_the_ooxml_word_parser() {
        // `doc/liar_docx.doc` is byte-for-byte `docx/cjk_doc.docx` under a
        // `.doc` name: dispatch picks the CFB Word extractor, the ZIP magic
        // then hands the bytes to the OOXML reader in the same family.
        let out = extract_doc_bytes(&fixture("doc/liar_docx.doc")).unwrap();
        assert!(!out.truncated);
        assert!(!out.text.contains('\u{FFFD}'), "no replacement chars");
        assert!(
            out.text.contains("办公室文档对拍样本") && out.text.contains("中文分词由 jieba-rs 承担"),
            "CJK body from the OOXML fallback: {:?}",
            out.text
        );
        // Same document, same text as when the extension tells the truth.
        let honest = crate::office::docx_bytes_to_text(&fixture("docx/cjk_doc.docx")).unwrap();
        assert_eq!(out.text, honest.text);
    }

    #[test]
    fn doc_fallback_never_borrows_another_family_parser() {
        // A ZIP behind `.doc` is routed to the *Word* OOXML reader, not to the
        // spreadsheet one: a package without word/document.xml stays Parse,
        // and the message keeps both the declared and the actual container.
        let err = extract_doc_bytes(&fixture("xlsx/cjk_rows10.xlsx")).unwrap_err();
        let ExtractError::Parse(msg) = err else {
            panic!("expected Parse, got {err:?}")
        };
        assert!(msg.contains("declared a CFB .doc"), "{msg}");
        assert!(msg.contains("actual ZIP package"), "{msg}");
    }

    #[test]
    fn doc_magic_mismatch_names_declared_container_and_actual_magic() {
        let err = extract_doc_bytes(&fixture("doc/garbage.doc")).unwrap_err();
        let ExtractError::Parse(msg) = err else {
            panic!("expected Parse, got {err:?}")
        };
        assert!(msg.contains("declared a CFB .doc"), "{msg}");
        assert!(msg.contains("actual magic 54 68 69 73"), "{msg}");
    }

    #[test]
    fn doc_piece_pointing_off_stream_is_a_parse_failure() {
        // fcClx claims a CLX far beyond the table stream.
        let mut word = vec![0u8; 4096];
        word[0..2].copy_from_slice(&FIB_W_IDENT.to_le_bytes());
        word[2..4].copy_from_slice(&FIB_N_FIB_WORD_97.to_le_bytes());
        word[32..34].copy_from_slice(&(FIB_RG_W97_WORDS as u16).to_le_bytes());
        word[62..64].copy_from_slice(&(FIB_RG_LW97_WORDS as u16).to_le_bytes());
        word[152..154].copy_from_slice(&93u16.to_le_bytes());
        word[418..422].copy_from_slice(&0xFFFF_u32.to_le_bytes()); // fcClx
        word[422..426].copy_from_slice(&4u32.to_le_bytes());
        let doc = build_cfb(&[("WordDocument", word), ("1Table", vec![0u8; 32])]);
        let err = extract_doc_bytes(&doc).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }

    #[test]
    fn doc_over_size_is_declined_without_reading() {
        let bytes = vec![0u8; OLE_MAX_FILE_BYTES as usize + 1];
        assert_eq!(
            extract_doc_bytes(&bytes).unwrap_err(),
            ExtractError::TooLarge
        );
        assert_eq!(
            extract_ppt_bytes(&bytes).unwrap_err(),
            ExtractError::TooLarge
        );
    }

    #[test]
    fn doc_timeout_abandons_the_parse() {
        let bytes = slow_doc(200_000);
        let err = extract_doc_within(&bytes, Duration::ZERO).unwrap_err();
        assert_eq!(err, ExtractError::Timeout);
        // …and the same bytes parse under a real budget (one char per piece,
        // read out of the FIB's own first byte).
        let out = extract_doc_within(&bytes, OLE_TIMEOUT).unwrap();
        assert_eq!(out.text.chars().count(), 200_000);
    }

    #[test]
    fn ppt_fixture_extracts_all_three_atom_kinds_in_record_order() {
        let out = extract_ppt_bytes(&fixture("ppt/cjk_slides.ppt")).unwrap();
        assert!(!out.truncated);
        assert!(!out.text.contains('\u{FFFD}'), "no replacement chars");
        let title = out.text.find("会议纪要").expect("TextCharsAtom title");
        let body = out
            .text
            .find("budget: café — “slide” · 42%")
            .expect("TextBytesAtom body (CP1252)");
        let note = out.text.find("备注 CString 文本").expect("CString note");
        assert!(title < body && body < note, "record order: {:?}", out.text);
    }

    #[test]
    fn ppt_encrypted_summary_is_encrypted_not_unsupported() {
        // #97 recorded this as 不支持 — "no path without the password" — which
        // #129 corrected: the path exists, the key does not.
        assert_eq!(
            extract_ppt_bytes(&fixture("ppt/encrypted.ppt")).unwrap_err(),
            ExtractError::Encrypted
        );
    }

    #[test]
    fn ppt_garbage_and_truncated_are_parse_failures() {
        let err = extract_ppt_bytes(&fixture("ppt/garbage.ppt")).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");

        let mut cut = fixture("ppt/cjk_slides.ppt");
        cut.truncate(cut.len() / 2);
        let err = extract_ppt_bytes(&cut).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }

    #[test]
    fn ppt_nested_containers_descend_and_cstring_count_is_forgiving() {
        let title = "标题";
        let chars: Vec<u8> = title.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut with_nul = (title.encode_utf16().count() as u32 + 1).to_le_bytes().to_vec();
        with_nul.extend_from_slice(&chars);
        with_nul.extend_from_slice(&0u16.to_le_bytes()); // terminating NUL
        let mut without_nul = (title.encode_utf16().count() as u32).to_le_bytes().to_vec();
        without_nul.extend_from_slice(&chars);

        let stream = ppt_container(
            1000,
            &[ppt_container(
                1006,
                &[
                    ppt_record(REC_TEXT_CHARS, &chars),
                    ppt_record(REC_CSTRING, &with_nul),
                    ppt_record(REC_CSTRING, &without_nul),
                ],
            )],
        );
        let ppt = build_cfb(&[("PowerPoint Document", stream)]);
        let out = ppt_bytes_to_text(&ppt).unwrap();
        assert_eq!(out.text, "标题\n标题\n标题");
    }

    #[test]
    fn ppt_record_overrunning_its_container_is_a_parse_failure() {
        let mut record = ppt_record(REC_TEXT_BYTES, b"short");
        record[4..8].copy_from_slice(&u32::MAX.to_le_bytes()); // recLen claims the moon
        let stream = ppt_container(1000, &[record]);
        let ppt = build_cfb(&[("PowerPoint Document", stream)]);
        let err = ppt_bytes_to_text(&ppt).unwrap_err();
        assert!(matches!(err, ExtractError::Parse(_)), "got {err:?}");
    }

    #[test]
    fn ppt_timeout_abandons_the_scan() {
        let records: Vec<u8> = (0..500_000)
            .flat_map(|_| ppt_record(REC_TEXT_BYTES, b""))
            .collect();
        let stream = ppt_container(1000, &[records]);
        let ppt = build_cfb(&[("PowerPoint Document", stream)]);
        let err = extract_ppt_within(&ppt, Duration::ZERO).unwrap_err();
        assert_eq!(err, ExtractError::Timeout);
    }

    #[test]
    fn ppt_cfb_pure_parser_reads_a_cfb_without_admit() {
        // #150: `ppt_cfb_bytes_to_text` is the pure byte reader the `.pptx`
        // reverse fallback calls from inside its own worker. It takes CFB bytes
        // directly — no sniff, no admission, no second budget.
        let bytes = fixture("ppt/cjk_slides.ppt");
        let out = ppt_cfb_bytes_to_text(&bytes).unwrap();
        assert!(!out.truncated);
        assert!(
            out.text.contains("会议纪要") && out.text.contains("budget: café"),
            "CJK body from the pure CFB reader: {:?}",
            out.text
        );
    }

    #[test]
    fn ppt_reverse_liar_routes_to_the_ooxml_slide_parser() {
        // #150: a .ppt holding an OOXML package is dispatched by admitted.kind
        // to the pure pptx parser, never the CFB reader — the same body the
        // honest .pptx twin produces.
        let bytes = fixture("ppt/liar_pptx.ppt");
        let via_entry = extract_ppt_bytes(&bytes).unwrap();
        assert!(
            via_entry.text.contains("会议纪要")
                && via_entry.text.contains("讨论办公室文档抽取方案"),
            "CJK slide body: {:?}",
            via_entry.text
        );
        let honest =
            crate::extract_bytes(&bytes, std::path::Path::new("/t/honest.pptx")).unwrap();
        assert_eq!(
            via_entry.text, honest.text,
            "same OOXML body as the honest .pptx twin"
        );
    }
}
