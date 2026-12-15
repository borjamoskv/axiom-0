use crate::ast::Plicity;
use crate::ast::{Ast, AstError, Command, Expr, ExprId, Level, Quantity, Span as AstSpan};
use crate::lexer::{Span as LexerSpan, Token, TokenKind};
use crate::stack::Stack;
use alloc::{
    borrow::ToOwned,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt;

use crate::ast::MAX_TERM_DEPTH as MAX_PARSE_DEPTH;

#[derive(Debug, Clone)]
pub enum ParseError {
    UnexpectedEof,
    UnexpectedToken {
        expected: &'static str,
        found: Option<TokenKind>,
        span: Option<AstSpan>,
    },
    UnknownVariable {
        name: String,
        span: AstSpan,
    },
    UniverseLevelOverflow {
        level: u64,
        span: AstSpan,
    },
    NestingLimitExceeded {
        limit: usize,
        span: Option<AstSpan>,
    },
    AstError(AstError),
}

impl From<AstError> for ParseError {
    fn from(err: AstError) -> Self {
        Self::AstError(err)
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => write!(f, "unexpected end of file"),
            Self::UnexpectedToken {
                expected, found, ..
            } => write!(f, "expected {}, but found {:?}", expected, found),
            Self::UnknownVariable { name, .. } => write!(f, "unknown variable '{}'", name),
            Self::UniverseLevelOverflow { level, .. } => {
                write!(f, "universe level {} exceeds {}", level, u32::MAX)
            }
            Self::NestingLimitExceeded { limit, .. } => {
                write!(f, "expression nesting exceeds the limit of {}", limit)
            }
            Self::AstError(err) => write!(f, "ast error: {}", err),
        }
    }
}
impl core::error::Error for ParseError {}

fn convert_span(span: LexerSpan) -> AstSpan {
    make_span(span.start, span.end)
}

const fn make_span(start: usize, end: usize) -> AstSpan {
    if start <= end {
        AstSpan { start, end }
    } else {
        AstSpan {
            start: end,
            end: start,
        }
    }
}

pub struct Parser<'a> {
    tokens: &'a [Token<'a>],
    cursor: usize,
    ast: &'a mut Ast,
    env: Vec<String>,
    parsing_command: bool,
}

impl<'a> Parser<'a> {
    pub fn new(tokens: &'a [Token<'a>], ast: &'a mut Ast, global_env: &[String]) -> Self {
        Self {
            tokens,
            cursor: 0,
            ast,
            env: global_env.to_vec(),
            parsing_command: false,
        }
    }

    fn peek(&self) -> Option<&'a Token<'a>> {
        self.tokens.get(self.cursor)
    }

    fn advance(&mut self) -> Option<&'a Token<'a>> {
        let tok = self.peek()?;
        self.cursor += 1;
        Some(tok)
    }

    fn expect(
        &mut self,
        kind: TokenKind,
        expected: &'static str,
    ) -> Result<&'a Token<'a>, ParseError> {
        let span = self.peek().map(|t| convert_span(t.span));
        let found = self.peek().map(|t| t.kind);
        if found == Some(kind) {
            if let Some(tok) = self.advance() {
                return Ok(tok);
            }
        }
        Err(ParseError::UnexpectedToken {
            expected,
            found,
            span,
        })
    }

    pub fn parse_command(&mut self) -> Result<Command, ParseError> {
        self.parsing_command = true;
        let result = self.parse_command_inner();
        self.parsing_command = false;
        result
    }

    fn parse_command_inner(&mut self) -> Result<Command, ParseError> {
        if let Some(tok) = self.peek() {
            if tok.kind == TokenKind::Module {
                self.advance();
                self.expect(TokenKind::Ident, "module identifier")?;
                while self.peek().map(|t| t.kind) == Some(TokenKind::Dot) {
                    self.advance();
                    self.expect(TokenKind::Ident, "submodule identifier")?;
                }
                if self.peek().map(|t| t.kind) == Some(TokenKind::Semicolon) {
                    self.advance();
                }
            }
        }

        if let Some(tok) = self.peek() {
            if tok.kind == TokenKind::Let || tok.kind == TokenKind::Theorem {
                self.advance();
                let name_tok = self.expect(TokenKind::Ident, "identifier")?;
                let name = name_tok.text.to_string();

                let mut ty = None;
                if let Some(colon) = self.peek() {
                    if colon.kind == TokenKind::Colon {
                        self.advance();
                        ty = Some(self.parse_expression()?);
                    }
                }

                if self.peek().map(|t| t.kind) == Some(TokenKind::ColonEq) {
                    self.advance();
                } else {
                    self.expect(TokenKind::Eq, "'=' or ':='")?;
                }
                let term = self.parse_expression()?;

                self.finish_command()?;
                return Ok(Command::Let { name, ty, term });
            }
        }

        let expr = self.parse_expression()?;
        self.finish_command()?;
        Ok(Command::Eval(expr))
    }

    fn finish_command(&mut self) -> Result<(), ParseError> {
        if let Some(semi) = self.peek() {
            if semi.kind == TokenKind::Semicolon {
                self.advance();
            }
        }
        if let Some(tok) = self.peek() {
            return Err(ParseError::UnexpectedToken {
                expected: "end of command",
                found: Some(tok.kind),
                span: Some(convert_span(tok.span)),
            });
        }
        Ok(())
    }

    /// Parse syntax only. Flat chains may exceed the checked term depth limit.
    /// Check the result before evaluation, or use `parse_command` for the REPL.
    pub fn parse_expression(&mut self) -> Result<ExprId, ParseError> {
        let outer = self.env.len();
        let result = self.expression_loop();
        self.env.truncate(outer);
        result
    }

    fn quantity(&mut self) -> Quantity {
        let q = match self.peek().map(|t| t.kind) {
            Some(TokenKind::QuantZero) => Quantity::Zero,
            Some(TokenKind::QuantOne) => Quantity::One,
            Some(TokenKind::QuantOmega) => Quantity::Omega,
            _ => return Quantity::Omega,
        };
        self.advance();
        q
    }

    fn spanned(&mut self, start: usize, term: Expr) -> Result<ExprId, ParseError> {
        let end = self
            .tokens
            .get(self.cursor.saturating_sub(1))
            .ok_or(ParseError::UnexpectedEof)?
            .span
            .end;
        Ok(self.ast.push_spanned_exact(term, make_span(start, end))?)
    }

    // A literal S(...S(Z)...) has constant checked height and erases to a
    // scalar. Recognize only complete runs. Preserve each constructor and
    // its source range without keeping a parser frame per successor.
    fn numeral(&mut self, retry_at: &mut usize) -> Result<Option<ExprId>, ParseError> {
        use TokenKind as K;
        // An incomplete run may contain a complete literal as a suffix.
        // Skip the unmatched prefix on subsequent probes to avoid rescanning.
        if self.cursor < *retry_at {
            return Ok(None);
        }
        let tokens = &self.tokens[self.cursor..];
        let count = tokens
            .chunks_exact(2)
            .take_while(|pair| pair[0].kind == K::Succ && pair[1].kind == K::LParen)
            .count();
        let tail = &tokens[2 * count..];
        *retry_at = self.cursor + 2 * count;
        let Some((zero, rest)) = tail.split_first() else {
            return Ok(None);
        };
        if zero.kind != K::Zero {
            return Ok(None);
        }
        let closed = rest
            .iter()
            .take(count)
            .take_while(|t| t.kind == K::RParen)
            .count();
        if closed < count {
            *retry_at -= 2 * closed;
            return Ok(None);
        }
        let mut id = self
            .ast
            .push_spanned_exact(Expr::Zero, convert_span(zero.span))?;
        for (open, close) in tokens[..2 * count]
            .chunks_exact(2)
            .rev()
            .zip(&rest[..count])
        {
            let span = make_span(open[0].span.start, close.span.end);
            id = self.ast.push_spanned_exact(Expr::Succ(id), span)?;
        }
        self.cursor += 3 * count + 1;
        Ok(Some(id))
    }

    fn expression_loop(&mut self) -> Result<ExprId, ParseError> {
        use TokenKind as K;
        enum Frame<'a> {
            Expression,
            Atom,
            More(AstSpan),
            End,
            App(ExprId, Plicity),
            Arrow(ExprId),
            Ann(ExprId),
            Group,
            Pair(ExprId),
            Domain(usize, &'a str, Quantity, Option<Plicity>),
            Body(usize, Quantity, Option<Plicity>, Option<ExprId>),
            Argument(usize, K, u8),
        }
        use Frame::*;
        let mut work = Stack::<_, 12>::new();
        let mut args = Stack::<ExprId, 4>::new();
        let mut result = None;
        let mut depth = 0;
        let mut retry_numeral_at = 0;
        work.push(Expression);
        while let Some(frame) = work.pop() {
            let current = || result.ok_or(ParseError::UnexpectedEof);
            match frame {
                Expression => {
                    let tok = self.peek();
                    if depth >= MAX_PARSE_DEPTH {
                        return Err(ParseError::NestingLimitExceeded {
                            limit: MAX_PARSE_DEPTH,
                            span: tok.map(|t| convert_span(t.span)),
                        });
                    }
                    depth += 1;
                    work.push(End);
                    work.push(More(convert_span(
                        tok.ok_or(ParseError::UnexpectedEof)?.span,
                    )));
                    work.push(Atom);
                }
                End => depth -= 1,
                More(span) => {
                    let expr = current()?;
                    if self.parsing_command && self.ast.height(expr)? > MAX_PARSE_DEPTH {
                        return Err(ParseError::NestingLimitExceeded {
                            limit: MAX_PARSE_DEPTH,
                            span: Some(span),
                        });
                    }
                    let Some(tok) = self.peek() else { continue };
                    let span = convert_span(tok.span);
                    match tok.kind {
                        K::Ident
                        | K::LParen
                        | K::Fn
                        | K::Type
                        | K::Sigma
                        | K::If
                        | K::Question
                        | K::NatType
                        | K::Zero
                        | K::Succ
                        | K::Ind
                        | K::IdType
                        | K::Refl
                        | K::J => {
                            work.extend([More(span), App(expr, Plicity::Explicit), Atom]);
                        }
                        K::LBrace => {
                            self.advance();
                            work.extend([More(span), App(expr, Plicity::Implicit), Expression]);
                        }
                        K::Dot => {
                            self.advance();
                            let field = self.peek().ok_or(ParseError::UnexpectedEof)?;
                            let node = match field.kind {
                                K::NatLiteral(1) => Expr::Fst(expr),
                                K::NatLiteral(2) => Expr::Snd(expr),
                                found => {
                                    return Err(ParseError::UnexpectedToken {
                                        expected: "1 or 2",
                                        found: Some(found),
                                        span: Some(convert_span(field.span)),
                                    });
                                }
                            };
                            self.advance();
                            result = Some(self.ast.push(node)?);
                            work.push(More(span));
                        }
                        K::Arrow => {
                            self.advance();
                            self.env.push(String::new());
                            work.extend([More(span), Arrow(expr), Expression]);
                        }
                        K::Colon => {
                            self.advance();
                            work.extend([More(span), Ann(expr), Expression]);
                        }
                        _ => {}
                    }
                }
                App(function, plicity) => {
                    if plicity == Plicity::Implicit {
                        self.expect(K::RBrace, "'}'")?;
                    }
                    result = Some(self.ast.push(Expr::App {
                        function,
                        plicity,
                        argument: current()?,
                    })?);
                }
                Arrow(domain) => {
                    self.env.pop();
                    result = Some(self.ast.push(Expr::Pi {
                        plicity: Plicity::Explicit,
                        quantity: Quantity::Omega,
                        domain,
                        codomain: current()?,
                    })?);
                }
                Ann(term) => {
                    result = Some(self.ast.push(Expr::Ann {
                        term,
                        ty: current()?,
                    })?)
                }
                Atom => {
                    let tok = self.peek().ok_or(ParseError::UnexpectedEof)?;
                    let start = tok.span.start;
                    match tok.kind {
                        K::Fn | K::Sigma => {
                            self.advance();
                            let q = self.quantity();
                            let sigma = tok.kind == K::Sigma;
                            let implicit = !sigma && self.peek().map(|t| t.kind) == Some(K::LBrace);
                            let typed = sigma
                                || (matches!(
                                    self.peek().map(|t| t.kind),
                                    Some(K::LParen | K::LBrace)
                                ) && self.tokens.get(self.cursor + 1).map(|t| t.kind)
                                    == Some(K::Ident)
                                    && self.tokens.get(self.cursor + 2).map(|t| t.kind)
                                        == Some(K::Colon));
                            let p = if implicit {
                                Plicity::Implicit
                            } else {
                                Plicity::Explicit
                            };
                            if sigma {
                                self.expect(K::LParen, "'('")?;
                            } else if typed || implicit {
                                self.advance();
                            }
                            let name = self.expect(K::Ident, "identifier")?.text;
                            if typed {
                                self.expect(K::Colon, "':'")?;
                                work.push(Domain(start, name, q, (!sigma).then_some(p)));
                            } else {
                                if implicit {
                                    self.expect(K::RBrace, "'}'")?;
                                }
                                self.expect(K::Arrow, "'->'")?;
                                self.env.push(name.to_owned());
                                work.push(Body(start, q, Some(p), None));
                            }
                            work.push(Expression);
                        }
                        K::LParen => {
                            self.advance();
                            if self.peek().map(|t| t.kind) == Some(K::RParen) {
                                self.advance();
                                result = Some(self.spanned(start, Expr::Unit)?);
                            } else {
                                work.extend([Group, Expression]);
                            }
                        }
                        K::Succ | K::Ind | K::Refl | K::IdType | K::J | K::If => {
                            if tok.kind == K::Succ {
                                if let Some(id) = self.numeral(&mut retry_numeral_at)? {
                                    result = Some(id);
                                    continue;
                                }
                            }
                            self.advance();
                            if tok.kind != K::If {
                                self.expect(K::LParen, "'('")?;
                            }
                            work.extend([Argument(start, tok.kind, 1), Expression]);
                        }
                        _ => result = Some(self.parse_leaf()?),
                    }
                }
                Domain(start, name, q, p) => {
                    if let Some(plicity) = p {
                        self.expect(
                            if plicity == Plicity::Implicit {
                                K::RBrace
                            } else {
                                K::RParen
                            },
                            "closing bracket",
                        )?;
                        self.expect(K::Arrow, "'->'")?;
                    } else {
                        self.expect(K::RParen, "')'")?;
                        self.expect(K::Asterisk, "'*'")?;
                    }
                    self.env.push(name.to_owned());
                    work.extend([Body(start, q, p, Some(current()?)), Expression]);
                }
                Body(start, quantity, p, domain) => {
                    self.env.pop();
                    let body = current()?;
                    let term = match domain {
                        None => Expr::Lambda {
                            quantity,
                            plicity: p.ok_or(ParseError::UnexpectedEof)?,
                            body,
                        },
                        Some(domain) => match p {
                            Some(plicity) => Expr::Pi {
                                quantity,
                                plicity,
                                domain,
                                codomain: body,
                            },
                            None => Expr::Sigma {
                                quantity,
                                domain,
                                codomain: body,
                            },
                        },
                    };
                    result = Some(self.spanned(start, term)?);
                }
                Group => {
                    if self.peek().map(|t| t.kind) == Some(K::Comma) {
                        self.advance();
                        work.extend([Pair(current()?), Expression]);
                    } else {
                        self.expect(K::RParen, "')'")?;
                    }
                }
                Pair(first) => {
                    self.expect(K::RParen, "')'")?;
                    result = Some(self.ast.push(Expr::Pair {
                        first,
                        second: current()?,
                    })?);
                }
                Argument(start, kind, i) => {
                    let arity = match kind {
                        K::Ind => 4,
                        K::Succ | K::Refl => 1,
                        _ => 3,
                    };
                    if i < arity {
                        match (kind, i) {
                            (K::If, 1) => self.expect(K::Then, "'then'")?,
                            (K::If, _) => self.expect(K::Else, "'else'")?,
                            _ => self.expect(K::Comma, "','")?,
                        };
                        args.push(current()?);
                        work.extend([Argument(start, kind, i + 1), Expression]);
                    } else {
                        if kind != K::If {
                            self.expect(K::RParen, "')'")?;
                        }
                        let mut pop = || args.pop().ok_or(ParseError::UnexpectedEof);
                        let last = current()?;
                        let term = match kind {
                            K::Succ => Expr::Succ(last),
                            K::Refl => Expr::Refl(last),
                            K::Ind => Expr::Ind {
                                target: last,
                                s: pop()?,
                                z: pop()?,
                                mot: pop()?,
                            },
                            K::IdType => Expr::IdType {
                                rhs: last,
                                lhs: pop()?,
                                ty: pop()?,
                            },
                            K::J => Expr::J {
                                target: last,
                                base: pop()?,
                                mot: pop()?,
                            },
                            K::If => Expr::If {
                                alt: last,
                                conseq: pop()?,
                                cond: pop()?,
                            },
                            _ => return Err(ParseError::UnexpectedEof),
                        };
                        result = Some(self.spanned(start, term)?);
                    }
                }
            }
        }
        result.ok_or(ParseError::UnexpectedEof)
    }

    fn parse_leaf(&mut self) -> Result<ExprId, ParseError> {
        let tok = self.peek().ok_or(ParseError::UnexpectedEof)?;
        match tok.kind {
            TokenKind::Type => {
                let start_span = tok.span;
                self.advance();
                let mut level = 0;
                if let Some(next_tok) = self.peek() {
                    if let TokenKind::NatLiteral(n) = next_tok.kind {
                        level =
                            u32::try_from(n).map_err(|_| ParseError::UniverseLevelOverflow {
                                level: n,
                                span: convert_span(next_tok.span),
                            })?;
                        self.advance();
                    }
                }
                let end_span = self
                    .tokens
                    .get(self.cursor.saturating_sub(1))
                    .map(|t| t.span)
                    .unwrap_or(start_span);
                let span = make_span(start_span.start, end_span.end);
                Ok(self.ast.push_spanned_exact(Expr::Universe(level), span)?)
            }
            TokenKind::Question => {
                let span = tok.span;
                self.advance();
                Ok(self
                    .ast
                    .push_spanned_exact(Expr::Hole, convert_span(span))?)
            }
            TokenKind::NatType => {
                let span = tok.span;
                self.advance();
                Ok(self
                    .ast
                    .push_spanned_exact(Expr::NatType, convert_span(span))?)
            }
            TokenKind::Zero => {
                let span = tok.span;
                self.advance();
                Ok(self
                    .ast
                    .push_spanned_exact(Expr::Zero, convert_span(span))?)
            }
            TokenKind::Ident => {
                let name = tok.text;
                let span = convert_span(tok.span);
                self.advance();
                let expr = if let Some(level) = self.env.iter().rposition(|x| x == name) {
                    Expr::Var(Level(level))
                } else if name == "UnitType" {
                    Expr::UnitType
                } else if name == "Bool" {
                    Expr::Bool
                } else if name == "True" {
                    Expr::True
                } else if name == "False" {
                    Expr::False
                } else {
                    return Err(ParseError::UnknownVariable {
                        name: name.to_string(),
                        span,
                    });
                };
                Ok(self.ast.push_spanned_exact(expr, span)?)
            }
            _ => Err(ParseError::UnexpectedToken {
                expected: "expression",
                found: Some(tok.kind),
                span: Some(convert_span(tok.span)),
            }),
        }
    }
}
