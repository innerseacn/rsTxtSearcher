/// Abstract syntax tree of a user query string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// Bare word(s); cut into tokens at build time.
    Term(String),
    /// `"quoted phrase"` — ordered match in precise mode.
    Phrase(String),
    /// `ext:md` — exact extension filter.
    Ext(String),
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
/// atoms are `(...)`, `"phrase"`, `ext:value`, or bare words.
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
            ref other => Err(ParseError::UnexpectedToken(format!("{other:?}"))),
        };
    }
    Ok(node)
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

fn tokenize(input: &str) -> Result<Vec<Tok>, ParseError> {
    let mut out = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            c if c.is_whitespace() => i += 1,
            '&' => {
                out.push(Tok::And);
                i += 1;
            }
            '|' => {
                out.push(Tok::Or);
                i += 1;
            }
            '!' => {
                out.push(Tok::Not);
                i += 1;
            }
            '(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            '"' => {
                let start = i + 1;
                let mut j = start;
                while j < chars.len() && chars[j] != '"' {
                    j += 1;
                }
                if j >= chars.len() {
                    return Err(ParseError::UnterminatedQuote);
                }
                out.push(Tok::Phrase(chars[start..j].iter().collect()));
                i = j + 1;
            }
            _ => {
                let start = i;
                while i < chars.len()
                    && !chars[i].is_whitespace()
                    && !matches!(chars[i], '&' | '|' | '!' | '(' | ')')
                {
                    i += 1;
                }
                out.push(Tok::Word(chars[start..i].iter().collect()));
            }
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
                if let Some(rest) = w.strip_prefix("ext:") {
                    Ok(Node::Ext(rest.to_lowercase()))
                } else if let Some(rest) = w.strip_prefix("EXT:") {
                    Ok(Node::Ext(rest.to_lowercase()))
                } else {
                    Ok(Node::Term(w))
                }
            }
            Some(other) => Err(ParseError::UnexpectedToken(format!("{other:?}"))),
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
    fn ext_field_is_lowercased() {
        assert_eq!(parse("ext:MD").unwrap(), Node::Ext("md".into()));
        assert_eq!(parse("ext:tar.gz").unwrap(), Node::Ext("tar.gz".into()));
    }

    #[test]
    fn unbalanced_paren_errors() {
        assert!(matches!(parse("(a | b").unwrap_err(), ParseError::UnbalancedParen));
        assert!(matches!(parse("a)").unwrap_err(), ParseError::UnbalancedParen));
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
                Node::Ext("md".into()),
                Node::Or(vec![Node::Term("搜索".into()), Node::Term("检索".into())]),
                Node::Not(Box::new(Node::Term("旧版".into()))),
            ])
        );
    }
}
