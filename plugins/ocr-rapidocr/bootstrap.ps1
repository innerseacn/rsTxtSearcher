param(
  [switch]$Check,
  [switch]$Install,
  [switch]$Confirm
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 } catch {}
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false) } catch {}
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$Manifest = Get-Content (Join-Path $Here "components.json") -Raw -Encoding UTF8 | ConvertFrom-Json

function Percent-Progress($index, $total, $phase, $bytes, $totalBytes) {
  if ($total -le 0) { if ($phase -eq "done") { return 100 }; return 0 }
  if ($phase -eq "done") { return 100 }
  $base = 0.0; $span = 0.0
  switch ($phase) {
    "download" { $base = 0.0;  $span = 0.60 }
    "verify"   { $base = 0.60; $span = 0.15 }
    "extract"  { $base = 0.75; $span = 0.20 }
    "mark"     { $base = 0.95; $span = 0.05 }
  }
  $ratio = 0.0
  if ($totalBytes -gt 0) { $ratio = [Math]::Min([Math]::Max(([double]$bytes / [double]$totalBytes), 0.0), 1.0) }
  $done = [Math]::Min([Math]::Max($index - 1, 0), $total)
  return [int][Math]::Floor([Math]::Min([Math]::Max(($done + $base + $span * $ratio) / $total * 100.0, 0.0), 100.0))
}

function Emit-Progress($phase, $index, $total, $comp, $bytes, $totalBytes, $message) {
  $componentName = ""
  if ($comp) { $componentName = [string]$comp.filename }
  $payload = [ordered]@{
    phase = $phase
    index = [int]$index
    total = [int]$total
    component = $componentName
    bytes = [long]$bytes
    total_bytes = [long]$totalBytes
    percent = (Percent-Progress $index $total $phase $bytes $totalBytes)
    message = $message
  }
  Write-Output ("RSTXT_PROGRESS " + ($payload | ConvertTo-Json -Compress))
}

function MarkerPath($comp) {
  Join-Path $Here ("runtime\.installed\" + $comp.filename + ".sha256")
}
function IsInstalled($comp) {
  $mp = MarkerPath $comp
  if (-not (Test-Path $mp)) { return $false }
  if ((Get-Content $mp -Raw).Trim() -ne $comp.sha256) { return $false }
  if ($comp.kind -eq "python_embed") {
    return (Test-Path (Join-Path $Here "runtime\python\python.exe"))
  }
  return (Test-Path (Join-Path $Here "runtime\python\Lib\site-packages"))
}
function MissingComponents {
  @($Manifest.components | Where-Object { -not (IsInstalled $_) })
}

if ($Check) {
  $missing = MissingComponents
  @{ installed = ($missing.Count -eq 0); missing = @($missing | ForEach-Object { $_.filename }) } | ConvertTo-Json -Compress
  exit 0
}
if (-not $Install) {
  Write-Output "usage: bootstrap.ps1 -Check | -Install -Confirm"
  exit 2
}
if (-not $Confirm) {
  @{ ok = $false; error = "download requires explicit confirmation (-Confirm)" } | ConvertTo-Json -Compress
  exit 1
}
$idx = 0
$total = 0
$current = $null
$currentSize = [long]0
try {
  $missing = MissingComponents
  $total = $missing.Count
  foreach ($c in $missing) {
    $current = $c
    $currentSize = [long]$c.size
    $idx++
    $size = [long]$c.size
    Emit-Progress "download" $idx $total $c 0 $size ("下载 " + $c.filename)
    # Expand-Archive requires a .zip extension on Windows PowerShell 5.1.
    $tmp = Join-Path $env:TEMP ("ocr-rapidocr-" + $c.filename + ".zip")
    Invoke-WebRequest -Uri $c.url -OutFile $tmp -UseBasicParsing -TimeoutSec 120
    $downloaded = (Get-Item -LiteralPath $tmp).Length
    Emit-Progress "download" $idx $total $c $downloaded $downloaded ("下载 " + $c.filename)
    Emit-Progress "verify" $idx $total $c 0 $downloaded ("SHA-256 校验 " + $c.filename)
    $got = (Get-FileHash -Algorithm SHA256 -Path $tmp).Hash.ToLower()
    if ($got -ne $c.sha256.ToLower()) { throw "sha256 mismatch for $($c.filename): got $got" }
    Emit-Progress "verify" $idx $total $c $downloaded $downloaded ("SHA-256 校验 " + $c.filename)
    Emit-Progress "extract" $idx $total $c 0 $size ("解压 " + $c.filename)
    if ($c.kind -eq "python_embed") {
      $dest = Join-Path $Here "runtime\python"
      New-Item -ItemType Directory -Force -Path $dest | Out-Null
      Expand-Archive -Path $tmp -DestinationPath $dest -Force
      $pth = Join-Path $dest "python312._pth"
      if (Test-Path $pth) {
        $text = Get-Content $pth -Raw
        if ($text -notmatch "Lib\\site-packages") {
          Add-Content -Path $pth -Value "Lib\site-packages`nimport site" -Encoding ASCII
        }
      }
    } else {
      $dest = Join-Path $Here "runtime\python\Lib\site-packages"
      New-Item -ItemType Directory -Force -Path $dest | Out-Null
      Expand-Archive -Path $tmp -DestinationPath $dest -Force
    }
    Emit-Progress "extract" $idx $total $c $size $size ("解压 " + $c.filename)
    Emit-Progress "mark" $idx $total $c $size $size ("写安装标记 " + $c.filename)
    $mp = MarkerPath $c
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $mp) | Out-Null
    Set-Content -Path $mp -Value $c.sha256 -Encoding ASCII
    Remove-Item -Force $tmp
  }
  Emit-Progress "done" $total $total $null 0 0 ("已完成 " + $total + "/" + $total + " 项")
  @{ ok = $true; installed = $missing.Count; missing = @() } | ConvertTo-Json -Compress
  exit 0
} catch {
  Emit-Progress "error" $idx $total $current 0 $currentSize ("失败：" + $_.Exception.Message)
  @{ ok = $false; error = $_.Exception.Message } | ConvertTo-Json -Compress
  exit 1
}
