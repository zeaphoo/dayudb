use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Word(String),
    QuotedIdent(String),
    Number(String),
    String(String),
    Param(usize),
    Symbol(&'static str),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub pos: usize,
}

impl Token {
    #[must_use]
    pub fn is_word(&self, keyword: &str) -> bool {
        matches!(&self.kind, TokenKind::Word(word) if word.eq_ignore_ascii_case(keyword))
    }

    #[must_use]
    pub fn is_symbol(&self, symbol: &str) -> bool {
        matches!(&self.kind, TokenKind::Symbol(value) if *value == symbol)
    }
}

pub fn lex(sql: &str) -> Result<Vec<Token>> {
    let chars: Vec<(usize, char)> = sql.char_indices().collect();
    let mut tokens = Vec::new();
    let mut index = 0usize;

    while index < chars.len() {
        let (pos, ch) = chars[index];
        if ch.is_whitespace() {
            index += 1;
            continue;
        }
        if ch == '-' && chars.get(index + 1).map(|(_, c)| *c) == Some('-') {
            while index < chars.len() && chars[index].1 != '\n' {
                index += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(index + 1).map(|(_, c)| *c) == Some('*') {
            index += 2;
            let mut depth = 1usize;
            loop {
                if index + 1 >= chars.len() {
                    return Err(Error::at("42601", "unterminated block comment", pos));
                }
                if chars[index].1 == '/' && chars[index + 1].1 == '*' {
                    depth += 1;
                    index += 2;
                } else if chars[index].1 == '*' && chars[index + 1].1 == '/' {
                    depth -= 1;
                    index += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    index += 1;
                }
            }
            continue;
        }
        if ch == '\'' {
            let mut value = String::new();
            index += 1;
            loop {
                let Some(&(next_pos, next)) = chars.get(index) else {
                    return Err(Error::at("42601", "unterminated string literal", pos));
                };
                if next == '\'' {
                    if chars.get(index + 1).map(|(_, c)| *c) == Some('\'') {
                        value.push('\'');
                        index += 2;
                    } else {
                        index += 1;
                        break;
                    }
                } else {
                    value.push(next);
                    index += 1;
                    let _ = next_pos;
                }
            }
            tokens.push(Token {
                kind: TokenKind::String(value),
                pos,
            });
            continue;
        }
        if ch == '"' {
            let mut value = String::new();
            index += 1;
            loop {
                let Some(&(_, next)) = chars.get(index) else {
                    return Err(Error::at("42601", "unterminated quoted identifier", pos));
                };
                if next == '"' {
                    if chars.get(index + 1).map(|(_, c)| *c) == Some('"') {
                        value.push('"');
                        index += 2;
                    } else {
                        index += 1;
                        break;
                    }
                } else {
                    value.push(next);
                    index += 1;
                }
            }
            tokens.push(Token {
                kind: TokenKind::QuotedIdent(value),
                pos,
            });
            continue;
        }
        if ch == '$' {
            // 先尝试美元引号（`$$body$$` 或 `$tag$body$tag$`）。
            let mut tag_end = index + 1;
            while tag_end < chars.len()
                && (chars[tag_end].1.is_ascii_alphanumeric() || chars[tag_end].1 == '_')
            {
                tag_end += 1;
            }
            if chars.get(tag_end).map(|(_, c)| *c) == Some('$') {
                let tag: String = chars[index..=tag_end].iter().map(|(_, c)| *c).collect();
                let body_start = tag_end + 1;
                let body: Vec<char> = chars[body_start..].iter().map(|(_, c)| *c).collect();
                let tag_chars: Vec<char> = tag.chars().collect();
                let mut at = 0usize;
                let mut found = None;
                while at + tag_chars.len() <= body.len() {
                    if body[at..at + tag_chars.len()] == tag_chars[..] {
                        found = Some(at);
                        break;
                    }
                    at += 1;
                }
                let Some(at) = found else {
                    return Err(Error::at("42601", "unterminated dollar-quoted string", pos));
                };
                tokens.push(Token {
                    kind: TokenKind::String(body[..at].iter().collect()),
                    pos,
                });
                index = body_start + at + tag_chars.len();
                continue;
            }
            let mut end = index + 1;
            while end < chars.len() && chars[end].1.is_ascii_digit() {
                end += 1;
            }
            if end == index + 1 {
                return Err(Error::at(
                    "42601",
                    "expected parameter number after `$`",
                    pos,
                ));
            }
            let digits: String = chars[index + 1..end].iter().map(|(_, c)| *c).collect();
            let number: usize = digits
                .parse()
                .map_err(|_| Error::at("42601", "parameter number out of range", pos))?;
            if number == 0 {
                return Err(Error::at("42P02", "parameter numbers start at $1", pos));
            }
            tokens.push(Token {
                kind: TokenKind::Param(number),
                pos,
            });
            index = end;
            continue;
        }
        if ch == '0'
            && chars
                .get(index + 1)
                .is_some_and(|(_, c)| matches!(c, 'b' | 'B' | 'o' | 'O' | 'x' | 'X'))
        {
            let start = index;
            index += 2;
            while index < chars.len() && chars[index].1.is_ascii_alphanumeric() {
                index += 1;
            }
            let text: String = chars[start..index].iter().map(|(_, c)| *c).collect();
            tokens.push(Token {
                kind: TokenKind::Number(text),
                pos,
            });
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '.'
                && chars
                    .get(index + 1)
                    .is_some_and(|(_, c)| c.is_ascii_digit()))
        {
            let start = index;
            let mut seen_dot = false;
            let mut seen_exp = false;
            while index < chars.len() {
                let (_, current) = chars[index];
                if current.is_ascii_digit() {
                    index += 1;
                } else if current == '.' && !seen_dot && !seen_exp {
                    seen_dot = true;
                    index += 1;
                } else if (current == 'e' || current == 'E') && !seen_exp {
                    seen_exp = true;
                    index += 1;
                    if chars
                        .get(index)
                        .is_some_and(|(_, c)| *c == '+' || *c == '-')
                    {
                        index += 1;
                    }
                } else {
                    break;
                }
            }
            let text: String = chars[start..index].iter().map(|(_, c)| *c).collect();
            tokens.push(Token {
                kind: TokenKind::Number(text),
                pos,
            });
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let start = index;
            while index < chars.len() {
                let (_, current) = chars[index];
                if current.is_alphanumeric() || current == '_' {
                    index += 1;
                } else {
                    break;
                }
            }
            let text: String = chars[start..index].iter().map(|(_, c)| *c).collect();
            tokens.push(Token {
                kind: TokenKind::Word(text),
                pos,
            });
            continue;
        }

        let next = chars.get(index + 1).map(|(_, c)| *c);
        let third = chars.get(index + 2).map(|(_, c)| *c);
        if ch == '-' && next == Some('>') {
            if third == Some('>') {
                tokens.push(Token {
                    kind: TokenKind::Symbol("->>"),
                    pos,
                });
                index += 3;
            } else {
                tokens.push(Token {
                    kind: TokenKind::Symbol("->"),
                    pos,
                });
                index += 2;
            }
            continue;
        }
        let symbol: &'static str = match (ch, next) {
            ('@', Some('>')) => "@>",
            ('?', _) => "?",
            (':', Some(':')) => "::",
            ('<', Some('=')) => "<=",
            ('>', Some('=')) => ">=",
            ('<', Some('>')) => "<>",
            ('|', Some('|')) => "||",
            ('!', Some('=')) => "!=",
            ('!', Some('~')) => "!~",
            ('~', Some('*')) => "~*",
            ('~', _) => "~",
            ('(', _) => "(",
            (')', _) => ")",
            (',', _) => ",",
            ('[', _) => "[",
            (']', _) => "]",
            (';', _) => ";",
            ('*', _) => "*",
            ('.', _) => ".",
            ('=', _) => "=",
            ('<', _) => "<",
            ('>', _) => ">",
            ('+', _) => "+",
            ('-', _) => "-",
            ('/', _) => "/",
            ('%', _) => "%",
            _ => {
                return Err(Error::at(
                    "42601",
                    format!("unexpected character `{ch}`"),
                    pos,
                ))
            }
        };
        index += if matches!(
            symbol,
            "<=" | ">=" | "<>" | "!=" | "!~" | "~*" | "::" | "@>" | "->" | "||"
        ) {
            2
        } else {
            1
        };
        tokens.push(Token {
            kind: TokenKind::Symbol(symbol),
            pos,
        });
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        pos: sql.len(),
    });
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_basic_statement() {
        let tokens = lex("SELECT id, 'ab''c' FROM \"Users\" WHERE id >= $1;").unwrap();
        assert!(tokens[0].is_word("select"));
        assert!(tokens
            .iter()
            .any(|t| t.kind == TokenKind::String("ab'c".into())));
        assert!(tokens
            .iter()
            .any(|t| t.kind == TokenKind::QuotedIdent("Users".into())));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Param(1)));
        assert!(tokens.iter().any(|t| t.is_symbol(">=")));
    }

    #[test]
    fn reports_position_on_bad_character() {
        let error = lex("SELECT #").unwrap_err();
        assert_eq!(error.sqlstate(), "42601");
        assert_eq!(error.position(), Some(7));
    }

    #[test]
    fn unterminated_string_is_error() {
        assert!(lex("SELECT 'abc").is_err());
    }
}
