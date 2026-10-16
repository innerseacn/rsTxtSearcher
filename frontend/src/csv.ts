/** CSV generation for the failure / coverage reports (票 #98).
 *
 * Kept DOM-free on purpose: the panel is the only caller that turns rows into
 * bytes, and the row count / quoting rules are worth testing without a
 * browser (`frontend/test/csv.test.ts` runs them on plain node).
 */

/** RFC 4180 quoting: a field needs quotes when it carries a comma, a quote or
 * a newline — and the embedded quotes double. Leading/trailing spaces are kept
 * verbatim because Excel would trim them otherwise. */
export function csvField(value: string): string {
  if (!/[",\r\n]/.test(value)) return value;
  return `"${value.replace(/"/g, '""')}"`;
}

/** A whole CSV document: CRLF rows, no trailing newline, no BOM (the caller
 * prepends it — see {@link csvBlob}). */
export function csvText(headers: string[], rows: string[][]): string {
  const lines = [headers, ...rows].map((row) => row.map(csvField).join(","));
  return lines.join("\r\n");
}

/** UTF-8 with the BOM Excel needs to read CJK as CJK instead of mojibake — a
 * coverage report is mostly Chinese file names, so the BOM is not optional. */
export function csvBlob(headers: string[], rows: string[][]): Blob {
  return new Blob(["\uFEFF", csvText(headers, rows)], {
    type: "text/csv;charset=utf-8",
  });
}

/** Hand a CSV to the browser as a download. The object URL is revoked on the
 * next macrotask — revoking it synchronously can cancel the download in
 * WebKit. */
export function downloadCsv(filename: string, headers: string[], rows: string[][]): void {
  const url = URL.createObjectURL(csvBlob(headers, rows));
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.style.display = "none";
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}