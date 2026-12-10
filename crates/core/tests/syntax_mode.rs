//! Ticket #66: 语法模式定型（#48）解析器集成测试。
//!
//! 把手测清单 A 区第 6 条「语法模式定型」的解析器部分转成自动化测试：
//! - 全角算符 ≡ 半角算符（含双字符 `&&`/`||` 行为一致）
//! - 未闭合引号 → `parse:unterminated_quote`（经 `SearchError` 透传）
//! - 正则模式占位（二期）护栏：正则元字符按字面量处理
//!
//! 只测查询解析器逻辑；前端反馈行渲染 / 正则按钮 disabled 留手测。
//! 不碰真实 `~/.rstxt/`：端到端用例用 in-ram 索引。

use rstxt_core::indexer::Indexer;
use rstxt_core::query::{parse, Node, ParseError};
use rstxt_core::registry::{FileRecord, FileStatus};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{export_terms, search, Mode, SearchOptions};
use std::collections::HashSet;
use tantivy::Index;

// ---- helpers -----------------------------------------------------------

fn record(path: &str, ext: &str, mtime: i64) -> FileRecord {
    FileRecord {
        path: path.to_string(),
        ext: ext.to_string(),
        category: "text".into(),
        mtime_i64: mtime,
        size: 1024,
        indexed_at: Some(mtime),
        status: FileStatus::Indexed,
        fail_detail: None,
        failed_at: None,
        no_text_layer: false,
    }
}

/// In-ram index with two fixture documents; reader refreshed after commit.
fn fixtures() -> (Index, tantivy::IndexReader) {
    let schema = build_schema();
    let index = Index::create_in_ram(schema);
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

    indexer
        .upsert(&record("/lib/a.md", "md", 1_700_000_000), "我爱北京天安门")
        .unwrap();
    indexer
        .upsert(&record("/lib/b.txt", "txt", 1_700_000_500), "我喜欢吃苹果香蕉")
        .unwrap();
    indexer.commit().unwrap();
    reader.reload().unwrap();
    (index, reader)
}

fn paths(hits: &[rstxt_core::search::Hit]) -> HashSet<String> {
    hits.iter().map(|h| h.path.clone()).collect()
}

// ---- 全角算符 ≡ 半角算符 ----------------------------------------------

#[test]
fn syntax_full_width_and_equivalent_to_ascii() {
    // 全角 ＆ ≡ 半角 &：AST 完全相等
    assert_eq!(
        parse("报告＆备忘").unwrap(),
        parse("报告 & 备忘").unwrap()
    );
    assert_eq!(
        parse("报告＆备忘").unwrap(),
        Node::And(vec![
            Node::Term("报告".into()),
            Node::Term("备忘".into())
        ])
    );
}

#[test]
fn syntax_full_width_or_equivalent_to_ascii() {
    // 全角 ｜ ≡ 半角 |：AST 完全相等
    assert_eq!(
        parse("苹果｜香蕉").unwrap(),
        parse("苹果 | 香蕉").unwrap()
    );
    assert_eq!(
        parse("苹果｜香蕉").unwrap(),
        Node::Or(vec![
            Node::Term("苹果".into()),
            Node::Term("香蕉".into())
        ])
    );
}

#[test]
fn syntax_full_width_not_equivalent_to_ascii() {
    // 全角 ！ ≡ 半角 !：AST 完全相等
    assert_eq!(parse("！旧版").unwrap(), parse("!旧版").unwrap());
    assert_eq!(
        parse("！旧版").unwrap(),
        Node::Not(Box::new(Node::Term("旧版".into())))
    );
}

#[test]
fn syntax_full_width_parens_equivalent_to_ascii() {
    // 全角 （） ≡ 半角 ()：分组优先级一致
    assert_eq!(
        parse("（苹果｜香蕉）＆备忘").unwrap(),
        parse("(苹果 | 香蕉) & 备忘").unwrap()
    );
}

#[test]
fn syntax_double_full_width_operators_match_double_ascii_behavior() {
    // 双字符 && / || 当前实现报错（重复算符是语法错误）；
    // 全角双字符的行为必须与半角完全一致（错误相等 = 等价）。
    let ascii_and = parse("a && b");
    let full_and = parse("a ＆＆ b");
    assert!(ascii_and.is_err(), "ascii && should error: {ascii_and:?}");
    assert!(full_and.is_err(), "full-width && should error: {full_and:?}");
    assert_eq!(ascii_and.unwrap_err(), full_and.unwrap_err());

    let ascii_or = parse("a || b");
    let full_or = parse("a ｜｜ b");
    assert!(ascii_or.is_err(), "ascii || should error: {ascii_or:?}");
    assert!(full_or.is_err(), "full-width || should error: {full_or:?}");
    assert_eq!(ascii_or.unwrap_err(), full_or.unwrap_err());
}

// ---- 未闭合引号 → parse:unterminated_quote -----------------------------

#[test]
fn syntax_unterminated_quote_returns_stable_error_code() {
    let err = parse("\"未闭合").unwrap_err();
    assert!(matches!(err, ParseError::UnterminatedQuote));
    assert_eq!(err.code(), "parse:unterminated_quote");

    // 经 search() 透传：SearchError::Parse 的 code 不变
    let (_index, reader) = fixtures();
    let opts = SearchOptions::default();
    let search_err = search(&reader, "\"未闭合", &opts).unwrap_err();
    assert_eq!(search_err.code().unwrap(), "parse:unterminated_quote");
}

#[test]
fn syntax_unterminated_quote_cjk_and_curly_variants() {
    // 中文内容未闭合
    assert_eq!(
        parse("\"北京 天安门"),
        Err(ParseError::UnterminatedQuote)
    );
    // 弯引号未闭合
    assert_eq!(
        parse("\u{201C}未闭合"),
        Err(ParseError::UnterminatedQuote)
    );
    // 混配（弯开直闭）→ 未闭合
    assert_eq!(parse("\u{201C}abc\""), Err(ParseError::UnterminatedQuote));
    // 错误 code 一致
    assert_eq!(
        parse("\"未闭合").unwrap_err().code(),
        "parse:unterminated_quote"
    );
}

// ---- 正则模式占位（二期）护栏 -----------------------------------------

#[test]
fn syntax_regex_placeholder_guard_parses_regex_as_literal_term() {
    // 正则元字符在语法模式下是普通字符，不产生正则语义、不报错
    for regex_query in ["/foo/", "foo.*", "a+b", "[abc]", "x?", "^start$", "a{2,3}"] {
        let node = parse(regex_query)
            .unwrap_or_else(|e| panic!("regex literal {regex_query:?} should parse: {e:?}"));
        assert_eq!(
            node,
            Node::Term(regex_query.to_string()),
            "regex literal {regex_query:?} must stay a literal term"
        );
    }
}

#[test]
fn syntax_regex_placeholder_guard_exports_literal_terms() {
    // export_terms 用于预览高亮：正则语法导出字面量片段，不拆分、不解释
    let terms = export_terms("/foo/", Mode::Precise);
    assert!(!terms.is_empty(), "regex literal should yield terms");
    for term in &terms {
        assert!(
            "/foo/".contains(term.as_str()),
            "term {term:?} must be a literal substring of the query"
        );
    }

    let terms = export_terms("foo.*", Mode::Fuzzy);
    assert!(!terms.is_empty(), "regex literal should yield terms");
    for term in &terms {
        assert!(
            "foo.*".contains(term.as_str()),
            "term {term:?} must be a literal substring of the query"
        );
    }
}

#[test]
fn syntax_regex_placeholder_guard_search_matches_literal_content() {
    // 端到端：索引含 /foo/ 的文件，搜 /foo/ 能搜到（字面匹配，非正则语义）
    let schema = build_schema();
    let index = Index::create_in_ram(schema);
    register_tokenizers(&index);
    let reader = index.reader().unwrap();
    let mut indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();

    indexer
        .upsert(
            &record("/t/literal.txt", "txt", 1_700_000_000),
            "路径 /foo/bar 在这里",
        )
        .unwrap();
    indexer
        .upsert(&record("/t/other.txt", "txt", 1_700_000_000), "没有匹配内容")
        .unwrap();
    indexer.commit().unwrap();
    reader.reload().unwrap();

    let opts = SearchOptions::default();
    let hits = search(&reader, "/foo/", &opts).unwrap();
    assert_eq!(
        paths(&hits),
        HashSet::from(["/t/literal.txt".to_string()]),
        "regex literal must match content literally"
    );
}

// ---- 全角算符端到端 ----------------------------------------------------

#[test]
fn syntax_full_width_operators_search_end_to_end() {
    let (_index, reader) = fixtures();
    let opts = SearchOptions::default();

    // 全角 & 搜索结果与半角 & 一致
    let ascii = search(&reader, "苹果 & 香蕉", &opts).unwrap();
    let full = search(&reader, "苹果＆香蕉", &opts).unwrap();
    assert_eq!(paths(&ascii), paths(&full));
    assert_eq!(paths(&ascii), HashSet::from(["/lib/b.txt".to_string()]));

    // 全角 | 搜索结果与半角 | 一致
    let ascii = search(&reader, "苹果 | 北京", &opts).unwrap();
    let full = search(&reader, "苹果｜北京", &opts).unwrap();
    assert_eq!(paths(&ascii), paths(&full));
    assert_eq!(
        paths(&ascii),
        HashSet::from(["/lib/a.md".to_string(), "/lib/b.txt".to_string()])
    );

    // 全角 ! 搜索结果与半角 ! 一致
    let ascii = search(&reader, "!苹果", &opts).unwrap();
    let full = search(&reader, "！苹果", &opts).unwrap();
    assert_eq!(paths(&ascii), paths(&full));
    assert!(!paths(&full).contains("/lib/b.txt"));
}
