export type Lang = "zh" | "en";

const zh = {
  searchPlaceholder: "搜索文件内容…",
  searchBtn: "搜索",
  modeFuzzy: "模糊",
  modePrecise: "精准",
  modeRegex: "正则",
  modeRegexTip: "正则检索（预留）",
  phraseFuzzyNote: "模糊模式下短语按无序匹配",
  errUnterminatedQuote: "引号没有闭合",
  errUnbalancedParen: "括号没有闭合",
  errUnexpectedToken: "无法解析 “{tok}”",
  errEmpty: "查询为空",
  errEmptyQuery: "查询为空（没有关键词）",
  categoryAll: "全部类型",
  catText: "文本",
  catCode: "代码",
  catWord: "文档",
  catSheet: "表格",
  catSlides: "幻灯",
  catPdf: "PDF",
  catEmail: "邮件",
  catArchive: "压缩",
  catOther: "其他",
  timeAll: "全部时间",
  timeToday: "今天",
  timeYesterday: "昨天",
  time60d: "近 60 天",
  filterToggle: "筛选",
  filterClear: "清除筛选",
  // ---- 筛选三胶囊（票 #137）----
  fcapName: "名称",
  fcapKind: "类型",
  fcapTime: "时间",
  fcapAll: "全部",
  fcapN: "{n} 项",
  filterNamePlaceholder: "文件名包含…",
  filterPathPlaceholder: "路径包含…",
  filterCaseSensitive: "区分大小写",
  filterGlob: "glob 模式",
  filterExcludeName: "排除文件名匹配",
  filterExcludePath: "排除路径包含",
  filterExcludeGroups: "排除类别",
  filterExcludeExts: "排除扩展名",
  filterExcludeTime: "排除时间范围",
  filterExcludeSize: "排除大小范围",
  filterPanelGroups: "名称与路径",
  filterPanelKind: "类别与扩展名",
  filterPanelTime: "时间",
  filterPanelSize: "大小",
  filterGroupDocument: "文档",
  filterGroupSheet: "表格",
  filterGroupImage: "图片",
  filterGroupOther: "其他",
  filterExtSearch: "查找扩展名…",
  filterExtAll: "全选",
  filterExtNone: "清空",
  filterExtCount: "{n} 个",
  filterDimName: "文件名",
  filterDimPath: "路径",
  filterDimGroup: "类别",
  filterDimExt: "扩展名",
  filterDimTime: "时间",
  filterDimSize: "大小",
  filterCustom: "自定义",
  timeFrom: "起始日期",
  timeTo: "截止日期",
  sizeAny: "不限大小",
  sizeLt10k: "< 10 KB",
  sizeLt100k: "< 100 KB",
  sizeLt1m: "< 1 MB",
  sizeLt10m: "< 10 MB",
  sizeGt100m: "> 100 MB",
  sizeMin: "最小",
  sizeMax: "最大",
  sizeUnitKb: "KB",
  filterChipRemove: "删除该条件",
  filterClearAll: "清空全部条件",
  filterExtNoneInResults: "结果里没有可选扩展名",
  colName: "名称",
  colDir: "目录",
  colType: "类型",
  colMtime: "修改时间",
  colSize: "大小",
  noQuery: "输入关键词开始搜索（支持 & | ! ( ) 与“短语”）",
  noResults: "没有匹配的结果",
  noFilterMatch: "没有符合筛选条件的结果",
  previewHint: "点击左侧结果查看内容预览",
  pdfTextLayerNote: "行号取自 PDF 文本层，非文件行号；不含图片扫描内容",
  settingsTitle: "设置",
  stateIdle: "就绪",
  stateWatching: "监控中",
  stateScanning: "索引中",
  stateWatchingOff: "监控已关闭",
  hitsMeta: "共 {n} 条 · {ms} ms",
  hitsFilteredMeta: "筛选后 {n} / 共 {m} 条",
  hitsTruncatedMeta: "已取 {n} / 命中 {m} 条",
  hitsLowerBoundMeta: "≥ {n} · 结果过多，请细化查询",
  scanLine: "已见 {seen} · 已入库 {indexed} · 失败 {failed} · 不支持 {unsupported} · {eta}",
  scanLineTotal: "已见 {seen}/{total} · {pct}% · 已入库 {indexed} · 失败 {failed} · 不支持 {unsupported} · {eta}",
  etaSuffix: "预计 {s}s",
  relevanceNote: "按相关度排序",
  loading: "加载中…",
  searching: "查询中…",
  openFile: "打开文件",
  close: "关闭",
  openDir: "打开所在目录",
  previewEmpty: "无法读取文件内容",
  previewNavPrev: "上一处命中（Shift+F3）",
  previewNavNext: "下一处命中（F3）",
  previewSourceUnavailable: "文件已不可用，显示索引快照",
  previewSourceNonUtf8: "非 UTF-8 编码，显示索引快照",
  previewModeTable: "表格",
  previewModeText: "原文",
  previewWrap: "自动换行",
  secRoots: "扫描根目录",
  addRoot: "添加目录…",
  removeRoot: "移除",
  noRoots: "尚未配置扫描根目录（默认不扫描任何目录）",
  rootsHint: "保存时自动重启监控服务",
  // #250 就地索引 per-root toggle（隐私措辞，不写「不索引 / 正文不外泄」）
  localIndexToggle: "就地索引",
  localIndexHint:
    "开关打开 = 索引与 meta.db 建在该目录下的 .rstxt-index/，随目录复制 / 删除；应用不会自动识别隐私内容。保存后需重启应用生效。",
  localIndexConfirmTitle: "切换就地索引",
  localIndexConfirmOn:
    "开启后，重启时该目录改由就地库索引与搜索；全局库中的旧索引会在重启后的首轮全量扫描中清除，不会迁移到就地库。确认切换？保存后需重启应用生效。",
  localIndexConfirmOff:
    "关闭后，该目录的 .rstxt-index/ 会留在目录内但不再被读取；再次开启会复用它。要彻底删除请自行删除该目录。确认切换？保存后需重启应用生效。",
  localIndexSavedRestart: "已保存，重启应用后生效",
  confirmBtn: "确认",
  secExclude: "排除规则",
  excludeDirsLabel: "目录名（精确匹配，每行一个）",
  excludePatternsLabel: "文件名模式（前后缀匹配，每行一个）",
  labelSkipHidden: "跳过隐藏文件",
  secInterval: "扫描间隔",
  iv30m: "30 分钟",
  iv1h: "1 小时",
  iv2h: "2 小时",
  iv4h: "4 小时",
  ivDaily: "每天",
  secStorage: "存储位置",
  openStorage: "打开",
  changeStorage: "更改…",
  storageRelocHint: "更改存储位置需重启应用，重启后索引将从头重建；旧数据目录不会被自动删除。",
  relocNoop: "所选目录与当前存储位置相同。",
  relocConfirmTitle: "更改存储位置",
  relocConfirm: "确认更改？更改后将立即重启应用，重启后索引将从头重建（扫描根目录、主题、语言等设置会保留；旧数据目录不会被删除）。",
  relocRestartNow: "立即重启",
  relocRestartLater: "稍后",
  relocDeferred: "已改址，重启应用后生效。",
  relocFailed: "改址失败：",
  secAppearance: "界面",
  labelTheme: "主题",
  themeSystem: "跟随系统",
  themeLight: "浅色",
  themeDark: "深色",
  labelLanguage: "语言",
  labelHotkey: "全局热键",
  hotkeyHint: "点「录制」按下组合键填入；留空或点「清除」= 禁用，保存后立即生效。已绑定的组合无法录制，请先清除或手动输入；Win+L、Ctrl+Alt+Del 等系统组合同理。冲突或非法组合保存时会报错。",
  labelAutostart: "开机自启",
  autostartHint: "登录时自动启动（开关状态从系统登录项读回）。",
  autostartFailed: "设置开机自启失败：",
  labelContextMenu: "在资源管理器右键菜单显示「在此搜索」",
  contextMenuHint: "右键目录本体或目录内空白处即可按该路径预填筛选（仅 Windows 生效；Win11 在「显示更多选项」里）。",
  pluginsHint: "扩展索引插件自动发现、默认关闭；勾选启用并在索引时抽取派生文本，查询阶段不启动插件。",
  pluginsNone: "未发现插件。",
  pluginRuntimeReady: "运行组件已就绪（{total}/{total}，离线可用）",
  pluginRuntimeMissing: "运行组件未安装：缺少 {n}/{total} 项（首次启用需临时联网补齐）",
  pluginNoRuntime: "该插件没有托管运行组件",
  pluginBootstrapBtn: "在线补齐…",
  pluginBootstrapping: "正在下载并校验…",
  pluginBootstrapTitle: "下载运行组件",
  pluginBootstrapConfirm: "该插件缺少 {n}/{total} 个锁定组件，需要临时联网从清单 URL 下载并逐项校验 SHA-256（解压后可能超过 250MB）。继续联网补齐吗？",
  pluginBootstrapOk: "联网下载",
  pluginBootstrapFailed: "在线补齐失败：",
  pluginImportOfflineBtn: "导入离线包…",
  pluginImportOfflineFailed: "离线包导入失败：",
  pluginLicensesBtn: "许可证目录",
  pluginComponentsSummary: "组件与许可证（{n} 项，点击展开）",
  pluginCompInstalled: "已安装",
  pluginCompMissing: "缺失",
  pluginModelLicenseHint: "模型与第三方许可证见 LICENSES/COMPONENTS.md 与 LICENSES/MODEL_LICENSES.md（RapidOCR 模型 Apache-2.0）。",
  secService: "服务",
  labelWatchEnabled: "实时监控文件变化",
  watchHint: "实时监控 = 事件驱动、秒级入索引；扫描间隔 = 周期补扫，监控关闭时是主要自动通道。",
  scanNowBtn: "立即扫描",
  saveSettings: "保存设置",
  savedTip: "已保存",
  savedServiceRestart: "已保存，服务已按新设置重启",
  closeBtn: "关闭",
  saveFailed: "保存失败：",
  statusUnknown: "未知",
  failuresTitle: "失败与覆盖度",
  failuresEmpty: "没有失败的文件",
  failuresHint: "失败的文件不进索引；修好源文件后自动恢复",
  failuresCount: "共 {n} 个失败文件",
  failedBadge: "失败 {n}",
  failedBadgeMixed: "失败 {failed} · 不支持 {unsupported}",
  unsupportedBadgeShort: "不支持 {n}",
  failuresTruncated: "只列出前 {n} 条",
  reasonTooLarge: "文件过大",
  reasonTimeout: "解析超时",
  reasonParse: "解析失败",
  reasonEncrypted: "加密",
  // ---- 未索引文件面板：按原因分组并列（票 #129）----
  unindexedTitle: "未索引文件",
  unindexedSummaryTotal: "共 {n} 个文件未进入索引",
  unindexedAllIndexed: "所有文件都已进入索引",
  groupParse: "解析失败",
  groupEncrypted: "加密",
  groupArchive: "压缩包",
  groupImage: "图片",
  groupOther: "其它不支持",
  // #173: hints point at their own action, no longer promise a plain rescan.
  // #217: 过大从本行拆出，交给逐行的 hintTooLarge（含 WPS 压缩建议）。
  hintParse: "损坏或超时的文件；修好源文件后强制重抽取即可入库。文件过大请用 WPS 压缩后重新保存（见各行提示）。",
  hintTooLarge: "文件过大，未入库（表格上限 50 MB）；建议用 WPS 重新保存压缩文件后再扫描。",
  hintEncrypted: "受密码保护；点「解锁并重试索引」输入密码即可重新抽取。",
  // ---- 解锁加密文件（票 #130）----
  unlockButton: "解锁并重试索引",
  unlockTitle: "解锁加密文件",
  unlockPasswordLabel: "密码",
  unlockPasswordPlaceholder: "输入打开文件所用的密码",
  unlockConfirm: "解锁",
  unlockCancel: "取消",
  unlockWorking: "正在解锁…",
  unlockSuccess: "已解锁并更新索引",
  unlockWrongPassword: "密码错误，请重试",
  unlockBusy: "正在扫描，请稍后再试",
  unlockFailed: "解锁后仍无法索引该文件",
  unlockGone: "文件已不存在或不可读",
  unlockError: "解锁失败：",
  hintArchive: "压缩包暂不展开：包内文件不会进入索引。",
  hintImage: "图片暂不做文字识别，不进索引；扫描件 PDF 按文件名可搜，正文为空。",
  // #299: a scanned PDF sits in the image group by read-time derivation, not
  // because it has no extractor — the row says so explicitly.
  scannedPdfNote: "扫描件 / 无文本层：正文为空，但文件名仍可搜索。",
  hintOther: "暂无对应格式的抽取器。",
  groupDrillCount: "{n} 个文件",
  openFailed: "打开失败：",
  // ---- 失败与覆盖度双分区（票 #98）----
  failSummary: "{failed} 个解析失败 · {unsupported} 个不支持（{exts} 种扩展名）",
  failedSectionTitle: "解析失败",
  unsupportedSectionTitle: "不支持格式",
  unsupportedBadge: "未支持",
  unsupportedCount: "{files} 个文件 · {exts} 种扩展名",
  unsupportedEmpty: "所有文件的格式都受支持",
  unsupportedHint: "按扩展名聚合。点一行看具体文件——这些格式没有抽取器，不进索引，也不会重试。",
  covColExt: "扩展名",
  covColCount: "数量",
  covColLastSeen: "最近出现",
  covColDrill: "下钻",
  drillTitle: "{ext} · {n} 个文件",
  drillHint: "第 {offset}–{end} 条 / 共 {n} 个",
  drillBack: "返回聚合",
  pagePrev: "上一页",
  pageNext: "下一页",
  pageInfo: "第 {page} / {pages} 页（本页 {n} / 共 {total}）",
  sortByPath: "按路径排序",
  sortByTime: "按时间排序",
  csvExport: "导出 CSV",
  csvSaveTitle: "导出失败文件 CSV",
  csvExporting: "导出中…",
  csvExported: "已导出 {n} 行到",
  csvExportFailed: "导出失败：",
  csvExportEmpty: "该组当前 0 行，未生成文件",
  csvErrNotCsv: "只能保存为 .csv 文件",
  csvErrTooLarge: "导出内容超过 64 MiB",
  csvErrParent: "目标文件夹不存在",
  csvErrReserved: "不能写入应用的索引目录",
  failedAtTitle: "记录失败的时间",
  mtimeTitle: "文件修改时间",
  seenAt: "扫描于 {s}",
  extNone: "无扩展名",
  csvColPath: "路径",
  csvColReason: "原因",
  csvColDetail: "详细",
  csvColFailedAt: "失败时间",
  csvColCategory: "类别",
  csvColSize: "大小（字节）",
  csvColExt: "扩展名",
  csvColCount: "数量",
  csvColLastSeen: "最近出现",
  csvColMtime: "修改时间",
  csvColSeenAt: "扫描时间",
  labelOldDataDir: "旧数据目录",
  revealOldDir: "在访达中显示",
  labelPointerResidue: "指针残留（已忽略，可清除）",
  clearPointer: "清除",
  clearPointerConfirmTitle: "清除指针残留",
  clearPointerConfirm: "清除后下次启动不再回退到该目录。该目录已不可达，清除只是忘掉这条指针记录，不会删除任何文件，也无需重启。",
  clearPointerDone: "已清除指针残留。",
  clearPointerFailed: "清除失败：",
  cancelBtn: "取消",
  revealFailed: "定位失败：",
  // ---- 语法速查面板 + 人话解释（票 #75）----
  helpBtn: "语法速查（?）",
  helpTitle: "语法速查（关键字语法）",
  helpOpSec: "5 个算符",
  helpAnd: "前后关键词都要出现",
  helpOr: "任意一边出现即可",
  helpNot: "排除这个词",
  helpParen: "括号里的先算，可改优先级",
  helpPhrase: "按完整短语匹配，词序固定",
  helpFullwidth: "全角 ＆｜！（）与半角完全等价（IME 输入也没问题）",
  helpPriority: "优先级：! 最强 → 并列 & 次之 → | 最弱；括号可改优先级",
  helpSpace: "空格分隔 = 与：两个词都要出现（想用「或」请写 `A | B`）",
  helpMatchScope: "一个词只要在正文或文件名里出现，就算这个文件有这个「词」；两个词不必相邻",
  helpExamples: "点一下直接插入查询框并搜索",
  exAndQ: "报告 & 备忘",
  exAndD: "两个词都要出现",
  exOrQ: "报告 | 备忘",
  exOrD: "出现一个就行",
  exGroupQ: "(报告 | 备忘) & !旧版",
  exGroupD: "括号先分组，再排除「旧版」",
  helpExtNote: "ext: 已从查询语法移除——写 ext:md 只会当成普通词搜索；按扩展名筛请用结果筛选器。",
  helpFilterHint: "扩展名 / 时间 / 大小不进查询串，都在结果筛选器里设置。",
  explainSummary: "查询结构：",
  explainExpand: "逐条解释",
  explainCollapse: "收起",
  explainTerm: "词「{w}」",
  explainPhrase: "短语「{w}」",
  explainAnd: "并且",
  explainOr: "或",
  explainNotInline: "排除 {x}",
  explainAndLabel: "以下条件全部满足：",
  explainOrLabel: "满足任意一条：",
  explainNotLabel: "并且排除：",
  previewToolHits: "命中 {n}",
  previewToolDist: "分布",
  previewToolPhrase: "共现",
  previewHeaderRow: "表头行",
  previewHeaderRowTitle: "表头所在行号（从 1 起，仅本次预览有效）",
  previewFindPlaceholder: "预览内查找…",
  previewFindPrev: "上一处内层查找",
  previewFindNext: "下一处内层查找",
  previewFindClear: "清除内层查找",
  previewToolsLine: "第 {n} 行",
  previewToolsNoHits: "没有命中",
  previewToolsMore: "另有 {n} 处…",
  previewToolsPartial: "基于已加载部分（滚到底可继续加载）",
  previewToolsBucket: "{from}%–{to}%：{n} 处",
  previewToolsDistSummary: "共 {n} 处命中，按文内位置分桶",
  previewToolsPhraseSingle: "共现统计需要两个以上关键词",
  previewToolsPhraseNone: "没有同一行内共现的关键词",
  previewToolsPhraseSummary: "共 {n} 行含共现",
  launchErrWrongScheme: "不是 rstxt:// 链接（收到 “{scheme}”）",
  launchErrMissingAction: "链接缺少动作，正确格式：rstxt://search?q=关键词",
  launchErrUnknownAction: "不支持的动作 “{action}”，只支持 search",
  launchErrMalformedUrl: "链接无法解析：{detail}",
  // #162
  splitterLabel: "调整搜索结果区与预览区宽度",
  // #173 重新解析本组（parse 组批量强制重抽取）
  reparseButton: "重新解析本组 {n} 个文件",
  reparseWorking: "处理中…",
  reparseDone: "重新解析完成：已索引 {indexed} · 仍失败 {failed} · 已不在 {gone}",
  reparseBusy: "正在扫描，请稍后再试",
  reparseError: "重新解析失败：",
  // #169 全局热键按键录制
  hotkeyRecord: "录制",
  hotkeyClear: "清除",
  hotkeyRecording: "按下组合键…（Esc 取消）",
  hotkeyInvalid: "无效组合：请至少按一个 Ctrl / Alt / Command 修饰键，或改用 F1–F24 / 小键盘 / 媒体键",
  // #170 全局热键前置冲突检测（status 提示 + reserved 提示）
  hotkeyCheckOk: "该组合可用",
  hotkeyCheckInvalid: "无效组合：请检查按键与修饰键写法",
  hotkeyCheckOccupied: "该组合已被占用，保存时可能失败",
  hotkeyCheckReserved: "该组合由系统或应用保留，不会生效（如 Win+L、Ctrl+Alt+Del、F3 预览导航）",
  hotkeyCheckUnverified: "无法确认该组合是否可用，保存时会再次校验",
} as const;

export type TKey = keyof typeof zh;

const en: Record<TKey, string> = {
  searchPlaceholder: "Search file contents…",
  searchBtn: "Search",
  modeFuzzy: "Fuzzy",
  modePrecise: "Precise",
  modeRegex: "Regex",
  modeRegexTip: "Regex search (reserved)",
  phraseFuzzyNote: "In fuzzy mode a quoted phrase matches its words in any order",
  errUnterminatedQuote: "Unclosed quote",
  errUnbalancedParen: "Unclosed parenthesis",
  errUnexpectedToken: "Can't parse “{tok}”",
  errEmpty: "Empty query",
  errEmptyQuery: "Empty query (no search term)",
  categoryAll: "All types",
  catText: "Text",
  catCode: "Code",
  catWord: "Document",
  catSheet: "Spreadsheet",
  catSlides: "Slides",
  catPdf: "PDF",
  catEmail: "Email",
  catArchive: "Archive",
  catOther: "Other",
  timeAll: "Any time",
  timeToday: "Today",
  timeYesterday: "Yesterday",
  time60d: "Last 60 days",
  filterToggle: "Filters",
  filterClear: "Clear filters",
  // ---- Filter capsules (#137) ----
  fcapName: "Name",
  fcapKind: "Type",
  fcapTime: "Time",
  fcapAll: "All",
  fcapN: "{n} set",
  filterNamePlaceholder: "Filename contains…",
  filterPathPlaceholder: "Path contains…",
  filterCaseSensitive: "Match case",
  filterGlob: "Glob mode",
  filterExcludeName: "Exclude filename match",
  filterExcludePath: "Exclude path contains",
  filterExcludeGroups: "Exclude group",
  filterExcludeExts: "Exclude extensions",
  filterExcludeTime: "Exclude time range",
  filterExcludeSize: "Exclude size range",
  filterPanelGroups: "Name & path",
  filterPanelKind: "Group & extension",
  filterPanelTime: "Time",
  filterPanelSize: "Size",
  filterGroupDocument: "Documents",
  filterGroupSheet: "Spreadsheets",
  filterGroupImage: "Images",
  filterGroupOther: "Other",
  filterExtSearch: "Find extension…",
  filterExtAll: "Select all",
  filterExtNone: "Clear",
  filterExtCount: "{n}",
  filterDimName: "Name",
  filterDimPath: "Path",
  filterDimGroup: "Group",
  filterDimExt: "Ext",
  filterDimTime: "Time",
  filterDimSize: "Size",
  filterCustom: "Custom",
  timeFrom: "From",
  timeTo: "To",
  sizeAny: "Any size",
  sizeLt10k: "< 10 KB",
  sizeLt100k: "< 100 KB",
  sizeLt1m: "< 1 MB",
  sizeLt10m: "< 10 MB",
  sizeGt100m: "> 100 MB",
  sizeMin: "Min",
  sizeMax: "Max",
  sizeUnitKb: "KB",
  filterChipRemove: "Remove this condition",
  filterClearAll: "Clear all conditions",
  filterExtNoneInResults: "No extensions in the current results",
  colName: "Name",
  colDir: "Directory",
  colType: "Type",
  colMtime: "Modified",
  colSize: "Size",
  noQuery: "Type a query to search (supports & | ! ( ) and \"phrase\")",
  noResults: "No matching results",
  noFilterMatch: "No result matches the filters",
  previewHint: "Click a result to preview its content",
  pdfTextLayerNote: "Line numbers come from the PDF text layer, not the file; scanned images are not included",
  settingsTitle: "Settings",
  stateIdle: "Ready",
  stateWatching: "Watching",
  stateScanning: "Indexing",
  stateWatchingOff: "Watching off",
  hitsMeta: "{n} hits · {ms} ms",
  hitsFilteredMeta: "{n} of {m} shown",
  hitsTruncatedMeta: "Showing {n} of {m} matches",
  hitsLowerBoundMeta: "≥ {n} · Too many matches — refine your query",
  scanLine: "Seen {seen} · Indexed {indexed} · Failed {failed} · Unsupported {unsupported} · {eta}",
  scanLineTotal: "Seen {seen}/{total} · {pct}% · Indexed {indexed} · Failed {failed} · Unsupported {unsupported} · {eta}",
  etaSuffix: "~{s}s left",
  relevanceNote: "Sorted by relevance",
  loading: "Loading…",
  searching: "Searching…",
  openFile: "Open file",
  close: "Close",
  openDir: "Open containing folder",
  previewEmpty: "Couldn't read file content",
  previewNavPrev: "Previous match (Shift+F3)",
  previewNavNext: "Next match (F3)",
  previewSourceUnavailable: "File is unavailable — showing the index snapshot",
  previewSourceNonUtf8: "Not UTF-8 — showing the index snapshot",
  previewModeTable: "Table",
  previewModeText: "Text",
  previewWrap: "Wrap lines",
  secRoots: "Scan roots",
  addRoot: "Add folder…",
  removeRoot: "Remove",
  noRoots: "No scan roots configured (nothing is scanned by default)",
  rootsHint: "The watcher restarts automatically when you save",
  // #250 per-root in-place index toggle (privacy wording; never "not indexed")
  localIndexToggle: "In-place index",
  localIndexHint:
    "On = the index and meta.db live in that folder's .rstxt-index/, copied/deleted with the folder; the app does not detect private content automatically. Restart the app after saving to apply.",
  localIndexConfirmTitle: "Switch in-place index",
  localIndexConfirmOn:
    "Turning this on makes the folder use its own in-place library on restart. Old global-library rows are cleared by the first full scan after restart; nothing is migrated. Confirm the switch? Restart the app after saving to apply.",
  localIndexConfirmOff:
    "Turning this off leaves the folder's .rstxt-index/ in place but unused; turning it back on reuses it. To remove it completely, delete that folder yourself. Confirm the switch? Restart the app after saving to apply.",
  localIndexSavedRestart: "Saved — restart the app to apply",
  confirmBtn: "Confirm",
  secExclude: "Exclusion rules",
  excludeDirsLabel: "Directory names (exact, one per line)",
  excludePatternsLabel: "Filename patterns (prefix/suffix, one per line)",
  labelSkipHidden: "Skip hidden files",
  secInterval: "Scan interval",
  iv30m: "30 minutes",
  iv1h: "1 hour",
  iv2h: "2 hours",
  iv4h: "4 hours",
  ivDaily: "Daily",
  secStorage: "Storage location",
  openStorage: "Open",
  changeStorage: "Change…",
  storageRelocHint: "Changing the storage location requires an app restart; the index is then rebuilt from scratch. The old data folder is not deleted automatically.",
  relocNoop: "The selected folder is the same as the current storage location.",
  relocConfirmTitle: "Change storage location",
  relocConfirm: "Change now? The app will restart immediately and the index will be rebuilt from scratch (scan roots, theme and language are kept; the old data folder is not deleted).",
  relocRestartNow: "Restart now",
  relocRestartLater: "Later",
  relocDeferred: "Relocation saved; it takes effect after an app restart.",
  relocFailed: "Relocation failed: ",
  secAppearance: "Appearance",
  labelTheme: "Theme",
  themeSystem: "System",
  themeLight: "Light",
  themeDark: "Dark",
  labelLanguage: "Language",
  labelHotkey: "Global hotkey",
  hotkeyHint: "Click Record and press a shortcut. Empty or Clear disables the hotkey; it takes effect immediately after saving. An already-bound combo can't be recorded — clear it first or type it manually; the same goes for system combos like Win+L or Ctrl+Alt+Del. Conflicting or invalid combos are reported on save.",
  labelAutostart: "Launch at login",
  autostartHint: "Start automatically when you sign in (state read back from system login items).",
  autostartFailed: "Failed to change autostart: ",
  labelContextMenu: "Show “Search here” in the Explorer context menu",
  contextMenuHint: "Right-click a folder or empty space inside it to prefill the path filter (Windows only; on Win11 look under “Show more options”).",
  pluginsHint: "Extension plugins are discovered automatically and start disabled. Enable here to extract derived text while indexing; plugins never run during queries.",
  pluginsNone: "No plugins discovered.",
  pluginRuntimeReady: "Runtime ready ({total}/{total}, offline-capable)",
  pluginRuntimeMissing: "Runtime not installed: {n}/{total} components missing (enabling needs a temporary network download)",
  pluginNoRuntime: "This plugin has no managed runtime components",
  pluginBootstrapBtn: "Complete online…",
  pluginBootstrapping: "Downloading and verifying…",
  pluginBootstrapTitle: "Download runtime components",
  pluginBootstrapConfirm: "This plugin is missing {n}/{total} pinned components. Completing it requires temporary networking to download from the manifest URLs and verify every SHA-256 (over 250MB extracted). Continue?",
  pluginBootstrapOk: "Download",
  pluginBootstrapFailed: "Online completion failed: ",
  pluginImportOfflineBtn: "Import offline bundle…",
  pluginImportOfflineFailed: "Offline bundle import failed: ",
  pluginLicensesBtn: "Licenses folder",
  pluginComponentsSummary: "Components & licenses ({n}, click to expand)",
  pluginCompInstalled: "installed",
  pluginCompMissing: "missing",
  pluginModelLicenseHint: "Model and third-party licenses live in LICENSES/COMPONENTS.md and LICENSES/MODEL_LICENSES.md (RapidOCR models are Apache-2.0).",
  secService: "Service",
  labelWatchEnabled: "Real-time file watching",
  watchHint: "Real-time watching is event-driven and indexes changes within seconds; the scan interval is a periodic backfill and the main automatic channel when watching is off.",
  scanNowBtn: "Scan now",
  saveSettings: "Save settings",
  savedTip: "Saved",
  savedServiceRestart: "Saved — service restarted with the new settings",
  closeBtn: "Close",
  saveFailed: "Save failed: ",
  statusUnknown: "Unknown",
  failuresTitle: "Failures & coverage",
  failuresEmpty: "No failed files",
  failuresHint: "Failed files stay out of the index; fixing the source file recovers them",
  failuresCount: "{n} failed files",
  failedBadge: "Failed {n}",
  failedBadgeMixed: "Failed {failed} · Unsupported {unsupported}",
  unsupportedBadgeShort: "Unsupported {n}",
  failuresTruncated: "showing the first {n}",
  reasonTooLarge: "File too large",
  reasonTimeout: "Timed out",
  reasonParse: "Parse error",
  reasonEncrypted: "Encrypted",
  // ---- Unindexed-files panel: one group per reason (票 #129) ----
  unindexedTitle: "Unindexed files",
  unindexedSummaryTotal: "{n} files are not in the index",
  unindexedAllIndexed: "Every file is in the index",
  groupParse: "Parse failures",
  groupEncrypted: "Encrypted",
  groupArchive: "Archives",
  groupImage: "Images",
  groupOther: "Other unsupported",
  // #173: hints point at their own action, no longer promise a plain rescan.
  // #217: oversized files split out into the row-level hintTooLarge (WPS advice).
  hintParse: "Broken or timed-out files; after fixing the source, force a fresh extraction to index them. Oversized files: re-save compressed with WPS (see each row's hint).",
  hintTooLarge: "File too large to index (spreadsheet limit: 50 MB). Re-save it with WPS to compress the file, then rescan.",
  hintEncrypted: "Password-protected; click “Unlock & re-index” to enter the password and re-extract.",
  // ---- Unlock encrypted files (#130) ----
  unlockButton: "Unlock & re-index",
  unlockTitle: "Unlock encrypted file",
  unlockPasswordLabel: "Password",
  unlockPasswordPlaceholder: "Enter the password that opens this file",
  unlockConfirm: "Unlock",
  unlockCancel: "Cancel",
  unlockWorking: "Unlocking…",
  unlockSuccess: "Unlocked and index updated",
  unlockWrongPassword: "Wrong password — try again",
  unlockBusy: "A scan is running; try again after it finishes",
  unlockFailed: "The file still could not be indexed after unlocking",
  unlockGone: "The file no longer exists or is unreadable",
  unlockError: "Unlock failed: ",
  hintArchive: "Archives are not expanded yet: files inside them stay out of the index.",
  hintImage: "Images get no text recognition yet and stay out of the index. Scanned PDFs stay searchable by file name with an empty body.",
  // #299: a scanned PDF sits in the image group by read-time derivation, not
  // because it has no extractor — the row says so explicitly.
  scannedPdfNote: "Scanned PDF / no text layer: empty body, but the file name is still searchable.",
  hintOther: "No extractor for this format yet.",
  groupDrillCount: "{n} files",
  openFailed: "Open failed: ",
  // ---- Failure + coverage sections (票 #98) ----
  failSummary: "{failed} parse failures · {unsupported} unsupported ({exts} extensions)",
  failedSectionTitle: "Parse failures",
  unsupportedSectionTitle: "Unsupported formats",
  unsupportedBadge: "unsupported",
  unsupportedCount: "{files} files · {exts} extensions",
  unsupportedEmpty: "Every file's format is supported",
  unsupportedHint:
    "Rolled up by extension. Click a row for the files behind it — these formats have no extractor, so nothing is indexed and nothing is retried.",
  covColExt: "Extension",
  covColCount: "Files",
  covColLastSeen: "Last seen",
  covColDrill: "Drill down",
  drillTitle: "{ext} · {n} files",
  drillHint: "rows {offset}–{end} of {n}",
  drillBack: "Back to summary",
  pagePrev: "Previous",
  pageNext: "Next",
  pageInfo: "Page {page} / {pages} ({n} of {total} on this page)",
  sortByPath: "Sort by path",
  sortByTime: "Sort by time",
  csvExport: "Export CSV",
  csvSaveTitle: "Export unindexed files as CSV",
  csvExporting: "Exporting…",
  csvExported: "Exported {n} rows to",
  csvExportFailed: "Export failed: ",
  csvExportEmpty: "This group has 0 rows; no file was written",
  csvErrNotCsv: "Only .csv files can be saved",
  csvErrTooLarge: "The export is larger than 64 MiB",
  csvErrParent: "The target folder does not exist",
  csvErrReserved: "The app's index directory is not a valid export target",
  failedAtTitle: "When the failure was recorded",
  mtimeTitle: "File modification time",
  seenAt: "seen {s}",
  extNone: "no extension",
  csvColPath: "Path",
  csvColReason: "Reason",
  csvColDetail: "Detail",
  csvColFailedAt: "Failed at",
  csvColCategory: "Category",
  csvColSize: "Size (bytes)",
  csvColExt: "Extension",
  csvColCount: "Files",
  csvColLastSeen: "Last seen",
  csvColMtime: "Modified at",
  csvColSeenAt: "Seen at",
  labelOldDataDir: "Previous data directory",
  revealOldDir: "Reveal in Finder",
  labelPointerResidue: "Pointer residue (ignored, can be cleared)",
  clearPointer: "Clear",
  clearPointerConfirmTitle: "Clear pointer residue",
  clearPointerConfirm:
    "After clearing, the next start will no longer fall back to that directory. It is already unreachable — clearing only forgets this pointer entry, deletes nothing, and needs no restart.",
  clearPointerDone: "Pointer residue cleared.",
  clearPointerFailed: "Clear failed: ",
  cancelBtn: "Cancel",
  revealFailed: "Reveal failed: ",
  // ---- Syntax cheatsheet + plain-language explain (#75) ----
  helpBtn: "Syntax help (?)",
  helpTitle: "Syntax cheatsheet (keyword syntax)",
  helpOpSec: "5 operators",
  helpAnd: "both keywords must appear",
  helpOr: "either side may match",
  helpNot: "exclude this word",
  helpParen: "group first; overrides precedence",
  helpPhrase: "exact phrase, word order fixed",
  helpFullwidth: "Full-width ＆｜！（） mean the same as ASCII",
  helpPriority: "Precedence: ! strongest, then &, then |; parentheses override",
  helpSpace: "Space between keywords means AND — both must appear (write `A | B` for OR)",
  helpMatchScope: "A keyword counts if it appears in the body or the file name; the two do not need to be adjacent",
  helpExamples: "Click to fill the search box and search",
  exAndQ: "报告 & 备忘",
  exAndD: "both words required",
  exOrQ: "报告 | 备忘",
  exOrD: "either word is enough",
  exGroupQ: "(报告 | 备忘) & !旧版",
  exGroupD: "parentheses group first, then exclude",
  helpExtNote:
    "ext: was removed from the query language — ext:md now searches as an ordinary word; filter by extension in the result filters instead.",
  helpFilterHint: "Extension / time / size never enter the query string — set them in the result filters.",
  explainSummary: "Structure: ",
  explainExpand: "Explain",
  explainCollapse: "Collapse",
  explainTerm: "word “{w}”",
  explainPhrase: "phrase “{w}”",
  explainAnd: "and",
  explainOr: "or",
  explainNotInline: "excluding {x}",
  explainAndLabel: "all of these must match:",
  explainOrLabel: "any one of these matches:",
  explainNotLabel: "and exclude:",
  previewToolHits: "Hits {n}",
  previewToolDist: "Distribution",
  previewToolPhrase: "Co-occurrence",
  previewHeaderRow: "Header row",
  previewHeaderRowTitle: "Header row number (1-based, this preview only)",
  previewFindPlaceholder: "Find in preview…",
  previewFindPrev: "Previous find match",
  previewFindNext: "Next find match",
  previewFindClear: "Clear find",
  previewToolsLine: "Line {n}",
  previewToolsNoHits: "No matches",
  previewToolsMore: "{n} more…",
  previewToolsPartial: "Based on the loaded portion (scroll to load more)",
  previewToolsBucket: "{from}%–{to}%: {n} matches",
  previewToolsDistSummary: "{n} matches bucketed by position",
  previewToolsPhraseSingle: "Co-occurrence needs at least two keywords",
  previewToolsPhraseNone: "No line holds two keywords together",
  previewToolsPhraseSummary: "{n} lines with co-occurrence",
  launchErrWrongScheme: "Not an rstxt:// link (got “{scheme}”)",
  launchErrMissingAction: "The link has no action; use rstxt://search?q=…",
  launchErrUnknownAction: "Unsupported action “{action}”; only search is supported",
  launchErrMalformedUrl: "Cannot parse the link: {detail}",
  // #162
  splitterLabel: "Resize results and preview panes",
  // #173 Re-parse group (forced batch re-extract of the parse group)
  reparseButton: "Re-parse {n} files in this group",
  reparseWorking: "Working…",
  reparseDone: "Re-parse complete: indexed {indexed} · still failed {failed} · gone {gone}",
  reparseBusy: "A scan is running; try again after it finishes",
  reparseError: "Re-parse failed: ",
  // #169 Global-hotkey key recording
  hotkeyRecord: "Record",
  hotkeyClear: "Clear",
  hotkeyRecording: "Press a shortcut… (Esc to cancel)",
  hotkeyInvalid: "Invalid shortcut: hold at least one Ctrl / Alt / Command modifier, or use F1–F24 / numpad / media keys",
  // #170 Global-hotkey pre-check (status + reserved hints)
  hotkeyCheckOk: "This shortcut is available",
  hotkeyCheckInvalid: "Invalid shortcut — check the key and modifier names",
  hotkeyCheckOccupied: "This shortcut is taken; saving may fail",
  hotkeyCheckReserved: "This shortcut is reserved by the system or app and won't work (e.g. Win+L, Ctrl+Alt+Del, F3 preview navigation)",
  hotkeyCheckUnverified: "Couldn't verify this shortcut; it will be checked again on save",
};

let lang: Lang = "zh";

export function setLang(l: Lang): void {
  lang = l;
  document.documentElement.lang = l === "zh" ? "zh-CN" : "en";
  if (typeof window !== "undefined") window.dispatchEvent(new Event("rstxt-lang"));
}

export function getLang(): Lang {
  return lang;
}

export function t(k: TKey, vars?: Record<string, string | number>): string {
  let s = lang === "zh" ? zh[k] : en[k];
  if (vars) {
    for (const [key, val] of Object.entries(vars)) {
      s = s.replace(`{${key}}`, String(val));
    }
  }
  return s;
}

const CAT_KEYS: Record<string, TKey> = {
  text: "catText",
  code: "catCode",
  word: "catWord",
  sheet: "catSheet",
  slides: "catSlides",
  pdf: "catPdf",
  email: "catEmail",
  archive: "catArchive",
  other: "catOther",
};

export function categoryLabel(cat: string): string {
  const k = CAT_KEYS[cat];
  return k ? t(k) : cat;
}

/** What the 查询反馈行 shows: a parse error (machine code from the backend) or a
 *  hint. Codes come from `ParseError::code` / `SearchError::code` (#30). */
export type Feedback = { kind: "error"; code: string } | { kind: "hint"; key: TKey };

const UNEXPECTED_PREFIX = "parse:unexpected_token:";

/** 外部唤起失败（票 #116）：`launch:<原因>` 后面可带一段细节（scheme / action /
 *  解析原因）。细节里可能有冒号，所以只切前两段当码。 */
const LAUNCH_KEYS: Record<string, TKey> = {
  "launch:wrong_scheme": "launchErrWrongScheme",
  "launch:missing_action": "launchErrMissingAction",
  "launch:unknown_action": "launchErrUnknownAction",
  "launch:malformed_url": "launchErrMalformedUrl",
};
/** 哪个码要把细节塞进占位符，以及塞进哪一个。 */
const LAUNCH_VARS: Record<string, string> = {
  "launch:wrong_scheme": "scheme",
  "launch:unknown_action": "action",
  "launch:malformed_url": "detail",
};
const ERR_KEYS: Record<string, TKey> = {
  "parse:unterminated_quote": "errUnterminatedQuote",
  "parse:unbalanced_paren": "errUnbalancedParen",
  "parse:empty": "errEmpty",
  empty_query: "errEmptyQuery",
};

/** Parse errors get a localized sentence; everything else (tantivy failures, a
 *  poisoned lock, a JS exception) is shown verbatim — no i18n for those (#30). */
export function feedbackText(f: Feedback): string {
  if (f.kind === "hint") return t(f.key);
  const key = ERR_KEYS[f.code];
  if (key) return t(key);
  if (f.code.startsWith(UNEXPECTED_PREFIX)) {
    return t("errUnexpectedToken", { tok: f.code.slice(UNEXPECTED_PREFIX.length) });
  }
  if (f.code.startsWith("launch:")) {
    const parts = f.code.split(":");
    const key = `${parts[0]}:${parts[1] ?? ""}`;
    const textKey = LAUNCH_KEYS[key];
    if (!textKey) return f.code;
    const detail = parts.slice(2).join(":");
    const varName = LAUNCH_VARS[key];
    return varName ? t(textKey, { [varName]: detail }) : t(textKey);
  }
  return f.code;
}

export function applyStaticText(): void {
  const q = document.getElementById("q") as HTMLInputElement | null;
  if (q) q.placeholder = t("searchPlaceholder");
  const go = document.getElementById("q-go") as HTMLButtonElement | null;
  if (go) {
    go.textContent = t("searchBtn");
    go.title = t("searchBtn");
    go.setAttribute("aria-label", t("searchBtn"));
  }
  const btn = (mode: string, key: TKey): void => {
    const el = document.querySelector<HTMLButtonElement>(`[data-mode="${mode}"]`);
    if (el) el.textContent = t(key);
  };
  btn("fuzzy", "modeFuzzy");
  btn("precise", "modePrecise");
  btn("regex", "modeRegex");
  const regexBtn = document.querySelector<HTMLButtonElement>('[data-mode="regex"]');
  if (regexBtn) regexBtn.title = t("modeRegexTip");
  const help = document.getElementById("q-help") as HTMLButtonElement | null;
  if (help) {
    help.title = t("helpBtn");
    help.setAttribute("aria-label", t("helpBtn"));
  }
  // 结果筛选器（票 #73）控件的静态文案。选项与动态列表由 filters.ts 在渲染时
  // 按当前语言重建，这里只负责 input placeholder / 无选项 select / 按钮文本。
  const fText = (id: string, key: TKey): void => {
    const el = document.getElementById(id);
    if (el) el.textContent = t(key);
  };
  const fPlaceholder = (id: string, key: TKey): void => {
    const el = document.getElementById(id) as HTMLInputElement | null;
    if (el) el.placeholder = t(key);
  };
  // 单一筛选入口（票 #137 → #199/#208）：按钮文案 = 「筛选」，摘要/聚合徽章由
  // App.vue 的筛选栏 按 countActive 实时刷新；面板内三个标签复用 fcap* 文案。
  fText("f-toggle-label", "filterToggle");
  fText("f-tab-name", "fcapName");
  fText("f-tab-kind", "fcapKind");
  fText("f-tab-time", "fcapTime");
  fText("f-clear-chips", "filterClearAll");
  fPlaceholder("f-name", "filterNamePlaceholder");
  fPlaceholder("f-path", "filterPathPlaceholder");
  fPlaceholder("f-ext-search", "filterExtSearch");
  fText("f-label-case", "filterCaseSensitive");
  fText("f-label-glob", "filterGlob");
  fText("f-label-name-exclude", "filterExcludeName");
  fText("f-label-path-exclude", "filterExcludePath");
  fText("f-label-groups-exclude", "filterExcludeGroups");
  fText("f-label-exts-exclude", "filterExcludeExts");
  fText("f-label-time-exclude", "filterExcludeTime");
  fText("f-panel-groups", "filterPanelGroups");
  fText("f-panel-kind", "filterPanelKind");
  fText("f-panel-time", "filterPanelTime");
  fText("f-ext-all", "filterExtAll");
  fText("f-ext-none", "filterExtNone");
  fText("f-time-from-label", "timeFrom");
  fText("f-time-to-label", "timeTo");
  const head = (sel: string, key: TKey): void => {
    const el = document.querySelector(sel);
    if (el) el.textContent = t(key);
  };
  head(".col-name", "colName");
  head(".col-dir", "colDir");
  head(".col-type", "colType");
  head(".col-mtime", "colMtime");
  head(".col-size", "colSize");
  // 查询中遮罩文案（票 #94）：语言切换即时生效，与 renderSearchOverlay 的每次刷新同源。
  const so = document.getElementById("search-overlay-text");
  if (so) so.textContent = t("searching");
  const pe = document.getElementById("preview-empty");
  if (pe) pe.textContent = t("previewHint");
  // #162：分隔条 aria-label 随语言切换（设置面板保存语言后会重调本函数）
  const splitter = document.getElementById("splitter");
  if (splitter) splitter.setAttribute("aria-label", t("splitterLabel"));
}
