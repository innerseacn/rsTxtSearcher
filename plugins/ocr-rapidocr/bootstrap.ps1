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

function Download-WithProgress($url, $dest, $index, $total, $comp, $size) {
  $req = [Net.HttpWebRequest]::Create($url)
  $req.Method = "GET"
  $req.Timeout = 120000
  $req.ReadWriteTimeout = 120000
  $resp = $req.GetResponse()
  try {
    $remote = [long]$resp.ContentLength
    $totalBytes = if ($size -gt 0) { [long]$size } elseif ($remote -gt 0) { $remote } else { [long]0 }
    $stream = $resp.GetResponseStream()
    $file = [IO.File]::Create($dest)
    try {
      $buf = New-Object byte[] 65536
      $done = [long]0
      $last = [Diagnostics.Stopwatch]::StartNew()
      $n = 0
      while (($n = $stream.Read($buf, 0, $buf.Length)) -gt 0) {
        $file.Write($buf, 0, $n)
        $done += $n
        if ($last.ElapsedMilliseconds -ge 200) {
          $reported = if ($totalBytes -gt 0) { [Math]::Min($done, $totalBytes) } else { $done }
          Emit-Progress "download" $index $total $comp $reported $totalBytes ("下载 " + $comp.filename)
          $last.Restart()
        }
      }
      $reported = if ($totalBytes -gt 0) { [Math]::Min($done, $totalBytes) } else { $done }
      Emit-Progress "download" $index $total $comp $reported $totalBytes ("下载 " + $comp.filename)
    } finally {
      $file.Dispose()
      $stream.Dispose()
    }
  } finally {
    $resp.Close()
  }
}

function Hash-WithProgress($path, $index, $total, $comp, $size) {
  $sha = [Security.Cryptography.SHA256]::Create()
  try {
    $stream = [IO.File]::OpenRead($path)
    try {
      $fileSize = [long]$stream.Length
      $buf = New-Object byte[] 1048576
      $done = [long]0
      $last = [Diagnostics.Stopwatch]::StartNew()
      $n = 0
      while (($n = $stream.Read($buf, 0, $buf.Length)) -gt 0) {
        $sha.TransformBlock($buf, 0, $n, $null, 0) | Out-Null
        $done += $n
        if ($last.ElapsedMilliseconds -ge 200) {
          Emit-Progress "verify" $index $total $comp $done $fileSize ("SHA-256 校验 " + $comp.filename)
          $last.Restart()
        }
      }
      $sha.TransformFinalBlock([byte[]]@(), 0, 0) | Out-Null
      return ([BitConverter]::ToString($sha.Hash) -replace "-", "").ToLowerInvariant()
    } finally {
      $stream.Dispose()
    }
  } finally {
    $sha.Dispose()
  }
}

function Expand-WithProgress($archive, $dest, $index, $total, $comp, $size) {
  Add-Type -AssemblyName System.IO.Compression
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  New-Item -ItemType Directory -Force -Path $dest | Out-Null
  $root = [IO.Path]::GetFullPath($dest).TrimEnd([IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar
  $zip = [System.IO.Compression.ZipFile]::OpenRead($archive)
  $last = [Diagnostics.Stopwatch]::StartNew()
  $done = [long]0
  try {
    foreach ($entry in $zip.Entries) {
      $target = [IO.Path]::GetFullPath((Join-Path $dest $entry.FullName))
      if (-not $target.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) {
        throw "invalid archive entry: $($entry.FullName)"
      }
      if ($entry.FullName.EndsWith("/") -or $entry.FullName.EndsWith("\")) {
        New-Item -ItemType Directory -Force -Path $target | Out-Null
      } else {
        $parent = Split-Path -Parent $target
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
        $src = $entry.Open()
        $out = [IO.File]::Create($target)
        try { $src.CopyTo($out) } finally { $out.Dispose(); $src.Dispose() }
      }
      $done += [long]$entry.Length
      if ($last.ElapsedMilliseconds -ge 200) {
        $reported = if ($size -gt 0) { [Math]::Min($done, $size) } else { $done }
        Emit-Progress "extract" $index $total $comp $reported $size ("解压 " + $comp.filename)
        $last.Restart()
      }
    }
  } finally {
    $zip.Dispose()
  }
  $reported = if ($size -gt 0) { [Math]::Min($done, $size) } else { $done }
  Emit-Progress "extract" $index $total $comp $reported $size ("解压 " + $comp.filename)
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
$all = @($Manifest.components)
$total = $all.Count
$idx = 0
$current = $null
$currentSize = [long]0
$tmp = $null
try {
  $missing = @($all | Where-Object { -not (IsInstalled $_) })
  $completed = $total - $missing.Count
  $idx = $completed
  foreach ($c in $missing) {
    $current = $c
    $currentSize = [long]$c.size
    $idx++
    $size = [long]$c.size
    $tmp = Join-Path $env:TEMP ("ocr-rapidocr-" + $c.filename + ".zip")
    Emit-Progress "download" $idx $total $c 0 $size ("下载 " + $c.filename)
    Download-WithProgress $c.url $tmp $idx $total $c $size
    $downloaded = (Get-Item -LiteralPath $tmp).Length
    Emit-Progress "verify" $idx $total $c 0 $downloaded ("SHA-256 校验 " + $c.filename)
    $got = Hash-WithProgress $tmp $idx $total $c $size
    if ($got -ne $c.sha256.ToLower()) { throw "sha256 mismatch for $($c.filename): got $got" }
    Emit-Progress "verify" $idx $total $c $downloaded $downloaded ("SHA-256 校验 " + $c.filename)
    Emit-Progress "extract" $idx $total $c 0 $size ("解压 " + $c.filename)
    if ($c.kind -eq "python_embed") {
      $dest = Join-Path $Here "runtime\python"
      Expand-WithProgress $tmp $dest $idx $total $c $size
      $pth = Join-Path $dest "python312._pth"
      if (Test-Path $pth) {
        $text = Get-Content $pth -Raw
        if ($text -notmatch "Lib\\site-packages") {
          Add-Content -Path $pth -Value "Lib\site-packages`nimport site" -Encoding ASCII
        }
      }
    } else {
      $dest = Join-Path $Here "runtime\python\Lib\site-packages"
      Expand-WithProgress $tmp $dest $idx $total $c $size
    }
    Emit-Progress "mark" $idx $total $c $size $size ("写安装标记 " + $c.filename)
    $mp = MarkerPath $c
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $mp) | Out-Null
    Set-Content -Path $mp -Value $c.sha256 -Encoding ASCII
    Remove-Item -Force -LiteralPath $tmp
    $tmp = $null
  }
  Emit-Progress "done" $total $total $null 0 0 ("已完成 " + $total + "/" + $total + " 项")
  @{ ok = $true; installed = $missing.Count; missing = @() } | ConvertTo-Json -Compress
  exit 0
} catch {
  if ($tmp -and (Test-Path -LiteralPath $tmp)) {
    Remove-Item -Force -LiteralPath $tmp -ErrorAction SilentlyContinue
  }
  Emit-Progress "error" $idx $total $current 0 $currentSize ("失败：" + $_.Exception.Message)
  @{ ok = $false; error = $_.Exception.Message } | ConvertTo-Json -Compress
  exit 1
}
