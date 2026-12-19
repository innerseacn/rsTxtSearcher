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
