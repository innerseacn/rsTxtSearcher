# rsTxtSearcher

> 输入一个词，找出电脑里所有提到它的文件——不只是文件名，还有文件里的内容。

[![CI](https://github.com/innerseacn/rsTxtSearcher/actions/workflows/ci.yml/badge.svg)](https://github.com/innerseacn/rsTxtSearcher/actions/workflows/ci.yml) [![Release](https://img.shields.io/github/v/release/innerseacn/rsTxtSearcher)](https://github.com/innerseacn/rsTxtSearcher/releases)

rsTxtSearcher 是一个**完全在本机运行**的全文搜索工具：先把文件的内容建立索引，之后搜索时直接查索引，所以即使文件很多、内容很长，也能很快得到结果。

它最初是作为 [AnyTXT Searcher](https://anytxt.net/) 的开源替代而开始的——保留那种「全盘找字」的体验，同时把索引和数据都留在你自己的机器上。

## 它能做什么

- **搜内容，也搜文件名**：支持中文分词，可选「精准」（按字面连续匹配）或「模糊」两种查找方式。
- **一眼看到命中位置**：结果列表带片段预览，点开可看全文或表格，搜索词高亮，还能在预览里继续查找；命中行可高亮选中，长内容支持虚拟滚动和命中位置小地图，表格列宽更紧凑。
- **随时停下扫描**：扫描过程中可以点击取消；结果行悬浮即可快速操作。
- **按需要收窄**：按目录、文件类型、扩展名、修改时间筛选；类型分组和排除开关都在界面上。
- **支持常见文档**：纯文本和代码、CSV/TSV、Excel（xlsx/xls）、Word/PPT（docx/pptx 及老版 doc/ppt）、PDF 文字层。
- **扫描件和图片**：可启用可选的 OCR 插件识别图片和扫描 PDF 里的文字；即使不启用，扫描件 PDF 也能按文件名搜到，并被单独标注出来。独立的「插件」页可查看插件运行状态、日志，并对旧文件按需重新识别。
- **索引跟着文件走**：文件增删改后自动更新；也可以为某个目录单独建「就地索引」，索引数据就放在那个目录里。
- **Windows 桌面集成**：托盘常驻、全局热键、开机自启、资源管理器右键「在此搜索」，以及 `rstxt://` 链接。
- **给脚本用的只读工具**：`rstxt-agent` 提供命令行和 MCP 两种只读入口，方便把搜索结果接进别的工具。
- **中英文界面与主题切换**。

## 0.2.0 新增

- 预览体验升级：命中行高亮与选择、紧凑表格、虚拟滚动、统一命中面板与小地图；大表格预览加了缓存与内存预算。
- 扫描可取消，搜索结果行增加悬浮快捷操作。
- 新增「插件」管理页：查看内置 OCR 插件状态与日志，精确重抽旧文件；OCR 扫描件标记更准确。
- 修复 Windows 与 Linux 上的若干稳定性与 CI 问题。

完整记录见 [`CHANGELOG.md`](CHANGELOG.md)。

## 下载安装

打版本标记时会自动生成 Windows 与 macOS 安装包：

- **Windows 64 位**：`*_x64-setup.exe`（NSIS，安装到当前用户，无需管理员权限）
- **macOS**：`*.dmg`，分 Apple Silicon（M 系列芯片）与 Intel 两种

- GitHub（主站）：[Releases](https://github.com/innerseacn/rsTxtSearcher/releases)
- cnb.cool（国内镜像）：[仓库页面](https://cnb.cool/innerseacn/rsTxtSearcher) 的 Releases

每个安装包都附带同名的 `.sha256` 校验文件，下载后可核对摘要。安装包**尚未做代码签名**：Windows 首次运行时可能弹出 SmartScreen 提示，选「仍要运行」；macOS 若提示「已损坏」，在终端执行 `xattr -d com.apple.quarantine <dmg路径>` 后再打开。

## 平台说明

| 平台 | 状态 |
| --- | --- |
| Windows | 正式发布，安装包与桌面集成均可用 |
| macOS | 自动发布未签名、未公证的 dmg 安装包（Apple Silicon / Intel） |
| Linux | 可从源码构建，主要用于开发；不提供安装包 |

## 从源码构建

项目把 Cargo 依赖随仓库一起放在 `vendor/`，前端依赖用 `package-lock.json` 锁定，因此构建默认离线：

```sh
npm ci
npm run tauri build
```

各系统需要的 WebKit/GTK 等环境准备见 [`scripts/offline-setup.md`](scripts/offline-setup.md)。

## 隐私

索引、`meta.db`、配置和日志都放在本机数据目录（默认 `~/.rstxt/`，可用 `RSTXT_HOME` 覆盖）。搜索和预览不上传任何内容，也没有账号或云服务。

## 致谢

### 灵感来源

**AnyTXT Searcher**（[官网](https://anytxt.net/)）是本项目最初的启发者。它在本地全文搜索上的产品形态——先建索引、再瞬间搜字——是我们想要复刻的体验。感谢它长期免费提供服务，也感谢它证明了这条产品路线的价值。

### 开源依赖

本项目站在很多优秀开源项目的肩膀上。主要直接依赖如下（完整清单见 `Cargo.lock`、`package-lock.json` 和 `plugins/ocr-rapidocr/components.json`）：

- **搜索与数据**：Tantivy、jieba-rs、SQLite（rusqlite）、Rayon、serde、serde_json、toml、chrono、jiff、tempfile
- **文档解析**：chardetng、encoding_rs、calamine、cfb、quick-xml、unpdf、zip、md-5、sha1、sha2、aes、rc4、base64
- **桌面与界面**：Tauri、Vue 3、Vite、TypeScript，以及 Tauri 的 opener / dialog / global-shortcut / autostart / single-instance 插件
- **文件监控与系统接口**：notify、walkdir、windows-sys
- **OCR 插件**：RapidOCR、ONNX Runtime、OpenCV、pypdfium2、numpy、Pillow、shapely、pyclipper、omegaconf、protobuf、flatbuffers，以及 requests、PyYAML、colorlog、certifi、charset-normalizer、idna、packaging、six、tqdm、urllib3、crc32c
- **安装包**：NSIS 与 Tauri 的 NSIS 工具链

感谢所有这些项目的作者和维护者。各依赖的许可证随源码一起保留在 `vendor/` 和 `plugins/ocr-rapidocr/LICENSES/`。

## 许可证

本项目采用 [MIT 许可证](LICENSE)。第三方依赖保留各自的许可证，详见上文致谢与 `vendor/`、`plugins/ocr-rapidocr/LICENSES/`。
