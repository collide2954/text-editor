//! Parses Python, except for code that is nested too deeply for the stack.

use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ModModule};
use ruff_python_parser::lexer::lex;
use ruff_python_parser::{Mode, ParseOptions, parse_expression, parse_unchecked};

/// The size of the stack for a thread that uses this crate. The parser and the search for names use
/// recursion, and need about 3 KB for each level.
pub const STACK: usize = 16 * 1024 * 1024;
/// Maximum depth of the code. Python itself allows 200 brackets inside each other.
const DEEPEST: usize = 1000;

/// Parses the code of a cell, even if it is incomplete. Returns `None` if it is too deep.
pub fn module(code: &str) -> Option<ModModule> {
    if !is_flat(code, Mode::Ipython) {
        return None;
    }
    parse_unchecked(code, ParseOptions::from(Mode::Ipython)).into_syntax().module()
}

/// Parses an expression. Returns `None` if it is not valid or too deep.
pub fn expression(code: &str) -> Option<Expr> {
    let parsed = is_flat(code, Mode::Expression).then(|| parse_expression(code))?;
    Some(parsed.ok()?.into_expr())
}

/// Whether the depth of the code is within the limit.
///
/// Each operator, keyword and opening bracket counts as one level until the end of its part of the
/// code, which is more than the real depth. The parser recurses for `not not a`, and the tree of
/// `a.b.c` is as deep as the name is long.
fn is_flat(code: &str, mode: Mode) -> bool {
    let mut lexer = lex(code, mode);
    let (mut blocks, mut depth) = (0_usize, 0);
    // The closing token of each open bracket, with the depth inside it.
    let mut open: Vec<(TokenKind, usize)> = Vec::new();
    while depth <= DEEPEST {
        let token = lexer.next_token();
        let end = match token {
            TokenKind::EndOfFile => return true,
            TokenKind::Lpar => Some(TokenKind::Rpar),
            TokenKind::Lsqb => Some(TokenKind::Rsqb),
            TokenKind::Lbrace => Some(TokenKind::Rbrace),
            TokenKind::FStringStart => Some(TokenKind::FStringEnd),
            TokenKind::TStringStart => Some(TokenKind::TStringEnd),
            _ => None,
        };
        if let Some(end) = end {
            depth += 1;
            open.push((end, depth));
            continue;
        }
        match token {
            TokenKind::Indent => blocks += 1,
            TokenKind::Dedent => blocks = blocks.saturating_sub(1),
            TokenKind::Newline => open.clear(),
            _ => {}
        }
        match token {
            TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent => depth = blocks,
            TokenKind::Semi if open.is_empty() => depth = blocks,
            TokenKind::Comma => depth = open.last().map_or(blocks, |(_, depth)| *depth),
            // A bracket of another kind does not close the last one for the parser.
            _ if open.last().is_some_and(|(end, _)| *end == token) => {
                depth = open.pop().map_or(blocks, |(_, depth)| depth);
            }
            _ if token.is_operator() || token.is_keyword() => depth += 1,
            _ => {}
        }
    }
    false
}
