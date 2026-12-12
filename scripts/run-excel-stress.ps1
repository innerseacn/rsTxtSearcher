# #271 / #300 / #303 / #309 — Windows native release Excel-limit stress harness
#
# Run this in PowerShell on the WINDOWS checkout after the #300 changes have
# landed in D:\dev\rsTxtSearcher. It generates REAL 50/100/200 MiB xlsx + xls
# workbooks (not sparse zero files), then runs the two ignored sheet stress
# tests against them in a release test binary with the file/char/time gates
# pre-cleared, so the measurement records raw cost instead of stopping at the
# first gate. Peak working set is polled from the test process itself.
#
# #309: this runner is a THIN ADAPTER. It only generates samples, runs rounds,
# collects shared measurement records as JSON, and calls the Rust verdict CLI.
# The record shape, the 50/100/200 MiB tier derivation and ALL verdict rules
# live in crates/parsers/src/excel_verdict.rs: no stdout field scraping, no
# hardcoded size table, no PowerShell-side verdict math.
#
#   <OutDir>\samples\         generated workbooks (NOT committed)
#   <OutDir>\input.json       JSON vectors handed to the verdict CLI
#   <OutDir>\results.tsv      one row per round (written by the CLI)
#   <OutDir>\summary.txt      aggregates + PROPOSED verdict (written by the CLI)
#   <OutDir>\logs\            per-round stdout/stderr
#
# You run it; the agent reads summary.txt. No data is faked here: if a step
# fails, the corresponding line stays empty and the verdict is 未出.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts\run-excel-stress.ps1

param(
  [string]$Repo   = "D:\dev\rsTxtSearcher",
  [string]$OutDir = "",
  [int]$Rounds    = 4,
  [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
if (-not $OutDir) { $OutDir = "D:\tmp\rstxt-excel-stress-" + (Get-Date -Format "yyyyMMdd-HHmmss") }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$samples = Join-Path $OutDir "samples"
$logDir  = Join-Path $OutDir "logs"
New-Item -ItemType Directory -Force -Path $samples, $logDir | Out-Null
$inputFile   = Join-Path $OutDir "input.json"
$resultsFile = Join-Path $OutDir "results.tsv"
$summaryFile = Join-Path $OutDir "summary.txt"

# Windows PowerShell 5.1 defaults Set/Add-Content to ANSI, which garbles the CJK
# verdict text. Write every result file explicitly as UTF-8 (no BOM); the Rust
# CLI does the same for summary.txt / results.tsv.
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
function Write-Utf8Text([string]$path, [string]$text) { [System.IO.File]::WriteAllText($path, $text, $utf8NoBom) }

function Say($msg) {
  $line = "[" + (Get-Date -Format "HH:mm:ss") + "] " + $msg
  Write-Host $line
  Add-Content -Path (Join-Path $OutDir "harness.log") -Value $line
}

Say "OutDir=$OutDir Repo=$Repo Rounds=$Rounds"
if (-not (Test-Path $Repo)) { throw "Repo not found: $Repo" }

# ---- 1. python (stdlib-only generator) ----
$py = $null
foreach ($cand in @("python3", "python")) {
  try {
    $ver = & $cand -c "import sys; print(sys.version_info[0])" 2>$null
    if ($LASTEXITCODE -eq 0 -and "$ver" -eq "3") { $py = $cand; break }
  } catch {}
}
if (-not $py) {
  try {
    $ver = & py -3 -c "import sys; print(sys.version_info[0])" 2>$null
    if ($LASTEXITCODE -eq 0 -and "$ver" -eq "3") { $py = "py -3" }
  } catch {}
}
if (-not $py) { throw "python3 not found; the generator is standard-library only" }
function Invoke-Py([string[]]$PyArgs) {
  if ($py -eq "py -3") { & py -3 @PyArgs } else { & $py @PyArgs }
}
Say "python=$py"

# ---- 2. generate real workbooks ----
$genScript = Join-Path $Repo "scripts\generate-excel-stress.py"
if (-not (Test-Path $genScript)) { throw "generator missing: $genScript" }
$genOut = Invoke-Py @($genScript, "--all", "--dir", $samples) 2>&1
if ($LASTEXITCODE -ne 0) { throw "generation failed: $genOut" }
$sampleRows = @()
foreach ($line in $genOut) {
  if (-not "$line".Trim().StartsWith("{")) { continue }
  $j = "$line" | ConvertFrom-Json
  $sampleRows += $j
  Say ("sample " + $j.kind + " -> " + $j.path + " bytes=" + $j.bytes)
}
if ($sampleRows.Count -ne 6) { throw "expected 6 samples (2 kinds x 3 sizes), got $($sampleRows.Count)" }

# ---- 3. release binaries: ignored stress tests + verdict CLI ----
Push-Location $Repo
try {
  if (-not $SkipBuild) {
    Say "cargo build/test --release (verdict CLI + test binary)"
    # PS 5.1 with ErrorActionPreference=Stop turns cargo's stderr progress into a
    # terminating NativeCommandError. Keep the global strict setting, but let the
    # compiler write progress while we capture only its JSON stdout.
    $savedEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
      & cargo build --offline -p rstxt-parsers --release --bin excel-verdict --message-format=json 2>$null |
        ForEach-Object { if ("$_".Trim().StartsWith("{")) { $_ | ConvertFrom-Json } } |
        Where-Object { $_.reason -eq "compiler-artifact" -and $_.target.name -eq "excel-verdict" -and $_.executable } |
        ForEach-Object { $script:verdictExe = $_.executable }
      if ($LASTEXITCODE -ne 0) { throw "verdict CLI build failed" }
      & cargo test --offline -p rstxt-parsers --release --lib --no-run --message-format=json 2>$null |
        ForEach-Object { if ("$_".Trim().StartsWith("{")) { $_ | ConvertFrom-Json } } |
        Where-Object { $_.reason -eq "compiler-artifact" -and $_.profile.test -and $_.executable } |
        ForEach-Object { $script:testExe = $_.executable }
    } finally { $ErrorActionPreference = $savedEap }
    if ($LASTEXITCODE -ne 0 -or -not $script:testExe -or -not (Test-Path $script:testExe)) {
      throw "release test binary build failed"
    }
  }
  if (-not $script:verdictExe) { $script:verdictExe = (Get-ChildItem (Join-Path $Repo "target\release\excel-verdict.exe") | Select-Object -First 1).FullName }
  if (-not $script:testExe) { $script:testExe = (Get-ChildItem (Join-Path $Repo "target\release\deps\rstxt_parsers-*.exe") | Select-Object -First 1).FullName }
  if (-not $script:verdictExe -or -not (Test-Path $script:verdictExe)) { throw "verdict CLI exe not found" }
  Say "testExe=$script:testExe"
  Say "verdictExe=$script:verdictExe"
} finally { Pop-Location }

# ---- 4. rounds: collect SHARED JSON measurement records ----
$records = @()
$roundNo = 0
foreach ($s in $sampleRows) {
  $testName = if ($s.kind -eq "xlsx") {
    "sheet::tests::stress_xlsx_completes_within_timeout"
  } else {
    "sheet::tests::stress_xls_completes_within_timeout"
  }
  # $round is the PER-GROUP counter (1 = this group's cold start). $roundNo is
  # only a unique sequence number for log file names.
  for ($round = 1; $round -le $Rounds; $round++) {
    $roundNo++
    Remove-Item Env:\RSTXT_STRESS_XLSX -ErrorAction SilentlyContinue
    Remove-Item Env:\RSTXT_STRESS_XLS  -ErrorAction SilentlyContinue
    if ($s.kind -eq "xlsx") { $env:RSTXT_STRESS_XLSX = $s.path } else { $env:RSTXT_STRESS_XLS = $s.path }
    $env:RSTXT_SHEET_MAX_FILE_BYTES      = "262144000"
    $env:RSTXT_SHEET_MAX_EXTRACTED_CHARS = "2000000000"
    $env:RSTXT_SHEET_TIMEOUT_SECS        = "1800"

    $outFile = Join-Path $logDir ("r" + $roundNo + "-" + $s.kind + ".out")
    $errFile = Join-Path $logDir ("r" + $roundNo + "-" + $s.kind + ".err")
    $proc = Start-Process -FilePath $script:testExe `
      -ArgumentList @("--exact", $testName, "--ignored", "--nocapture") `
      -RedirectStandardOutput $outFile -RedirectStandardError $errFile `
      -PassThru -NoNewWindow -WorkingDirectory $Repo
    $peak = 0
    while (-not $proc.HasExited) {
      $proc.Refresh()
      if ($proc.PeakWorkingSet64 -gt $peak) { $peak = $proc.PeakWorkingSet64 }
      Start-Sleep -Milliseconds 50
    }
    $proc.WaitForExit()
    $proc.Refresh()
    if ($proc.PeakWorkingSet64 -gt $peak) { $peak = $proc.PeakWorkingSet64 }

    # The Rust stress test prints ONE shared measurement record as JSON.
    # Detect the line by its fixed prefix, then let ConvertFrom-Json do the
    # field mapping: no regex, no hardcoded field names on this side.
    $rec = $null
    foreach ($line in (Get-Content $outFile)) {
      if ("$line".StartsWith("[sheet-stress] ")) {
        $json = "$line".Substring("[sheet-stress] ".Length)
        try { $rec = $json | ConvertFrom-Json } catch { $rec = $null }
        break
      }
    }
    if ($null -eq $rec) {
      Say ("ERROR: no measurement record in " + $outFile + "; round stays unmeasured")
      $rec = [pscustomobject]@{ kind=$s.kind; bytes=0; chars=0; elapsed_ms=0; gate="failed"; path=$s.path }
    }
    # PowerShell owns ONLY these two added fields; every other field came from
    # the shared Rust record. Rust serde-defaults them on the raw stress line.
    $rec | Add-Member -NotePropertyName round -NotePropertyValue $round -Force
    $rec | Add-Member -NotePropertyName peak_mib -NotePropertyValue ([math]::Round($peak / 1MB, 1)) -Force

    # A failed test stays in results.tsv (gate=failed) but Rust excludes it from
    # every aggregate. PS 5.1 can leave ExitCode null, so also read the test
    # result line from stdout without a regex.
    $ec = $proc.ExitCode
    $outText = Get-Content $outFile -Raw
    $testFailed = $outText.Contains("test result: FAILED") -or $outText.Contains("1 failed")
    if (($null -ne $ec -and $ec -ne 0) -or $testFailed) { $rec.gate = "failed" }

    $records += $rec
    Say ("seq " + $roundNo + " / group round " + $round + " " + $s.kind + " gate=" + $rec.gate)
  }
}

# ---- 5. hand JSON vectors to the Rust verdict CLI ----
# Rust owns the record shape, size_mib derivation, aggregation and all verdict
# rules. It writes summary.txt + results.tsv as explicit UTF-8 without BOM.
$payload = [pscustomobject]@{
  samples = @($sampleRows)
  records = @($records)
  rounds  = $Rounds
}
Write-Utf8Text $inputFile (($payload | ConvertTo-Json -Depth 8))
Say "verdict CLI: $script:verdictExe"
& $script:verdictExe $inputFile $summaryFile $resultsFile
if ($LASTEXITCODE -ne 0) { throw "verdict CLI failed (exit $LASTEXITCODE)" }
if (-not (Test-Path $summaryFile) -or -not (Test-Path $resultsFile)) { throw "verdict CLI did not produce both result files" }
Say "DONE. Read $summaryFile"
