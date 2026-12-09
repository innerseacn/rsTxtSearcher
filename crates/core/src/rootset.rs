//! Root identity primitives — one component-wise fold, every caller derives
//! from it (decision #225 A, exec #230).
//!
//! This is deliberately *not* a library router: the "which library owns this
//! path" decision lives in [`crate::library_set::owner`] (#251 / #257), which
//! consumes this module's [`under`] and [`spellings`]. What lives here is the
//! small, shared answer to "do these two paths name the same directory", "is
//! this path at or below that root", and "are these roots pairwise disjoint".
//! The three adapters (service config / scanner+service / app IPC) used to
//! carry three slightly different answers; they now all call this module.
//!
//! ADR-0006 决策 6 is preserved: the configured spelling is the key (display /
//! registry / index), the comparison is a case-insensitive *component* prefix
//! on Windows, and there are no file IDs. Folded spelling is only ever used to
//! compare — never to rewrite the caller's path — except in [`configured_path`],
//! which rewrites a reported path onto the configured root spelling.

use std::path::{Path, PathBuf};

/// Strip a Windows verbatim (`\\?\`) prefix from a path *spelling* so the
/// ordinary and canonicalized forms share one identity (#275). `canonicalize`
/// on Windows returns `\\?\C:\...` / `\\?\UNC\srv\share\...`; without this the
/// first `Component::Prefix` is `VerbatimDisk` / `VerbatimUNC` and never
/// compares equal to the ordinary `Disk` / `UNC` prefix of a watcher event.
///
/// Pure string transformation — no I/O and no Windows-only API — so it is
/// unit-testable on every host. `None` means "no verbatim prefix; leave the
/// spelling untouched". `\\.\` (device namespace) is deliberately not touched.
#[cfg(any(windows, test))]
fn strip_verbatim_str(spelling: &str) -> Option<String> {
    let rest = spelling.strip_prefix(r"\\?\")?;
    Some(match rest.strip_prefix("UNC\\") {
        // \\?\UNC\srv\share\... -> \\srv\share\...
        Some(unc) => format!(r"\\{unc}"),
        // \\?\C:\... -> C:\...
        None => rest.to_string(),
    })
}

/// Fold one `Component` for identity comparison on Windows: the lowercasing
/// this module always used, plus verbatim-prefix stripping so a canonicalized
/// spelling matches an ordinary event spelling (#275). Only a `Prefix` can
/// carry `\\?\`; `Normal` components never contain a separator byte.
#[cfg(windows)]
fn fold_windows_component(component: &std::path::Component<'_>) -> String {
    let raw = component.as_os_str().to_string_lossy();
    match component {
        std::path::Component::Prefix(_) => {
            strip_verbatim_str(&raw).unwrap_or_else(|| raw.into_owned())
        }
        _ => raw.into_owned(),
    }
    .to_lowercase()
}

/// Windows components with the share-root spelling normalized: an ordinary UNC
/// root (`\\srv\share`) carries a `RootDir` that its verbatim twin
/// (`\\?\UNC\srv\share`) does not. A `RootDir` directly after a UNC-family
/// prefix therefore carries no identity — dropping it lets the two spellings
/// compare equal (#289).
#[cfg(windows)]
fn normalized_components(path: &Path) -> Vec<std::path::Component<'_>> {
    let mut components: Vec<_> = path.components().collect();
    if components.len() >= 2
        && fold_windows_component(&components[0]).starts_with(r"\\")
        && matches!(components[1], std::path::Component::RootDir)
    {
        components.remove(1);
    }
    components
}

/// `path` relative to `root`, folded component by component.
///
/// Windows filesystem paths are case-insensitive while `Path::strip_prefix`
/// compares bytes, so each component is lowercased before comparison (ADR-0006
/// 决策 6). `Path::components()` also normalises trailing separators and `.`
/// components away, so `D:\X`, `D:\X\` and `D:\X\.` share one identity. A
/// verbatim prefix from `canonicalize` (`\\?\C:\`, `\\?\UNC\srv\share`) is
/// stripped before comparison so it matches the ordinary spelling of a watcher
/// event (#275). The remainder keeps the *reported* spelling; only the prefix
/// comparison is folded. Other platforms compare bytes as before.
///
/// This is the low-level primitive the public identity functions derive from.
/// It is public because the scanner's hidden / in-place-index component rules
/// need the remainder path, not just the boolean answer.
pub fn relative(path: &Path, root: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let path_components = normalized_components(path);
        let base_components = normalized_components(root);
        if path_components.len() < base_components.len() {
            return None;
        }
        for (path_component, base_component) in path_components.iter().zip(&base_components) {
            let path_part = fold_windows_component(path_component);
            let base_part = fold_windows_component(base_component);
            if path_part != base_part {
                return None;
            }
        }
        let mut rest = PathBuf::new();
        for component in &path_components[base_components.len()..] {
            rest.push(component.as_os_str());
        }
        Some(rest)
    }
    #[cfg(not(windows))]
    {
        path.strip_prefix(root).ok().map(Path::to_path_buf)
    }
}

/// Whether two roots name the same directory (case-folded per component on
/// Windows, byte-exact elsewhere). Replaces the old whole-string ASCII fold in
/// the config adapter and the scanner-local copy: the two disagreed on trailing
/// separators and drive-letter case, and only this one survives.
pub fn same(a: &Path, b: &Path) -> bool {
    relative(a, b).is_some() && relative(b, a).is_some()
}

/// Whether `path` sits at or below `root`, component-wise.
///
/// Only the spelling passed in is considered — no `canonicalize` I/O, so the
/// preview / snippet path is not slowed by per-request filesystem probes. Call
/// sites that need junction / symlink aliases combine this with [`spellings`].
pub fn under(path: &Path, root: &Path) -> bool {
    relative(path, root).is_some()
}

/// Every accepted spelling of `root`: the configured path plus its canonical
/// form, when it differs and exists. Matches what the scanner keys under, so a
/// symlink-resolved event still lands in the library that owns the root.
pub fn spellings(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    if let Some(resolved) = std::fs::canonicalize(root)
        .ok()
        .filter(|c| c.as_path() != root)
    {
        out.push(resolved);
    }
    out
}

/// `path` rewritten onto the configured spelling of `root`, or `None` when
/// `path` is under neither the configured nor the resolved spelling.
///
/// Used by the scanner to key a watcher event back to `config.toml`'s spelling
/// (ADR-0006 决策 6): the remainder keeps its reported spelling, only the root
/// prefix is replaced. Never calls `canonicalize` on a path that already sits
/// under the configured spelling.
pub fn configured_path(path: &Path, root: &Path) -> Option<PathBuf> {
    if let Some(rel) = relative(path, root) {
        return Some(root.join(rel));
    }
    let resolved = std::fs::canonicalize(root).ok()?;
    if resolved.as_path() == root {
        return None;
    }
    let rel = relative(path, &resolved)?;
    Some(root.join(rel))
}

/// Configuration-time disjointness check (#221): no root may be a *strict*
/// ancestor of another, in any accepted spelling.
///
/// `Ok(())` means all roots are disjoint. Otherwise the offending pairs are
/// returned as `(ancestor, descendant)` in the original configured spelling.
/// Equal spellings are never reported as an intersection. Illegal input is
/// rejected at the two config gates (`Config::save` / `Service::start_in`);
/// there is no runtime fallback slow path.
pub fn disjoint(roots: &[PathBuf]) -> Result<(), Vec<(PathBuf, PathBuf)>> {
    let expanded: Vec<Vec<PathBuf>> = roots.iter().map(|r| spellings(r)).collect();
    let mut overlapping: Vec<(PathBuf, PathBuf)> = Vec::new();
    for i in 0..roots.len() {
        for j in (i + 1)..roots.len() {
            let mut pair = None;
            'spellings: for sa in &expanded[i] {
                for sb in &expanded[j] {
                    let a_under_b = under(sa, sb);
                    let b_under_a = under(sb, sa);
                    // `under` is true for equality too; XOR keeps equal
                    // spellings legal while flagging a strict ancestor.
                    if a_under_b != b_under_a {
                        pair = Some(if a_under_b {
                            (roots[j].clone(), roots[i].clone())
                        } else {
                            (roots[i].clone(), roots[j].clone())
                        });
                        break 'spellings;
                    }
                }
            }
            if let Some(p) = pair {
                overlapping.push(p);
            }
        }
    }
    if overlapping.is_empty() {
        Ok(())
    } else {
        Err(overlapping)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #275: the pure normalization that makes verbatim and ordinary spellings
    /// share one identity. Runs on every host so the red/green evidence is not
    /// gated behind a Windows runner; the `cfg(windows)` tests below exercise
    /// it through the real `Path::components` fold.
    #[cfg(any(windows, test))]
    #[test]
    fn strip_verbatim_str_normalizes_windows_verbatim_prefixes() {
        assert_eq!(
            strip_verbatim_str(r"\\?\D:\Docs\a.txt").as_deref(),
            Some(r"D:\Docs\a.txt"),
            "verbatim disk -> ordinary disk spelling"
        );
        assert_eq!(
            strip_verbatim_str(r"\\?\UNC\srv\share\a.txt").as_deref(),
            Some(r"\\srv\share\a.txt"),
            "verbatim UNC -> ordinary UNC spelling"
        );
        assert_eq!(
            strip_verbatim_str(r"\\?\C:").as_deref(),
            Some("C:"),
            "a bare drive prefix is handled too"
        );
        // Ordinary spellings are reported as "nothing to strip" (None).
        assert_eq!(strip_verbatim_str(r"D:\Docs\a.txt"), None);
        assert_eq!(strip_verbatim_str(r"\\srv\share\a.txt"), None);
        assert_eq!(
            strip_verbatim_str(r"\\.\pipe\name"),
            None,
            "the device namespace is not a verbatim path"
        );
    }

    #[test]
    fn relative_returns_remainder_in_reported_spelling() {
        assert_eq!(
            relative(Path::new("/data/docs/a.txt"), Path::new("/data/docs")),
            Some(PathBuf::from("a.txt"))
        );
        assert_eq!(
            relative(Path::new("/data/docs/sub/a.txt"), Path::new("/data/docs")),
            Some(PathBuf::from("sub/a.txt"))
        );
        assert_eq!(
            relative(Path::new("/data/docs"), Path::new("/data/docs")),
            Some(PathBuf::new())
        );
        assert_eq!(
            relative(Path::new("/privates/a.txt"), Path::new("/private")),
            None
        );
    }

    #[test]
    fn trailing_separator_and_dot_component_share_one_identity() {
        // `Path::components()` normalises both away, on every platform.
        for (stem, dotted, slashed) in [
            ("/data", "/data/.", "/data/"),
            ("/data/sub", "/data/sub/.", "/data/sub/"),
        ] {
            assert!(same(Path::new(stem), Path::new(dotted)), "{stem} vs {dotted}");
            assert!(same(Path::new(stem), Path::new(slashed)), "{stem} vs {slashed}");
            assert!(under(&Path::new(dotted).join("a.txt"), Path::new(stem)));
        }
    }

    #[test]
    fn under_is_a_component_prefix_not_a_string_prefix() {
        let root = Path::new("/private");
        assert!(under(root, root), "equality counts as under");
        assert!(under(Path::new("/private/a.txt"), root));
        assert!(under(Path::new("/private/nested/a.txt"), root));
        assert!(!under(Path::new("/privates/a.txt"), root));
        assert!(!under(Path::new("/public/a.txt"), root));
    }

    #[test]
    fn same_is_reflexive_symmetric_and_rejects_siblings() {
        let a = Path::new("/data/docs");
        let b = Path::new("/data/other");
        assert!(same(a, a));
        assert!(same(a, Path::new("/data/docs/")));
        assert!(!same(a, b));
        assert_eq!(same(a, b), same(b, a));
    }

    #[test]
    fn disjoint_accepts_siblings_and_equal_roots() {
        let roots = vec![PathBuf::from("/data/a"), PathBuf::from("/data/b")];
        assert!(disjoint(&roots).is_ok(), "siblings are disjoint");

        let equal = vec![PathBuf::from("/data/docs"), PathBuf::from("/data/docs")];
        assert!(disjoint(&equal).is_ok(), "equal spellings are not an intersection");
    }

    #[test]
    fn disjoint_reports_strict_ancestor_first_regardless_of_order() {
        for roots in [
            vec![PathBuf::from("/data"), PathBuf::from("/data/sub")],
            vec![PathBuf::from("/data/sub"), PathBuf::from("/data")],
        ] {
            assert_eq!(
                disjoint(&roots),
                Err(vec![(
                    PathBuf::from("/data"),
                    PathBuf::from("/data/sub")
                )]),
                "ancestor must be named first: {roots:?}"
            );
        }
    }

    #[test]
    fn disjoint_reports_every_offending_pair() {
        let roots = vec![
            PathBuf::from("/data"),
            PathBuf::from("/data/a"),
            PathBuf::from("/data/b"),
        ];
        let err = disjoint(&roots).unwrap_err();
        assert_eq!(
            err,
            vec![
                (PathBuf::from("/data"), PathBuf::from("/data/a")),
                (PathBuf::from("/data"), PathBuf::from("/data/b")),
            ]
        );
        assert!(disjoint(&[]).is_ok(), "empty root set is trivially disjoint");
    }

    #[cfg(unix)]
    #[test]
    fn spellings_and_disjoint_cover_symlink_alias() {
        let base = std::env::temp_dir().join(format!(
            "rstxt-rootset-symlink-{}-{}",
            std::process::id(),
            "alias"
        ));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real");
        let sub = real.join("sub");
        let link = base.join("link");
        std::fs::create_dir_all(&sub).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let all = spellings(&link);
        assert_eq!(all[0], link, "configured spelling is kept as the key");
        assert_eq!(all.len(), 2, "resolved spelling is included");
        assert_eq!(all[1], real);
        assert_eq!(
            configured_path(&real.join("sub").join("a.txt"), &link),
            Some(link.join("sub").join("a.txt")),
            "resolved-spelling paths key back onto the configured root"
        );
        assert_eq!(configured_path(Path::new("/elsewhere/a.txt"), &link), None);
        assert!(
            all.iter().any(|s| under(&real.join("sub").join("x.txt"), s)),
            "watcher routing checks every spelling"
        );

        // Two spellings of nested directories must still be caught.
        assert!(
            disjoint(&[link.clone(), sub.clone()]).is_err(),
            "a resolved alias cannot hide a nesting"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn spellings_without_a_resolvable_alias_is_just_the_configured_path() {
        let root = PathBuf::from("/definitely/not/a/real/dir/rstxt-rootset");
        assert_eq!(spellings(&root), vec![root.clone()]);
        assert_eq!(configured_path(&root.join("a.txt"), &root), Some(root.join("a.txt")));
    }

    #[cfg(windows)]
    #[test]
    fn windows_drive_letter_case_and_dot_component_fold() {
        assert!(same(Path::new(r"D:\Docs"), Path::new(r"d:\docs")));
        assert!(same(Path::new(r"D:\Docs"), Path::new(r"D:\Docs\")));
        assert!(same(Path::new(r"D:\Docs"), Path::new(r"d:\docs\.")));
        assert!(!same(Path::new(r"D:\Docs"), Path::new(r"D:\Other")));
        assert!(under(Path::new(r"d:\docs\a.txt"), Path::new(r"D:\Docs")));
        assert_eq!(
            relative(Path::new(r"d:\docs\sub\a.txt"), Path::new(r"D:\Docs")),
            Some(PathBuf::from(r"sub\a.txt"))
        );
        assert_eq!(
            configured_path(Path::new(r"d:\docs\a.txt"), Path::new(r"D:\Docs")),
            Some(PathBuf::from(r"D:\Docs\a.txt")),
            "key must keep the configured drive-letter case"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_junction_two_spellings_key_back_to_configured_root() {
        use std::os::windows::fs::symlink_dir;

        let base = std::env::temp_dir().join(format!(
            "rstxt-rootset-junction-{}-{}",
            std::process::id(),
            "route"
        ));
        let _ = std::fs::remove_dir_all(&base);
        let real = base.join("real");
        let link = base.join("link");
        std::fs::create_dir_all(&real).unwrap();
        if symlink_dir(&real, &link).is_err() {
            // 无 SeCreateSymbolicLink 权限时跳过；真机 junction 路由由手测清单覆盖。
            let _ = std::fs::remove_dir_all(&base);
            return;
        }

        let all = spellings(&link);
        assert_eq!(all[0], link, "configured (pre-resolution) spelling is the key");
        let resolved = all
            .iter()
            .find(|p| p.as_path() != link.as_path())
            .expect("junction must resolve to a second spelling");
        assert_eq!(
            configured_path(&resolved.join("sub").join("a.txt"), &link),
            Some(link.join("sub").join("a.txt")),
            "a hit path in the resolved spelling must key back to config spelling"
        );
        assert!(
            all.iter()
                .any(|s| under(&resolved.join("a.txt"), s)),
            "watcher / reader routing checks every spelling"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #275: `canonicalize` hands back a verbatim prefix, while watcher events
    /// carry an ordinary spelling. The two must now be the same identity, so a
    /// junction / alternate-spelled in-place root is not silently routed to
    /// the main library.
    #[cfg(windows)]
    #[test]
    fn windows_under_matches_ordinary_path_against_verbatim_spelling() {
        let ordinary = Path::new(r"D:\Docs");
        let verbatim = Path::new(r"\\?\D:\Docs");
        assert!(under(ordinary, verbatim), "ordinary path under a verbatim root");
        assert!(under(verbatim, ordinary), "verbatim path under an ordinary root");
        assert!(same(ordinary, verbatim), "both spellings name one directory");
        assert_eq!(
            relative(&ordinary.join(r"sub\a.txt"), verbatim),
            Some(PathBuf::from(r"sub\a.txt")),
            "the remainder keeps the reported (ordinary) spelling"
        );
        assert_eq!(
            configured_path(&ordinary.join(r"sub\a.txt"), verbatim),
            Some(verbatim.join(r"sub\a.txt")),
            "configured_path rewrites onto the configured (verbatim) root"
        );

        // UNC form: \\?\UNC\srv\share <-> \\srv\share.
        let unc_ordinary = Path::new(r"\\srv\share");
        let unc_verbatim = Path::new(r"\\?\UNC\srv\share");
        assert!(under(&unc_ordinary.join("a.txt"), unc_verbatim));
        assert!(under(&unc_verbatim.join("a.txt"), unc_ordinary));
        assert!(same(unc_ordinary, unc_verbatim));
        // #289: the ordinary spelling carries a RootDir the verbatim one lacks;
        // identical roots must still produce an empty remainder both ways.
        assert_eq!(relative(unc_ordinary, unc_verbatim), Some(PathBuf::new()));
        assert_eq!(relative(unc_verbatim, unc_ordinary), Some(PathBuf::new()));
    }

    #[cfg(windows)]
    #[test]
    fn windows_disjoint_folds_drive_case_and_rejects_nesting() {
        let equal = vec![PathBuf::from(r"D:\Docs"), PathBuf::from(r"d:\docs\")];
        assert!(disjoint(&equal).is_ok(), "case / trailing-slash equal roots are legal");

        let nested = vec![PathBuf::from(r"D:\Docs"), PathBuf::from(r"d:\docs\sub")];
        assert_eq!(
            disjoint(&nested),
            Err(vec![(
                PathBuf::from(r"D:\Docs"),
                PathBuf::from(r"d:\docs\sub")
            )])
        );
    }
}
