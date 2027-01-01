/** 搜索结果表头列宽模型：默认沿用改前自适应 fr 模板，仅被拖动列固定为 px。
 *  表头与行共享同一横向滚动容器，只在容器窄于最小内容宽度时横滚。 */

export type ColKey = "name" | "dir" | "type" | "mtime" | "size";
export const COL_KEYS: readonly ColKey[] = ["name", "dir", "type", "mtime", "size"];
/** 仅保存被拖动覆盖的列；缺省列按 COL_TRACKS 自适应。 */
export type ColOverrides = Partial<Record<ColKey, number>>;

export const COL_MIN: Record<ColKey, number> = {
  name: 110,
  dir: 90,
  type: 56,
  mtime: 124,
  size: 76,
};
/** 改前自适应默认轨道，与 styles.css 的回退模板一致。 */
export const COL_TRACKS: Record<ColKey, string> = {
  name: "minmax(110px, 2.2fr)",
  dir: "minmax(90px, 2.4fr)",
  type: "56px",
  mtime: "124px",
  size: "76px",
};
export const COL_DEFAULT_TEMPLATE = COL_KEYS.map((key) => COL_TRACKS[key]).join(" ");
/** clampColWidth 对非有限值的回落宽度，兼作旧版全列固定 px 持久化的「未拖动」哨兵。
 *  哨兵局限：type/mtime/size 的旧默认值 64/140/90 与当前默认轨道 56/124/76 不同，
 *  旧存储中这几列恰等于旧默认值时无法区分「从未拖动」与「拖到旧默认值」，
 *  normalizeColWidths 会误留固定 px 覆盖。后续若要精确迁移，应给持久化格式加版本号
 *  （如 { version: 2, widths }），仅对无版本号的旧记录做启发式回落；本次不改当前行为。 */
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

/** 合并存储值：仅保留有效且偏离默认值的覆盖列，宽容旧版全列固定 px 的格式（哨兵局限见 COL_DEFAULT）。 */
export function normalizeColWidths(raw: unknown): ColOverrides {
  const src = raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const out: ColOverrides = {};
  for (const key of COL_KEYS) {
    const v = src[key];
    if (typeof v !== "number" || !Number.isFinite(v)) continue;
    const w = clampColWidth(key, v);
    if (w !== COL_DEFAULT[key]) out[key] = w;
  }
  return out;
}

export function loadColWidths(): ColOverrides {
  try {
    const stored = localStorage.getItem(COL_STORAGE_KEY);
    if (stored) return normalizeColWidths(JSON.parse(stored));
  } catch { /* no localStorage / malformed JSON */ }
  return {};
}

export function saveColWidths(widths: ColOverrides): void {
  try {
    localStorage.setItem(COL_STORAGE_KEY, JSON.stringify(widths));
  } catch { /* no localStorage */ }
}

/** 默认输出改前自适应模板；仅被覆盖列输出固定 px。 */
export function colTemplate(overrides: ColOverrides = {}): string {
  return COL_KEYS.map((key) => {
    const w = overrides[key];
    return w === undefined ? COL_TRACKS[key] : `${clampColWidth(key, w)}px`;
  }).join(" ");
}

/** 最小内容宽度：自适应列取 COL_MIN，被拖列取实测 px，加列间隙与左右内边距。 */
export function colGridMin(overrides: ColOverrides = {}): number {
  const sum = COL_KEYS.reduce((acc, key) => {
    const w = overrides[key];
    return acc + (w === undefined ? COL_MIN[key] : clampColWidth(key, w));
  }, 0);
  return sum + COL_GAP * (COL_KEYS.length - 1) + COL_PAD_X * 2;
}
