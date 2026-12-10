# rsTxtSearcher — Mac 原生全文搜索（Tantivy 核心）复刻方案

> 状态：**历史方案文档**（2026-09-10 第 1 轮定稿：Tauri 跨平台壳 + `~/.rstxt` 数据目录）。本文件保留初始架构与决策的原始措辞，不再维护阶段进度；当前落地状态以 `AGENTS.md` 为准，票据进度见 GitHub issues。下方清单与 v1 范围均为历史基线，不代表当前完成度。

## Context(为什么做)

复刻 `/Applications/anytxt.app/`(AnyTXT Searcher 1.3.3173, CBEWIN Tech, Qt 跨平台版)为一个 **跨平台(Tauri)** 全文内容搜索软件,核心索引引擎用 **Tantivy**(Rust)。

原软件定位:"文件内容秒搜" — 本地离线全文搜索引擎,对数十种文档格式提取文本后建立倒排索引,按关键词快速检索内容、高亮预览、过滤(类型/目录/时间)、管理索引。

## 原软件逆向分析(/Applications/anytxt.app/)

### 进程架构(5 个二进制,均为 x86_64)
| 进程 | 体积 | 职责 |
|---|---|---|
| `ATGUI` | 24MB | Qt GUI 主程序:搜索/结果/预览/设置/书签/历史/HTTP搜索服务(Qt CHTTPServer,默认端口 9966)/用户授权 |
| `ATService` | 5.8MB | launchd 后台索引服务("Full-Text Indexing Engine"):枚举+监控文件、解析文本、构建索引、JSON-RPC 服务(UNIX socket) |
| `ATOHHelper` | 140MB | OCR RPC 服务(`ATRpcServer.OCR`):OpenCV 4.0.6 + Wt 3.7.0 + GPU 加速,图片文字识别 |
| `ATDHelper` / `ATDHelper2` | 9.5/2MB | 文档解析助手:OOXML/ODF 解析(CommonXMLDocumentParser、ODFOOXMLParser) |

### 核心技术栈(从二进制字符串提取)
- **索引**:SQLite 3.46.0 + **FTS5**(含 fts5vocab);数据库用 **sqlite_crypt**(SQLCipher 兼容)加密;设置表 `Setting(key,value)`、`ExtSupportStat(ext,stat)`、浏览历史表 `(ID,SEARCHWORDS,TIME,NAME,PATH)`
- **中文分词**:**cppjieba 5.1.0**(Jieba C++ 移植:dict/hmm/stop_words),`CIdeoWords` 词表 + `CharDistributionAnalysis` 编码/字符分析
- **IPC**:Qt JsonRpc over **UNIX domain socket**(GUI↔Service,Service↔OCR 均为 RPC);另有 HTTP 搜索(浏览器远程搜,端口 9966)
- **PDF**:MuPDF(AGPL)封装为 `Libs/libPdfCore.dylib`;**xlsx**:QXlsx;**压缩包**:bit7z + lib7z + libminizip;另含 OpenCV 4.0.6(libopencv_world.406)
- **文本编码检测**:universalchardet(类 chardet)
- 索引数据文件扩展名:`.ati` / `.atc`;排除目录模式:`tmp|temp|cache|log|dump|.db|.sqlite|.dat|moc_|qrc_|journal` 等

### 功能清单(自 zh_CHS.ini + 符号表)
- 搜索:模糊/精准(全词)模式;高级搜索操作符 `& | ! ( ) "完全匹配"`;正则搜索;大小写/全词匹配;繁简中文混合搜索;从现有结果中搜索/排除
- 过滤:文件类型分类(Word/电子表格/幻灯片/电子书/图片/代码/压缩归档/全部)+ 目录 + 时间段(今天/昨天/本周/本月/近三月/今年/近三年/三年以前);文件名过滤
- 结果:列(名称/目录/类型/修改日期/大小)、相似度或修改时间排序、匹配内容预览(高亮+行号+浮动预览窗口)、翻页
- 索引管理:按文件类型设置包含/排除目录规则;自动更新(30分/1/2/4 小时/每天定时);立即更新;重建索引;存储路径设置;索引进度/剩余时间
- 文件类型支持:txt 及代码(200+ 扩展名)、doc/docx、xls/xlsx、ppt/pptx、pdf、wps/et/dps、eid/eis/eip、ODF/OFD、eml、epub/mobi/chm/fb2/azw、xmind/mm、图片(OCR:jpg/png/bmp)、二进制(exe/dll)、zip/7z/rar/iso
- 其他:托盘+全局热键(Alt+Q)唤醒、目录右键菜单、书签/分组、浏览历史、多语言(17 种)、主题(默认/浅色/深色)、开机自启、导出结果、授权/登录(付费功能:预览、高级搜索、主题)
- 命令行:`atgui /s 关键字 [/d 盘符] [/e 后缀]`

## 目标环境(本机)

- **Apple Silicon (arm64)**,macOS 26.6.2,Homebrew 6.0.21,Swift 6.3.3 + Xcode CLT
- **无 Rust 工具链**(无 ~/.cargo / ~/.rustup),**离线环境**,用户手动安装所需包(待给出清单)
- 工作目录 `/Users/innersea/works/rsTxtSearcher/` 为空 git 仓库

## Approach(推荐方案)

**Tauri v2 跨平台壳 + Rust/Tantivy 核心(同进程,无需 FFI 层)**:

```
┌──────────────────────────────────────────────────┐
│  Tauri v2 应用(跨平台: macOS / Windows / Linux)    │
│  前端: Vite + TypeScript(原生 webview 渲染)        │
│  搜索框·结果表格·预览高亮·索引管理·设置·托盘·热键    │
├─────────── Rust 后端(编译进同一二进制) ───────────┤
│  core:      Tantivy 索引/检索 + jieba 分词         │
│  parsers:   各格式文本提取(docx/xlsx/pptx/pdf/eml…) │
│  service:   目录遍历 + notify 文件监控 + 增量更新    │
└──────────────────────────────────────────────────┘
```

- **同进程架构**:Tauri 的 `[command]` 即 Rust↔JS IPC,替代原版的 UNIX socket JSON-RPC;无需 cdylib/FFI 桥接(已取消)
- **数据目录**:根目录 `~/.rstxt/`,可用环境变量 **`RSTXT_HOME`** 覆盖:
  - `config.toml` — 设置(索引规则/热键/主题/更新周期)
  - `index/` — Tantivy 索引
  - `meta.db` — SQLite(rusqlite bundled 编译,免系统依赖):文件注册表(path/mtime/size)、搜索历史、书签
  - `logs/`
- **中文分词**(已确认):`jieba-rs` 定制 Tantivy tokenizer 用于精准(全词)搜索;Tantivy 内置 `cjk` tokenizer 用于模糊搜索;繁简混搜用 `opencc` 或同形词扩展(二期)
- **跨平台选型**(已确认,全部跨平台 crate):
  - 文件监控: `notify`(macOS FSEvents / Linux inotify / Windows ReadDirectoryChanges)
  - 遍历: `walkdir`;编码检测: `chardet` + `encoding_rs`(纯 Rust,替代原版 universalchardet)
  - 托盘/热键/自启: Tauri v2 `tray-icon` / `global-hotkey` / `autostart`
  - PDF: ~~v1 用纯 Rust `pdf-extract`~~ → **2026-10-02 改为 `unpdf` 0.23（`default-features = false`,MIT,纯 Rust）**。改判理由（实测 resolver 闭包 + 源码检索,非估计）：`pdf-extract` 源码里**不含任何预定义 CJK CMap 表**（grep `UniGB|AdobeGB|cid_to_unicode` 全无）,对没有 `/ToUnicode` 的 Type0/CID 中文字体（国产 PDF 生成器常态）**静默丢字**——中文用户搜不到字,这条线是残的;`unpdf` 内置 Adobe-GB1/Japan1/CNS1 的 CID→Unicode 表（7.3MB）,是唯一验证过覆盖的纯 Rust 选项。排除项:`mupdf` 是 **AGPL-3.0**（桌面应用分发不可接受）且需系统 libmupdf;`pdfium-render` 需**联网下载三平台 libpdfium**,破坏"每次 `cargo build` 全离线"这一仓库性质,且其文档明示非线程安全;`pdf_oxide` 要 60 个新 crate 且自带进程级全局字体缓存（#732/#407 跨文档缓存键冲突,长驻索引器上是真风险）。**须 `default-features = false`**:默认 feature 含 `ai`(会拉 `ureq`/`rustls`/整棵 `icu_*`,面向 LLM 管线而非索引),关掉后仅 +14 crate;`refine` 只影响 markdown 渲染,我们要 `plain_text()`,关掉零损失。
  - **已知风险**:unpdf 2026-01-28 才发布、单一主作者、血统源自 pdf_oxide → 继承上述全局缓存缺陷。故设**上线闸门**:先由 `scripts/generate-pdf-fixtures.py` 生成的 CJK 语料（尤其**无 `/ToUnicode`** 的 `cjk_predefined.pdf`）过测试,并以 poppler `pdftotext` 为独立基准对拍,通过才进主干。
  - OOXML: docx/pptx 用 `quick-xml`;xlsx/**xls** 用 `calamine`(纯 Rust,覆盖新旧格式)
  - eml: `eml-parser`;epub: `epub-rs`;zip: `zip`;7z: `sevenz-rust`(纯 Rust);tar: `tar`;**rar 无可靠纯 Rust 读库 → v1 不做**
- **进程模型**(已确认):初版索引服务跑在 App 进程内;后续可拆独立 daemon(跨平台,macOS 用 launchd)
- **元数据加密**(默认决策,可调):不加密,保持简单(原版为 SQLCipher,非复刻必需)

### 离线依赖策略(按"尽量现成"原则)
1. **Rust 工具链**:rustup 一行命令安装(`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`);若执行环境完全断网,用 rustup 官方 arm64 tarball + `rustup-init` 本地安装(清单见 Step 0)
2. **crates**:联网机器上 `cargo vendor` 生成 `vendor/` 目录 + `Cargo.lock`,整目录拷入(清单在 Step 0 固定)
3. **npm**:前端保持极简(Vite + TypeScript,无 UI 框架),联网机器 `npm install` 后打包 `package-lock.json` + 全部 `*.tgz`(`npm pack` 清单),或整目录拷贝 `node_modules/`;完全断网时零构建方案:静态 HTML/JS 直接放 `frontend/`(备选)
4. **系统依赖**:zstd/lz4 由 `zstd-sys`/`lz4-sys` 用 cc 从源码编译(macOS 已有 Xcode CLT ✓;Windows 需 VS Build Tools,Linux 需 build-essential — 仅交叉目标机需要)

## Files to modify(规划)

```
rsTxtSearcher/
├── PLAN.md                     # 本文件
├── package.json                # 前端依赖(极简: vite + typescript)
├── frontend/                   # Tauri 前端: index.html, src/main.ts, src/style.css
│   └── src/                    #   组件: 搜索栏/结果表格/预览/设置/索引管理
├── Cargo.toml                  # workspace: app / core / parsers / service
├── crates/
│   ├── app/                    # tauri 二进制: 窗口/托盘/热键/[command] 注册
│   ├── core/                   # tantivy 索引+检索+jieba 分词+meta.db (crate: rstxt-core)
│   ├── parsers/                # 各格式文本提取 (crate: rstxt-parsers)
│   └── service/                # 遍历/notify 监控/增量更新/进度 (crate: rstxt-service)
├── scripts/                    # 离线安装/打包/vendor 清单脚本
└── vendor/                     # cargo vendor 输出(离线 crates,构建时生成)
```

## 已确认决策(第 1 轮反馈)

1. UI 壳 = **Tauri v2**(跨平台,不用 macOS 原生 SwiftUI)
2. 数据根目录 = **`~/.rstxt/`**,env **`RSTXT_HOME`** 可覆盖
3. 分词 = jieba 精准 + tantivy cjk 模糊(方案可行)
4. 进程模型 = 初版 App 进程内索引,后续拆 daemon
5. Rust 工具链 = 现成一行命令(rustup);其余依赖尽量跨平台纯 Rust

## v1 范围(默认建议,可在评审中调整)

- **一期(v1)**:文本/代码(200+ 扩展名)、PDF、docx/xlsx/pptx(含旧 xls)、eml、zip/7z/tar 归档内文件;功能:模糊/精准搜索、高级语法 `& | ! ( ) "…"`、类型/目录/时间过滤、结果表格、内容预览高亮、索引管理(包含/排除规则)、定时+立即增量更新、托盘+热键、中英文界面
- **二期**:旧 OLE doc/ppt、epub/mobi/chm、图片 OCR(重,原版为独立 140MB 进程)、wps/ofd、二进制、繁简混搜、正则搜索、HTTP 远程搜索、书签/历史/导出、i18n 全量
- 砍掉/缓做:rar 解压(无纯 Rust 读库)、付费授权体系(原版有,复刻版不做)

## Steps(实施清单)

> 当前状态核对（2026-12-11）：Step 6 已于 2026-10-22 落地（#113–#116）；Windows 侧 `rstxt://`（#121）/ 自启（#122）/ 右键「在此搜索」（#123）与 NSIS per-user 打包（#126）另见 `AGENTS.md`。macOS 打包/签名与 Linux 发布按 ADR-0006 延期，i18n 落地为 zh/en 双语。原 v1 范围中的 eml 与 zip/7z/tar 归档未纳入，实际抽取范围为文本/代码 + PDF + Office（docx/pptx/xlsx/xls）。

- [x] **Step 0 离线环境准备**:输出工具链安装清单(rustup 一行命令 / 断网 fallback tarball)+ 固定 `Cargo.lock` 版本 + `cargo vendor` crates 清单 + npm tgz 清单;本机验证 `cargo build` 通过（2026-10-01 完成,详见 `scripts/offline-setup.md`:npm 采用 cache 快照路径而非 tgz 清单）
- [x] **Step 1 项目骨架**:Cargo workspace(app/core/parsers/service)+ Tauri v2 空窗口 + Vite 前端 + IPC 冒烟(ping command)+ 打包冒烟(tauri build)（2026-10-01 完成）
- [x] **Step 2 core 索引/检索**:Tantivy schema(path/name/ext/category/mtime_i64/size/内容字段,external content 模式);jieba 精准 tokenizer + cjk 模糊 tokenizer;查询构造(布尔/短语/模糊/范围 mtime/term ext);高亮 snippet;meta.db(rusqlite)文件注册表;单元测试（2026-10-01 完成,"external content 模式"歧义与 Q1a/Q2a/Q3 语义见 `GLOSSARY.md`;mtime 走结构化参数而非文本语法）
- [x] **Step 3 parsers 文本提取**(2026-10-01 范围修订,用户批准:先纯文本/代码跑通全流程):编码检测(chardetng+encoding_rs,BOM 优先)+二进制嗅探+10MiB 截断;ext/特殊名→category 表(text/code)入 rstxt-core 作单一事实源;**后置到后续增量票**:docx/pptx(quick-xml)、xlsx+xls(calamine)、eml(eml-parser)、zip/7z/tar 归档(解压后递归解析)（2026-10-01 完成:12 单元测试红→绿 + fixtures/corpus 四文件端到端冒烟;解码语义见 `GLOSSARY.md`）
- [x] **Step 5.5 pdf 抽取**(2026-10-02,Step 5 UI 改版后追加):类目 `pdf` 从"只登记不抽取"转为真抽取;页间空行拼接不插页码标记;护栏(2026-10-03 #51 修订)= 抽出字符上限 20,000,000(拒收 `TooLarge`)+ 文件上限 64MiB(拒收)+ 墙钟 5s(拒收 `Timeout`),**一律失败不截断**:原字符上限 2,000,000 的截断已删除(纯静默数据丢失,`unpdf` 早已完整解析),失败写 `<数据目录>/logs/scan-failures.log` 并计入 `files_failed`(状态列随 #26 E1);无文本层扫描件**入库但正文为空**(静默跳过=告诉用户"文件不存在"),不做 OCR;预览标注行号来自文本层;`ExtractError` 增 `Parse`/`TooLarge`/`Timeout`;抽取可行性收敛到 parsers 的 `is_extractable`,扫描器不再自带 Text|Code 副本;语料 = `scripts/generate-pdf-fixtures.py` 确定性生成并入库,以 poppler `pdftotext` 对拍（术语与理由见 `GLOSSARY.md`;库改判见上方"跨平台选型"）
- [x] **Step 4 service 扫描/增量**:walkdir 遍历(默认排除目录规则,仿原版)+ notify 监控事件队列 + 工作线程池解析 + 增量更新(新增/变更/删除)+ 进度/ETA + 定时扫描(30分/1/2/4小时/每天)（2026-10-01 完成:config/扫描器/watcher/scheduler/Service 句柄;PLAN:131 增删改验证测试 3 跑稳定;语义细节见 `GLOSSARY.md`）
- [x] **Step 5 前端 UI**:搜索栏(模糊/精准切换+「正则」预留按钮)+ 结果表格(名称/目录/类型/修改时间/大小,虚拟化滚动,排序)+ 过滤(类型分类/目录/时间段)+ 预览面板(高亮+行号)+ 设置页(索引管理/包含排除规则/存储路径/热键/主题)+ 中英文
- [ ] **Step 6 系统集成**:托盘图标(含索引状态✓)、全局热键唤出、开机自启、目录右键"在此搜索"(macOS:Finder 扩展可选)、命令行参数(`--search 关键词 --ext xxx`)
- [ ] **Step 7 打包/i18n**:tauri bundle(.app/.dmg/.msi/.deb),图标,版本号

## Verification(验证方式)

- **离线构建验证**:`cargo build --offline` + `npm run build`(用 vendored 依赖)+ `tauri build` 出 .app
- **单元测试**:jieba 分词正确性(全词/模糊对比)、各 parser 对真实样本文件提取、查询构造(布尔/短语/范围)
- **端到端**:对已知语料目录(含中文文档/Office/PDF/压缩包)全量索引 → 关键词搜索 → 结果数与高亮预览抽查
- **增量验证**:新增/修改/删除文件后,等待 notify 事件,再搜索确认结果更新
- **性能抽查**:1 万文件规模下首屏搜索 < 1s、增量扫描进度与 ETA 合理
- **体验对比**:同一目录用 AnyTXT 与 rsTxtSearcher 搜相同关键词,对比召回与耗时
