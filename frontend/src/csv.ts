/** CSV generation for the failure / coverage reports (票 #98).
 *
 * Kept DOM-free on purpose: the panel is the only caller that turns rows into
 * text, and the row count / quoting rules are worth testing without a browser
 * (`frontend/test/csv.test.ts` runs them on plain node).
 */

/** RFC 4180 quoting: a field needs quotes when it carries a comma, a quote or
 * a newline — and the embedded quotes double. Leading/trailing spaces are kept
 * verbatim because Excel would trim them otherwise. */
export function csvField(value: string): string {
  if (!/[",\r\n]/.test(value)) return value;
  return `"${value.replace(/"/g, '""')}"`;
}

/** A whole CSV document: CRLF rows, no trailing newline, no BOM (the caller
 * prepends it — see {@link csvDocument}). */
export function csvText(headers: string[], rows: string[][]): string {
  const lines = [headers, ...rows].map((row) => row.map(csvField).join(","));
  return lines.join("\r\n");
}

/** UTF-8 with the BOM Excel needs to read CJK as CJK instead of mojibake — a
 * coverage report is mostly Chinese file names, so the BOM is not optional.
 * This is the exact string the export IPC writes to disk (票 #272). */
export function csvDocument(headers: string[], rows: string[][]): string {
  return `\uFEFF${csvText(headers, rows)}`;
}

/** Default name for a per-group export: English machine keys stay stable across
 * UI languages, and the local timestamp keeps repeated exports apart (票 #272). */
export function unindexedExportFileName(group: string, at: Date): string {
  const pad = (n: number): string => String(n).padStart(2, "0");
  const stamp =
    `${at.getFullYear()}${pad(at.getMonth() + 1)}${pad(at.getDate())}-` +
    `${pad(at.getHours())}${pad(at.getMinutes())}${pad(at.getSeconds())}`;
  const key = group.replace(/[^A-Za-z0-9_-]/g, "_");
  return `rstxt-unindexed-${key}-${stamp}.csv`;
}

/** The save dialog lets the user type a bare name; Windows appends the filter
 * extension, other platforms may not. Append `.csv` only when there is no
 * extension at all — an explicit different extension is left for the backend
 * guard to reject with a real error. */
export function ensureCsvExtension(path: string): string {
  const base = path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1);
  if (base === "" || base.includes(".")) return path;
  return `${path}.csv`;
}
