//! Extension → UI filter-group mapping (#68 §6). Parallel to — not a
//! replacement for — [`crate::category`], which answers "can this be
//! extracted / how is it stored". This table answers a narrower question:
//! which of the four result-filter checkboxes does this extension belong to.
//!
//! Anything not listed lands in [`ExtGroup::Other`] (code, archives, media,
//! unknowns, extension-less files).

/// The four groups offered by the result filter's 类别 checkbox row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExtGroup {
    Document,
    Sheet,
    Image,
    Other,
}

impl ExtGroup {
    /// Stable display key — the value the frontend filter uses. Same wording
    /// as the index `category` values where the names coincide, but the two
    /// vocabularies are independent and must not be merged.
    pub fn as_str(&self) -> &'static str {
        match self {
            ExtGroup::Document => "document",
            ExtGroup::Sheet => "sheet",
            ExtGroup::Image => "image",
            ExtGroup::Other => "other",
        }
    }
}

/// The extension inventory per group, in display order. Lowercase, no leading
/// dot — [`ext_group_for_ext`] normalises its input to match.
pub const EXT_GROUPS: [(ExtGroup, &[&str]); 4] = [
    (
        ExtGroup::Document,
        &[
            "txt", "text", "md", "markdown", "mdx", "rst", "adoc", "org", "tex", "nfo", "log",
            "doc", "docx", "odt", "rtf", "wps", "wpd", "pages", "abw", "xmind", "pdf", "epub",
            "mobi", "azw3",
        ],
    ),
    (
        ExtGroup::Sheet,
        &[
            "xls", "xlsx", "xlsm", "xlsb", "xlt", "xltx", "ods", "fods", "csv", "tsv", "tab",
            "numbers", "et",
        ],
    ),
    (
        ExtGroup::Image,
        &[
            "png", "jpg", "jpeg", "jpe", "jfif", "gif", "bmp", "webp", "svg", "tif", "tiff",
            "ico", "icns", "heic", "heif", "avif", "apng", "psd",
        ],
    ),
    (
        ExtGroup::Other,
        &[
            "rs", "py", "js", "ts", "tsx", "jsx", "go", "c", "h", "cpp", "hpp", "java", "rb",
            "php", "sh", "sql", "html", "htm", "css", "scss", "json", "yaml", "yml", "toml",
            "xml", "ini", "vue", "swift", "kt", "zip", "7z", "tar", "gz", "bz2", "xz", "rar",
            "eml", "msg", "ppt", "pptx", "odp", "key", "mp3", "wav", "flac", "mp4", "mkv",
            "mov", "avi", "ttf", "otf", "woff", "woff2", "exe", "dll", "dmg", "iso", "bin",
        ],
    ),
];

/// Map an extension to its filter group. Case-insensitive and tolerant of a
/// leading dot (`.PDF` and `pdf` both work), so callers can pass
/// `Path::extension()` output or a bare ext without normalising first.
/// Unknown and empty extensions → [`ExtGroup::Other`].
pub fn ext_group_for_ext(ext: &str) -> ExtGroup {
    let norm = ext.trim_start_matches('.').to_ascii_lowercase();
    for (group, exts) in EXT_GROUPS {
        if exts.contains(&norm.as_str()) {
            return group;
        }
    }
    ExtGroup::Other
}

/// Extension-less files the index does carry (`category.rs` admits these as
/// text/code), pinned here so their group is a **decision** rather than an
/// accident of the empty extension. All of them are build/config/doc-scaffolding
/// files — none is a document, a sheet or an image, so they land in
/// [`ExtGroup::Other`] alongside code and archives.
///
/// The names are listed, not globbed, so that a new `category.rs` special name
/// cannot silently join this bucket without a review here.
pub const EXTENSIONLESS_NAMES: &[&str] = &[
    "makefile", "gnumakefile", "dockerfile", "containerfile", "rakefile", "gemfile", "vagrantfile",
    "justfile", "brewfile", "license", "licence", "copying", "readme", "cname",
    "changelog", "authors", "contributors", "notice", ".gitignore", ".gitattributes", ".env",
    ".editorconfig", ".npmrc",
];

/// Group a **file path** for the result filter. Extension first; extension-less
/// files (the [`EXTENSIONLESS_NAMES`] inventory plus anything unknown) fall into
/// [`ExtGroup::Other`]. This is the entry point the IPC layer uses — `Hit.ext`
/// alone is an empty string for `Makefile`, which is indistinguishable from a
/// binary with no extension.
pub fn ext_group_for_path(path: &std::path::Path) -> ExtGroup {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => ext_group_for_ext(ext),
        // Extension-less: every entry in the inventory is code/scaffolding, and
        // an unknown extension-less file is a binary or a bare data file. Both
        // are "not a document, sheet or image" — i.e. Other.
        _ => ExtGroup::Other,
    }
}

/// Every listed extension, flattened — for tests and for UI affordances that
/// need the union (e.g. "does the result set contain anything filterable").
pub fn all_listed_exts() -> impl Iterator<Item = &'static str> {
    EXT_GROUPS
        .iter()
        .flat_map(|(_, exts)| exts.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::Path;

    fn group(ext: &str) -> ExtGroup {
        ext_group_for_ext(ext)
    }

    #[test]
    fn every_listed_extension_lands_in_its_own_group() {
        for (g, exts) in EXT_GROUPS {
            for ext in exts {
                assert_eq!(group(ext), g, "{ext} should be {g:?}");
            }
        }
    }

    #[test]
    fn inventory_has_no_duplicates_across_groups() {
        let mut seen = HashSet::new();
        for (_, exts) in EXT_GROUPS {
            for ext in exts {
                assert!(!ext.is_empty());
                assert_eq!(*ext, ext.to_ascii_lowercase(), "{ext} must be lowercase");
                assert!(!ext.starts_with('.'), "{ext} must have no leading dot");
                assert!(seen.insert(*ext), "{ext} listed twice");
            }
        }
        assert_eq!(seen.len(), all_listed_exts().count());
    }

    #[test]
    fn document_extensions_match_the_ticket_draft() {
        for ext in [
            "txt", "md", "doc", "docx", "odt", "rtf", "wps", "xmind", "pdf", "epub", "log",
        ] {
            assert_eq!(group(ext), ExtGroup::Document, "{ext}");
        }
    }

    #[test]
    fn sheet_extensions_match_the_ticket_draft() {
        // `et` is WPS Spreadsheets' alias for the xls container (#128).
        for ext in ["xls", "xlsx", "ods", "csv", "tsv", "numbers", "et"] {
            assert_eq!(group(ext), ExtGroup::Sheet, "{ext}");
        }
        assert_eq!(group("ET"), ExtGroup::Sheet);
    }

    #[test]
    fn image_extensions_match_the_ticket_draft() {
        for ext in [
            "png", "jpg", "jpeg", "gif", "bmp", "webp", "svg", "tiff", "heic", "avif",
        ] {
            assert_eq!(group(ext), ExtGroup::Image, "{ext}");
        }
    }

    #[test]
    fn unlisted_extensions_land_in_other() {
        for ext in ["rs", "py", "js", "zip", "rar", "xyzzy", "qqq", "wasm", ""] {
            assert_eq!(group(ext), ExtGroup::Other, "{ext}");
        }
    }

    #[test]
    fn lookup_is_case_insensitive_and_dot_tolerant() {
        assert_eq!(group("PDF"), ExtGroup::Document);
        assert_eq!(group("PdF"), ExtGroup::Document);
        assert_eq!(group(".pdf"), ExtGroup::Document);
        assert_eq!(group(".PDF"), ExtGroup::Document);
        assert_eq!(group("XLSX"), ExtGroup::Sheet);
        assert_eq!(group(".Xlsx"), ExtGroup::Sheet);
        assert_eq!(group("JPEG"), ExtGroup::Image);
        assert_eq!(group(".JPG"), ExtGroup::Image);
        assert_eq!(group("ZIP"), ExtGroup::Other);
        assert_eq!(group(".ZiP"), ExtGroup::Other);
        assert_eq!(group("..PDF"), ExtGroup::Document);
    }

    #[test]
    fn extensionless_or_missing_input_is_other() {
        for arg in ["", ".", "Makefile", "LICENSE", "Dockerfile", "README", "somebinary"] {
            assert_eq!(group(arg), ExtGroup::Other, "{arg}");
        }
    }

    #[test]
    fn extensionless_paths_are_other() {
        for name in EXTENSIONLESS_NAMES {
            assert_eq!(
                ext_group_for_path(Path::new(name)),
                ExtGroup::Other,
                "{name}"
            );
        }
        assert_eq!(
            ext_group_for_path(Path::new("/proj/Makefile")),
            ExtGroup::Other
        );
        assert_eq!(
            ext_group_for_path(Path::new("/proj/somebinary")),
            ExtGroup::Other
        );
        assert_eq!(ext_group_for_path(Path::new("")), ExtGroup::Other);
        // a dot-file with no extension is Other too, whatever its name
        assert_eq!(
            ext_group_for_path(Path::new("/proj/.env")),
            ExtGroup::Other
        );
    }

    #[test]
    fn path_lookup_matches_extension_lookup() {
        for (g, exts) in EXT_GROUPS {
            for ext in exts {
                assert_eq!(ext_group_for_path(Path::new(&format!("/a/b.{ext}"))), g, "{ext}");
            }
        }
        // case-insensitive, dot-tolerant — same contract as ext_group_for_ext
        assert_eq!(ext_group_for_path(Path::new("/a/B.PDF")), ExtGroup::Document);
        assert_eq!(ext_group_for_path(Path::new("/a/B.XlSx")), ExtGroup::Sheet);
        // a name containing a dot but no real extension stays Other
        assert_eq!(
            ext_group_for_path(Path::new("/a/.gitignore")),
            ExtGroup::Other
        );
    }

    #[test]
    fn as_str_keys_are_stable() {
        assert_eq!(ExtGroup::Document.as_str(), "document");
        assert_eq!(ExtGroup::Sheet.as_str(), "sheet");
        assert_eq!(ExtGroup::Image.as_str(), "image");
        assert_eq!(ExtGroup::Other.as_str(), "other");
    }
}