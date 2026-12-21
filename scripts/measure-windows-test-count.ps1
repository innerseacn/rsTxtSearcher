# Measure the Windows test count for scripts/test-count-baseline-windows.txt.
# Run in native PowerShell from the Windows checkout:
#   powershell -ExecutionPolicy Bypass -File scripts\measure-windows-test-count.ps1
# Streams cargo output to the console, writes the full log to
# scripts\windows-test-count-result.txt, and prints the measured count next to
# the current baseline. It does not commit anything: update the baseline's first
# line by hand when the number differs.
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Split-Path -Parent $here
$log = Join-Path $here "windows-test-count-result.txt"
Push-Location $root
try {
  cargo test --offline 2>&1 | Tee-Object -FilePath $log
  if ($LASTEXITCODE -ne 0) { throw "cargo test failed with exit $LASTEXITCODE" }
  $text = Get-Content $log -Raw
  $count = 0
  foreach ($m in [regex]::Matches($text, '(?m)^test result: ok\. (\d+) passed')) {
    $count += [int]$m.Groups[1].Value
  }
  $baselinePath = Join-Path $here "test-count-baseline-windows.txt"
  $baseline = (Get-Content $baselinePath -TotalCount 1).Trim()
  $summary = "measured=$count baseline=$baseline"
  Add-Content -Path $log -Value "`n$summary"
  Write-Output $summary
  if ($count -ne [int]$baseline) {
    Write-Output "ACTION: set the first line of scripts/test-count-baseline-windows.txt to $count and commit it."
  } else {
    Write-Output "OK: baseline already matches the measured count."
  }
} finally {
  Pop-Location
}
