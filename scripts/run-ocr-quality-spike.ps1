# #322 — Windows native OCR quality spike (Tesseract tessdata_fast vs tessdata_best)
#
# The spike answers ONE question for #318 ruling item 5 / execution ticket #323:
# which tessdata tier becomes the acceptance baseline, and do the paper thresholds
# (archived in docs/benchmarks/ocr-quality-spike.md §5) survive contact with real numbers?
#
# This script is self-contained. It does NOT download anything, does NOT touch
# fixtures/corpus/, and does NOT fabricate numbers: a tier that cannot run is
# written as 未出 (not run) with the reason, never as a zero.
#
# What it does, in order:
#   1. Renders the §4 boundary samples (3 per class + one A4 scan) with
#      System.Drawing and writes the ground truth next to them. The generated
#      text IS the ground truth; the images are synthetic renderings (see the
#      limitations section of docs/benchmarks/ocr-quality-spike.md).
#   2. Runs `tesseract <img> <out> -l chi_sim+chi_sim_vert+eng --tessdata-dir
#      <dir> --psm 3 tsv` once per tier per sample, N runs for timing, and
#      polls PeakWorkingSet64 while the process runs.
#   3. Scores: char accuracy, vertical reading order, table cell recall +
#      adjacent-column sticking, low-contrast recall, P50 latency, peak memory,
#      confidence distribution, bbox reading-order usability.
#   4. Applies the pre-declared verdict rule and writes:
#        <OutDir>\summary.md          <- paste into docs/benchmarks/ocr-quality-spike.md
#        <OutDir>\spike-results.json  <- machine-readable, all numbers
#        <OutDir>\manifest.json       <- sample list + ground truth
#        <OutDir>\runs\<tier>\*       <- raw tsv / stdout / stderr per run
#
# You (the human) run it on the WINDOWS checkout; the agent reads summary.md and
# spike-results.json. Checklist: docs/benchmarks/ocr-quality-spike.md
#
# Usage (self-test, no tesseract needed — proves the harness itself works):
#   powershell -ExecutionPolicy Bypass -File scripts\run-ocr-quality-spike.ps1 -SelfTest
#
# Usage (generate samples only, to eyeball them before the real run):
#   powershell -ExecutionPolicy Bypass -File scripts\run-ocr-quality-spike.ps1 -GenerateOnly
#
# Usage (real run):
#   powershell -ExecutionPolicy Bypass -File scripts\run-ocr-quality-spike.ps1 `
#     -TesseractExe "C:\tesseract\tesseract.exe" `
#     -TessdataFast "C:\tessdata\fast" `
#     -TessdataBest "C:\tessdata\best"
#
# Optional corroboration with real material (never feeds the four-item gate):
#   -ExtraDir "D:\tmp\rstxt-ocr-extra"  containing <name>.png + <name>.txt
#   (one ground-truth line per visual line, UTF-8)
#
# -TessdataFast / -TessdataBest must each contain chi_sim.traineddata,
# chi_sim_vert.traineddata and eng.traineddata. Obtain them once, by hand, from
# the tessdata_fast / tessdata_best repositories (the plugin will ship the fast
# set; the spike only reads whatever you point it at). This script never
# downloads models.

param(
  [string]$OutDir       = "D:\tmp\rstxt-ocr-samples",
  [string]$TesseractExe = "",
  [string]$TessdataFast = "",
  [string]$TessdataBest = "",
  [string]$ExtraDir     = "",
  [int]   $Runs         = 3,
  [switch]$GenerateOnly,
  [switch]$SelfTest
)

$ErrorActionPreference = "Stop"
$ProgressPreference    = "SilentlyContinue"
Add-Type -AssemblyName System.Drawing | Out-Null

$script:Langs   = "chi_sim+chi_sim_vert+eng"
$script:LatencyGateMs = 2000   # §5 paper target (original is qualified "Apple Silicon"; see doc §5)
$script:LogPath = $null

function Say([string]$msg) {
  $line = "[" + (Get-Date -Format "HH:mm:ss") + "] " + $msg
  Write-Host $line
  if ($script:LogPath) { Add-Content -LiteralPath $script:LogPath -Value $line -Encoding UTF8 }
}

function Write-Utf8([string]$path, [string]$text) {
  [System.IO.File]::WriteAllText($path, $text, (New-Object System.Text.UTF8Encoding($false)))
}

# ---------------------------------------------------------------------------
# Sample specs (§4: 中文截图 / 竖排 / 表格 / 低对比度, 3 each, + one A4 scan)
# Each spec carries its own ground truth, so a mismatch is a real OCR miss and
# never a generator/text disagreement.
# ---------------------------------------------------------------------------

function Get-SampleSpecs {
  $specs = New-Object System.Collections.ArrayList

  # --- 1. 中文截图 (1920x1080, UI-like, 22px; one 15px code sample) ---------
  [void]$specs.Add(@{
    id = "zh_screenshot_01"; cls = "zh_screenshot"; shape = "lines"; kind = "1080p"
    w = 1920; h = 1080; fontPx = 22; lineH = 42; x = 80; y = 80
    lines = @(
      "搜索设置",
      "索引根目录：D:\work\材料",
      "模糊搜索：全文检索 · 精准匹配",
      "包含英文词 rsTxtSearcher 与日期 2026-12-17。",
      '全角标点：“测试”，《说明》；半角标点: test, ok.'
    )
  })
  [void]$specs.Add(@{
    id = "zh_screenshot_02"; cls = "zh_screenshot"; shape = "lines"; kind = "1080p"
    w = 1920; h = 1080; fontPx = 22; lineH = 42; x = 80; y = 80
    lines = @(
      "系统通知",
      "扫描完成，共处理 1,234 个文件，失败 5 个。",
      "请检查「设置 → 索引」中的排除规则。",
      "上次扫描时间：2026 年 12 月 17 日 09:30",
      "点击此处查看失败明细，或导出为 CSV。"
    )
  })
  [void]$specs.Add(@{
    id = "zh_screenshot_03"; cls = "zh_screenshot"; shape = "lines"; kind = "1080p"
    w = 1920; h = 1080; fontPx = 15; lineH = 30; x = 80; y = 80
    lines = @(
      "// 计算文件哈希",
      "let digest = sha256(bytes); // 32 字节",
      "if (digest == expected) { return true; }",
      "// 中文注释：哈希用于去重与增量扫描",
      "const 索引版本 = 3;"
    )
  })

  # --- 2. 竖排中文 (900x1200, columns right-to-left, upright chars) ---------
  [void]$specs.Add(@{
    id = "vertical_01"; cls = "vertical"; shape = "vertical"; kind = "portrait"
    w = 900; h = 1200; fontPx = 44; charH = 56; colGap = 76; rightX = 780; topY = 90
    columns = @("春眠不觉晓", "处处闻啼鸟", "夜来风雨声", "花落知多少")
  })
  [void]$specs.Add(@{
    id = "vertical_02"; cls = "vertical"; shape = "vertical"; kind = "portrait"
    w = 900; h = 1200; fontPx = 44; charH = 56; colGap = 76; rightX = 780; topY = 90
    columns = @("风急天高猿啸哀", "渚清沙白鸟飞回", "无边落木萧萧下", "不尽长江滚滚来")
  })
  [void]$specs.Add(@{
    id = "vertical_03"; cls = "vertical"; shape = "vertical"; kind = "portrait"
    w = 900; h = 1200; fontPx = 44; charH = 56; colGap = 76; rightX = 780; topY = 90
    columns = @("床前明月光，", "疑是地上霜。", "举头望明月，", "低头思故乡。")
  })

  # --- 3. 表格截图 (1920x1080, 3 cols x 6 rows, header + numbers) ----------
  [void]$specs.Add(@{
    id = "table_01"; cls = "table"; shape = "table"; kind = "1080p"
    w = 1920; h = 1080; fontPx = 22; x0 = 80; y0 = 80; rowH = 70; colW = @(220, 260, 320)
    cells = @(
      @("姓名", "部门", "金额"),
      @("张三", "技术部", "12,345.00"),
      @("李四", "市场部", "9,876.50"),
      @("王五", "财务部", "1,234,567.89"),
      @("赵六", "人事部", "45.00"),
      @("孙七", "研发部", "87.50")
    )
  })
  [void]$specs.Add(@{
    id = "table_02"; cls = "table"; shape = "table"; kind = "1080p"
    w = 1920; h = 1080; fontPx = 22; x0 = 80; y0 = 80; rowH = 70; colW = @(140, 280, 240, 220)
    cells = @(
      @("序号", "产品", "单价", "库存"),
      @("1", "笔记本", "6,999.00", "128"),
      @("2", "显示器", "1,899.00", "56"),
      @("3", "键盘", "329.00", "430"),
      @("4", "鼠标", "159.00", "1,205")
    )
  })
  [void]$specs.Add(@{
    id = "table_03"; cls = "table"; shape = "table"; kind = "1080p"
    w = 1920; h = 1080; fontPx = 22; x0 = 80; y0 = 80; rowH = 70; colW = @(240, 300, 240)
    cells = @(
      @("城市", "人口", "占比"),
      @("北京", "21,893,000", "1.55%"),
      @("上海", "24,870,000", "1.76%"),
      @("广州", "18,676,000", "1.32%"),
      @("深圳", "17,560,000", "1.24%")
    )
  })

  # --- 4. 低对比度 (1920x1080, #777 on #8a8a8a, 16px) ----------------------
  [void]$specs.Add(@{
    id = "lowcontrast_01"; cls = "lowcontrast"; shape = "lines"; kind = "1080p"
    w = 1920; h = 1080; fontPx = 16; lineH = 34; x = 80; y = 80
    fg = @(119, 119, 119); bg = @(138, 138, 138)
    lines = @(
      "系统设置中的索引根目录必须为绝对路径。",
      "排除目录支持通配符，例如 build 与 node_modules。",
      "保存后需要重新扫描才能生效。"
    )
  })
  [void]$specs.Add(@{
    id = "lowcontrast_02"; cls = "lowcontrast"; shape = "lines"; kind = "1080p"
    w = 1920; h = 1080; fontPx = 16; lineH = 34; x = 80; y = 80
    fg = @(119, 119, 119); bg = @(138, 138, 138)
    lines = @(
      "通知中心会显示最近一次的扫描摘要。",
      "失败文件按扩展名聚合，可下钻查看单个文件。",
      "点击导出按钮生成 CSV 台账。",
      "台账包含路径、失败原因与失败时间。"
    )
  })
  [void]$specs.Add(@{
    id = "lowcontrast_03"; cls = "lowcontrast"; shape = "lines"; kind = "1080p"
    w = 1920; h = 1080; fontPx = 16; lineH = 34; x = 80; y = 80
    fg = @(119, 119, 119); bg = @(138, 138, 138)
    lines = @(
      "快捷键 Ctrl+Shift+F 打开全局搜索。",
      "结果列表支持键盘上下选择。",
      "按 Enter 打开文件所在位置。"
    )
  })

  # --- 5. A4 扫描件 (1654x2339 = A4 @200dpi, body 26px, multi-paragraph) ---
  [void]$specs.Add(@{
    id = "a4_scan_01"; cls = "a4_scan"; shape = "lines"; kind = "a4"
    w = 1654; h = 2339; fontPx = 26; lineH = 46; x = 140; y = 150
    lines = @(
      "索引与检索系统验收说明",
      "",
      "一、总则",
      "本说明用于验收离线全文检索系统在中文文档上的抽取质量。系统应能在无网络环境下完成扫描、",
      "索引与查询，并对无法解析的文件给出可读的失败原因。",
      "",
      "二、验收范围",
      "验收覆盖纯文本、Office 文档、PDF 与图片四类输入。中文样本不少于三十份，英文样本不少于",
      "十份。每份样本均需记录人工核对后的期望文本，作为准确率计算的基准。",
      "",
      "三、质量要求",
      "中文文档的字符准确率应不低于 95%，表格单元格的文本召回应不低于 90%，低对比度图片的",
      "召回应不低于 80%。竖排文本的阅读顺序应保持列内自上而下、列间自右向左。",
      "",
      "四、记录与归档",
      "所有测量结果写入 docs/benchmarks 目录，命令、版本号与样本清单必须同时归档。未实际执行",
      "的项目应标注「未出」，不得以估算值代替实测值。",
      "",
      "编制：质量组    日期：2026 年 12 月 17 日"
    )
  })

  return $specs
}

function Get-GroundTruth($spec) {
  switch ($spec.shape) {
    "lines"    { return (($spec.lines | Where-Object { $_ -ne "" }) -join "") }
    "vertical" { return ($spec.columns -join "") }
    "table"    { return (($spec.cells | ForEach-Object { $_ -join "" }) -join "") }
  }
  return ""
}

# ---------------------------------------------------------------------------
# Rendering
# ---------------------------------------------------------------------------

function Get-CjkFont([int]$px, [switch]$Bold) {
  if (-not $script:CjkFamilies) {
    $script:CjkFamilies = @((New-Object System.Drawing.Text.InstalledFontCollection).Families | ForEach-Object { $_.Name })
  }
  $pick = $null
  foreach ($cand in @("Microsoft YaHei", "SimSun", "SimHei", "Arial")) {
    if ($script:CjkFamilies -contains $cand) { $pick = $cand; break }
  }
  if (-not $pick) { $pick = "Arial" }
  $style = if ($Bold) { [System.Drawing.FontStyle]::Bold } else { [System.Drawing.FontStyle]::Regular }
  $family = New-Object System.Drawing.FontFamily($pick)
  return New-Object System.Drawing.Font($family, [single]$px, $style, [System.Drawing.GraphicsUnit]::Pixel)
}

function New-Canvas([int]$w, [int]$h, $bgRgb) {
  $bmp = New-Object System.Drawing.Bitmap($w, $h)
  $gfx = [System.Drawing.Graphics]::FromImage($bmp)
  $gfx.SmoothingMode    = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $gfx.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
  $gfx.Clear([System.Drawing.Color]::FromArgb($bgRgb[0], $bgRgb[1], $bgRgb[2]))
  return @{ Bitmap = $bmp; Gfx = $gfx }
}

# Single source of truth for table geometry: renderer, manifest and scorer must
# agree pixel-for-pixel, so none of them may recompute the grid on its own.
function Get-GridLines($spec) {
  $xLines = @($spec.x0)
  foreach ($cw in $spec.colW) { $xLines += ($xLines[-1] + $cw) }
  $yLines = @($spec.y0)
  for ($r = 0; $r -lt $spec.cells.Count; $r++) { $yLines += ($yLines[-1] + $spec.rowH) }
  return @{ xLines = $xLines; yLines = $yLines }
}

function Render-Sample($spec, [string]$pngPath) {
  $bg = if ($spec.bg) { $spec.bg } else { @(255, 255, 255) }
  $fg = if ($spec.fg) { $spec.fg } else { @(0, 0, 0) }
  $w  = if ($spec.w) { $spec.w } else { 1920 }
  $h  = if ($spec.h) { $spec.h } else { 1080 }

  $canvas = New-Canvas $w $h $bg
  $gfx    = $canvas.Gfx
  $font   = Get-CjkFont $spec.fontPx
  $brush  = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb($fg[0], $fg[1], $fg[2]))
  $sf     = New-Object System.Drawing.StringFormat

  try {
    switch ($spec.shape) {
      "lines" {
        $y = $spec.y
        foreach ($line in $spec.lines) {
          if ($line -ne "") { $gfx.DrawString($line, $font, $brush, [single]$spec.x, [single]$y) }
          $y += $spec.lineH
        }
      }
      "vertical" {
        $sf.Alignment = [System.Drawing.StringAlignment]::Center
        $x = $spec.rightX
        foreach ($col in $spec.columns) {
          $y = $spec.topY
          foreach ($ch in $col.ToCharArray()) {
            $rect = [System.Drawing.RectangleF]::new([single]($x - $spec.colGap / 2), [single]$y,
                                                     [single]$spec.colGap, [single]$spec.charH)
            $gfx.DrawString([string]$ch, $font, $brush, $rect, $sf)
            $y += $spec.charH
          }
          $x -= $spec.colGap
        }
      }
      "table" {
        $grid = Get-GridLines $spec
        $xLines = $grid.xLines; $yLines = $grid.yLines

        $pen = New-Object System.Drawing.Pen([System.Drawing.Color]::FromArgb($fg[0], $fg[1], $fg[2]), 2)
        foreach ($gx in $xLines) { $gfx.DrawLine($pen, [single]$gx, [single]$yLines[0], [single]$gx, [single]$yLines[-1]) }
        foreach ($gy in $yLines) { $gfx.DrawLine($pen, [single]$xLines[0], [single]$gy, [single]$xLines[-1], [single]$gy) }
        $pen.Dispose()

        for ($r = 0; $r -lt $spec.cells.Count; $r++) {
          for ($c = 0; $c -lt $spec.cells[$r].Count; $c++) {
            $gfx.DrawString($spec.cells[$r][$c], $font, $brush,
              [single]($xLines[$c] + 14), [single]($yLines[$r] + 12))
          }
        }
      }
    }
    $canvas.Bitmap.Save($pngPath, [System.Drawing.Imaging.ImageFormat]::Png)
  }
  finally {
    $sf.Dispose(); $brush.Dispose(); $font.Dispose()
    $gfx.Dispose(); $canvas.Bitmap.Dispose()
  }
}

# Optional: real screenshots/scans with a hand-written ground truth. One PNG +
# one .txt (one line per visual line) at the top level of -ExtraDir. They are
# scored as class "extra" for char accuracy + line recall and are reported
# separately — they never feed the four-item gate, because structure metrics
# (vertical order, table cell bands) need generator geometry.
function Get-ExtraSamples([string]$dir) {
  $recs = New-Object System.Collections.ArrayList
  if (-not $dir) { return $recs }
  if (-not (Test-Path -LiteralPath $dir)) { throw "ExtraDir not found: $dir" }
  foreach ($png in @(Get-ChildItem -LiteralPath $dir -Filter *.png | Sort-Object Name)) {
    $txt = [System.IO.Path]::ChangeExtension($png.FullName, ".txt")
    if (-not (Test-Path -LiteralPath $txt)) {
      Say ("extra: skip " + $png.Name + " (no sibling .txt ground truth)")
      continue
    }
    # ReadAllLines (not Get-Content): Get-Content decorates each line with ETS
    # provider note properties (PSPath/PSDrive/...), which ConvertTo-Json then
    # expands recursively and turns a ~13 KB manifest into hundreds of MB.
    $rawLines = [System.IO.File]::ReadAllLines($txt, [System.Text.Encoding]::UTF8)
    $lines = @($rawLines | Where-Object { $_.Trim() -ne "" })
    if ($lines.Count -eq 0) {
      Say ("extra: skip " + $png.Name + " (empty ground truth)")
      continue
    }
    [void]$recs.Add([pscustomobject][ordered]@{
      id = "extra_" + $png.BaseName; cls = "extra"; shape = "lines"; kind = "extra"
      image = $png.FullName; bytes = $png.Length
      text = ($lines -join ""); lines = $lines; columns = @(); cells = @(); grid = $null
    })
    Say ("extra sample " + $png.Name + " (" + $lines.Count + " ground-truth lines)")
  }
  return $recs
}

function New-Samples([string]$root) {
  $specs = Get-SampleSpecs
  $records = New-Object System.Collections.ArrayList
  foreach ($spec in $specs) {
    $dir = Join-Path $root $spec.cls
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $png = Join-Path $dir ($spec.id + ".png")
    Render-Sample $spec $png

    $rec = [ordered]@{
      id    = $spec.id
      cls   = $spec.cls
      shape = $spec.shape
      kind  = $spec.kind
      image = ($spec.cls + "/" + $spec.id + ".png")
      bytes = (Get-Item -LiteralPath $png).Length
      text  = (Get-GroundTruth $spec)
      lines = @()
      columns = @()
      cells = @()
      grid  = $null
    }
    switch ($spec.shape) {
      "lines" {
        $rec.lines = @($spec.lines | Where-Object { $_ -ne "" })
        $rec.width = $spec.w; $rec.height = $spec.h
      }
      "vertical" {
        $rec.columns = @($spec.columns)
        $rec.lines   = @($spec.columns)
        $rec.width   = $spec.w; $rec.height = $spec.h
      }
      "table" {
        $grid = Get-GridLines $spec
        $rec.cells = @($spec.cells)
        $rec.grid  = $grid
        $rec.width = $spec.w
        $rec.height = $spec.h
        $rec.lines = @($spec.cells | ForEach-Object { $_ -join " " })
      }
    }
    [void]$records.Add([pscustomobject]$rec)
    Say ("sample " + $spec.id + " -> " + $png + " (" + $rec.bytes + " B)")
  }
  return $records
}

# ---------------------------------------------------------------------------
# Text helpers
# ---------------------------------------------------------------------------

# Accuracy ignores whitespace and keeps every other character (so full-width vs
# half-width punctuation stays a real error). Documented in the benchmark doc.
function ConvertTo-NormText([string]$s) {
  if ($null -eq $s) { return "" }
  return ($s -replace '\s', '')
}

function Get-Levenshtein([string]$a, [string]$b) {
  $n = $a.Length; $m = $b.Length
  if ($n -eq 0) { return $m }
  if ($m -eq 0) { return $n }
  $prev = New-Object 'int[]' ($m + 1)
  $cur  = New-Object 'int[]' ($m + 1)
  for ($j = 0; $j -le $m; $j++) { $prev[$j] = $j }
  for ($i = 1; $i -le $n; $i++) {
    $cur[0] = $i
    $ca = $a[$i - 1]
    for ($j = 1; $j -le $m; $j++) {
      $cost = if ($ca -eq $b[$j - 1]) { 0 } else { 1 }
      $v = $prev[$j - 1] + $cost
      $d = $prev[$j] + 1
      if ($d -lt $v) { $v = $d }
      $ins = $cur[$j - 1] + 1
      if ($ins -lt $v) { $v = $ins }
      $cur[$j] = $v
    }
    $tmp = $prev; $prev = $cur; $cur = $tmp
  }
  return $prev[$m]
}

function Get-Similarity([string]$refNorm, [string]$hypNorm) {
  if ($refNorm.Length -eq 0) { return $null }
  return (1.0 - ((Get-Levenshtein $refNorm $hypNorm) / [double]$refNorm.Length))
}

function Get-CharAccuracy([string]$ref, [string]$hyp) {
  return (Get-Similarity (ConvertTo-NormText $ref) (ConvertTo-NormText $hyp))
}

function Get-Percentile($values, [double]$p) {
  $v = @($values | Where-Object { $null -ne $_ } | Sort-Object)
  if ($v.Count -eq 0) { return $null }
  if ($v.Count -eq 1) { return [double]$v[0] }
  $idx = ($v.Count - 1) * $p
  $lo = [int][Math]::Floor($idx); $hi = [int][Math]::Ceiling($idx)
  if ($lo -eq $hi) { return [double]$v[$lo] }
  return ([double]$v[$lo] + (([double]$v[$hi] - [double]$v[$lo]) * ($idx - $lo)))
}

# ---------------------------------------------------------------------------
# Tesseract TSV -> words / lines
# ---------------------------------------------------------------------------

function Read-TsvWords([string]$path) {
  $words = New-Object System.Collections.ArrayList
  if (-not (Test-Path -LiteralPath $path)) { return @() }
  foreach ($line in Get-Content -LiteralPath $path -Encoding UTF8) {
    if ([string]::IsNullOrWhiteSpace($line)) { continue }
    $f = $line -split "`t"
    if ($f.Count -lt 12) { continue }
    if ($f[0] -ne "5") { continue }
    [void]$words.Add([pscustomobject]@{
      Block  = [int]$f[2]; Par = [int]$f[3]; Line = [int]$f[4]; Word = [int]$f[5]
      Left   = [int]$f[6]; Top = [int]$f[7]; Width = [int]$f[8]; Height = [int]$f[9]
      Conf   = [double]$f[10]; Text = $f[11]
    })
  }
  return $words
}

function Get-TsvLines($words) {
  $order = New-Object System.Collections.ArrayList
  $map   = @{}
  foreach ($w in $words) {
    $k = "{0}/{1}/{2}" -f $w.Block, $w.Par, $w.Line
    if (-not $map.ContainsKey($k)) {
      $map[$k] = New-Object System.Collections.ArrayList
      [void]$order.Add($k)
    }
    [void]$map[$k].Add($w.Text)
  }
  $out = New-Object System.Collections.ArrayList
  foreach ($k in $order) { [void]$out.Add(($map[$k] -join " ")) }
  return $out
}

function Get-TsvText($words) { return ((Get-TsvLines $words) -join " ") }

# A tier is usable only when every invocation exited 0 AND the analysed TSV
# carries word-level rows. A wrong --tessdata-dir, a missing DLL or a crashed
# engine shows up here and must be reported as an environment/run error (未出)
# — never scored as char_acc 0, which would masquerade as "quality failed".
function Get-RunErrors([string]$id, $exitCodes, [string]$tsvPath) {
  $errs = New-Object System.Collections.ArrayList
  for ($i = 0; $i -lt $exitCodes.Count; $i++) {
    if ($exitCodes[$i] -ne 0) { [void]$errs.Add(("{0} run {1}: exit {2}" -f $id, ($i + 1), $exitCodes[$i])) }
  }
  $words = @(Read-TsvWords $tsvPath)
  if ($words.Count -eq 0) { [void]$errs.Add(("{0}: no word-level TSV output" -f $id)) }
  return @($errs)
}

# ---------------------------------------------------------------------------
# Metrics
# ---------------------------------------------------------------------------

function Measure-LineRecall($sample, $lineTexts) {
  $hits = 0
  $ratios = New-Object System.Collections.ArrayList
  foreach ($want in $sample.lines) {
    $wn = ConvertTo-NormText $want
    if ($wn.Length -eq 0) { continue }
    $best = 0.0
    foreach ($hyp in $lineTexts) {
      $r = Get-Similarity $wn (ConvertTo-NormText $hyp)
      if ($r -gt $best) { $best = $r }
    }
    [void]$ratios.Add($best)
    if ($best -ge 0.8) { $hits++ }
  }
  $total = $ratios.Count
  return @{
    line_recall = if ($total -gt 0) { $hits / [double]$total } else { $null }
    line_mean_ratio = if ($total -gt 0) { (($ratios | Measure-Object -Average).Average) } else { $null }
    lines_total = $total
    lines_hit   = $hits
  }
}

# A column counts as correct when its characters appear in order in the output
# AND its first character appears after the previous column's first character
# (right-to-left column order). Documented proxy: it needs no engine-specific
# bbox conventions.
function Measure-VerticalOrder($sample, [string]$hypNorm) {
  $columns = $sample.columns
  $firstPos = New-Object System.Collections.ArrayList
  $columnCharsInOrder = New-Object System.Collections.ArrayList
  foreach ($col in $columns) {
    $last = -1; $ok = $true; $first = -1
    foreach ($ch in $col.ToCharArray()) {
      $idx = $hypNorm.IndexOf($ch, [Math]::Max(0, $last + 1))
      if ($idx -lt 0) { $ok = $false; break }
      if ($first -lt 0) { $first = $idx }
      $last = $idx
    }
    [void]$firstPos.Add($first)
    [void]$columnCharsInOrder.Add($ok)
  }

  $orderOk = 0
  for ($i = 0; $i -lt $columns.Count; $i++) {
    $ok = $columnCharsInOrder[$i]
    if ($i -eq 0) {
      if ($firstPos[$i] -lt 0) { $ok = $false }
    } elseif ($ok -and ($firstPos[$i] -lt 0 -or $firstPos[$i - 1] -lt 0 -or $firstPos[$i] -le $firstPos[$i - 1])) {
      $ok = $false
    }
    if ($ok) { $orderOk++ }
  }
  return @{
    order_correct = if ($columns.Count -gt 0) { $orderOk / [double]$columns.Count } else { $null }
    columns_total = $columns.Count
    columns_ok    = $orderOk
  }
}

function Measure-Table($sample, $words) {
  $cells  = $sample.cells
  $xLines = $sample.grid.xLines
  $yLines = $sample.grid.yLines
  $rows   = $cells.Count
  $hit = 0; $total = 0; $ratioSum = 0.0
  $rowStuck = 0
  for ($r = 0; $r -lt $rows; $r++) {
    $rowMiss = $false
    for ($c = 0; $c -lt $cells[$r].Count; $c++) {
      $total++
      $x0 = $xLines[$c]; $x1 = $xLines[$c + 1]
      $y0 = $yLines[$r]; $y1 = $yLines[$r + 1]
      $in = @($words | Where-Object {
        $cx = $_.Left + ($_.Width / 2.0)
        $cy = $_.Top + ($_.Height / 2.0)
        ($cx -gt $x0) -and ($cx -lt $x1) -and ($cy -gt $y0) -and ($cy -lt $y1)
      })
      $got  = ConvertTo-NormText (($in | ForEach-Object { $_.Text }) -join " ")
      $want = ConvertTo-NormText $cells[$r][$c]
      if ($got -eq $want) { $hit++; $ratioSum += 1.0 }
      else {
        $rowMiss = $true
        $sim = Get-Similarity $want $got
        if ($null -ne $sim) { $ratioSum += $sim }
      }
    }
    if ($rowMiss) { $rowStuck++ }
  }

  # Words that straddle an inner vertical grid line: the engine glued two
  # adjacent columns into one token.
  $straddle = 0
  if ($xLines.Count -gt 2) {
    $inner = $xLines[1..($xLines.Count - 2)]
    foreach ($w in $words) {
      $l = $w.Left; $rt = $w.Left + $w.Width
      foreach ($gx in $inner) {
        if (($l -lt ($gx - 3)) -and ($rt -gt ($gx + 3))) { $straddle++; break }
      }
    }
  }

  return @{
    cell_recall  = if ($total -gt 0) { $hit / [double]$total } else { $null }
    cell_char_ratio = if ($total -gt 0) { $ratioSum / [double]$total } else { $null }
    cells_total  = $total
    cells_hit    = $hit
    straddle_words = $straddle
    rows_with_miss = $rowStuck
    rows_total   = $rows
  }
}

# Fraction of adjacent words (in the engine's own line order) whose (top,left)
# is non-decreasing: 1.0 means the bbox order is directly usable without a
# re-sort.
function Measure-BboxOrder($words) {
  if ($words.Count -lt 2) { return $null }
  $ok = 0; $pairs = 0
  for ($i = 1; $i -lt $words.Count; $i++) {
    $pairs++
    $prev = $words[$i - 1]; $cur = $words[$i]
    if (($cur.Top -gt $prev.Top) -or (($cur.Top -eq $prev.Top) -and ($cur.Left -ge $prev.Left))) { $ok++ }
  }
  return @{ agreement = $ok / [double]$pairs; pairs = $pairs }
}

function Measure-Sample($sample, $words) {
  $lineTexts = Get-TsvLines $words
  $hypText   = Get-TsvText $words
  $hypNorm   = ConvertTo-NormText $hypText
  $out = [ordered]@{
    id = $sample.id; cls = $sample.cls
    char_acc = (Get-CharAccuracy $sample.text $hypText)
    word_count = $words.Count
  }

  $conf = @($words | ForEach-Object { $_.Conf } | Where-Object { $_ -ge 0 })
  $out.conf_mean = if ($conf.Count -gt 0) { ($conf | Measure-Object -Average).Average } else { $null }
  $out.conf_p10  = Get-Percentile $conf 0.10
  $out.conf_p50  = Get-Percentile $conf 0.50
  $out.conf_p90  = Get-Percentile $conf 0.90
  $out.conf_below60 = if ($conf.Count -gt 0) { (@($conf | Where-Object { $_ -lt 60 }).Count / [double]$conf.Count) } else { $null }

  $bbox = Measure-BboxOrder $words
  $out.bbox_order_agreement = if ($bbox) { $bbox.agreement } else { $null }

  switch ($sample.cls) {
    "vertical" {
      $v = Measure-VerticalOrder $sample $hypNorm
      $out.vertical_order = $v.order_correct
      $out.vertical_columns_ok = $v.columns_ok
      $out.vertical_columns_total = $v.columns_total
      $lr = Measure-LineRecall $sample $lineTexts
      $out.line_recall = $lr.line_recall
    }
    "table" {
      $tbl = Measure-Table $sample $words
      $out.cell_recall = $tbl.cell_recall
      $out.cell_char_ratio = $tbl.cell_char_ratio
      $out.cells_hit = $tbl.cells_hit
      $out.cells_total = $tbl.cells_total
      $out.straddle_words = $tbl.straddle_words
      $out.rows_with_miss = $tbl.rows_with_miss
    }
    "lowcontrast" {
      $lr = Measure-LineRecall $sample $lineTexts
      $out.line_recall = $lr.line_recall
      $out.line_mean_ratio = $lr.line_mean_ratio
      $out.lines_hit = $lr.lines_hit
      $out.lines_total = $lr.lines_total
    }
    default {
      $lr = Measure-LineRecall $sample $lineTexts
      $out.line_recall = $lr.line_recall
    }
  }
  return $out
}

# ---------------------------------------------------------------------------
# Tesseract runner (wall clock + polled peak working set)
# ---------------------------------------------------------------------------

function Invoke-TesseractRun([string]$exe, [string]$img, [string]$outBase, [string]$tessdata) {
  $argLine = '"{0}" "{1}" -l {2} --tessdata-dir "{3}" --psm 3 tsv' -f $img, $outBase, $script:Langs, $tessdata
  $stdout = "$outBase.stdout.txt"
  $stderr = "$outBase.stderr.txt"

  # System.Diagnostics.Process (not Start-Process -PassThru): Windows PowerShell
  # 5.1 leaves `$proc.ExitCode` empty on Start-Process results, which would turn
  # a non-zero engine exit into a blank code. Async readers drain the pipes so a
  # verbose engine cannot deadlock while we poll the peak working set.
  $psi = New-Object System.Diagnostics.ProcessStartInfo
  $psi.FileName = $exe
  $psi.Arguments = $argLine
  $psi.UseShellExecute = $false
  $psi.CreateNoWindow = $true
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  $proc = New-Object System.Diagnostics.Process
  $proc.StartInfo = $psi

  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  try { [void]$proc.Start() }
  catch {
    $sw.Stop()
    Write-Utf8 $stdout ""
    Write-Utf8 $stderr ("failed to start: " + $_.Exception.Message)
    return @{ exit_code = -1; ms = 0.0; peak_mb = 0.0; tsv = "$outBase.tsv"; stderr = $stderr }
  }
  $outTask = $proc.StandardOutput.ReadToEndAsync()
  $errTask = $proc.StandardError.ReadToEndAsync()
  $peak = 0L
  while (-not $proc.HasExited) {
    try {
      $proc.Refresh()
      if ($proc.PeakWorkingSet64 -gt $peak) { $peak = $proc.PeakWorkingSet64 }
    } catch { }
    Start-Sleep -Milliseconds 10
  }
  $proc.WaitForExit()
  $sw.Stop()
  $exitCode = $proc.ExitCode
  $proc.Dispose()

  $outText = ""; $errText = ""
  try { $outText = $outTask.GetAwaiter().GetResult() } catch { }
  try { $errText = $errTask.GetAwaiter().GetResult() } catch { }
  Write-Utf8 $stdout $outText
  Write-Utf8 $stderr $errText

  return @{
    exit_code = $exitCode
    ms        = [Math]::Round($sw.Elapsed.TotalMilliseconds, 1)
    peak_mb   = [Math]::Round($peak / 1MB, 1)
    tsv       = "$outBase.tsv"
    stderr    = $stderr
  }
}

function Test-TessdataDir([string]$dir, [string]$label) {
  if (-not $dir) { return @{ ok = $false; reason = "$label 未提供" } }
  if (-not (Test-Path -LiteralPath $dir)) { return @{ ok = $false; reason = "$label 目录不存在: $dir" } }
  $need = @("chi_sim.traineddata", "chi_sim_vert.traineddata", "eng.traineddata")
  $missing = @($need | Where-Object { -not (Test-Path -LiteralPath (Join-Path $dir $_)) })
  if ($missing.Count -gt 0) { return @{ ok = $false; reason = "$label 缺少模型: $($missing -join ', ')" } }
  $bytes = @{}
  foreach ($n in $need) { $bytes[$n] = (Get-Item -LiteralPath (Join-Path $dir $n)).Length }
  $sum = ($bytes.Values | Measure-Object -Sum).Sum
  return @{ ok = $true; model_bytes = $bytes; model_total_bytes = $sum }
}

function Get-TierMetrics($samples, [string]$tier, [string]$exe, [string]$tessdata, [string]$runRoot, [int]$runs) {
  $dir = Join-Path $runRoot $tier
  New-Item -ItemType Directory -Force -Path $dir | Out-Null

  $perImage = New-Object System.Collections.ArrayList
  $latencies = New-Object System.Collections.ArrayList       # 1920x1080 images only
  $latenciesPortrait = New-Object System.Collections.ArrayList
  $latenciesA4 = New-Object System.Collections.ArrayList
  $tierErrors = New-Object System.Collections.ArrayList

  foreach ($s in $samples) {
    $img = if ([System.IO.Path]::IsPathRooted($s.image)) { $s.image } else { Join-Path $OutDir $s.image }
    $ms = New-Object System.Collections.ArrayList
    $imgPeaks = New-Object System.Collections.ArrayList
    $tsvForMetrics = $null
    $exitCodes = @()
    for ($r = 1; $r -le $runs; $r++) {
      $base = Join-Path $dir ($s.id + "-r" + $r)
      $res = Invoke-TesseractRun $exe $img $base $tessdata
      $exitCodes += $res.exit_code
      [void]$ms.Add($res.ms)
      [void]$imgPeaks.Add($res.peak_mb)
      if ($r -eq 1) { $tsvForMetrics = $res.tsv }
      if ($res.exit_code -ne 0) { Say ("  ! " + $tier + "/" + $s.id + " run " + $r + " exit=" + $res.exit_code) }
    }
    $words = Read-TsvWords $tsvForMetrics
    foreach ($e in (Get-RunErrors $s.id $exitCodes $tsvForMetrics)) { [void]$tierErrors.Add($e) }
    $m = Measure-Sample $s $words
    $m.latency_ms_median = Get-Percentile $ms 0.5
    $m.latency_ms_min    = ($ms | Measure-Object -Minimum).Minimum
    $m.latency_ms_max    = ($ms | Measure-Object -Maximum).Maximum
    $m.peak_mb_max       = ($imgPeaks | Measure-Object -Maximum).Maximum
    $m.exit_codes        = $exitCodes
    [void]$perImage.Add([pscustomobject]$m)
    foreach ($v in $ms) {
      if ($s.kind -eq "a4") { [void]$latenciesA4.Add($v) }
      elseif ($s.kind -eq "1080p") { [void]$latencies.Add($v) }
      elseif ($s.kind -eq "portrait") { [void]$latenciesPortrait.Add($v) }
    }
    Say ("  " + $tier + " " + $s.id + " acc=" + $(if ($null -ne $m.char_acc) { [Math]::Round($m.char_acc, 4) } else { "n/a" }) +
         " median=" + [Math]::Round($m.latency_ms_median, 1) + "ms")
  }

  # class aggregates
  $agg = [ordered]@{}
  foreach ($cls in @("zh_screenshot", "vertical", "table", "lowcontrast", "a4_scan", "extra")) {
    $rows = @($perImage | Where-Object { $_.cls -eq $cls })
    if ($rows.Count -eq 0) { continue }
    $accVals  = @($rows | ForEach-Object { $_.char_acc } | Where-Object { $null -ne $_ })
    $ordVals  = @($rows | ForEach-Object { $_.vertical_order } | Where-Object { $null -ne $_ })
    $recVals  = @($rows | ForEach-Object { $_.cell_recall } | Where-Object { $null -ne $_ })
    $lrVals   = @($rows | ForEach-Object { $_.line_recall } | Where-Object { $null -ne $_ })
    $strVals  = @($rows | ForEach-Object { $_.straddle_words } | Where-Object { $null -ne $_ })
    $confAll  = @($rows | ForEach-Object { $_.conf_p50 } | Where-Object { $null -ne $_ })
    $agg[$cls] = [ordered]@{
      images = $rows.Count
      char_acc       = if ($accVals.Count -gt 0) { ($accVals | Measure-Object -Average).Average } else { $null }
      vertical_order = if ($ordVals.Count -gt 0) { ($ordVals | Measure-Object -Average).Average } else { $null }
      cell_recall    = if ($recVals.Count -gt 0) { ($recVals | Measure-Object -Average).Average } else { $null }
      line_recall    = if ($lrVals.Count -gt 0) { ($lrVals | Measure-Object -Average).Average } else { $null }
      straddle_words_total = if ($strVals.Count -gt 0) { ($strVals | Measure-Object -Sum).Sum } else { $null }
      conf_p50_mean  = if ($confAll.Count -gt 0) { ($confAll | Measure-Object -Average).Average } else { $null }
      bbox_order_agreement = (($rows | ForEach-Object { $_.bbox_order_agreement } | Where-Object { $null -ne $_ }) | Measure-Object -Average).Average
    }
  }

  return [ordered]@{
    ran = $true
    valid = ($tierErrors.Count -eq 0)
    errors = @($tierErrors)
    tessdata_dir = $tessdata
    samples_scored = $perImage.Count
    per_image = @($perImage)
    classes = $agg
    latency_1080p_p50_ms = Get-Percentile $latencies 0.5
    latency_1080p_max_ms = ($latencies | Measure-Object -Maximum).Maximum
    latency_portrait_p50_ms = Get-Percentile $latenciesPortrait 0.5
    latency_a4_p50_ms    = Get-Percentile $latenciesA4 0.5
    peak_mb_max          = ((@($perImage) | ForEach-Object { $_.peak_mb_max } | Where-Object { $null -ne $_ }) | Measure-Object -Maximum).Maximum
  }
}

# ---------------------------------------------------------------------------
# Verdict (pre-declared in #322 / #318 item 5)
# ---------------------------------------------------------------------------

$script:GateDefs = @(
  @{ key = "zh_screenshot.char_acc";     cls = "zh_screenshot"; field = "char_acc";       op = "ge"; value = 0.95; label = "中文截图字符准确率" },
  @{ key = "vertical.vertical_order";    cls = "vertical";      field = "vertical_order";  op = "ge"; value = 0.80; label = "竖排阅读顺序正确率" },
  @{ key = "table.cell_recall";          cls = "table";         field = "cell_recall";     op = "ge"; value = 0.90; label = "表格单元格文本召回" },
  @{ key = "table.straddle_words_total"; cls = "table";         field = "straddle_words_total"; op = "eq"; value = 0; label = "表格相邻列粘连词数" },
  @{ key = "lowcontrast.line_recall";    cls = "lowcontrast";   field = "line_recall";     op = "ge"; value = 0.80; label = "低对比度召回" }
)

function Get-TierVerdict($tierResult) {
  $rows = New-Object System.Collections.ArrayList
  $qualityPass = $true
  foreach ($g in $script:GateDefs) {
    $clsAgg = $tierResult.classes[$g.cls]
    $val = if ($clsAgg) { $clsAgg[$g.field] } else { $null }
    $ok = $false
    if ($null -ne $val) {
      if ($g.op -eq "ge") { $ok = ($val -ge $g.value) } else { $ok = ($val -eq $g.value) }
    }
    if (-not $ok) { $qualityPass = $false }
    [void]$rows.Add([pscustomobject]@{
      check = $g.label; key = $g.key; value = $val; threshold = $g.value; op = $g.op; pass = $ok
    })
  }
  # The 1080p P50 target is a threshold in its own right (§5), so a tier only
  # passes when it clears both the quality items and the latency gate.
  $latOk = $false
  if ($null -ne $tierResult.latency_1080p_p50_ms) { $latOk = ($tierResult.latency_1080p_p50_ms -le $script:LatencyGateMs) }
  return @{
    quality_pass = $qualityPass
    pass         = ($qualityPass -and $latOk)
    checks       = @($rows)
    latency_pass = $latOk
    latency_p50  = $tierResult.latency_1080p_p50_ms
    latency_gate_ms = $script:LatencyGateMs
  }
}

# Pre-declared decision rule (#322 step 4 / doc §6). A tier is "usable" only
# when it actually ran AND every invocation exited 0 with word-level output
# (Get-RunErrors): an engine/environment error is 未出, never a 0-accuracy
# failure. A tier that never ran is 未出 — it is never a pass and never turns
# into "both tiers failed" -> escalate. A tier whose quality items pass but
# whose 1080p P50 misses the latency gate gets its own pending branch; #318
# has no engine-swap ruling for that case, so it must not be called a quality
# failure.
function Get-Decision($verdicts, $tiers) {
  $fastUsable = [bool]($tiers.Contains("fast") -and $tiers["fast"].ran -and $tiers["fast"].valid)
  $bestUsable = [bool]($tiers.Contains("best") -and $tiers["best"].ran -and $tiers["best"].valid)
  $fastV = if ($fastUsable) { $verdicts["fast"] } else { $null }
  $bestV = if ($bestUsable) { $verdicts["best"] } else { $null }
  $fastPass = [bool]($fastV -and $fastV.pass)
  $bestPass = [bool]($bestV -and $bestV.pass)
  $fastLatencyOnly = [bool]($fastV -and $fastV.quality_pass -and (-not $fastV.latency_pass))
  $bestLatencyOnly = [bool]($bestV -and $bestV.quality_pass -and (-not $bestV.latency_pass))

  $stateOf = {
    param([string]$k, [bool]$usable, $v)
    if ($usable) {
      if ($v.quality_pass -and (-not $v.latency_pass)) {
        return ($k + " 质量项达标但 1080p P50 未过 " + $script:LatencyGateMs + " ms")
      }
      if ($v.quality_pass) { return ($k + " 已实测达标") }
      return ($k + " 已实测质量未达标")
    }
    $t = if ($tiers.Contains($k)) { $tiers[$k] } else { $null }
    if ($t -and $t.ran) {
      $firstErr = if ($t.errors -and $t.errors.Count -gt 0) { [string]$t.errors[0] } else { "无有效输出" }
      return ($k + " 运行错误/未出（" + $firstErr + "）")
    }
    $why = if ($t -and $t.reason) { [string]$t.reason } else { "未运行" }
    return ($k + " 未出（" + $why + "）")
  }

  $decision = "未出"
  $text = ""
  if ($fastPass) {
    $decision = "tessdata_fast"
    $text = "验收口径定为 tessdata_fast 档（四项质量阈值全达标，1080p P50 ≤ $($script:LatencyGateMs) ms）"
  } elseif ($bestPass) {
    $decision = "tessdata_best"
    $fastState = & $stateOf "fast" $fastUsable $fastV
    $bestBytes = $tiers["best"].model_total_bytes
    if ($tiers.Contains("fast") -and $tiers["fast"].model_total_bytes) {
      $cost = "模型体积代价 " + ($bestBytes - $tiers["fast"].model_total_bytes) + " B（fast " +
              $tiers["fast"].model_total_bytes + " B → best " + $bestBytes + " B）"
    } else {
      $cost = "模型体积代价 " + $bestBytes + " B（best 三件套合计；fast 未出无基线）"
    }
    $text = "验收口径定为 tessdata_best 档（" + $fastState + "；best 四项质量阈值 + 延迟达标）；" + $cost
  } elseif ($fastUsable -and $bestUsable -and ($fastLatencyOnly -or $bestLatencyOnly)) {
    $decision = "pending_latency"
    $text = "未定档（延迟未过）：" + (& $stateOf "fast" $fastUsable $fastV) + "；" + (& $stateOf "best" $bestUsable $bestV) +
            "。spec 没有「质量达标仅延迟未过」的换引擎分支，不自动回 #318 改评"
  } elseif ($fastUsable -and $bestUsable) {
    $decision = "escalate"
    $text = "两档质量阈值均未达标 → 回 #318 改评第二引擎（Paddle，须先闭合许可）"
  } elseif ($fastLatencyOnly -or $bestLatencyOnly) {
    $decision = "pending_latency"
    $text = "未定档（延迟未过）：" + (& $stateOf "fast" $fastUsable $fastV) + "；" + (& $stateOf "best" $bestUsable $bestV) +
            "。另一档未出，不自动回 #318 改评，待补齐后重跑"
  } else {
    $decision = "未出"
    $text = "未出：无法判档（" + (& $stateOf "fast" $fastUsable $fastV) + "；" + (& $stateOf "best" $bestUsable $bestV) + "）"
  }
  return @{ decision = $decision; text = $text }
}

# ---------------------------------------------------------------------------
# Self-test: proves the scoring pipeline on synthetic TSV, no tesseract needed
# ---------------------------------------------------------------------------

function New-FakeTsv($spec, [string]$path, [switch]$Degraded) {
  $sb = New-Object System.Text.StringBuilder
  [void]$sb.AppendLine("level`tpage_num`tblock_num`tpar_num`tline_num`tword_num`tleft`ttop`twidth`theight`tconf`ttext")
  $emit = {
    param($lineNo, $left, $top, $w, $h, $text)
    [void]$sb.AppendLine(("5`t1`t1`t1`t{0}`t1`t{1}`t{2}`t{3}`t{4}`t90`t{5}" -f $lineNo, $left, $top, $w, $h, $text))
  }

  switch ($spec.shape) {
    "lines" {
      $i = 0
      foreach ($ln in $spec.lines) {
        if ($ln -eq "") { continue }
        $i++
        $t = $ln
        if ($Degraded -and $i -eq 1) { $t = $t.Substring(1) }
        & $emit $i 10 (10 + $i * 40) 400 30 $t
      }
    }
    "vertical" {
      $i = 0
      $cols = @($spec.columns)
      if ($Degraded -and $cols.Count -ge 2) { $tmp = $cols[0]; $cols[0] = $cols[1]; $cols[1] = $tmp }
      foreach ($col in $cols) {
        $i++
        $x = $spec.rightX - (($i - 1) * $spec.colGap)
        & $emit $i $x 10 $spec.colGap ($col.Length * $spec.charH) $col
      }
    }
    "table" {
      $grid = Get-GridLines $spec
      $xLines = $grid.xLines; $yLines = $grid.yLines
      for ($r = 0; $r -lt $spec.cells.Count; $r++) {
        for ($c = 0; $c -lt $spec.cells[$r].Count; $c++) {
          $left  = $xLines[$c] + 6
          $width = ($xLines[$c + 1] - $xLines[$c]) - 12
          if ($Degraded -and $r -eq 1 -and $c -eq 0) {
            $left  = $xLines[1] - 40
            $width = 80 + ($xLines[1] - $xLines[0])
          }
          & $emit ($r + 1) $left ($yLines[$r] + 6) $width ($spec.rowH - 12) $spec.cells[$r][$c]
        }
      }
    }
  }
  Write-Utf8 $path $sb.ToString()
}

function Invoke-SelfTest {
  $root = Join-Path $OutDir "selftest"
  New-Item -ItemType Directory -Force -Path $root | Out-Null
  $script:LogPath = Join-Path $root "selftest.log"
  Set-Content -LiteralPath $script:LogPath -Value "" -Encoding UTF8

  function Check($name, $cond, $detail) {
    if ($cond) { Say ("SELFTEST ok   " + $name + "  " + $detail) }
    else { Say ("SELFTEST FAIL " + $name + "  " + $detail); $script:SelfTestFails++ }
  }
  $script:SelfTestFails = 0

  Say "self-test root: $root"
  $samples = @(New-Samples $root)
  Check "sample count" ($samples.Count -eq 13) ("got " + $samples.Count + " (expected 13)")
  foreach ($cls in @("zh_screenshot", "vertical", "table", "lowcontrast", "a4_scan")) {
    $n = @($samples | Where-Object { $_.cls -eq $cls }).Count
    $want = if ($cls -eq "a4_scan") { 1 } else { 3 }
    Check ("class " + $cls) ($n -eq $want) ("got " + $n + " expected " + $want)
  }
  $tiny = @($samples | Where-Object { $_.bytes -lt 2000 })
  Check "images non-trivial" ($tiny.Count -eq 0) ("small: " + (($tiny | ForEach-Object { $_.id }) -join ","))

  # extra real-sample path: one PNG + sibling .txt ground truth
  $extraDir = Join-Path $root "extra"
  New-Item -ItemType Directory -Force -Path $extraDir | Out-Null
  Copy-Item -LiteralPath (Join-Path $root "zh_screenshot\zh_screenshot_01.png") -Destination (Join-Path $extraDir "real_01.png") -Force
  Write-Utf8 (Join-Path $extraDir "real_01.txt") "第一行人工转录。`r`n第二行人工转录。"
  $extras = @(Get-ExtraSamples $extraDir)
  Check "extra sample discovered" ($extras.Count -eq 1) ("got " + $extras.Count)
  Check "extra ground truth joined" ($extras[0].text -eq "第一行人工转录。第二行人工转录。") ("text=" + $extras[0].text)
  $em = Measure-Sample $extras[0] (Read-TsvWords (Join-Path $root "zh_screenshot_01-perfect.tsv"))
  Check "extra sample scores" ($null -ne $em.char_acc) ("char_acc=" + $em.char_acc)
  # the -ExtraDir merge path in main is an array concatenation (PS 5.1 arrays
  # have no .Add); assert it keeps every record instead of throwing.
  $merged = @($samples) + @($extras)
  Check "extra merge keeps all samples" ($merged.Count -eq 14) ("merged=" + $merged.Count)
  $mergedJson = ($merged | ConvertTo-Json -Depth 8)
  Check "manifest json stays plain and small" (($mergedJson.Length -lt 200000) -and ($mergedJson -notmatch 'PSPath')) ("chars=" + $mergedJson.Length)

  $specs = @{}
  foreach ($sp in (Get-SampleSpecs)) { $specs[$sp.id] = $sp }

  # --- perfect engine: every metric must be 1.0 / 0 ---
  foreach ($s in $samples) {
    $spec = $specs[$s.id]
    $tsv = Join-Path $root ($s.id + "-perfect.tsv")
    New-FakeTsv $spec $tsv
    $words = Read-TsvWords $tsv
    $m = Measure-Sample $s $words
    Check ("perfect " + $s.id + " char_acc") ([Math]::Abs($m.char_acc - 1.0) -lt 1e-9) ("acc=" + $m.char_acc)
    if ($s.cls -eq "vertical") {
      Check ("perfect " + $s.id + " order") ([Math]::Abs($m.vertical_order - 1.0) -lt 1e-9) ("order=" + $m.vertical_order)
    }
    if ($s.cls -eq "table") {
      Check ("perfect " + $s.id + " recall") ([Math]::Abs($m.cell_recall - 1.0) -lt 1e-9) ("recall=" + $m.cell_recall)
      Check ("perfect " + $s.id + " straddle") ($m.straddle_words -eq 0) ("straddle=" + $m.straddle_words)
    }
    if ($s.cls -eq "lowcontrast") {
      Check ("perfect " + $s.id + " line recall") ([Math]::Abs($m.line_recall - 1.0) -lt 1e-9) ("recall=" + $m.line_recall)
    }
  }

  # --- degraded engine: each metric must move in the documented direction ---
  $s = @($samples | Where-Object { $_.id -eq "zh_screenshot_01" })[0]
  $tsv = Join-Path $root "zh_screenshot_01-degraded.tsv"
  New-FakeTsv $specs["zh_screenshot_01"] $tsv -Degraded
  $m = Measure-Sample $s (Read-TsvWords $tsv)
  $refLen = (ConvertTo-NormText $s.text).Length
  $want = 1.0 - (1.0 / $refLen)
  Check "degraded char_acc" ([Math]::Abs($m.char_acc - $want) -lt 1e-9) ("acc=" + $m.char_acc + " want=" + $want)

  $s = @($samples | Where-Object { $_.id -eq "vertical_01" })[0]
  $tsv = Join-Path $root "vertical_01-degraded.tsv"
  New-FakeTsv $specs["vertical_01"] $tsv -Degraded
  $m = Measure-Sample $s (Read-TsvWords $tsv)
  Check "degraded vertical order" ($m.vertical_order -lt 1.0) ("order=" + $m.vertical_order)

  $s = @($samples | Where-Object { $_.id -eq "table_01" })[0]
  $tsv = Join-Path $root "table_01-degraded.tsv"
  New-FakeTsv $specs["table_01"] $tsv -Degraded
  $m = Measure-Sample $s (Read-TsvWords $tsv)
  Check "degraded table recall" ($m.cell_recall -lt 1.0) ("recall=" + $m.cell_recall)
  Check "degraded table straddle" ($m.straddle_words -gt 0) ("straddle=" + $m.straddle_words)

  # --- run validity: non-zero exit / empty TSV is an environment error (未出),
  #     never a 0-accuracy quality failure ---
  $okTsv = Join-Path $root "zh_screenshot_01-perfect.tsv"
  $runErrs = @(Get-RunErrors "s1" @(0, 0, 0) $okTsv)
  Check "run validity clean" ($runErrs.Count -eq 0) ("errors=" + $runErrs.Count)
  $runErrs = @(Get-RunErrors "s1" @(0, 1, 0) $okTsv)
  Check "run validity nonzero exit" (($runErrs.Count -eq 1) -and ($runErrs[0] -match "exit 1")) ("errors=" + ($runErrs -join "; "))
  $emptyTsv = Join-Path $root "empty.tsv"
  Write-Utf8 $emptyTsv ("level`tpage_num`tblock_num`tpar_num`tline_num`tword_num`tleft`ttop`twidth`theight`tconf`ttext`r`n")
  $runErrs = @(Get-RunErrors "s1" @(0) $emptyTsv)
  Check "run validity empty tsv" (($runErrs.Count -eq 1) -and ($runErrs[0] -match "no word-level TSV")) ("errors=" + ($runErrs -join "; "))

  # --- verdict rule on synthetic tiers ---
  $makeTier = {
    param($zh, $vert, $tab, $strad, $low, $latency = 1200)
    @{
      classes = @{
        zh_screenshot = @{ char_acc = $zh }
        vertical      = @{ vertical_order = $vert }
        table         = @{ cell_recall = $tab; straddle_words_total = $strad }
        lowcontrast   = @{ line_recall = $low }
      }
      latency_1080p_p50_ms = $latency
    }
  }
  $verdict = Get-TierVerdict (& $makeTier 0.96 0.85 0.92 0 0.85)
  Check "verdict all-pass" ($verdict.pass -and $verdict.quality_pass -and $verdict.latency_pass) ("pass=" + $verdict.pass)
  $verdict = Get-TierVerdict (& $makeTier 0.96 0.85 0.92 0 0.85 2500)
  Check "verdict latency-fail blocks pass" ((-not $verdict.pass) -and $verdict.quality_pass -and (-not $verdict.latency_pass)) ("pass=" + $verdict.pass + " quality=" + $verdict.quality_pass)
  $verdict = Get-TierVerdict (& $makeTier 0.94 0.85 0.92 0 0.85)
  Check "verdict zh-fail" (-not $verdict.pass) ("pass=" + $verdict.pass)
  $verdict = Get-TierVerdict (& $makeTier 0.96 0.85 0.92 2 0.85)
  Check "verdict straddle-fail" (-not $verdict.pass) ("pass=" + $verdict.pass)
  $verdict = Get-TierVerdict (& $makeTier 0.96 0.85 0.92 0 0.79)
  Check "verdict lowcontrast-fail" (-not $verdict.pass) ("pass=" + $verdict.pass)

  # --- pre-declared decision rule: a tier that never ran / errored is 未出,
  #     never a pass and never an escalate; latency-only gets its own branch ---
  $tierStub = {
    param([bool]$fastRan, [bool]$bestRan, [bool]$fastValid = $true, [bool]$bestValid = $true, [int]$fastBytes = 4000, [int]$bestBytes = 6000)
    $st = [ordered]@{
      fast = @{ ran = $fastRan; valid = $fastValid; model_total_bytes = $fastBytes }
      best = @{ ran = $bestRan; valid = $bestValid; model_total_bytes = $bestBytes }
    }
    return $st
  }
  $passV = @{ pass = $true;  quality_pass = $true;  latency_pass = $true }
  $failV = @{ pass = $false; quality_pass = $false; latency_pass = $true }
  $latFailV = @{ pass = $false; quality_pass = $true; latency_pass = $false }

  $d = Get-Decision @{ fast = $passV } (& $tierStub $true $false)
  Check "decision fast-pass" ($d.decision -eq "tessdata_fast") ("decision=" + $d.decision)
  $d = Get-Decision @{ fast = $passV; best = $passV } (& $tierStub $true $true)
  Check "decision fast-beats-best" ($d.decision -eq "tessdata_fast") ("decision=" + $d.decision)
  $d = Get-Decision @{ best = $passV } (& $tierStub $false $true)
  Check "decision best-only pass is best" (($d.decision -eq "tessdata_best") -and ($d.text -match "fast 未出")) ("decision=" + $d.decision + " text=" + $d.text)
  $d = Get-Decision @{ fast = $failV } (& $tierStub $true $false)
  Check "decision fast-fail best-not-run is 未出" ($d.decision -eq "未出") ("decision=" + $d.decision)
  $d = Get-Decision @{ fast = $failV } (& $tierStub $true $false $false $true)
  Check "decision invalid-fast best-not-run is 未出" ($d.decision -eq "未出") ("decision=" + $d.decision)
  $d = Get-Decision @{ fast = $failV } (& $tierStub $true $true $false $true)
  Check "decision invalid-fast best-fail is 未出 not escalate" ($d.decision -eq "未出") ("decision=" + $d.decision)
  $d = Get-Decision @{ fast = $failV; best = $passV } (& $tierStub $true $true)
  Check "decision only-best-pass" (($d.decision -eq "tessdata_best") -and ($d.text -match "fast 已实测质量未达标")) ("decision=" + $d.decision + " text=" + $d.text)
  $d = Get-Decision @{ fast = $failV; best = $failV } (& $tierStub $true $true)
  Check "decision both-fail escalates" ($d.decision -eq "escalate") ("decision=" + $d.decision)
  $d = Get-Decision @{} (& $tierStub $false $false)
  Check "decision none-ran is 未出" ($d.decision -eq "未出") ("decision=" + $d.decision)
  $d = Get-Decision @{ fast = $latFailV; best = $failV } (& $tierStub $true $true)
  Check "decision latency-only is pending_latency" ($d.decision -eq "pending_latency") ("decision=" + $d.decision)
  Check "decision pending_latency never claims both failed" ($d.text -notmatch "两档") ("text=" + $d.text)
  $d = Get-Decision @{ fast = $latFailV; best = $latFailV } (& $tierStub $true $true)
  Check "decision both latency-only is pending_latency" ($d.decision -eq "pending_latency") ("decision=" + $d.decision)
  $d = Get-Decision @{ fast = $latFailV; best = $passV } (& $tierStub $true $true)
  Check "decision fast latency-fail best-pass is best" ($d.decision -eq "tessdata_best") ("decision=" + $d.decision)
  $d = Get-Decision @{ fast = $latFailV } (& $tierStub $true $false)
  Check "decision fast latency-only best-not-run is pending_latency" ($d.decision -eq "pending_latency") ("decision=" + $d.decision + " text=" + $d.text)

  if ($script:SelfTestFails -gt 0) {
    Say ("SELFTEST RESULT: FAIL (" + $script:SelfTestFails + " check(s))")
    exit 1
  }
  Say "SELFTEST RESULT: PASS"
  exit 0
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$script:LogPath = Join-Path $OutDir "spike.log"
Set-Content -LiteralPath $script:LogPath -Value "" -Encoding UTF8

if ($SelfTest) { Invoke-SelfTest }

if ($Runs -lt 1) { throw "-Runs must be >= 1" }

Say "OutDir=$OutDir"
$samples = @(New-Samples $OutDir)
if ($ExtraDir) {
  Say "ExtraDir=$ExtraDir"
  $samples += @(Get-ExtraSamples $ExtraDir)
}
$manifestPath = Join-Path $OutDir "manifest.json"
Write-Utf8 $manifestPath (($samples | ConvertTo-Json -Depth 8))

if ($GenerateOnly) {
  Say "GenerateOnly: $($samples.Count) samples + ground truth under $OutDir; nothing was measured."
  Say "Eyeball every PNG (no tofu boxes, no clipped glyphs) before the real run."
  exit 0
}

if (-not $TesseractExe) { throw "TesseractExe is required for a real run (see docs/benchmarks/ocr-quality-spike.md). Nothing was measured." }
if (-not (Test-Path -LiteralPath $TesseractExe)) { throw "TesseractExe not found: $TesseractExe. Nothing was measured." }

$ver = ""
try { $ver = (& $TesseractExe --version 2>&1 | Select-Object -First 1) } catch { $ver = "unknown" }
Say "tesseract: $TesseractExe ($ver)"

$tiers = [ordered]@{}
$tierDirs = [ordered]@{ fast = $TessdataFast; best = $TessdataBest }
$tierCheck = [ordered]@{}
foreach ($k in @("fast", "best")) {
  $chk = Test-TessdataDir $tierDirs[$k] $k
  $tierCheck[$k] = $chk
  if ($chk.ok) {
    Say ("tier " + $k + ": " + $tierDirs[$k] + " models=" + $chk.model_total_bytes + " B")
  } else {
    Say ("tier " + $k + ": 未出 — " + $chk.reason)
    $tiers[$k] = [ordered]@{ ran = $false; valid = $false; reason = $chk.reason }
  }
}

foreach ($k in @("fast", "best")) {
  if (-not $tierCheck[$k].ok) { continue }
  Say ("running tier " + $k + " ...")
  $tierMetrics = Get-TierMetrics $samples $k $TesseractExe $tierDirs[$k] (Join-Path $OutDir "runs") $Runs
  $tierMetrics.model_bytes = $tierCheck[$k].model_bytes
  $tierMetrics.model_total_bytes = $tierCheck[$k].model_total_bytes
  $tiers[$k] = $tierMetrics
}

# --- verdict ---
$verdicts = [ordered]@{}
foreach ($k in @("fast", "best")) {
  if ($tiers[$k].ran -and $tiers[$k].valid) { $verdicts[$k] = Get-TierVerdict $tiers[$k] }
}
$decisionResult = Get-Decision $verdicts $tiers
$decision = $decisionResult.decision
$decisionText = $decisionResult.text

$hostInfo = @{
  os   = (Get-CimInstance Win32_OperatingSystem).Caption
  cpu  = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
  ram_gb = [Math]::Round(((Get-CimInstance Win32_OperatingSystem).TotalVisibleMemorySize / 1MB), 1)
  ps   = $PSVersionTable.PSVersion.ToString()
}

$results = [ordered]@{
  ticket        = 322
  generated_at  = (Get-Date).ToString("o")
  script        = "scripts/run-ocr-quality-spike.ps1"
  host          = $hostInfo
  tesseract     = @{ exe = $TesseractExe; version = $ver; langs = $script:Langs; runs_per_image = $Runs }
  samples       = @($samples)
  tiers         = $tiers
  verdict       = [ordered]@{
    rule        = "fast 可判且四项质量 + 1080p P50 <= 2000ms 全达标 -> fast；best 可判且全达标 -> best（记体积代价，fast 未达标/未出如实标注）；两档可判且质量均未达标 -> escalate 回 #318；质量达标仅延迟未过 -> pending_latency 未定档（不自动换引擎）；未跑或 exit_code!=0/空 TSV 的档位按未出/运行错误，不参与判档"
    fast_pass   = if ($verdicts.Contains("fast")) { $verdicts["fast"].pass } else { $null }
    best_pass   = if ($verdicts.Contains("best")) { $verdicts["best"].pass } else { $null }
    fast_quality_pass = if ($verdicts.Contains("fast")) { $verdicts["fast"].quality_pass } else { $null }
    best_quality_pass = if ($verdicts.Contains("best")) { $verdicts["best"].quality_pass } else { $null }
    checks      = $verdicts
    decision    = $decision
    decision_text = $decisionText
    latency_gate_ms = $script:LatencyGateMs
  }
}
$jsonPath = Join-Path $OutDir "spike-results.json"
Write-Utf8 $jsonPath (($results | ConvertTo-Json -Depth 12))

# --- summary.md ---
$sb = New-Object System.Text.StringBuilder
function Add-Line([string]$s) { [void]$sb.AppendLine($s) }
Add-Line "# OCR quality spike — machine summary (#322)"
Add-Line ""
Add-Line ("- generated: " + $results.generated_at)
Add-Line ("- host: " + $hostInfo.os + " / " + $hostInfo.cpu + " / " + $hostInfo.ram_gb + " GiB")
Add-Line ("- tesseract: " + $ver)
Add-Line ("- langs: " + $script:Langs + " ; runs/image: " + $Runs)
Add-Line ("- samples: " + $samples.Count)
Add-Line ""
Add-Line "## 阈值判定"
Add-Line ""
Add-Line "| 档 | 检查 | 实测 | 阈值 | 通过 |"
Add-Line "| --- | --- | ---: | ---: | --- |"
foreach ($k in @("fast", "best")) {
  if (-not $verdicts.Contains($k)) {
    $why = "未出"
    if ($tiers[$k].ran -and -not $tiers[$k].valid) {
      $firstErr = @($tiers[$k].errors) | Select-Object -First 1
      $why = "未出（运行错误: " + $firstErr + "）"
    } elseif (-not $tiers[$k].ran -and $tiers[$k].reason) {
      $why = "未出（" + $tiers[$k].reason + "）"
    }
    Add-Line ("| " + $k + " | " + $why + " | — | — | 未出 |")
    continue
  }
  foreach ($c in $verdicts[$k].checks) {
    $val = if ($null -eq $c.value) { "未出" } else { [Math]::Round($c.value, 4) }
    Add-Line ("| " + $k + " | " + $c.check + " | " + $val + " | " + $c.threshold + " | " + $(if ($c.pass) { "✅" } else { "❌" }) + " |")
  }
  $lat = if ($null -eq $verdicts[$k].latency_p50) { "未出" } else { [Math]::Round($verdicts[$k].latency_p50, 1) }
  Add-Line ("| " + $k + " | 1080p P50 延迟 (ms) | " + $lat + " | " + $verdicts[$k].latency_gate_ms + " | " + $(if ($verdicts[$k].latency_pass) { "✅" } else { "❌" }) + " |")
}
Add-Line ""
Add-Line "## 逐图"
Add-Line ""
Add-Line "| 档 | 样本 | 字符准确率 | 竖排顺序 | 单元格召回 | 粘连词 | 行召回 | P50 ms | 峰值 MiB | conf P50 |"
Add-Line "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
foreach ($k in @("fast", "best")) {
  if (-not $tiers[$k].ran) { continue }
  if (-not $tiers[$k].valid) {
    Add-Line ("| " + $k + " | 运行错误/未出（详见 spike.log 与 spike-results.json 的 errors） | — | — | — | — | — | — | — | — |")
    continue
  }
  foreach ($row in $tiers[$k].per_image) {
    Add-Line ("| " + $k + " | " + $row.id + " | " + $(if ($null -ne $row.char_acc) { [Math]::Round($row.char_acc, 4) } else { "—" }) +
      " | " + $(if ($null -ne $row.vertical_order) { [Math]::Round($row.vertical_order, 4) } else { "—" }) +
      " | " + $(if ($null -ne $row.cell_recall) { [Math]::Round($row.cell_recall, 4) } else { "—" }) +
      " | " + $(if ($null -ne $row.straddle_words) { $row.straddle_words } else { "—" }) +
      " | " + $(if ($null -ne $row.line_recall) { [Math]::Round($row.line_recall, 4) } else { "—" }) +
      " | " + [Math]::Round($row.latency_ms_median, 1) +
      " | " + $(if ($null -ne $row.peak_mb_max) { $row.peak_mb_max } else { "—" }) +
      " | " + $(if ($null -ne $row.conf_p50) { [Math]::Round($row.conf_p50, 1) } else { "—" }) + " |")
  }
}
Add-Line ""
Add-Line "## 判决"
Add-Line ""
Add-Line ("**" + $decision + "** — " + $decisionText)
Add-Line ""
if ($tiers["fast"].ran -and $tiers["best"].ran) {
  Add-Line ("- fast 模型合计: " + $tiers["fast"].model_total_bytes + " B")
  Add-Line ("- best 模型合计: " + $tiers["best"].model_total_bytes + " B")
}
Add-Line ""
Add-Line "原始数据: spike-results.json / manifest.json / runs/"
$summaryPath = Join-Path $OutDir "summary.md"
Write-Utf8 $summaryPath $sb.ToString()

Say "decision: $decision — $decisionText"
Say "wrote: $summaryPath"
Say "wrote: $jsonPath"
