# Refactor Windows verification helper.
# Runs in the canonical Windows-native checkout by default; -RepoRoot can override it.
# ASCII-only on purpose: Windows PowerShell 5.1 reads UTF-8 without BOM as ANSI.
param(
  [string]$RepoRoot = "D:\dev\rsTxtSearcher",
  [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path -LiteralPath $RepoRoot)) {
  throw "RepoRoot not found: $RepoRoot"
}
Set-Location -LiteralPath $RepoRoot
Write-Host "repo root: $RepoRoot"

function Run-Step {
  param([string]$Name, [string]$Exe, [string[]]$CmdArgs)
  Write-Host ""
  Write-Host "=== $Name ==="
  & $Exe @CmdArgs
  if ($LASTEXITCODE -ne 0) {
    throw "$Name failed with exit code $LASTEXITCODE"
  }
}

Write-Host ""
Write-Host "=== branch ==="
$branch = (& git rev-parse --abbrev-ref HEAD).Trim()
if ($LASTEXITCODE -ne 0) {
  throw "git rev-parse failed with exit code $LASTEXITCODE"
}
Write-Host $branch
if ($branch -ne "refactor/simplify-2026-12-19") {
  Write-Warning "Expected branch refactor/simplify-2026-12-19, got $branch. Check out the refactor branch before validating."
}
Run-Step "status" "git" @("status", "--short")
Run-Step "backend tests (offline)" "cargo" @("test", "--offline", "--workspace")
Run-Step "backend clippy (deny warnings)" "cargo" @("clippy", "--offline", "--workspace", "--all-targets", "--", "-D", "warnings")

if (-not $SkipBuild) {
  if (-not (Test-Path -LiteralPath (Join-Path $RepoRoot "node_modules\vue\package.json"))) {
    Run-Step "frontend dependencies (npm install)" "npm" @("install", "--no-audit", "--no-fund")
  }
  Run-Step "frontend build + tests" "npm" @("run", "build")
  Run-Step "frontend pure tests" "npm" @("run", "test:csv")
}

Write-Host ""
Write-Host "=== Manual Windows checklist (launch the app on Windows) ==="
Write-Host "1. Start the app with npm run tauri dev (or your normal Windows launcher)."
Write-Host "2. Main search screen (Vue 3): type a query, press Enter, verify result rows, sorting, filters, help popover and query explanation."
Write-Host "3. Preview pane (legacy controller): click a result, verify text/table preview, highlight marks, F3 navigation, in-preview find and wrap toggle."
Write-Host "4. Settings drawer: open, change theme/language, save; verify the main screen texts and preview labels update without restarting."
Write-Host "5. Unindexed/failures drawer: open from the status badge, verify groups and drilldown."
Write-Host "6. Windows-only integrations still work: tray icon + close-to-tray, global hotkey registration, Explorer context-menu toggle, autostart toggle."
Write-Host "7. Protocol/deep link (optional): open an rstxt:// link and verify it fills the query/filters."
Write-Host ""
Write-Host "Automated checks finished."
