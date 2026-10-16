# AnyTXT 复刻方案（v1 收口版）

> 状态：2026-10-16 锁定 · 四轮 grilling 决策存证见 #96 · 地图票 #25 已收口
> 对标证据：docs/research/anytxt-baseline.md（GUI / ini 基线）+ 2026-10 REA 二进制级静态证据（见文末附录）
> 执行票：Phase A = #97 / #98 / #99 · Phase B 存档 = #100

## 1. 目标

以 rsTxtSearcher 复刻 AnyTXT 的搜索体验主干（查询语法、五列排序、抽取管线、失败可见性、索引触发），并在四点上刻意超越：开放索引格式、字面量精准模式、可见 BM25 相关性、跨平台 Rust 单栈。

## 2. AnyTXT 架构结论（RE 基线）

- **组件**：ATGUI（Qt 桌面）/ ATService（launchd 常驻索引服务，com.cbewin.anytxt.service.plist）/ ATOHelper（内容抽取引擎）/ ATDHelper、ATDHelper2；五枚无扩展名主二进制 + Language/*.ini + resources/ + www/
- **抽取栈**：自研 libPdfCore.dylib（PDF 引擎，配套 224 枚 Adobe CMap 资源）；Office 抽取器（doc/docx/xls/xlsx/ppt/pptx token）；7-Zip；OpenCV（libopencv_world.406）+ Tesseract OCR（扫描件与图片）
- **分词**：cppjieba（MPSegment / FullSegment / SegmentTagged 单例）；词典运行时从 <app>/jieba/dict/{jieba.dict.utf8, hmm, idf, stop_words.utf8} 加载
- **索引**：每卷（per-volume）加密 SQLite + WAL（.ati / .atc 轮转）
- **配套库**：config.db（IndexStat / Setting / ExtSupportStat）、history.db（history / tags / tagname / bookmark）、http.db（user —— 多用户 HTTP 接口）
- **服务形态**：常驻索引服务 + Wt 3.7.0（libwt / libwthttp）局域网 Web 搜索 UI + 多用户
- **数据根**：~/Library/Application Support/com.cbewin.anytxt/{config,library}

## 3. 差距矩阵 v2（现状对账，2026-10-16）

| 维度 | AnyTXT | rsTxtSearcher 现状 | 决策 / 票 |
| --- | --- | --- | --- |
| 查询语法 | 条件面板（时间/大小/类型/路径规则） | 语法面板已落地（#75）、机器码 parse:* 已落地（#30） | 保持，不扩 |
| 排序 | 五列可排（含反向） | 全客户端排序已落地（#71） | 保持 |
| 命中摘要 | 摘要 + 悬停浮层 | 悬停浮层已移除（#86），改为预览内命中导航（磁盘全文回源，ADR-0004） | 刻意简化；四件套入 Phase B |
| 时间过滤 | 多档 + 区间语义 | 4 档 | **保持 4 档**；不扩 9 档、time_to 闭区间与反向不做（#96 R4） |
| 格式抽取 | PDF / Office / RTF / CHM / 压缩包 | pdf / docx / xlsx / pptx / csv 等已支持；**doc、ppt（OLE）缺失** | **Phase A：#97**（只补 doc/ppt） |
| OCR | Tesseract + OpenCV 内置 | 无 | **Phase B：#100**（先定 OcrEngine 接口） |
| 预览 | 内置预览 + 命中定位 | 磁盘全文回源 + 命中导航已落地 | Phase B 四件套：#100 |
| 历史 / 标签 | history.db 三库（history / tags / bookmark） | 无 | 不做（v1，#96 R2） |
| 服务化 | launchd 常驻 + 托盘 | 无（前台启动才扫描） | **不做**；索引触发对齐：#99（监控开关） |
| Web UI / 多用户 | Wt 局域网 UI + http.db | 无 | **不做**（#96 R1） |
| 失败 / 覆盖度上报 | IndexStat / ExtSupportStat 扩展名统计 | 解析失败面板已落地（#41）；**不支持格式静默丢失** | **Phase A：#98**（聚合 + 时间戳 + CSV） |
| 索引基座 | 每卷加密 SQLite（.ati/.atc WAL） | Tantivy 开放格式 | 保持（差异化） |
| Agent 通道 | 无（GUI + Web） | 无 | Phase B MCP(stdio) + CLI 只读：#100 |

## 4. 锁定决策（grilling 四轮，存证 #96）

- **平台**：macOS 优先
- **阶段**：两阶段收敛，无独立 C。A = P0 收口 + doc/ppt 抽取 + 失败上报；B = 预览四件套 + OCR + MCP/CLI
- **常驻服务**：不做（无 launchd / 无托盘）
- **Web UI / 多用户**：不做
- **格式边界**：v1 只新增 doc / ppt（OLE）；eml / rtf / zip / 7z / tar / rar / chm 不做
- **失败上报**：不支持格式与解析失败**分开**上报；聚合按扩展名可下钻；逐文件含原因与时间；CSV 导出
- **索引触发**：启动增量续扫（已有）+ 运行期持续（可开关，#99）+ 手动触发（已有）
- **时间档位**：保持 4 档
- **辅助数据**：搜索历史 / 标签收藏 / 扩展名统计不做（v1）
- **OCR**：Phase B 动工再定引擎，先设计 OcrEngine 接口
- **Agent**：MCP(stdio) + CLI 双轨，只读
- **索引基座**：Tantivy 开放格式（保持）

## 5. Phase A 收口清单

| 票 | 内容 | 要点 |
| --- | --- | --- |
| #97 | doc/ppt（OLE）抽取 | CFB 容器（cfb crate）→ Word FIB + piece table（0Table/1Table、fCompressed 双分支）；PPT recVer/recType 线性扫描（TextCharsAtom / TextBytesAtom / CString）；加密归类 Unsupported；三闸门 128MiB / 120s / 无字符上限 |
| #98 | 失败上报增强 | 扫描期不支持格式记账（unsupported_ext / unsupported_file）；Failed 补 failed_at；面板双分区（解析失败逐文件+时间 ｜ 不支持格式聚合+下钻）；两分区各自 CSV 导出 |
| #99 | 运行期监控开关 | config watch_enabled（默认 true）；运行期即时启停 watcher；settings 开关 + 三触发语义入文档 |

P0 收口项（查询语法 #75、排序 #71、parse:* #30、悬停移除 #86 等）均已落地，无遗留动作。

## 6. Phase B（范围锁定，动工时拆票，存档 #100）

1. **预览四件套**：命中位置列表 / 关键词分布 / 短语统计 / 预览内再搜索
2. **OCR**：OcrEngine 接口先行；引擎候选 macOS Vision（objc2）/ leptess / ocrs；范围 = 图片扩展名 + 图片型 PDF 页
3. **MCP(stdio) + CLI**：只读双轨，同源 ops（search / preview / stats / failures / open|reveal），crates/agent 复用 core

## 7. 刻意差异化（相对 AnyTXT）

1. **开放索引格式**：Tantivy 目录 vs 加密私有 .ati —— 可检查、可备份、可迁移
2. **字面量精准模式**：量子串直配（ADR-0003），不受分词切分影响
3. **可见 BM25 相关性**：排序分数可解释
4. **跨平台 Rust 单栈**：macOS 先行，Windows / Linux 同源

## 8. 非目标（v1 明确不做）

常驻 launchd / 托盘、局域网 Web UI、多用户、搜索历史 / 标签 / 收藏 / 扩展名统计、eml / rtf / zip / 7z / tar / rar / chm、9 档时间与 time_to 闭区间 / 反向、云端能力。

## 附录：RE 证据要点（2026-10）

- 组件：ATGUI / ATService / ATOHelper / ATDHelper / ATDHelper2（无扩展名）+ Language/*.ini + resources/ + www/
- Contents/Libs/：libPdfCore.dylib（自研 PDF）、lib7z.dylib、libminizip.1.dylib、libopencv_world.406.dylib、libwt / libwthttp 3.7.0、libtrans.1、Codecs/
- resources/：224 枚 Adobe CMap（CNS1 / GB1 / Japan1 / ETen-B5 / 90ms-RKSJ 全套）
- 分词：cppjieba（MPSegment / FullSegment / SegmentTagged，boost 链接）；词典路径 <app>/jieba/dict/
- launchd：com.cbewin.anytxt.service.plist（ATService 常驻）
- 数据根：~/Library/Application Support/com.cbewin.anytxt/{config,library}；per-volume .ati / .atc
- DB schema：config.db = IndexStat(ext, stat, total, group, rule) / Setting(key, value) / ExtSupportStat(ext, stat)；history.db = history(SEARCHWORDS, TIME, NAME, PATH) / tags(FILEID, TAGNAME, COMMENT) / tagname / tag(NAME, COMMENT) / bookmark(DIRECTORY, NAME, PATH)；http.db = user(NAME, PATHS, SESSIONS, VALUE, SALT, FUNCTION)
