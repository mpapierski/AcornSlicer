use crate::{
    Access, Dependency, Diagnostic, Dialect, Effects, ErrorCode, MAX_DEPTH, MAX_NODES,
    MAX_PATTERNS, MAX_SOURCE, Program, REGEX_BYTES, Result, Span, Template,
    ast::{Arguments, Binary, Builtin, Expr, ExprId, ExprKind, Node, NodeKind, SlotId, SymbolId},
    lexer::{Kind, Lexer, Token},
};
use std::{collections::HashMap, sync::Arc};

pub(crate) fn compile(source: Arc<str>, dialect: Dialect) -> Result<Template> {
    if source.len() > MAX_SOURCE {
        return Err(Diagnostic::limit(Span::default(), "Template exceeds 1 MiB"));
    }
    let mut p = Parser {
        lex: Lexer::new(&source),
        nodes: vec![],
        expressions: vec![],
        patterns: vec![],
        names: HashMap::new(),
        symbols: vec![],
        slots: HashMap::new(),
        dependencies: vec![],
        effects: Effects::default(),
    };
    p.blocks()?;
    Ok(Template(Arc::new(Program {
        dialect,
        nodes: p.nodes.into_boxed_slice(),
        expressions: p.expressions.into_boxed_slice(),
        symbols: p.symbols.into_boxed_slice(),
        dependencies: p.dependencies.into_boxed_slice(),
        effects: p.effects,
        patterns: p.patterns.into_boxed_slice(),
        source,
    })))
}

struct Parser<'s> {
    lex: Lexer<'s>,
    nodes: Vec<Node>,
    expressions: Vec<Expr>,
    patterns: Vec<(Span, regex::Regex)>,
    names: HashMap<&'s str, SymbolId>,
    symbols: Vec<Span>,
    slots: HashMap<(SymbolId, Access), SlotId>,
    dependencies: Vec<Dependency>,
    effects: Effects,
}
impl Parser<'_> {
    fn check_size(&self, span: Span) -> Result<()> {
        if self.expressions.len() + self.nodes.len() >= MAX_NODES {
            return Err(Diagnostic::limit(span, "Too many template nodes"));
        }
        Ok(())
    }
    fn push(&mut self, kind: ExprKind, span: Span) -> Result<ExprId> {
        self.check_size(span)?;
        let id = ExprId(self.expressions.len() as u32);
        self.expressions.push(Expr { kind, span });
        Ok(id)
    }
    fn expr(&self, id: ExprId) -> Expr {
        self.expressions[id.0 as usize]
    }
    fn blocks(&mut self) -> Result<()> {
        use NodeKind::*;
        // Opening location and whether an unconditional else was already seen.
        let mut stack: Vec<(Span, bool)> = vec![];
        // Studio's parser skips white space before the first block, and only there.
        self.lex.skip_spaces();
        while self.lex.pos < self.lex.source.len() {
            if let Some(span) = self.lex.literal() {
                self.check_size(span)?;
                self.nodes.push(Node { kind: Text, span });
                continue;
            }
            let start = self.lex.pos;
            let legacy = self.lex.source.as_bytes()[start] == b'[';
            self.lex.pos += 1;
            let first = self.lex.peek()?;
            let kind = if legacy {
                let name = self.lex.expect(Kind::Identifier, "a placeholder name")?;
                Legacy(self.variable(name, true, 0)?)
            } else {
                let key = self.lex.text(first.span);
                match key {
                    "if" => {
                        if stack.len() >= MAX_DEPTH {
                            return Err(Diagnostic::limit(
                                first.span,
                                "Conditional nesting limit exceeded",
                            ));
                        }
                        stack.push((first.span, false));
                        self.lex.take()?;
                        If(self.expression(0, 0)?)
                    }
                    "elsif" | "else" => {
                        let Some((_, seen_else)) = stack.last_mut() else {
                            return Err(Diagnostic::syntax(
                                first.span,
                                "Branch without an opening if",
                            ));
                        };
                        if *seen_else {
                            return Err(Diagnostic::syntax(first.span, "Branch after else"));
                        }
                        self.lex.take()?;
                        if key == "else" {
                            *seen_else = true;
                            Else
                        } else {
                            Elsif(self.expression(0, 0)?)
                        }
                    }
                    "endif" => {
                        stack
                            .pop()
                            .ok_or_else(|| Diagnostic::syntax(first.span, "Unmatched endif"))?;
                        self.lex.take()?;
                        EndIf
                    }
                    "local" | "global" | "switch" | "for" | "while" => {
                        return Err(Diagnostic::new(
                            ErrorCode::Unsupported,
                            first.span,
                            format!("Unsupported template directive {key}"),
                        ));
                    }
                    _ => Emit(self.expression(0, 0)?),
                }
            };
            let end = if legacy {
                self.lex.expect(Kind::CloseIndex, "']'")?
            } else {
                self.lex.expect(Kind::End, "'}'")?
            };
            let span = Span::new(start, end.end as usize);
            self.check_size(span)?;
            self.nodes.push(Node { kind, span });
        }
        if let Some((span, _)) = stack.pop() {
            return Err(Diagnostic::new(
                ErrorCode::UnclosedBlock,
                span,
                "Missing {endif} for this {if}",
            ));
        }
        Ok(())
    }

    fn variable(&mut self, name: Span, legacy: bool, depth: usize) -> Result<ExprId> {
        let text = self.lex.text(name);
        let symbol = *self.names.entry(text).or_insert_with(|| {
            let id = SymbolId(self.symbols.len() as u32);
            self.symbols.push(name);
            id
        });
        let (index, access, span) = if self.lex.eat(Kind::OpenIndex)? {
            let index = self.expression(0, depth + 1)?;
            let end = self.lex.expect(Kind::CloseIndex, "']' after array index")?;
            let access = match self.expr(index).kind {
                ExprKind::Integer(i) => Access::Constant(i.into()),
                _ => Access::Dynamic,
            };
            (Some(index), access, name.through(end))
        } else {
            // The schema decides whether [name_0] is a literal key or an old
            // spelling of name[0]. A directly defined key always wins.
            let access = if legacy
                && text
                    .rsplit_once('_')
                    .is_some_and(|(_, i)| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()))
            {
                Access::LegacySuffix
            } else {
                Access::Direct
            };
            (None, access, name)
        };
        if matches!(
            text,
            "timestamp" | "year" | "month" | "day" | "hour" | "minute" | "second"
        ) {
            self.effects.uses_clock = true;
        }
        let slot = *self.slots.entry((symbol, access)).or_insert_with(|| {
            let id = SlotId(self.dependencies.len() as u32);
            self.dependencies.push(Dependency {
                symbol,
                access,
                span: name,
            });
            id
        });
        self.push(ExprKind::Read { slot, index }, span)
    }

    fn expression(&mut self, min_bp: u8, depth: usize) -> Result<ExprId> {
        if depth >= MAX_DEPTH {
            return Err(Diagnostic::limit(
                self.lex.peek()?.span,
                "Expression nesting limit exceeded",
            ));
        }
        let token = self.lex.take()?;
        let mut left = self.prefix(token, depth)?;
        loop {
            let token = self.lex.peek()?;
            let precedence = match token.kind {
                Kind::Question => 1,
                Kind::Op(Binary::Or) => 2,
                Kind::Op(Binary::And) => 3,
                Kind::Op(Binary::Eq | Binary::Ne) | Kind::Matches(_) => 4,
                Kind::Op(Binary::Lt | Binary::Le | Binary::Gt | Binary::Ge) => 5,
                Kind::Op(Binary::Add | Binary::Sub) => 6,
                Kind::Op(Binary::Mul | Binary::Div | Binary::Rem) => 7,
                _ => break,
            };
            if precedence < min_bp {
                break;
            }
            self.lex.take()?;
            let start = self.expr(left).span;
            left = match token.kind {
                Kind::Question => {
                    let yes = self.expression(0, depth + 1)?;
                    self.lex
                        .expect(Kind::Colon, "':' in conditional expression")?;
                    let no = self.expression(precedence, depth + 1)?;
                    self.push(
                        ExprKind::Conditional {
                            test: left,
                            yes,
                            no,
                        },
                        start.through(self.expr(no).span),
                    )?
                }
                Kind::Matches(negated) => {
                    let span = self.lex.pattern()?;
                    if self.patterns.len() >= MAX_PATTERNS {
                        return Err(Diagnostic::limit(span, "Too many regular expressions"));
                    }
                    let raw = self.lex.text(span);
                    let body = raw[1..raw.len() - 1].replace(r"\/", "/");
                    let pattern = self.patterns.len() as u32;
                    // Validate before wrapping. Otherwise an unmatched ')' in
                    // the source could close our group and bypass the anchors.
                    regex_syntax::ast::parse::ParserBuilder::new()
                        .nest_limit(MAX_DEPTH as u32)
                        .build()
                        .parse(&body)
                        .map_err(|e| {
                            Diagnostic::new(ErrorCode::InvalidPattern, span, e.to_string())
                        })?;
                    let compiled = regex::RegexBuilder::new(&format!(r"\A(?:{body})\z"))
                        .size_limit(REGEX_BYTES)
                        .dfa_size_limit(REGEX_BYTES)
                        .nest_limit(MAX_DEPTH as u32)
                        .build()
                        .map_err(|e| {
                            Diagnostic::new(ErrorCode::InvalidPattern, span, e.to_string())
                        })?;
                    self.patterns.push((span, compiled));
                    self.push(
                        ExprKind::Match {
                            value: left,
                            pattern,
                            negated,
                        },
                        start.through(span),
                    )?
                }
                Kind::Op(op) => {
                    let right = self.expression(precedence + 1, depth + 1)?;
                    self.push(
                        ExprKind::Binary(op, left, right),
                        start.through(self.expr(right).span),
                    )?
                }
                _ => unreachable!(),
            };
        }
        Ok(left)
    }

    fn prefix(&mut self, token: Token, depth: usize) -> Result<ExprId> {
        use ExprKind::{Bool, Float, Integer, String, Unary};
        let span = token.span;
        let text = self.lex.text(span);
        let kind = match token.kind {
            Kind::Number => {
                let invalid = || {
                    Diagnostic::new(
                        ErrorCode::NumericRange,
                        span,
                        "Number outside supported range",
                    )
                };
                if text.contains(['.', 'e', 'E']) {
                    let v = text.parse::<f64>().map_err(|_| invalid())?;
                    if !v.is_finite() {
                        return Err(invalid());
                    }
                    Float(v)
                } else {
                    Integer(text.parse().map_err(|_| invalid())?)
                }
            }
            Kind::String => String(Span {
                start: span.start + 1,
                end: span.end - 1,
            }),
            Kind::Identifier => match text {
                "true" => Bool(true),
                "false" => Bool(false),
                "if" | "else" | "elsif" | "endif" => {
                    return Err(Diagnostic::syntax(span, "Unexpected conditional keyword"));
                }
                _ if self.lex.eat(Kind::Open)? => return self.call(span, depth),
                _ => return self.variable(span, false, depth),
            },
            Kind::Open => {
                let id = self.expression(0, depth + 1)?;
                let close = self.lex.expect(Kind::Close, "')'")?;
                self.expressions[id.0 as usize].span = span.through(close);
                return Ok(id);
            }
            Kind::Op(Binary::Add | Binary::Sub) | Kind::Not => {
                let op = match token.kind {
                    Kind::Op(Binary::Add) => crate::ast::Unary::Positive,
                    Kind::Op(Binary::Sub) => crate::ast::Unary::Negative,
                    _ => crate::ast::Unary::Not,
                };
                let operand = self.expression(8, depth + 1)?;
                return self.push(Unary(op, operand), span.through(self.expr(operand).span));
            }
            _ => return Err(Diagnostic::syntax(span, "Expected an expression")),
        };
        self.push(kind, span)
    }

    fn call(&mut self, name: Span, depth: usize) -> Result<ExprId> {
        let text = self.lex.text(name);
        let function = Builtin::get(text).ok_or_else(|| {
            Diagnostic::new(
                ErrorCode::Unsupported,
                name,
                format!("Unknown function {text}"),
            )
        })?;
        match function {
            Builtin::Random => self.effects.uses_randomness = true,
            Builtin::FilamentChange => self.effects.writes_state = true,
            _ => {}
        }
        let arity = || {
            Diagnostic::new(
                ErrorCode::Arity,
                name,
                format!("Wrong number of arguments for {text}"),
            )
        };
        let mut args = Arguments {
            ids: [ExprId(0); 3],
            len: 0,
        };
        if self.lex.peek()?.kind != Kind::Close {
            loop {
                if args.len == 3 {
                    return Err(arity());
                }
                args.ids[args.len as usize] = self.expression(0, depth + 1)?;
                args.len += 1;
                if !self.lex.eat(Kind::Comma)? {
                    break;
                }
            }
        }
        let end = self
            .lex
            .expect(Kind::Close, "')' after function arguments")?;
        if !function.accepts(args.len) {
            return Err(arity());
        }
        self.push(ExprKind::Call(function, args), name.through(end))
    }
}
