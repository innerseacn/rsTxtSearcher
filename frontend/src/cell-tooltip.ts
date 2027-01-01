/** 结果表单元格悬停提示的纯逻辑（#hover-tooltip）。
 *
 *  浏览器原生 title 的延迟由系统控制、无法调短，因此结果表改用自定义
 *  tooltip：延迟与定位规则集中在这里，DOM 接线在 table.ts。
 *  纯函数无 DOM 依赖，可在 node --test 里直接钉住。
 */
import { splitPreviewPath } from "./preview-path.ts";

/** 悬停后显示提示的延迟（毫秒）：明显短于系统原生 title（约 0.5–1s）。 */
export const RESULT_CELL_TOOLTIP_DELAY_MS = 200;

/** 结果表「目录」列展示的父目录路径：只保留目录，不含文件名；
 *  Windows/POSIX 分隔符、盘符根、UNC 与 POSIX 根沿用 preview-path 规则，
 *  没有父目录时返回空串。 */
export function resultDirText(path: string): string {
  return splitPreviewPath(path).dir;
}

export type ResultCellKind = "name" | "dir";

/** 结果表单元格的悬停提示文本按列区分：名称列只给文件名，目录列只给目录。 */
export function resultCellTooltip(hit: { name: string; path: string }, kind: ResultCellKind): string {
  return kind === "name" ? hit.name : resultDirText(hit.path);
}

export interface TooltipPosition {
  left: number;
  top: number;
}

/** 自定义 tooltip 的视口内定位：默认贴在指针右下方，越过右/下边界时
 *  翻到左侧/上方，最后钳制在 pad 安全边距内。 */
export function placeTooltip(
  x: number,
  y: number,
  tipW: number,
  tipH: number,
  viewW: number,
  viewH: number,
  pad = 8,
  dx = 12,
  dy = 16,
): TooltipPosition {
  let left = x + dx;
  if (left + tipW > viewW - pad) left = x - dx - tipW;
  let top = y + dy;
  if (top + tipH > viewH - pad) top = y - dy - tipH;
  const maxLeft = Math.max(pad, viewW - pad - tipW);
  const maxTop = Math.max(pad, viewH - pad - tipH);
  return {
    left: Math.max(pad, Math.min(left, maxLeft)),
    top: Math.max(pad, Math.min(top, maxTop)),
  };
}
