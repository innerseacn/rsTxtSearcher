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
