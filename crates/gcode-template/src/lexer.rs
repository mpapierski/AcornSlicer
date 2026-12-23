//! Only tokenize inside a directive. The parser requests delimited regexes
//! explicitly, so division and regex literals never compete for the same slash.
use crate::{Diagnostic, Result, Span, ast::Binary};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Identifier,
    Number,
    String,
    Open,
    Close,
    OpenIndex,
    CloseIndex,
    End,
    Question,
    Colon,
    Comma,
    Not,
    Op(Binary),
    Matches(bool),
    Eof,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Token {
    pub kind: Kind,
    pub span: Span,
}

pub(crate) struct Lexer<'s> {
    pub source: &'s str,
    pub pos: usize,
    next: Option<Token>,
}
impl<'s> Lexer<'s> {
    pub fn new(source: &'s str) -> Self {
        Self {
            source,
            pos: 0,
            next: None,
        }
    }
    pub fn text(&self, span: Span) -> &'s str {
        &self.source[span.range()]
    }
    pub fn literal(&mut self) -> Option<Span> {
        debug_assert!(self.next.is_none());
        let start = self.pos;
        let rest = &self.source.as_bytes()[start..];
        self.pos += memchr::memchr2(b'{', b'[', rest).unwrap_or(rest.len());
        (self.pos > start).then(|| Span::new(start, self.pos))
    }
    pub fn peek(&mut self) -> Result<Token> {
        if let Some(t) = self.next {
            return Ok(t);
        }
        let t = self.scan()?;
        self.next = Some(t);
        Ok(t)
    }
    pub fn take(&mut self) -> Result<Token> {
        self.next.take().map_or_else(|| self.scan(), Ok)
    }
    pub fn eat(&mut self, expected: Kind) -> Result<bool> {
        if self.peek()?.kind != expected {
            return Ok(false);
        }
        self.next = None;
        Ok(true)
    }
    pub fn expect(&mut self, expected: Kind, label: &str) -> Result<Span> {
        let t = self.take()?;
        if t.kind == expected {
            Ok(t.span)
        } else {
            Err(Diagnostic::syntax(t.span, format!("Expected {label}")))
        }
    }
    pub fn skip_spaces(&mut self) {
        let is_space = |b: &u8| b.is_ascii_whitespace() || *b == b'\x0b';
        while self.source.as_bytes().get(self.pos).is_some_and(is_space) {
            self.pos += 1;
        }
    }
    // Handles escaped delimiters without treating punctuation in a string as syntax.
    fn delimited(&mut self, delimiter: u8, label: &str) -> Result<Span> {
        let start = self.pos;
        self.pos += 1;
        let bytes = self.source.as_bytes();
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            self.pos += 1;
            if b == delimiter {
                return Ok(Span::new(start, self.pos));
            }
            if b == b'\\' && self.pos < bytes.len() {
                self.pos += 1;
            }
        }
        Err(Diagnostic::syntax(
            Span::new(start, self.pos),
            format!("Unterminated {label}"),
        ))
    }
    pub fn pattern(&mut self) -> Result<Span> {
        debug_assert!(self.next.is_none());
        self.skip_spaces();
        if self.source.as_bytes().get(self.pos) != Some(&b'/') {
            return Err(Diagnostic::syntax(
                Span::new(self.pos, self.pos),
                "Expected a /pattern/",
            ));
        }
        self.delimited(b'/', "regular expression")
    }
    fn number(&mut self) -> Result<()> {
        let start = self.pos;
        let bytes = self.source.as_bytes();
        while bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        if bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            while bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
        }
        if matches!(bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exponent = self.pos;
            while bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
            if exponent == self.pos {
                return Err(Diagnostic::syntax(
                    Span::new(start, self.pos),
                    "Missing exponent digits",
                ));
            }
        }
        Ok(())
    }
    fn scan(&mut self) -> Result<Token> {
        use Binary::*;
        use Kind::*;
        self.skip_spaces();
        let start = self.pos;
        let bytes = self.source.as_bytes();
        let Some(&first) = bytes.get(start) else {
            return Ok(Token {
                kind: Eof,
                span: Span::new(start, start),
            });
        };
        let second = bytes.get(start + 1).copied();
        let kind = if first.is_ascii_alphabetic() || first == b'_' {
            self.pos += 1;
            while bytes
                .get(self.pos)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                self.pos += 1;
            }
            match &self.source[start..self.pos] {
                "and" => Op(And),
                "or" => Op(Or),
                "not" => Not,
                _ => Identifier,
            }
        } else if first.is_ascii_digit()
            || (first == b'.' && second.is_some_and(|b| b.is_ascii_digit()))
        {
            self.number()?;
            Number
        } else if first == b'"' {
            self.delimited(first, "string")?;
            String
        } else {
            let pair = match (first, second) {
                (b'=', Some(b'=')) => Some(Op(Eq)),
                (b'!', Some(b'=')) | (b'<', Some(b'>')) => Some(Op(Ne)),
                (b'=', Some(b'~')) => Some(Matches(false)),
                (b'!', Some(b'~')) => Some(Matches(true)),
                (b'<', Some(b'=')) => Some(Op(Le)),
                (b'>', Some(b'=')) => Some(Op(Ge)),
                (b'&', Some(b'&')) => Some(Op(And)),
                (b'|', Some(b'|')) => Some(Op(Or)),
                _ => None,
            };
            if let Some(kind) = pair {
                self.pos += 2;
                kind
            } else {
                let ch = self.source[start..].chars().next().unwrap();
                self.pos += ch.len_utf8();
                match ch {
                    '(' => Open,
                    ')' => Close,
                    '[' => OpenIndex,
                    ']' => CloseIndex,
                    '}' => End,
                    '?' => Question,
                    ':' => Colon,
                    ',' => Comma,
                    '!' => Not,
                    '+' => Op(Add),
                    '-' => Op(Sub),
                    '*' => Op(Mul),
                    '/' => Op(Div),
                    '%' => Op(Rem),
                    '<' => Op(Lt),
                    '>' => Op(Gt),
                    _ => {
                        return Err(Diagnostic::syntax(
                            Span::new(start, self.pos),
                            format!("Unexpected character {ch:?}"),
                        ));
                    }
                }
            }
        };
        Ok(Token {
            kind,
            span: Span::new(start, self.pos),
        })
    }
}
