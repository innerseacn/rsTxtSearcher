/** Pure path splitting for the preview header (#334 定案 A / #342).
 *
 *  Windows paths use both "/" and "\"; the old currentPath.split("/").pop()
 *  treated a whole Windows path as the file name. Drive roots (C:\), UNC roots
 *  (\\server\share\) and POSIX roots (/) are kept intact so the directory line
 *  never loses its separator or produces an empty trailing component.
 *  DOM-free so the rules can be pinned in plain node tests.
 */

export interface PreviewPathParts {
  /** Last path component (file name). */
  name: string;
  /** Parent directory without the file name; root paths keep their root form. */
  dir: string;
}

export function splitPreviewPath(full: string): PreviewPathParts {
  const i = Math.max(full.lastIndexOf("/"), full.lastIndexOf("\\"));
  if (i < 0) return { name: full, dir: "" };
  const sep = full[i];
  const name = full.slice(i + 1);
  let dir = full.slice(0, i);
  if (dir === "") dir = sep; // "/a.txt" -> "/", "\\a.txt" -> "\"
  else if (/^[A-Za-z]:$/.test(dir)) dir = dir + sep; // "C:\a.txt" -> "C:\"
  return { name, dir };
}

export interface PreviewDirParts {
  /** Shrinkable root + intermediate directories + separator (middle ellipsis). */
  prefix: string;
  /** Final directory component, kept visible. */
  tail: string;
}

/** Split a parent directory into a prefix and a last-directory tail for middle
 *  ellipsis: "C:\资料\2026" -> { prefix: "C:\资料\", tail: "2026" }.
 *  A bare root has the whole root in prefix and an empty tail. */
export function splitPreviewDir(dir: string): PreviewDirParts {
  if (!dir) return { prefix: "", tail: "" };
  let root = "";
  let rest = "";
  const unc = dir.match(/^(\\\\[^\\/]+\\[^\\/]+)([\\/]?)(.*)$/);
  if (unc) {
    root = unc[1] + (unc[2] || "");
    rest = unc[3] || "";
  } else {
    const drive = dir.match(/^([A-Za-z]:[\\/]?)(.*)$/);
    if (drive) {
      root = drive[1].length === 2 ? drive[1] + "\\" : drive[1];
      rest = drive[2] || "";
    } else if (dir.startsWith("/")) {
      root = "/";
      rest = dir.slice(1);
    } else {
      root = "";
      rest = dir;
    }
  }
  const last = Math.max(rest.lastIndexOf("/"), rest.lastIndexOf("\\"));
  if (last < 0) return { prefix: root, tail: rest };
  return { prefix: root + rest.slice(0, last + 1), tail: rest.slice(last + 1) };
}
