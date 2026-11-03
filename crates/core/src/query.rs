/// Abstract syntax tree of a user query string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// Bare word(s); cut into tokens at build time.
    Term(String),
    /// `"quoted phrase"` — ordered match in precise mode.
    Phrase(String),
    /// Implicit or explicit (`&`) conjunction; juxtaposition is AND.
    And(Vec<Node>),
    /// Disjunction (`|`).
    Or(Vec<Node>),
    /// Negation (`!`).
    Not(Box<Node>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    EmptyInput,
    UnterminatedQuote,
    UnbalancedParen,
    UnexpectedToken(String),
}

impl ParseError {
    /// Stable machine code for the frontend i18n map (#30 decision 2b). `Display`
    /// stays human-readable for logs; this is the contract the UI maps to zh/en.
    pub fn code(&self) -> String {
        match self {
            ParseError::EmptyInput => "parse:empty".to_string(),
            ParseError::UnterminatedQuote => "parse:unterminated_quote".to_string(),
            ParseError::UnbalancedParen => "parse:unbalanced_paren".to_string(),
            ParseError::UnexpectedToken(tok) => format!("parse:unexpected_token:{tok}"),
        }
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::EmptyInput => write!(f, "empty query"),
            ParseError::UnterminatedQuote => write!(f, "unterminated quote"),
            ParseError::UnbalancedParen => write!(f, "unbalanced parenthesis"),
            ParseError::UnexpectedToken(t) => write!(f, "unexpected token: {t}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Parse a query string into a [`Node`].
///
/// Grammar: `|` lowest, then `&`/juxtaposition, then `!`, then atoms —
/// atoms are `(...)`, `"phrase"`, or bare words.
pub fn parse(input: &str) -> Result<Node, ParseError> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return Err(ParseError::EmptyInput);
    }
    let mut parser = Parser { tokens, pos: 0 };
    let node = parser.parse_or()?;
    if parser.pos != parser.tokens.len() {
        return match parser.tokens[parser.pos] {
            Tok::RParen => Err(ParseError::UnbalancedParen),
            ref other => Err(ParseError::UnexpectedToken(tok_text(other))),
        };
    }
    Ok(node)
}

/// One row of the flattened query explanation (票 #146 分支 A).
///
/// `explain` reuses [`parse`], so an explainable query is exactly a searchable
/// one: the frontend renders these rows and never parses the query itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clause {
    /// Nesting level: 0 at the root, +1 per group / negation step.
    pub depth: u8,
    pub kind: ClauseKind,
    /// Atom text for `Term`/`Phrase`; `None` for operators.
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClauseKind {
    Term,
    Phrase,
    And,
    Or,
    Not,
}

/// Flatten `input` into pre-order clauses for the plain-language explanation
/// (#75 人话解释): a group row precedes its children, which sit one `depth`
/// deeper. Parse failures come back as [`ParseError`]; the UI already renders
/// their `parse:*` codes, so a failed query is simply not explained.
pub fn explain(input: &str) -> Result<Vec<Clause>, ParseError> {
    let node = parse(input)?;
    let mut out = Vec::new();
    flatten(&node, 0, &mut out);
    Ok(out)
}

fn flatten(node: &Node, depth: u8, out: &mut Vec<Clause>) {
    match node {
        Node::Term(text) => out.push(Clause {
            depth,
            kind: ClauseKind::Term,
            text: Some(text.clone()),
        }),
        Node::Phrase(text) => out.push(Clause {
            depth,
            kind: ClauseKind::Phrase,
            text: Some(text.clone()),
        }),
        Node::Not(inner) => {
            out.push(Clause {
                depth,
                kind: ClauseKind::Not,
                text: None,
            });
            flatten(inner, depth.saturating_add(1), out);
        }
        Node::And(children) => flatten_group(ClauseKind::And, children, depth, out),
        Node::Or(children) => flatten_group(ClauseKind::Or, children, depth, out),
    }
}

fn flatten_group(kind: ClauseKind, children: &[Node], depth: u8, out: &mut Vec<Clause>) {
    out.push(Clause {
        depth,
        kind,
        text: None,
    });
    for child in children {
        flatten(child, depth.saturating_add(1), out);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    And,
    Or,
    Not,
    LParen,
    RParen,
    Word(String),
    Phrase(String),
}

/// Operator characters accepted at operator position. Full-width forms are the
/// IME-typed equivalents and mean exactly the same thing (#30 decision 3) —
/// only at operator positions; inside a phrase every character stays literal.
fn is_op(c: char) -> bool {
    matches!(
        c,
        '&' | '|' | '!' | '(' | ')' | '＆' | '｜' | '！' | '（' | '）'
    )
}

/// Phrase openers: ASCII `"` and the CJK `“`. The matching close is `closing_for`.
/// A lone `”` is ordinary text — pasted Chinese prose must not become an error.
fn is_open_quote(c: char) -> bool {
    matches!(c, '"' | '\u{201C}')
}

/// Closing delimiter of an opener. `“` pairs with `”` only; mixing the two
/// families (`“abc"`) is an unterminated quote, not a match.
fn closing_for(open: char) -> char {
    match open {
        '\u{201C}' => '\u{201D}',
        _ => '"',
    }
}

/// Token text for error messages (never the `Debug` form — it reaches the UI).
fn tok_text(t: &Tok) -> String {
    match t {
        Tok::And => "&".to_string(),
        Tok::Or => "|".to_string(),
        Tok::Not => "!".to_string(),
        Tok::LParen => "(".to_string(),
        Tok::RParen => ")".to_string(),
        Tok::Word(w) | Tok::Phrase(w) => w.clone(),
    }
}

fn tokenize(input: &str) -> Result<Vec<Tok>, ParseError> {
    let mut out = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if is_op(c) {
            out.push(match c {
                '&' | '＆' => Tok::And,
                '|' | '｜' => Tok::Or,
                '!' | '！' => Tok::Not,
                '(' | '（' => Tok::LParen,
                _ => Tok::RParen,
            });
            i += 1;
        } else if is_open_quote(c) {
            let close = closing_for(c);
            let start = i + 1;
            let mut j = start;
            while j < chars.len() && chars[j] != close {
                j += 1;
            }
            if j >= chars.len() {
                return Err(ParseError::UnterminatedQuote);
            }
            out.push(Tok::Phrase(chars[start..j].iter().collect()));
            i = j + 1;
        } else {
            let start = i;
            while i < chars.len()
                && !chars[i].is_whitespace()
                && !is_op(chars[i])
                && !is_open_quote(chars[i])
            {
                i += 1;
            }
            out.push(Tok::Word(chars[start..i].iter().collect()));
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    fn parse_or(&mut self) -> Result<Node, ParseError> {
        let mut parts = vec![self.parse_and()?];
        while matches!(self.peek(), Some(Tok::Or)) {
            self.pos += 1;
            parts.push(self.parse_and()?);
        }
        if parts.len() == 1 {
            Ok(parts.pop().unwrap())
        } else {
            Ok(Node::Or(parts))
        }
    }

    fn at_unary_start(&self) -> bool {
        matches!(
            self.peek(),
            Some(Tok::Word(_)) | Some(Tok::Phrase(_)) | Some(Tok::Not) | Some(Tok::LParen)
        )
    }

    fn parse_and(&mut self) -> Result<Node, ParseError> {
        let mut parts = Vec::new();
        loop {
            if self.at_unary_start() {
                parts.push(self.parse_unary()?);
            } else if matches!(self.peek(), Some(Tok::And)) {
                // leading/duplicate `&` with nothing after it is an error
                if parts.is_empty() || !self.would_start_unary_after_and() {
                    return Err(ParseError::UnexpectedToken("&".into()));
                }
                self.pos += 1;
            } else {
                break;
            }
        }
        match parts.len() {
            0 => Err(ParseError::UnexpectedToken("expected expression".into())),
            1 => Ok(parts.pop().unwrap()),
            _ => Ok(Node::And(parts)),
        }
    }

    fn would_start_unary_after_and(&self) -> bool {
        self.pos + 1 < self.tokens.len()
            && matches!(
                self.tokens.get(self.pos + 1),
                Some(Tok::Word(_)) | Some(Tok::Phrase(_)) | Some(Tok::Not) | Some(Tok::LParen)
            )
    }

    fn parse_unary(&mut self) -> Result<Node, ParseError> {
        if matches!(self.peek(), Some(Tok::Not)) {
            self.pos += 1;
            let inner = self.parse_unary()?;
            return Ok(Node::Not(Box::new(inner)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Node, ParseError> {
        match self.peek().cloned() {
            Some(Tok::LParen) => {
                self.pos += 1;
                let inner = self.parse_or()?;
                if matches!(self.peek(), Some(Tok::RParen)) {
                    self.pos += 1;
                    Ok(inner)
                } else {
                    Err(ParseError::UnbalancedParen)
                }
            }
            Some(Tok::RParen) => Err(ParseError::UnbalancedParen),
            Some(Tok::Phrase(p)) => {
                self.pos += 1;
                Ok(Node::Phrase(p))
            }
            Some(Tok::Word(w)) => {
                self.pos += 1;
                Ok(Node::Term(w))
            }
            Some(other) => Err(ParseError::UnexpectedToken(tok_text(&other))),
            None => Err(ParseError::UnexpectedToken("unexpected end".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_errors() {
        assert_eq!(parse(""), Err(ParseError::EmptyInput));
        assert_eq!(parse("   \t "), Err(ParseError::EmptyInput));
    }

    #[test]
    fn single_bare_word() {
        assert_eq!(parse("北京").unwrap(), Node::Term("北京".into()));
    }

    #[test]
    fn juxtaposition_is_and() {
        assert_eq!(
            parse("北京 天安门").unwrap(),
            Node::And(vec![Node::Term("北京".into()), Node::Term("天安门".into())])
        );
    }

    #[test]
    fn explicit_and_mixed_with_juxtaposition() {
        assert_eq!(
            parse("苹果 & 香蕉").unwrap(),
            Node::And(vec![Node::Term("苹果".into()), Node::Term("香蕉".into())])
        );
    }

    #[test]
    fn or_binds_looser_than_and() {
        assert_eq!(
            parse("a | b & c").unwrap(),
            Node::Or(vec![
                Node::Term("a".into()),
                Node::And(vec![Node::Term("b".into()), Node::Term("c".into())]),
            ])
        );
    }

    #[test]
    fn not_binds_tighter_than_and() {
        assert_eq!(
            parse("a & !b").unwrap(),
            Node::And(vec![
                Node::Term("a".into()),
                Node::Not(Box::new(Node::Term("b".into()))),
            ])
        );
    }

    #[test]
    fn grouping_overrides_precedence() {
        assert_eq!(
            parse("(a | b) & c").unwrap(),
            Node::And(vec![
                Node::Or(vec![Node::Term("a".into()), Node::Term("b".into())]),
                Node::Term("c".into()),
            ])
        );
    }

    #[test]
    fn quoted_phrase_keeps_spaces_and_symbols() {
        assert_eq!(
            parse("\"全文 & 搜索 | 引擎\"").unwrap(),
            Node::Phrase("全文 & 搜索 | 引擎".into())
        );
    }

    #[test]
    fn unterminated_quote_errors() {
        assert_eq!(parse("\"未闭合"), Err(ParseError::UnterminatedQuote));
    }

    #[test]
    fn ext_prefix_is_an_ordinary_word() {
        // #72: `ext:` is no longer syntax — the whole run is one bare word, no
        // lowercasing at parse level (the tokenizer's LowerCaser handles case).
        assert_eq!(parse("ext:MD").unwrap(), Node::Term("ext:MD".into()));
        assert_eq!(parse("ext:tar.gz").unwrap(), Node::Term("ext:tar.gz".into()));
    }

    #[test]
    fn unbalanced_paren_errors() {
        assert!(matches!(
            parse("(a | b").unwrap_err(),
            ParseError::UnbalancedParen
        ));
        assert!(matches!(
            parse("a)").unwrap_err(),
            ParseError::UnbalancedParen
        ));
    }

    #[test]
    fn dangling_operator_errors() {
        assert!(parse("& a").is_err());
        assert!(parse("a &").is_err());
        assert!(parse("a |").is_err());
    }

    #[test]
    fn nested_expression_parses() {
        let node = parse("ext:md & (搜索 | 检索) & !旧版").unwrap();
        assert_eq!(
            node,
            Node::And(vec![
                Node::Term("ext:md".into()),
                Node::Or(vec![Node::Term("搜索".into()), Node::Term("检索".into())]),
                Node::Not(Box::new(Node::Term("旧版".into()))),
            ])
        );
    }
    // ---- full-width operators / curly quotes (#30 decision 3) ----

    #[test]
    fn full_width_operators_equal_ascii_ones() {
        assert_eq!(parse("报告＆备忘").unwrap(), parse("报告 & 备忘").unwrap());
        assert_eq!(
            parse("苹果｜香蕉").unwrap(),
            Node::Or(vec![Node::Term("苹果".into()), Node::Term("香蕉".into())])
        );
        assert_eq!(
            parse("！旧版").unwrap(),
            Node::Not(Box::new(Node::Term("旧版".into())))
        );
    }

    #[test]
    fn full_width_operators_keep_precedence() {
        assert_eq!(parse("a ｜ b ＆ c").unwrap(), parse("a | b & c").unwrap());
        assert_eq!(
            parse("（a ｜ b）＆ c").unwrap(),
            Node::And(vec![
                Node::Or(vec![Node::Term("a".into()), Node::Term("b".into())]),
                Node::Term("c".into()),
            ])
        );
    }

    #[test]
    fn operators_inside_phrase_stay_literal() {
        assert_eq!(
            parse("\"全文 ＆ 搜索 ｜ ！ （ ）\"").unwrap(),
            Node::Phrase("全文 ＆ 搜索 ｜ ！ （ ）".into())
        );
        assert_eq!(
            parse("“报告＆备忘”").unwrap(),
            Node::Phrase("报告＆备忘".into())
        );
    }

    #[test]
    fn curly_quotes_delimit_a_phrase() {
        assert_eq!(
            parse("“北京 天安门”").unwrap(),
            Node::Phrase("北京 天安门".into())
        );
        // a quoted run splits the surrounding words — `报告“年”会` is not one term
        assert_eq!(
            parse("报告“年”会").unwrap(),
            Node::And(vec![
                Node::Term("报告".into()),
                Node::Phrase("年".into()),
                Node::Term("会".into()),
            ])
        );
    }

    #[test]
    fn mixed_quote_families_are_unterminated() {
        assert_eq!(parse("“abc\""), Err(ParseError::UnterminatedQuote));
        assert_eq!(parse("\"abc”"), Err(ParseError::UnterminatedQuote));
    }

    #[test]
    fn lone_closing_quote_stays_ordinary_text() {
        // pasted prose with a `”` must still search as one term, not error out
        assert_eq!(parse("他说”好").unwrap(), Node::Term("他说”好".into()));
    }

    #[test]
    fn error_codes_are_stable() {
        assert_eq!(ParseError::EmptyInput.code(), "parse:empty");
        assert_eq!(
            ParseError::UnterminatedQuote.code(),
            "parse:unterminated_quote"
        );
        assert_eq!(ParseError::UnbalancedParen.code(), "parse:unbalanced_paren");
        assert_eq!(
            ParseError::UnexpectedToken("&".into()).code(),
            "parse:unexpected_token:&"
        );
        // Display stays human-readable for logs
        assert_eq!(
            ParseError::UnterminatedQuote.to_string(),
            "unterminated quote"
        );
    }

    #[test]
    fn dangling_full_width_operator_reports_its_symbol() {
        let err = parse("北京 ＆").unwrap_err();
        assert_eq!(err.code(), "parse:unexpected_token:&");
    }

    // ---- explain: pre-order clauses for the plain-language view (#146) ----

    fn clause(depth: u8, kind: ClauseKind, text: Option<&str>) -> Clause {
        Clause {
            depth,
            kind,
            text: text.map(str::to_string),
        }
    }

    #[test]
    fn explain_flattens_pre_order_with_depth() {
        // `| < & < !`: the Not sits under the And, one level deeper than it.
        assert_eq!(
            explain("a | b & !c").unwrap(),
            vec![
                clause(0, ClauseKind::Or, None),
                clause(1, ClauseKind::Term, Some("a")),
                clause(1, ClauseKind::And, None),
                clause(2, ClauseKind::Term, Some("b")),
                clause(2, ClauseKind::Not, None),
                clause(3, ClauseKind::Term, Some("c")),
            ]
        );
    }

    #[test]
    fn explain_grouping_adds_depth_not_extra_rows() {
        assert_eq!(
            explain("(a | b) & c").unwrap(),
            vec![
                clause(0, ClauseKind::And, None),
                clause(1, ClauseKind::Or, None),
                clause(2, ClauseKind::Term, Some("a")),
                clause(2, ClauseKind::Term, Some("b")),
                clause(1, ClauseKind::Term, Some("c")),
            ]
        );
    }

    #[test]
    fn explain_atoms_carry_their_text() {
        assert_eq!(
            explain("北京").unwrap(),
            vec![clause(0, ClauseKind::Term, Some("北京"))]
        );
        assert_eq!(
            explain("“北京 天安门”").unwrap(),
            vec![clause(0, ClauseKind::Phrase, Some("北京 天安门"))]
        );
        // operators never carry text
        assert!(explain("a !b")
            .unwrap()
            .iter()
            .filter(|c| c.kind == ClauseKind::Not)
            .all(|c| c.text.is_none()));
    }

    #[test]
    fn explain_full_width_operators_match_ascii_ones() {
        assert_eq!(
            explain("苹果｜香蕉＆！旧版").unwrap(),
            explain("苹果 | 香蕉 & !旧版").unwrap()
        );
        assert_eq!(
            explain("（a ｜ b）＆ c").unwrap(),
            explain("(a | b) & c").unwrap()
        );
    }

    #[test]
    fn explain_curly_and_straight_quotes_pair_as_phrases() {
        assert_eq!(
            explain("“报告” \"备忘\"").unwrap(),
            vec![
                clause(0, ClauseKind::And, None),
                clause(1, ClauseKind::Phrase, Some("报告")),
                clause(1, ClauseKind::Phrase, Some("备忘")),
            ]
        );
    }

    #[test]
    fn explain_shares_the_search_parser_errors() {
        // One parser: whatever search rejects, explain rejects with the same code.
        assert_eq!(explain(""), Err(ParseError::EmptyInput));
        assert_eq!(explain("“未闭合"), Err(ParseError::UnterminatedQuote));
        assert_eq!(explain("(a | b"), Err(ParseError::UnbalancedParen));
        assert_eq!(
            explain("a |").unwrap_err().code(),
            "parse:unexpected_token:expected expression"
        );
        assert_eq!(explain("& a").unwrap_err().code(), "parse:unexpected_token:&");
    }
}
