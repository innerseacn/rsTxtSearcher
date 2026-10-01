use std::sync::Arc;

use jieba_rs::Jieba;
use tantivy::tokenizer::{
    LowerCaser, NgramTokenizer, TextAnalyzer, Token, TokenStream, Tokenizer,
};

#[derive(Clone)]
pub struct JiebaTokenizer {
    jieba: Arc<Jieba>,
}

impl Default for JiebaTokenizer {
    fn default() -> Self {
        static JIEBA: std::sync::OnceLock<Arc<Jieba>> = std::sync::OnceLock::new();
        Self {
            jieba: JIEBA.get_or_init(|| Arc::new(Jieba::new())).clone(),
        }
    }
}

pub struct JiebaTokenStream {
    tokens: Vec<Token>,
    idx: usize,
}

impl TokenStream for JiebaTokenStream {
    fn advance(&mut self) -> bool {
        if self.idx < self.tokens.len() {
            self.idx += 1;
            true
        } else {
            false
        }
    }

    fn token(&self) -> &Token {
        &self.tokens[self.idx - 1]
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.tokens[self.idx - 1]
    }
}

impl Tokenizer for JiebaTokenizer {
    type TokenStream<'a> = JiebaTokenStream;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        let words = self.jieba.cut(text, true);
        let mut tokens = Vec::with_capacity(words.len());
        for w in words {
            if w.word.trim().is_empty() {
                continue;
            }
            tokens.push(Token {
                offset_from: w.byte_start,
                offset_to: w.byte_end,
                position: 0,
                text: w.word.to_string(),
                position_length: 1,
            });
        }
        for (i, t) in tokens.iter_mut().enumerate() {
            t.position = i;
        }
        JiebaTokenStream { tokens, idx: 0 }
    }
}

pub fn jieba_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(JiebaTokenizer::default())
        .filter(LowerCaser)
        .build()
}

pub fn fuzzy_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(NgramTokenizer::new(1, 2, false).expect("1..=2 grams"))
        .filter(LowerCaser)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens_of(analyzer: &mut TextAnalyzer, text: &str) -> Vec<Token> {
        let mut stream = analyzer.token_stream(text);
        let mut out = Vec::new();
        while stream.advance() {
            out.push(stream.token().clone());
        }
        out
    }

    #[test]
    fn jieba_splits_chinese_words() {
        let mut a = jieba_analyzer();
        let text = "我爱北京天安门";
        let tokens = tokens_of(&mut a, text);
        let words: Vec<&str> = tokens.iter().map(|t| t.text.as_str()).collect();
        assert!(words.contains(&"北京"), "got {words:?}");
        assert!(words.contains(&"天安门"), "got {words:?}");
    }

    #[test]
    fn jieba_offsets_map_into_original_text() {
        let mut a = jieba_analyzer();
        let text = "全文搜索引擎 Rust 实现";
        for t in tokens_of(&mut a, text) {
            assert!(t.offset_from < t.offset_to);
            assert!(t.offset_to <= text.len(), "offset {}..{} beyond len {}", t.offset_from, t.offset_to, text.len());
            // offsets always point at the original text; token text may differ
            // by case because LowerCaser must not move offsets (tokenizer contract)
            assert_eq!(text[t.offset_from..t.offset_to].to_lowercase(), t.text.to_lowercase());
        }
    }

    #[test]
    fn jieba_positions_are_sequential() {
        let mut a = jieba_analyzer();
        let tokens = tokens_of(&mut a, "全文检索系统");
        for (i, t) in tokens.iter().enumerate() {
            assert_eq!(t.position, i);
        }
    }

    #[test]
    fn jieba_lowercases_ascii() {
        let mut a = jieba_analyzer();
        let tokens = tokens_of(&mut a, "Hello Rust");
        let words: Vec<&str> = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(words, vec!["hello", "rust"]);
    }

    #[test]
    fn fuzzy_emits_unigrams_and_bigrams() {
        let mut a = fuzzy_analyzer();
        let tokens = tokens_of(&mut a, "计算机");
        let words: std::collections::HashSet<&str> =
            tokens.iter().map(|t| t.text.as_str()).collect();
        for expected in ["计", "算", "机", "计算", "算机"] {
            assert!(words.contains(expected), "missing {expected}, got {words:?}");
        }
    }

    #[test]
    fn fuzzy_covers_substring_queries() {
        let mut a = fuzzy_analyzer();
        let doc: std::collections::HashSet<String> =
            tokens_of(&mut a, "全文搜索引擎").iter().map(|t| t.text.clone()).collect();
        let query: std::collections::HashSet<String> =
            tokens_of(&mut a, "搜索引").iter().map(|t| t.text.clone()).collect();
        assert!(!query.is_empty());
        for q in &query {
            assert!(doc.contains(q), "doc misses query gram {q}");
        }
    }

    #[test]
    fn fuzzy_lowercases_ascii() {
        let mut a = fuzzy_analyzer();
        let tokens = tokens_of(&mut a, "AB");
        let words: std::collections::HashSet<&str> =
            tokens.iter().map(|t| t.text.as_str()).collect();
        assert!(words.contains("ab"));
        assert!(words.contains("a"));
        assert!(words.contains("b"));
    }
}
