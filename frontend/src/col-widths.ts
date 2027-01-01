/** 搜索结果表头列宽模型：纯函数 + localStorage 持久化。
 *  列宽为固定像素值，模板直接输出 px 轨道，表头与行共享同一横向滚动容器。 */

export type ColKey = "name" | "dir" | "type" | "mtime" | "size";
export const COL_KEYS: readonly ColKey[] = ["name", "dir", "type", "mtime", "size"];
export type ColWidths = Record<ColKey, number>;

export const COL_MIN: Record<ColKey, number> = {
  name: 110,
  dir: 90,
  type: 56,
  mtime: 124,
  size: 76,
};
export const COL_DEFAULT: Record<ColKey, number> = {
  name: 240,
  dir: 260,
  type: 64,
  mtime: 140,
  size: 90,
};
export const COL_MAX = 1200;
export const COL_STORAGE_KEY = "rstxt-col-widths";
/** 与 styles.css #table-head/.row 的 gap: 6px、padding: 0 var(--sp-3)=12px 对齐。 */
export const COL_GAP = 6;
export const COL_PAD_X = 12;

export function clampColWidth(key: ColKey, width: number): number {
  if (!Number.isFinite(width)) return COL_DEFAULT[key];
  return Math.min(COL_MAX, Math.max(COL_MIN[key], Math.round(width)));
}

/** 合并存储值：未知键、非数字、越界值逐列回落默认或夹紧。 */
export function normalizeColWidths(raw: unknown): ColWidths {
  const src = raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const out = {} as ColWidths;
  for (const key of COL_KEYS) {
    const v = src[key];
    out[key] = typeof v === "number" && Number.isFinite(v) ? clampColWidth(key, v) : COL_DEFAULT[key];
  }
  return out;
}

export function loadColWidths(): ColWidths {
  try {
    const stored = localStorage.getItem(COL_STORAGE_KEY);
    if (stored) return normalizeColWidths(JSON.parse(stored));
  } catch { /* no localStorage / malformed JSON */ }
  return { ...COL_DEFAULT };
}

export function saveColWidths(widths: ColWidths): void {
  try {
    localStorage.setItem(COL_STORAGE_KEY, JSON.stringify(widths));
  } catch { /* no localStorage */ }
}

export function colTemplate(widths: ColWidths): string {
  return COL_KEYS.map((key) => `${clampColWidth(key, widths[key])}px`).join(" ");
}

/** 共享横滚容器的最小内容宽度：列宽总和 + 列间隙 + 左右内边距。 */
export function colGridMin(widths: ColWidths): number {
  const sum = COL_KEYS.reduce((acc, key) => acc + clampColWidth(key, widths[key]), 0);
  return sum + COL_GAP * (COL_KEYS.length - 1) + COL_PAD_X * 2;
}
