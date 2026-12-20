param(
  [switch]$Check,
  [switch]$Install,
  [switch]$Confirm
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 } catch {}
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$Manifest = Get-Content (Join-Path $Here "components.json") -Raw -Encoding UTF8 | ConvertFrom-Json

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
try {
  $missing = MissingComponents
  foreach ($c in $missing) {
    # Expand-Archive requires a .zip extension on Windows PowerShell 5.1.
    $tmp = Join-Path $env:TEMP ("ocr-rapidocr-" + $c.filename + ".zip")
    Invoke-WebRequest -Uri $c.url -OutFile $tmp -UseBasicParsing
    $got = (Get-FileHash -Algorithm SHA256 -Path $tmp).Hash.ToLower()
    if ($got -ne $c.sha256.ToLower()) { throw "sha256 mismatch for $($c.filename): got $got" }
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
    $mp = MarkerPath $c
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $mp) | Out-Null
    Set-Content -Path $mp -Value $c.sha256 -Encoding ASCII
    Remove-Item -Force $tmp
  }
  @{ ok = $true; installed = $missing.Count; missing = @() } | ConvertTo-Json -Compress
  exit 0
} catch {
  @{ ok = $false; error = $_.Exception.Message } | ConvertTo-Json -Compress
  exit 1
}
