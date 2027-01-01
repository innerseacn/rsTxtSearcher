/// File category keys (Q3: nine values, stored as English keys in meta.db).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Text,
    Code,
    Word,
    Sheet,
    Slides,
    Pdf,
    Email,
    Archive,
    Other,
}

impl Category {
    /// The registry key — identical to the `ext:…` / result-list values.
    pub fn as_str(&self) -> &'static str {
        match self {
            Category::Text => "text",
            Category::Code => "code",
            Category::Word => "word",
            Category::Sheet => "sheet",
            Category::Slides => "slides",
            Category::Pdf => "pdf",
            Category::Email => "email",
            Category::Archive => "archive",
            Category::Other => "other",
        }
    }
}

/// Classify a path by its extension; extension-less special files (Makefile,
/// Dockerfile, …) fall back to well-known names. Single source of truth for
/// both the registry `category` value and parser dispatch.
pub fn category_for_path(path: &std::path::Path) -> Category {
    match ext_lower(path) {
        Some(e) => category_of_ext(&e),
        None => match path.file_name().and_then(|n| n.to_str()) {
            Some(name) => category_of_file_name(&name.to_lowercase()),
            None => Category::Other,
        },
    }
}

/// Lowercased extension, or `None` for extension-less files (Makefile, …).
/// Single place extensions are read so the category table and the
/// per-format predicates below cannot drift apart.
fn ext_lower(path: &std::path::Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
}

/// Is this a *delimited* sheet (csv/tsv)? Those are line-oriented text, so they
/// ride the decode pipeline with txt/code; binary workbooks (xls/xlsx/ods/
/// numbers) need a real workbook parser and must stay out of the extraction
/// whitelist until one exists — an "extractable" format without an extractor
/// would land in the index as an empty shell (票 #41).
pub fn is_delimited_sheet(path: &std::path::Path) -> bool {
    matches!(ext_lower(path).as_deref(), Some("csv" | "tsv"))
}

/// Which Word parser an extension declares: the OOXML package (`.docx`) or
/// the Word 97–2003 CFB (`.doc`, `.wps`). `.odt`, `.rtf`, `.pages` stay out
/// until their extractor lands.
///
/// Dispatch needs the claim ([`declared_word`]), and so do
/// the extractors: a lying extension inside the Word family is a parser swap,
/// and the diagnostic has to name what the extension *claimed* (#142).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordFormat {
    /// `.docx` — an OOXML ZIP package.
    Docx,
    /// `.doc` / `.wps` — a Word 97–2003 CFB.
    Doc,
}

/// The Word parser this extension claims, or `None` if no Word extractor reads
/// it. The one table behind [`is_docx`] and [`is_doc`], so the dispatch
/// predicates and the parsers' declared-kind cannot drift apart.
///
/// `.wps` is WPS Writer's save-as name for the very same container (CFB +
/// `WordDocument` + `0Table`/`1Table`), so it rides the `.doc` extractor
/// unchanged (#128).
pub fn declared_word(path: &std::path::Path) -> Option<WordFormat> {
    match ext_lower(path).as_deref() {
        Some("docx") => Some(WordFormat::Docx),
        Some("doc" | "wps") => Some(WordFormat::Doc),
        _ => None,
    }
}

/// Is this a `.docx` (OOXML Word)? The binary Word 97–2003 `.doc` is
/// [`is_doc`].
pub fn is_docx(path: &std::path::Path) -> bool {
    declared_word(path) == Some(WordFormat::Docx)
}

/// Is this a legacy binary `.doc` (Word 97–2003, an OLE/CFB container)?
pub fn is_doc(path: &std::path::Path) -> bool {
    declared_word(path) == Some(WordFormat::Doc)
}

/// Which Slides parser an extension declares: the OOXML package (`.pptx`) or
/// the PowerPoint 97–2003 CFB (`.ppt`). `.odp`, `.key` stay out until their
/// extractor lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlidesFormat {
    /// `.pptx` — an OOXML ZIP package.
    Pptx,
    /// `.ppt` — a PowerPoint 97–2003 CFB.
    Ppt,
}

/// The Slides parser this extension claims, or `None` if no Slides extractor
/// reads it. See [`declared_word`] for why the claim itself is exported.
pub fn declared_slides(path: &std::path::Path) -> Option<SlidesFormat> {
    match ext_lower(path).as_deref() {
        Some("pptx") => Some(SlidesFormat::Pptx),
        Some("ppt") => Some(SlidesFormat::Ppt),
        _ => None,
    }
}

/// Is this a `.pptx` (OOXML PowerPoint)? The binary PowerPoint 97–2003 `.ppt`
/// is [`is_ppt`].
pub fn is_pptx(path: &std::path::Path) -> bool {
    declared_slides(path) == Some(SlidesFormat::Pptx)
}

/// Is this a legacy binary `.ppt` (PowerPoint 97–2003, an OLE/CFB
/// container)?
pub fn is_ppt(path: &std::path::Path) -> bool {
    declared_slides(path) == Some(SlidesFormat::Ppt)
}

/// Which *binary* workbook parser an extension declares: `.xlsx` is an OOXML
/// package, `.xls` and WPS Spreadsheets' `.et` are the same BIFF8 CFB
/// (#128). Delimited sheets (`.csv`/`.tsv`) are [`is_delimited_sheet`] and
/// ride the decode pipeline instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetFormat {
    /// `.xlsx` — an OOXML ZIP package.
    Xlsx,
    /// `.xls` / `.et` — a BIFF8 CFB.
    Xls,
}

/// The binary workbook parser this extension claims, or `None` for anything
/// else (including `.csv`/`.tsv`). The one table behind the workbook
/// extractor's `is_workbook` and its declared-kind (#142).
pub fn declared_sheet(path: &std::path::Path) -> Option<SheetFormat> {
    match ext_lower(path).as_deref() {
        Some("xlsx") => Some(SheetFormat::Xlsx),
        Some("xls" | "et") => Some(SheetFormat::Xls),
        _ => None,
    }
}

fn category_of_ext(ext_lower: &str) -> Category {
    match ext_lower {
        // text
        "txt" | "md" | "markdown" | "log" | "rst" | "tex" | "org" | "text" | "nfo" => {
            Category::Text
        }
        // code (incl. markup/config/data-as-code)
        "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "c" | "h" | "cpp"
        | "hpp" | "cc" | "cxx" | "java" | "kt" | "kts" | "go" | "rb" | "php" | "sh"
        | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" | "sql" | "html" | "htm"
        | "css" | "scss" | "less" | "json" | "yaml" | "yml" | "toml" | "xml" | "ini"
        | "cfg" | "conf" | "lua" | "r" | "dart" | "vue" | "swift" | "scala" | "cs"
        | "vb" | "pl" | "pm" | "ex" | "exs" | "erl" | "hs" | "ml" | "m" | "asm"
        | "gradle" | "properties" | "gitignore" | "env" => Category::Code,
        // documents. `wps`/`et` are WPS Office's names for the `.doc`/`.xls`
        // containers — aliases, not new formats (#128).
        "doc" | "docx" | "odt" | "rtf" | "pages" | "wps" | "xmind" => Category::Word,
        "xls" | "xlsx" | "csv" | "tsv" | "ods" | "numbers" | "et" => Category::Sheet,
        "ppt" | "pptx" | "odp" | "key" => Category::Slides,
        "pdf" => Category::Pdf,
        "eml" | "mbox" => Category::Email,
        "zip" | "7z" | "tar" | "gz" | "bz2" | "xz" | "rar" | "tgz" | "zst" => {
            Category::Archive
        }
        _ => Category::Other,
    }
}

fn category_of_file_name(name_lower: &str) -> Category {
    match name_lower {
        // extension-less special files
        "makefile" | "gnumakefile" | "license" | "licence" | "copying" | "readme"
        | "cname" | "changelog" | "authors" | "contributors" | "notice" | ".gitignore"
        | ".gitattributes" | ".env" | ".editorconfig" | ".npmrc" => Category::Text,
        "dockerfile" | "containerfile" | "rakefile" | "gemfile" | "vagrantfile"
        | "justfile" | "brewfile" => Category::Code,
        _ => Category::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn cat(p: &str) -> Category {
        category_for_path(Path::new(p))
    }

    #[test]
    fn docx_and_pptx_predicates_match_extensions() {
        assert!(is_docx(Path::new("/t/a.docx")));
        assert!(is_docx(Path::new("/t/a.DOCX")));
        assert!(!is_docx(Path::new("/t/a.doc")));
        assert!(!is_docx(Path::new("/t/a.odt")));

        assert!(is_pptx(Path::new("/t/a.pptx")));
        assert!(is_pptx(Path::new("/t/a.PPTX")));
        assert!(!is_pptx(Path::new("/t/a.ppt")));
        assert!(!is_pptx(Path::new("/t/a.odp")));
    }

    #[test]
    fn doc_and_ppt_predicates_match_extensions() {
        assert!(is_doc(Path::new("/t/a.doc")));
        assert!(is_doc(Path::new("/t/a.DOC")));
        assert!(!is_doc(Path::new("/t/a.docx")));
        assert!(!is_doc(Path::new("/t/a.odt")));

        assert!(is_ppt(Path::new("/t/a.ppt")));
        assert!(is_ppt(Path::new("/t/a.PPT")));
        assert!(!is_ppt(Path::new("/t/a.pptx")));
        assert!(!is_ppt(Path::new("/t/a.odp")));
    }

    #[test]
    fn declared_formats_name_the_parser_each_extension_claims() {
        // #142/#157: the declared-kind table the Office extractors route with.
        assert_eq!(declared_word(Path::new("/t/a.docx")), Some(WordFormat::Docx));
        assert_eq!(declared_word(Path::new("/t/A.DOCX")), Some(WordFormat::Docx));
        assert_eq!(declared_word(Path::new("/t/a.doc")), Some(WordFormat::Doc));
        assert_eq!(declared_word(Path::new("/t/a.wps")), Some(WordFormat::Doc));
        assert_eq!(declared_word(Path::new("/t/a.odt")), None);

        assert_eq!(
            declared_slides(Path::new("/t/a.pptx")),
            Some(SlidesFormat::Pptx)
        );
        assert_eq!(declared_slides(Path::new("/t/a.ppt")), Some(SlidesFormat::Ppt));
        assert_eq!(declared_slides(Path::new("/t/a.odp")), None);

        assert_eq!(
            declared_sheet(Path::new("/t/a.xlsx")),
            Some(SheetFormat::Xlsx)
        );
        assert_eq!(declared_sheet(Path::new("/t/a.xls")), Some(SheetFormat::Xls));
        assert_eq!(declared_sheet(Path::new("/t/a.et")), Some(SheetFormat::Xls));
        for not_a_workbook in ["/t/a.csv", "/t/a.tsv", "/t/a.ods", "/t/a"] {
            assert_eq!(declared_sheet(Path::new(not_a_workbook)), None);
        }
    }

    #[test]
    fn wps_extensions_are_office_aliases_not_new_formats() {
        // #128: .wps is the same CFB container as .doc, .et the same as .xls.
        assert_eq!(cat("/a/b.wps"), Category::Word);
        assert_eq!(cat("/a/b.et"), Category::Sheet);
        assert!(is_doc(Path::new("/a/b.wps")));
        assert!(is_doc(Path::new("/a/A.WPS")));
        assert!(!is_doc(Path::new("/a/b.et")));
        assert!(
            !is_delimited_sheet(Path::new("/a/b.et")),
            ".et is a binary workbook, not csv/tsv"
        );
    }

    #[test]
    fn known_extensions_map_to_nine_categories() {
        assert_eq!(cat("/a/b.txt"), Category::Text);
        assert_eq!(cat("/a/b.md"), Category::Text);
        assert_eq!(cat("/a/b.log"), Category::Text);
        assert_eq!(cat("/a/b.rs"), Category::Code);
        assert_eq!(cat("/a/b.py"), Category::Code);
        assert_eq!(cat("/a/b.js"), Category::Code);
        assert_eq!(cat("/a/b.html"), Category::Code);
        assert_eq!(cat("/a/b.docx"), Category::Word);
        assert_eq!(cat("/a/b.doc"), Category::Word);
        assert_eq!(cat("/a/b.wps"), Category::Word);
        assert_eq!(cat("/a/b.xmind"), Category::Word);
        assert_eq!(cat("/a/b.xls"), Category::Sheet);
        assert_eq!(cat("/a/b.xlsx"), Category::Sheet);
        assert_eq!(cat("/a/b.et"), Category::Sheet);
        assert_eq!(cat("/a/b.csv"), Category::Sheet);
        assert_eq!(cat("/a/b.pptx"), Category::Slides);
        assert_eq!(cat("/a/b.ppt"), Category::Slides);
        assert_eq!(cat("/a/b.pdf"), Category::Pdf);
        assert_eq!(cat("/a/b.eml"), Category::Email);
        assert_eq!(cat("/a/b.zip"), Category::Archive);
        assert_eq!(cat("/a/b.7z"), Category::Archive);
        assert_eq!(cat("/a/b.tar"), Category::Archive);
        assert_eq!(cat("/a/b.gz"), Category::Archive);
        assert_eq!(cat("/a/b.rar"), Category::Archive);
        assert_eq!(cat("/a/b.xyzzy"), Category::Other);
        assert_eq!(cat("/a/b"), Category::Other);
    }

    #[test]
    fn extension_lookup_is_case_insensitive() {
        assert_eq!(cat("/a/B.MD"), Category::Text);
        assert_eq!(cat("/a/B.RS"), Category::Code);
        assert_eq!(cat("/a/B.PDF"), Category::Pdf);
        assert_eq!(cat("/a/B.DOCX"), Category::Word);
        assert_eq!(cat("/a/B.WPS"), Category::Word);
        assert_eq!(cat("/a/B.XMIND"), Category::Word);
        assert_eq!(cat("/a/B.ET"), Category::Sheet);
    }

    #[test]
    fn extensionless_special_files_are_text_or_code() {
        assert_eq!(cat("/proj/Makefile"), Category::Text);
        assert_eq!(cat("/proj/makefile"), Category::Text);
        assert_eq!(cat("/proj/Dockerfile"), Category::Code);
        assert_eq!(cat("/proj/LICENSE"), Category::Text);
        assert_eq!(cat("/proj/README"), Category::Text);
        assert_eq!(cat("/proj/CNAME"), Category::Text);
        assert_eq!(cat("/proj/Rakefile"), Category::Code);
        assert_eq!(cat("/proj/.gitignore"), Category::Text);
        assert_eq!(cat("/proj/.env"), Category::Text);
    }

    #[test]
    fn unknown_extensionless_stays_other() {
        assert_eq!(cat("/proj/somebinary"), Category::Other);
        assert_eq!(cat("/proj/图标.icns"), Category::Other);
        assert_eq!(cat("/proj/photo.png"), Category::Other);
    }

    #[test]
    fn as_str_matches_q3_keys() {
        for c in [
            Category::Text,
            Category::Code,
            Category::Word,
            Category::Sheet,
            Category::Slides,
            Category::Pdf,
            Category::Email,
            Category::Archive,
            Category::Other,
        ] {
            assert!(!c.as_str().is_empty());
        }
        assert_eq!(Category::Text.as_str(), "text");
        assert_eq!(Category::Other.as_str(), "other");
    }
}
