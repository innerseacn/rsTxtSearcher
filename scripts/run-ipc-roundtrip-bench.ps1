# #295 / #294 — Windows native release IPC round-trip benchmark harness
#
# Run this in PowerShell on the WINDOWS checkout, after the #295 changes have
# been merged into D:\dev\rsTxtSearcher. It builds a release exe with a
# throwaway console collector injected into the embedded frontend, launches it
# against the real corpus with BOTH profile gates on, and collects the frontend
# [search-profile] console lines plus the backend search-profile.log.
# YOU drive the queries (instructions print at runtime); this script only
# collects and writes result files.
#
#   Full log :  <OutDir>\bench.log
#   Frontend :  <OutDir>\front.log
#   Backend  :  <OutDir>\backend.log
#   Summary  :  <OutDir>\summary.txt   <- agent reads this first
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts\run-ipc-roundtrip-bench.ps1

param(
  [string]$Repo   = "D:\dev\rsTxtSearcher",
  [string]$Corpus = "D:\work\材料",
  [string]$OutDir = "",
  [int]$Rounds    = 4,
  [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
if (-not $OutDir) { $OutDir = "D:\tmp\rstxt-ipc-bench-" + (Get-Date -Format "yyyyMMdd-HHmmss") }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$benchLog = Join-Path $OutDir "bench.log"
function Say($msg) {
  $line = "[" + (Get-Date -Format "HH:mm:ss") + "] " + $msg
  Write-Host $line
  Add-Content -Path $benchLog -Value $line
}

Say "OutDir=$OutDir Repo=$Repo Corpus=$Corpus Rounds=$Rounds"
if (-not (Test-Path $Repo))   { throw "Repo not found: $Repo" }
if (-not (Test-Path $Corpus)) { throw "Corpus not found: $Corpus" }

# ---- 1. Fresh data dir with a known-good config ----
# scan_interval MUST be a valid ScanInterval enum value ("30min"/"1h"/"2h"/
# "4h"/"daily"); an invalid value silently falls back to empty roots.
$home = Join-Path $OutDir "home"
New-Item -ItemType Directory -Force -Path (Join-Path $home "logs") | Out-Null
$rootsLiteral = $Corpus.Replace('\', '\\')
$cfg = @"
include_roots = ["$rootsLiteral"]
local_index_roots = []
exclude_dirs = []
exclude_patterns = []
skip_hidden = true
scan_interval = "4h"
watch_enabled = false
theme = "system"
language = "zh"
hotkey = ""
preview_wrap = true
context_menu = false
"@
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText((Join-Path $home "config.toml"), $cfg, $utf8NoBom)

# ---- 2. Build release with a throwaway collector injected into dist ----
$indexPath = Join-Path $Repo "frontend\dist\index.html"
$backup    = Join-Path $OutDir "index.html.orig"
$inject = @'
<script>
(function () {
  try { localStorage.setItem("rstxt-search-profile", "1"); } catch (e) {}
  var orig = console.info.bind(console);
  console.info = function () {
    var s = Array.prototype.join.call(arguments, " ");
    if (String(s).indexOf("[search-profile]") === 0) {
      try {
        fetch("http://127.0.0.1:18765/log", {
          method: "POST", body: String(s), keepalive: true
        });
      } catch (e) {}
    }
    orig.apply(console, arguments);
  };
})();
</script>
'@
$htmlRestored = $false
try {
  Push-Location $Repo
  if (-not $SkipBuild) {
    Say "npm run build"
    & npm run build 2>&1 | Add-Content -Path $benchLog
    if ($LASTEXITCODE -ne 0) { throw "npm run build failed" }

    if (-not (Test-Path $indexPath)) { throw "dist index.html missing: $indexPath" }
    Copy-Item $indexPath $backup -Force
    $html = Get-Content $indexPath -Raw -Encoding UTF8
    $pos = $html.IndexOf("</head>")
    if ($pos -lt 0) { throw "no </head> in dist index.html" }
    $html = $html.Insert($pos, $inject + "<!-- rstxt-ipc-bench-collector -->")
    [System.IO.File]::WriteAllText($indexPath, $html, $utf8NoBom)

    Say "npm run tauri build (embeds the injected dist)"
    & npm run tauri build 2>&1 | Add-Content -Path $benchLog
    if ($LASTEXITCODE -ne 0) { throw "npm run tauri build failed" }

    # Restore the checkout's dist so subsequent builds are clean.
    Copy-Item $backup $indexPath -Force
    $htmlRestored = $true
  }
  Pop-Location
} catch {
  if (-not $htmlRestored -and (Test-Path $backup)) { Copy-Item $backup $indexPath -Force }
  throw
}

# ---- 3. Local HTTP collector for [search-profile] lines ----
$frontLog = Join-Path $OutDir "front.log"
$collector = Start-Job -ScriptBlock {
  param($f)
  # TcpListener (not HttpListener) — no urlacl / elevation needed on loopback.
  $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 18765)
  $listener.Start()
  $sw = New-Object System.IO.StreamWriter($f, $true, (New-Object System.Text.UTF8Encoding($false)))
  try {
    while ($true) {
      $client = $listener.AcceptTcpClient()
      try {
        $stream = $client.GetStream()
        $reader = New-Object System.IO.StreamReader($stream)
        $writer = New-Object System.IO.StreamWriter($stream)
        $len = 0
        while (($line = $reader.ReadLine()) -ne $null -and $line -ne "") {
          if ($line -match '^Content-Length:\s*(\d+)') { $len = [int]$Matches[1] }
        }
        $body = ""
        if ($len -gt 0) {
          $buf = New-Object char[] $len
          $n = $reader.Read($buf, 0, $len)
          if ($n -gt 0) { $body = [string]::new($buf, 0, $n) }
        }
        $sw.WriteLine($body)
        $sw.Flush()
        $crlf = [string]([char]13) + [string]([char]10)
        $writer.Write("HTTP/1.1 200 OK" + $crlf + "Content-Length: 0" + $crlf + "Connection: close" + $crlf + $crlf)
        $writer.Flush()
      } finally { $client.Close() }
    }
  } finally { $sw.Dispose(); $listener.Stop() }
} -ArgumentList $frontLog
Start-Sleep -Seconds 1

# ---- 4. Launch release app ----
$exe = Join-Path $Repo "target\release\rsTxtSearcher.exe"
if (-not (Test-Path $exe)) { throw "release exe missing: $exe" }
$env:RSTXT_HOME = $home
$env:RSTXT_SEARCH_PROFILE = "1"
$app = Start-Process -FilePath $exe -PassThru
Say "launched $exe pid=$($app.Id)"

# ---- 5. User drives the queries ----
Write-Host ""
Write-Host "=== DRIVE THE QUERIES IN THE APP ==="
Write-Host "1. Wait until the initial corpus scan finishes (status = watching)."
Write-Host "2. For EACH of these queries, press Enter $Rounds times (discard round 1):"
Write-Host "     公司    (≈54 hits)"
Write-Host "     的      (≈186 hits)"
Write-Host "     项目    (a mid-size set)"
Write-Host "     zzzqqqxxx  (0 hits — floor check)"
Write-Host "3. Come back here and press Enter to stop collection."
Write-Host ""
$null = Read-Host "Press Enter here when all queries are done"

# ---- 6. Stop, collect, summarize ----
Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue
Stop-Job $collector -ErrorAction SilentlyContinue
Remove-Job $collector -Force -ErrorAction SilentlyContinue

$backend = Join-Path $home "logs\search-profile.log"
$backendOut = Join-Path $OutDir "backend.log"
if (Test-Path $backend) { Copy-Item $backend $backendOut -Force }

$frontCount = 0
if (Test-Path $frontLog) { $frontCount = @(Get-Content $frontLog -ErrorAction SilentlyContinue).Count }
$backCount = 0
if (Test-Path $backendOut) { $backCount = @(Get-Content $backendOut -ErrorAction SilentlyContinue).Count }
$summary = Join-Path $OutDir "summary.txt"
$sum = @(
  "#295 IPC round-trip benchmark handoff",
  "Repo=$Repo",
  "Corpus=$Corpus",
  "Rounds=$Rounds (round 1 discarded)",
  "OutDir=$OutDir",
  "FrontLines=$frontCount",
  "BackendLines=$backCount",
  "FrontFile=$frontLog",
  "BackendFile=$backendOut",
  "BenchLog=$benchLog",
  "Generated=" + (Get-Date -Format "yyyy-MM-dd HH:mm:ss")
)
[System.IO.File]::WriteAllLines($summary, $sum, $utf8NoBom)
Say "DONE. front=$frontCount lines back=$backCount lines. See summary.txt"
