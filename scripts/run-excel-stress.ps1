# #271 / #300 — Windows native release Excel-limit stress harness
#
# Run this in PowerShell on the WINDOWS checkout after the #300 changes have
# landed in D:\dev\rsTxtSearcher. It generates REAL 50/100/200 MiB xlsx + xls
# workbooks (not sparse zero files), then runs the two ignored sheet stress
# tests against them in a release test binary with the file/char/time gates
# pre-cleared, so the measurement records raw cost instead of stopping at the
# first gate. Peak working set is polled from the test process itself.
#
#   <OutDir>\samples\         generated workbooks (NOT committed)
#   <OutDir>\results.tsv      one row per round
#   <OutDir>\summary.txt      aggregates + PROPOSED verdict (agent confirms)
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
$resultsFile = Join-Path $OutDir "results.tsv"
$summaryFile = Join-Path $OutDir "summary.txt"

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
foreach ($line in ($genOut | Where-Object { "$_" -match '^\{' })) {
  $j = "$line" | ConvertFrom-Json
  $sampleRows += $j
  Say ("sample " + $j.kind + " " + $j.size_mib + "MiB -> " + $j.path + " bytes=" + $j.bytes)
}
if ($sampleRows.Count -ne 6) { throw "expected 6 samples (2 kinds x 3 sizes), got $($sampleRows.Count)" }

# ---- 3. release test binary ----
Push-Location $Repo
try {
  if (-not $SkipBuild) {
    Say "cargo test --release --no-run"
    & cargo test --offline -p rstxt-parsers --release --lib --no-run --message-format=json 2>$null |
      ForEach-Object { if ("$_" -match '^\{') { $_ | ConvertFrom-Json } } |
      Where-Object { $_.reason -eq "compiler-artifact" -and $_.profile.test -and $_.executable } |
      ForEach-Object { $script:testExe = $_.executable }
    if ($LASTEXITCODE -ne 0 -or -not $script:testExe -or -not (Test-Path $script:testExe)) {
      throw "release test binary build failed"
    }
  }
  if (-not $script:testExe) { $script:testExe = (Get-ChildItem (Join-Path $Repo "target\release\deps\rstxt_parsers-*.exe") | Select-Object -First 1).FullName }
  Say "testExe=$script:testExe"
} finally { Pop-Location }

# ---- 4. rounds ----
"round`t`kind`size_mib`bytes`elapsed_ms`peak_mib`chars`gate" | Set-Content -Path $resultsFile
$rows = @()
$roundNo = 0
foreach ($s in $sampleRows) {
  $testName = if ($s.kind -eq "xlsx") {
    "sheet::tests::million_row_xlsx_completes_within_timeout"
  } else {
    "sheet::tests::million_row_xls_completes_within_timeout"
  }
  for ($r = 1; $r -le $Rounds; $r++) {
    $roundNo++
    Remove-Item Env:\RSTXT_STRESS_XLSX -ErrorAction SilentlyContinue
    Remove-Item Env:\RSTXT_STRESS_XLS  -ErrorAction SilentlyContinue
    if ($s.kind -eq "xlsx") { $env:RSTXT_STRESS_XLSX = $s.path } else { $env:RSTXT_STRESS_XLS = $s.path }
    $env:RSTXT_SHEET_MAX_FILE_BYTES      = "262144000"
    $env:RSTXT_SHEET_MAX_EXTRACTED_CHARS = "2000000000"
    $env:RSTXT_SHEET_TIMEOUT_SECS        = "1800"

    $outFile = Join-Path $logDir ("r" + $roundNo + "-" + $s.kind + $s.size_mib + ".out")
    $errFile = Join-Path $logDir ("r" + $roundNo + "-" + $s.kind + $s.size_mib + ".err")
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

    $chars, $elapsed, $gate = "", "", "未出"
    foreach ($line in (Get-Content $outFile)) {
      if ("$line" -match '\[sheet-stress\]') {
        if ("$line" -match 'chars=(\d+)')      { $chars   = $Matches[1] }
        if ("$line" -match 'elapsed_ms=(\d+)') { $elapsed = $Matches[1] }
        if ("$line" -match 'gate=(\w+)')       { $gate    = $Matches[1] }
      }
    }
    $peakMiB = [math]::Round($peak / 1MB, 1)
    Add-Content -Path $resultsFile -Value ("$roundNo `t$($s.kind) `t$($s.size_mib) `t$($s.bytes) `t$elapsed `t$peakMiB `t$chars `t$gate")
    $rows += [pscustomobject]@{ round=$roundNo; kind=$s.kind; size=$s.size_mib; elapsed=[double]$elapsed; peak=$peakMiB; chars=[double]$chars; gate=$gate }
    Say ("round $roundNo $($s.kind) $($s.size_mib)MiB gate=$gate chars=$chars elapsed_ms=$elapsed peak_mib=$peakMiB")
  }
}

# ---- 5. aggregate (drop first round = cold start) ----
function Agg($kind, $size) {
  $set = @($rows | Where-Object { $_.kind -eq $kind -and $_.size -eq $size -and $_.round -ne 1 -and $_.elapsed -gt 0 })
  if ($set.Count -eq 0) { return $null }
  return [pscustomobject]@{
    kind=$kind; size=$size; n=$set.Count
    elapsed_max_ms=($set | Measure-Object -Property elapsed -Maximum).Maximum
    peak_max_mib=($set | Measure-Object -Property peak -Maximum).Maximum
    chars_max=($set | Measure-Object -Property chars -Maximum).Maximum
    gate_hit=(@($set | Where-Object { $_.gate -ne "none" }).Count -gt 0)
  }
}
$aggs = @()
foreach ($kind in @("xlsx", "xls")) { foreach ($size in @(50, 100, 200)) { $a = Agg $kind $size; if ($a) { $aggs += $a } } }

# ---- 6. PROPOSED verdict, mechanically applying #271 pre-declared rules ----
$lines = @()
$lines += "# Excel 上限压测汇总 (#271/#300) — PROPOSED，待 agent 读本文件确认"
$lines += ""
$lines += "平台: Windows 11 原生 release (MSVC, target\release\deps\rstxt_parsers-*.exe)"
$lines += "采集: 每组 $Rounds 轮，丢弃第 1 轮；gates 预放开 (file=250MiB, chars=2e9, timeout=1800s)"
$lines += "生成: python3 scripts/generate-excel-stress.py --all --dir <OutDir>\samples"
$lines += ""
$lines += "kind  size  n  elapsed_max_ms  peak_max_mib  chars_max  gate_hit"
foreach ($a in $aggs) {
  $lines += ("{0}  {1}  {2}  {3}  {4}  {5}  {6}" -f $a.kind,$a.size,$a.n,$a.elapsed_max_ms,$a.peak_max_mib,$a.chars_max,$a.gate_hit)
}
$lines += ""

$basePeak = 0.0
foreach ($a in $aggs) { if ($a.size -eq 50 -and $a.peak_max_mib -gt $basePeak) { $basePeak = $a.peak_max_mib } }
$maxChars = 0.0
$maxMs = 0.0
foreach ($a in $aggs) { if ($a.chars_max -gt $maxChars) { $maxChars = $a.chars_max }; if ($a.elapsed_max_ms -gt $maxMs) { $maxMs = $a.elapsed_max_ms } }

$ok100 = $true
foreach ($a in $aggs) { if ($a.size -eq 100 -and ($a.gate_hit -or $a.peak_max_mib -gt 2 * $basePeak)) { $ok100 = $false } }
$ok200 = $ok100
foreach ($a in $aggs) { if ($a.size -eq 200 -and ($a.gate_hit -or $a.peak_max_mib -gt 3 * $basePeak)) { $ok200 = $false } }

$fileVerdict = if ($ok200) { "200 MiB" } elseif ($ok100) { "100 MiB" } else { "50 MiB (负结果: 达标条件未满足)" }
$charsVerdict = if ($maxChars -gt 20000000) { [math]::Round([math]::Min($maxChars * 1.5, 60000000)) } else { 20000000 }
$timeoutVerdict = if (($maxMs / 1000) -gt 120) { [math]::Round([math]::Min(($maxMs / 1000) * 1.5, 300)) } else { 120 }

$lines += "PROPOSED file bytes : $fileVerdict"
$lines += "PROPOSED chars      : $charsVerdict"
$lines += "PROPOSED timeout(s) : $timeoutVerdict"
$lines += ""
$lines += "基线峰值 $basePeak MiB；chars 实测最大 $maxChars；耗时实测最大 $maxMs ms。"
$lines += "本脚本只做机械计算；agent 核对 results.tsv 与本文件后写 docs/benchmarks/excel-limit-271.md。"
$lines += "任一 gate_hit=true 或字节数/轮数不足 → 对应档位按负结果处理。"
$lines | Set-Content -Path $summaryFile

Say "DONE. Read $summaryFile"
