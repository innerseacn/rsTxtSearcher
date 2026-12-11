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

# Windows PowerShell 5.1 defaults Set/Add-Content to ANSI, which garbles the CJK
# verdict text below. Write both result files explicitly as UTF-8 (no BOM) so the
# agent reading summary.txt / results.tsv gets reliable bytes.
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
function Write-Utf8Text([string]$path, [string]$text) { [System.IO.File]::WriteAllText($path, $text, $utf8NoBom) }
function Add-Utf8Line([string]$path, [string]$text) { [System.IO.File]::AppendAllText($path, $text + [Environment]::NewLine, $utf8NoBom) }

function Say($msg) {
  $line = "[" + (Get-Date -Format "HH:mm:ss") + "] " + $msg
  Write-Host $line
  Add-Content -Path (Join-Path $OutDir "harness.log") -Value $line
}

# The generator emits `bytes`, NOT `size_mib` (see generate-excel-stress.py).
# Derive the 50/100/200 MiB tier from the byte count here — the single source of
# truth for grouping, log names, results.tsv and $rows. The xls writer uses a
# fixed 65536 rows and can land a few MiB above its target (e.g. the 200 MiB
# workbook is ~201 MiB), so map to the NEAREST tier with a 5 MiB / 5% tolerance
# instead of requiring an exact round. Truly invalid samples are still skipped
# with a loud error instead of silently collapsing into one null group.
function Get-SampleSize($bytes) {
  $mib = [double]$bytes / 1MB
  $tier = [int](@(50, 100, 200) | Sort-Object { [math]::Abs($_ - $mib) } | Select-Object -First 1)
  $tolerance = [math]::Max(5.0, $tier * 0.05)
  if ([math]::Abs($mib - $tier) -gt $tolerance) {
    Say "ERROR: cannot derive 50/100/200 MiB tier from bytes=$bytes ($([math]::Round($mib, 1)) MiB); skipping sample"
    return $null
  }
  return $tier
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
  $size = Get-SampleSize $j.bytes
  if ($null -eq $size) { continue }
  $j | Add-Member -NotePropertyName size -NotePropertyValue $size -Force
  $sampleRows += $j
  Say ("sample " + $j.kind + " " + $size + "MiB -> " + $j.path + " bytes=" + $j.bytes)
}
if ($sampleRows.Count -ne 6) { throw "expected 6 samples (2 kinds x 3 sizes), got $($sampleRows.Count)" }

# ---- 3. release test binary ----
Push-Location $Repo
try {
  if (-not $SkipBuild) {
    Say "cargo test --release --no-run"
    # PS 5.1 with ErrorActionPreference=Stop turns cargo's stderr progress into a
    # terminating NativeCommandError. Keep the global strict setting, but let the
    # native compiler write progress while we capture only its JSON stdout.
    $savedEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
      & cargo test --offline -p rstxt-parsers --release --lib --no-run --message-format=json 2>$null |
        ForEach-Object { if ("$_" -match '^\{') { $_ | ConvertFrom-Json } } |
        Where-Object { $_.reason -eq "compiler-artifact" -and $_.profile.test -and $_.executable } |
        ForEach-Object { $script:testExe = $_.executable }
    } finally { $ErrorActionPreference = $savedEap }
    if ($LASTEXITCODE -ne 0 -or -not $script:testExe -or -not (Test-Path $script:testExe)) {
      throw "release test binary build failed"
    }
  }
  if (-not $script:testExe) { $script:testExe = (Get-ChildItem (Join-Path $Repo "target\release\deps\rstxt_parsers-*.exe") | Select-Object -First 1).FullName }
  Say "testExe=$script:testExe"
} finally { Pop-Location }

# ---- 4. rounds ----
Write-Utf8Text $resultsFile ("round`t`kind`size_mib`bytes`elapsed_ms`peak_mib`chars`gate" + [Environment]::NewLine)
$rows = @()
$roundNo = 0
foreach ($s in $sampleRows) {
  $size = $s.size
  $testName = if ($s.kind -eq "xlsx") {
    "sheet::tests::stress_xlsx_completes_within_timeout"
  } else {
    "sheet::tests::stress_xls_completes_within_timeout"
  }
  # Per-group round counter: round 1 is THIS group's cold start and is dropped in Agg.
  # $roundNo is only a unique sequence number used in log file names.
  for ($round = 1; $round -le $Rounds; $round++) {
    $roundNo++
    Remove-Item Env:\RSTXT_STRESS_XLSX -ErrorAction SilentlyContinue
    Remove-Item Env:\RSTXT_STRESS_XLS  -ErrorAction SilentlyContinue
    if ($s.kind -eq "xlsx") { $env:RSTXT_STRESS_XLSX = $s.path } else { $env:RSTXT_STRESS_XLS = $s.path }
    $env:RSTXT_SHEET_MAX_FILE_BYTES      = "262144000"
    $env:RSTXT_SHEET_MAX_EXTRACTED_CHARS = "2000000000"
    $env:RSTXT_SHEET_TIMEOUT_SECS        = "1800"

    $outFile = Join-Path $logDir ("r" + $roundNo + "-" + $s.kind + $size + ".out")
    $errFile = Join-Path $logDir ("r" + $roundNo + "-" + $s.kind + $size + ".err")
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
    # A failed test is fatal for this round: keep it observable in results.tsv
    # as gate=failed but exclude it from the measured aggregation. PS 5.1 can
    # leave Start-Process.ExitCode null, and `$null -ne 0` is true, so check the
    # authoritative test-result line in stdout as well as a real exit code.
    $ec = $proc.ExitCode
    $testFailed = (Select-String -Path $outFile -Pattern 'test result: FAILED|1 failed').Count -gt 0
    if (($null -ne $ec -and $ec -ne 0) -or $testFailed) { $gate = "failed" }
    Add-Utf8Line $resultsFile ("$round `t$($s.kind) `t$($size) `t$($s.bytes) `t$elapsed `t$peakMiB `t$chars `t$gate")
    $rows += [pscustomobject]@{ round=$round; kind=$s.kind; size=$size; elapsed=[double]$elapsed; peak=$peakMiB; chars=[double]$chars; gate=$gate }
    Say ("seq $roundNo / group round $round $($s.kind) $($size)MiB gate=$gate chars=$chars elapsed_ms=$elapsed peak_mib=$peakMiB")
  }
}

# ---- 5. aggregate (drop each group's first round = cold start) ----
# `round` is now per-group (1..Rounds), so `round -ne 1` drops EVERY group's cold
# start rather than only the first row of the whole run.
function Agg($kind, $size) {
  $groupRows = @($rows | Where-Object { $_.kind -eq $kind -and $_.size -eq $size })
  $set = @($groupRows | Where-Object { $_.round -ne 1 -and $_.elapsed -gt 0 -and $_.gate -eq "none" })
  if ($set.Count -eq 0) { return $null }
  return [pscustomobject]@{
    kind=$kind; size=$size; n=$set.Count
    elapsed_max_ms=($set | Measure-Object -Property elapsed -Maximum).Maximum
    peak_max_mib=($set | Measure-Object -Property peak -Maximum).Maximum
    chars_max=($set | Measure-Object -Property chars -Maximum).Maximum
    gate_hit=(@($groupRows | Where-Object { $_.gate -ne "none" }).Count -gt 0)
  }
}
$aggs = @()
foreach ($kind in @("xlsx", "xls")) { foreach ($size in @(50, 100, 200)) { $a = Agg $kind $size; if ($a) { $aggs += $a } } }

# ---- 6. PROPOSED verdict, mechanically applying #271 pre-declared rules ----
$lines = @()
$lines += "# Excel 上限压测汇总 (#271/#300) — PROPOSED，待 agent 读本文件确认"
$lines += ""
$lines += "平台: Windows 11 原生 release (MSVC, target\release\deps\rstxt_parsers-*.exe)"
$lines += "采集: 每组 $Rounds 轮；round 为组内轮次（各组从 1 重新计数），丢弃各组第 1 轮（冷启动）"
$lines += "gate 预放开 (file=250MiB, chars=2e9, timeout=1800s) 仅为让压测跑完并产出指标，不参与达标判定"
$lines += "生成: python3 scripts/generate-excel-stress.py --all --dir <OutDir>\samples"
$lines += ""
$lines += "kind  size  n  elapsed_max_ms  peak_max_mib  chars_max  gate_hit  note"
foreach ($a in $aggs) {
  $note = ""
  if ($a.n -lt 3) { $note = "未出（轮数不足，保留 $($a.n) 轮）" }
  $lines += ("{0}  {1}  {2}  {3}  {4}  {5}  {6}  {7}" -f $a.kind,$a.size,$a.n,$a.elapsed_max_ms,$a.peak_max_mib,$a.chars_max,$a.gate_hit,$note)
}
$lines += ""

$basePeak = 0.0
foreach ($a in $aggs) { if ($a.size -eq 50 -and $a.peak_max_mib -gt $basePeak) { $basePeak = $a.peak_max_mib } }
$maxChars = 0.0
$maxMs = 0.0
foreach ($a in $aggs) { if ($a.chars_max -gt $maxChars) { $maxChars = $a.chars_max }; if ($a.elapsed_max_ms -gt $maxMs) { $maxMs = $a.elapsed_max_ms } }

# 达标判定：只用实测数值，不用 gate_hit。
# gate 预放开（file=250MiB / chars=2e9 / timeout=1800s）只是让压测跑完并产出
# 原始指标；gate=none 是预期观测值，不能冒充「未撞 20M chars / 120s」。
function Get-Agg($kind, $size) {
  foreach ($a in $aggs) { if ($a.kind -eq $kind -and $a.size -eq $size) { return $a } }
  return $null
}
function Test-Qualifies($agg, $peakMultiplier, $base) {
  if ($null -eq $agg -or $agg.n -lt 3) { return $false }
  if ($agg.chars_max -gt 20000000) { return $false }
  if ($agg.elapsed_max_ms -gt 120000) { return $false }
  if ($base -le 0 -or $agg.peak_max_mib -gt ($peakMultiplier * $base)) { return $false }
  return $true
}

# All six groups (xlsx/xls x 50/100/200 MiB) must exist AND keep >=3 rounds.
# In particular the 50 MiB BASELINE group is checked too: a 1-2 round baseline
# must not feed the 2x/3x thresholds and produce a positive verdict. Any short
# group -> 未出, never a positive/negative result.
$missingBaseParts = @()
$missingTierParts = @()
$insufficientParts = @()
foreach ($kind in @("xlsx", "xls")) {
  $a50 = Get-Agg $kind 50
  if ($null -eq $a50) { $missingBaseParts += "$kind/50MiB" }
  elseif ($a50.n -lt 3) { $insufficientParts += "$kind/50MiB 保留 $($a50.n) 轮" }
  foreach ($size in @(100, 200)) {
    $a = Get-Agg $kind $size
    if ($null -eq $a) { $missingTierParts += "$kind/$($size)MiB" }
    elseif ($a.n -lt 3) { $insufficientParts += "$kind/$($size)MiB 保留 $($a.n) 轮" }
  }
}

$fail100 = $false
$fail200 = $false
foreach ($kind in @("xlsx", "xls")) {
  $a100 = Get-Agg $kind 100
  $a200 = Get-Agg $kind 200
  if ($null -eq $a100 -or $null -eq $a200) { continue }
  if ($a100.n -lt 3 -or $a200.n -lt 3) { continue }
  if (-not (Test-Qualifies $a100 2 $basePeak)) { $fail100 = $true }
  if (-not (Test-Qualifies $a200 3 $basePeak)) { $fail200 = $true }
}

if ($basePeak -le 0 -or $missingBaseParts.Count -gt 0) {
  $detail = if ($missingBaseParts.Count -gt 0) { "（缺基线：$($missingBaseParts -join '；')）" } else { "（缺基线）" }
  $fileVerdict = "未出$detail"
} elseif ($missingTierParts.Count -gt 0) {
  $fileVerdict = "未出（缺 100/200 MiB 档位数据：$($missingTierParts -join '；')）"
} elseif ($insufficientParts.Count -gt 0) {
  $fileVerdict = "未出（轮数不足：$($insufficientParts -join '；')）"
} elseif ($fail100) {
  $fileVerdict = "50 MiB（负结果：100 MiB 档达标条件未满足）"
} elseif ($fail200) {
  $fileVerdict = "100 MiB（200 MiB 档达标条件未满足）"
} else {
  $fileVerdict = "200 MiB"
}

# chars/timeout numbers are only meaningful when ALL six groups have data,
# every group kept >=3 rounds and a baseline exists. Anything short gets the
# same 未出 verdict as file, so no number is emitted on incomplete data.
$dataComplete = (($basePeak -gt 0) -and ($missingBaseParts.Count -eq 0) -and ($missingTierParts.Count -eq 0) -and ($insufficientParts.Count -eq 0))
if ($dataComplete) {
  $charsVerdict = if ($maxChars -gt 20000000) { [math]::Round([math]::Min($maxChars * 1.5, 60000000)) } else { 20000000 }
  $timeoutVerdict = if (($maxMs / 1000) -gt 120) { [math]::Round([math]::Min(($maxMs / 1000) * 1.5, 300)) } else { 120 }
} else {
  $charsVerdict = "未出（缺数据 / 轮数不足）"
  $timeoutVerdict = "未出（缺数据 / 轮数不足）"
}

$lines += "PROPOSED file bytes : $fileVerdict"
$lines += "PROPOSED chars      : $charsVerdict"
$lines += "PROPOSED timeout(s) : $timeoutVerdict"
$lines += ""
if ($dataComplete) {
  $lines += "基线峰值 $basePeak MiB；chars 实测最大 $maxChars；耗时实测最大 $maxMs ms。"
} else {
  $lines += "数据未齐备（缺档 / 轮数不足 / 缺基线）：不输出基线峰值 / chars / 耗时数值，PROPOSED 三项均为未出。"
}
$lines += "达标判定（仅按实测值）：100 MiB 需 chars ≤ 20,000,000 且 elapsed ≤ 120,000ms 且 peak ≤ 基线×2；200 MiB 另需 peak ≤ 基线×3。"
$lines += "gate_hit 只是测量期观测列（三闸已预放开，gate=none 是预期），不参与达标判定；轮数不足 / 缺基线 / 缺档位标「未出」，不脑补正/负结果。"
$lines += ""
$lines += "达标判定明细（chars ≤ 20M / elapsed ≤ 120000ms / peak ≤ 基线×N）："
$lines += "50 MiB 基线（2×/3× 阈值来源，同样要求每组 ≥3 轮）："
foreach ($kind in @("xlsx", "xls")) {
  $a = Get-Agg $kind 50
  if ($null -eq $a) { $lines += "$kind 50 MiB : 无数据 → 未出（缺基线）"; continue }
  if ($a.n -lt 3) { $lines += "$kind 50 MiB : 保留 $($a.n) 轮 (<3) → 未出（轮数不足，基线不可用）"; continue }
  $lines += "$kind 50 MiB : 保留 $($a.n) 轮，peak_max=$($a.peak_max_mib) MiB（基线候选）"
}
foreach ($kind in @("xlsx", "xls")) {
  foreach ($size in @(100, 200)) {
    $a = Get-Agg $kind $size
    if ($null -eq $a) { $lines += "$kind $size : 无数据 → 未出"; continue }
    if ($a.n -lt 3) { $lines += "$kind $size : 保留 $($a.n) 轮 (<3) → 未出（轮数不足）"; continue }
    $mult = if ($size -eq 100) { 2 } else { 3 }
    $reasons = @()
    if ($a.chars_max -gt 20000000) { $reasons += "chars=$($a.chars_max)>20M" }
    if ($a.elapsed_max_ms -gt 120000) { $reasons += "elapsed=$($a.elapsed_max_ms)ms>120000ms" }
    if ($basePeak -le 0) { $reasons += "peak 未判（缺基线）" }
    elseif ($a.peak_max_mib -gt ($mult * $basePeak)) { $reasons += "peak=$($a.peak_max_mib)>$([math]::Round($mult * $basePeak, 1))MiB" }
    if ($reasons.Count -eq 0) { $lines += "$kind $size MiB : 达标（peak ≤ 基线×$mult）" }
    else { $lines += "$kind $size MiB : 未达标 - " + ($reasons -join "; ") }
  }
}
$lines += ""
$lines += "本脚本只做机械计算；agent 核对 results.tsv 与本文件后写 docs/benchmarks/excel-limit-271.md。"
Write-Utf8Text $summaryFile (($lines -join [Environment]::NewLine) + [Environment]::NewLine)

Say "DONE. Read $summaryFile"
