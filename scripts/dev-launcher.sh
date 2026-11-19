#!/usr/bin/env bash
# rsTxtSearcher dev 启动器（macOS / Linux）
# 用独立的临时数据目录启动 Tauri dev 窗口，避免污染真实 ~/.rstxt/。
# 用法见 --help。
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"

TMP_BASE="${TMPDIR:-/tmp}"
TMP_BASE="${TMP_BASE%/}"
DEFAULT_HOME="$TMP_BASE/rstxt-dev"

DEV_HOME="${RSTXT_DEV_HOME:-$DEFAULT_HOME}"
FRESH=0
DRY_RUN=0
APP_ARGS=()
APP_ARG_COUNT=0

usage() {
  cat <<'EOF'
rsTxtSearcher dev 启动器（macOS / Linux）

用法:
  scripts/dev-launcher.sh [脚本选项] [应用参数...]

脚本选项:
  --home <dir>   数据目录（默认 ${TMPDIR:-/tmp}/rstxt-dev，或环境变量 RSTXT_DEV_HOME）
  --fresh        启动前清空数据目录（重新建索引）
  --dry-run      只打印将要执行的命令，不真正启动
  -h, --help     显示帮助

其余参数原样转发给应用，例如 --search 报告 --ext md --path fixtures。

示例:
  scripts/dev-launcher.sh
  scripts/dev-launcher.sh --fresh --search 报告 --ext md --path fixtures
EOF
}

add_app_arg() {
  APP_ARGS+=("$1")
  APP_ARG_COUNT=$((APP_ARG_COUNT + 1))
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --home)
      [[ $# -ge 2 ]] || { echo "错误: --home 需要一个目录参数" >&2; exit 1; }
      DEV_HOME="$2"; shift 2 ;;
    --fresh|--clean) FRESH=1; shift ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    --)
      shift
      while [[ $# -gt 0 ]]; do add_app_arg "$1"; shift; done
      ;;
    *) add_app_arg "$1"; shift ;;
  esac
done

# 防止 --fresh 误删危险路径
case "$DEV_HOME" in
  ""|"/"|"$HOME"|"$PROJECT_ROOT")
    echo "错误: 拒绝使用危险数据目录 '$DEV_HOME'" >&2; exit 1 ;;
esac

print_command() {
  printf '[dry-run] npm run tauri dev'
  if [[ "$APP_ARG_COUNT" -gt 0 ]]; then
    printf ' --'
    local arg
    for arg in "${APP_ARGS[@]}"; do printf ' %s' "$arg"; done
  fi
  printf '\n'
}

if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "[dry-run] 项目根目录: $PROJECT_ROOT"
  echo "[dry-run] 数据目录:   $DEV_HOME"
  if [[ "$FRESH" -eq 1 ]]; then
    echo "[dry-run] 清空数据目录: $DEV_HOME"
  fi
  echo "[dry-run] export RSTXT_HOME=$DEV_HOME"
  print_command
  exit 0
fi

if [[ "$FRESH" -eq 1 ]]; then
  echo "清空数据目录: $DEV_HOME"
  rm -rf -- "$DEV_HOME"
fi
mkdir -p -- "$DEV_HOME"

if [[ ! -d "$PROJECT_ROOT/node_modules" ]]; then
  echo "node_modules 缺失，执行 npm ci --offline ..."
  (cd "$PROJECT_ROOT" && npm ci --offline)
fi

cd "$PROJECT_ROOT"
export RSTXT_HOME="$DEV_HOME"
echo "RSTXT_HOME=$DEV_HOME"
echo "启动 npm run tauri dev"
if [[ "$APP_ARG_COUNT" -gt 0 ]]; then
  exec npm run tauri dev -- "${APP_ARGS[@]}"
fi
exec npm run tauri dev
