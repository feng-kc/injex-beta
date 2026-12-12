//! Injex 语法分析器。
//!
//! 将 token 流解析为 AST，使用手写递归下降算法，错误携带行列号。

use std::fmt;

pub use injex_lexer::Position;
use injex_lexer::{Token, TokenKind};

/// 语法错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// 错误位置。
    pub pos: Position,
    /// 错误描述。
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "语法错误 at {}: {}", self.pos, self.message)
    }
}

/// 类型标注。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    /// 32 位有符号整数。
    I32,
    /// 64 位有符号整数（预留，解释器暂不支持）。
    I64,
    /// 双精度浮点（预留，解释器暂不支持）。
    F64,
    /// 布尔值。
    Bool,
    /// 字符串。
    Str,
}

/// 二元运算符。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `%`
    Mod,
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `<`
    Lt,
    /// `>`
    Gt,
    /// `<=`
    Le,
    /// `>=`
    Ge,
    /// `&&`
    And,
    /// `||`
    Or,
    /// `=`（赋值，v0.1 作为表达式支持，使 while 循环可用）
    Assign,
}

/// 一元运算符。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    /// `!`
    Not,
    /// `-`
    Neg,
}

/// 表达式。
#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    /// 表达式种类。
    pub kind: ExprKind,
    /// 表达式起始位置。
    pub pos: Position,
}

/// 表达式种类。
#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    /// 整数字面量。
    IntLit(i64),
    /// 字符串字面量。
    StrLit(String),
    /// 布尔字面量。
    BoolLit(bool),
    /// 变量引用。
    Var(String),
    /// 二元运算。
    Binary {
        /// 运算符。
        op: BinOp,
        /// 左操作数。
        lhs: Box<Expr>,
        /// 右操作数。
        rhs: Box<Expr>,
    },
    /// 一元运算。
    Unary {
        /// 运算符。
        op: UnOp,
        /// 操作数。
        operand: Box<Expr>,
    },
    /// 函数调用。
    Call {
        /// 函数名。
        name: String,
        /// 实参列表。
        args: Vec<Expr>,
    },
}

/// 语句。
#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    /// 变量声明。
    Let(VarDecl),
    /// 返回语句。
    Return {
        /// 返回值；`None` 表示 `return;`。
        value: Option<Expr>,
        /// 位置。
        pos: Position,
    },
    /// 条件语句。
    If {
        /// 条件表达式。
        cond: Expr,
        /// 条件为真时执行的代码块。
        then: Block,
        /// 可选的 else 分支。
        otherwise: Option<Block>,
        /// 位置。
        pos: Position,
    },
    /// while 循环。
    While {
        /// 循环条件。
        cond: Expr,
        /// 循环体。
        body: Block,
        /// 位置。
        pos: Position,
    },
    /// 表达式语句。
    Expr(Expr),
}

/// 代码块。
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// 块内语句。
    pub stmts: Vec<Stmt>,
}

/// 变量声明（`let name: Type = expr`）。
#[derive(Debug, Clone, PartialEq)]
pub struct VarDecl {
    /// 变量名。
    pub name: String,
    /// 类型标注。
    pub ty: Type,
    /// 初始化表达式。
    pub init: Expr,
    /// 位置。
    pub pos: Position,
}

/// 函数参数。
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    /// 参数名。
    pub name: String,
    /// 参数类型。
    pub ty: Type,
    /// 位置。
    pub pos: Position,
}

/// 函数声明。
#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    /// 函数名。
    pub name: String,
    /// 参数列表。
    pub params: Vec<Param>,
    /// 返回类型；`None` 表示无返回值。
    pub ret: Option<Type>,
    /// 函数体。
    pub body: Block,
    /// 位置。
    pub pos: Position,
}

/// `use` 声明。
#[derive(Debug, Clone, PartialEq)]
pub struct UseDecl {
    /// 模块名。
    pub module: String,
    /// 位置。
    pub pos: Position,
}

/// 顶层项。
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// `use` 声明。
    Use(UseDecl),
    /// 全局变量声明。
    Var(VarDecl),
    /// 函数声明。
    Fn(FnDecl),
}

/// 程序（顶层项的序列）。
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    /// 顶层项。
    pub items: Vec<Item>,
}

/// 递归下降语法分析器。
pub struct Parser {
    tokens: Vec<Token>,
    idx: usize,
}

impl Parser {
    /// 从 token 流构造语法分析器。
    pub fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, idx: 0 }
    }

    /// 解析整个程序。
    pub fn parse_program(&mut self) -> Result<Program, ParseError> {
        let mut items = Vec::new();
        while !self.check(&TokenKind::Eof) {
            items.push(self.parse_item()?);
        }
        Ok(Program { items })
    }

    fn peek(&self) -> &TokenKind {
        &self.tokens[self.idx].kind
    }

    fn peek_pos(&self) -> Position {
        self.tokens[self.idx].pos
    }

    fn bump(&mut self) -> TokenKind {
        let kind = self.tokens[self.idx].kind.clone();
        if self.idx + 1 < self.tokens.len() {
            self.idx += 1;
        }
        kind
    }

    fn check(&self, kind: &TokenKind) -> bool {
        self.peek() == kind
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind) -> Result<(), ParseError> {
        if self.check(kind) {
            self.bump();
            Ok(())
        } else {
            Err(ParseError {
                pos: self.peek_pos(),
                message: format!("此处需要 {}，发现 {}", kind, self.peek()),
            })
        }
    }

    fn expect_ident(&mut self) -> Result<(String, Position), ParseError> {
        let pos = self.peek_pos();
        match self.peek().clone() {
            TokenKind::Ident(name) => {
                self.bump();
                Ok((name, pos))
            }
            other => Err(ParseError {
                pos,
                message: format!("此处需要标识符，发现 {}", other),
            }),
        }
    }

    fn parse_item(&mut self) -> Result<Item, ParseError> {
        let pos = self.peek_pos();
        match self.peek() {
            TokenKind::Use => Ok(Item::Use(self.parse_use()?)),
            TokenKind::Let => {
                let decl = self.parse_var_decl()?;
                self.expect(&TokenKind::Semicolon)?;
                Ok(Item::Var(decl))
            }
            TokenKind::Fn => Ok(Item::Fn(self.parse_fn_decl()?)),
            other => Err(ParseError {
                pos,
                message: format!("顶层只支持 use / let / fn，发现 {}", other),
            }),
        }
    }

    fn parse_use(&mut self) -> Result<UseDecl, ParseError> {
        let pos = self.peek_pos();
        self.bump();
        let (module, _) = self.expect_ident()?;
        self.expect(&TokenKind::Semicolon)?;
        Ok(UseDecl { module, pos })
    }

    fn parse_var_decl(&mut self) -> Result<VarDecl, ParseError> {
        let pos = self.peek_pos();
        self.bump(); // let
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::Colon)?;
        let ty = self.parse_type()?;
        self.expect(&TokenKind::Assign)?;
        let init = self.parse_expr()?;
        Ok(VarDecl { name, ty, init, pos })
    }

    fn parse_type(&mut self) -> Result<Type, ParseError> {
        let pos = self.peek_pos();
        let ty = match self.peek() {
            TokenKind::KwI32 => Type::I32,
            TokenKind::KwI64 => Type::I64,
            TokenKind::KwF64 => Type::F64,
            TokenKind::KwBool => Type::Bool,
            TokenKind::KwString => Type::Str,
            other => {
                return Err(ParseError {
                    pos,
                    message: format!(
                        "此处需要类型标注（i32 / i64 / f64 / bool / string），发现 {}",
                        other
                    ),
                });
            }
        };
        self.bump();
        Ok(ty)
    }

    fn parse_fn_decl(&mut self) -> Result<FnDecl, ParseError> {
        let pos = self.peek_pos();
        self.bump(); // fn
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LParen)?;
        let mut params = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                let ppos = self.peek_pos();
                let (pname, _) = self.expect_ident()?;
                self.expect(&TokenKind::Colon)?;
                let ty = self.parse_type()?;
                params.push(Param {
                    name: pname,
                    ty,
                    pos: ppos,
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }
        self.expect(&TokenKind::RParen)?;
        let ret = if self.eat(&TokenKind::Arrow) {
            Some(self.parse_type()?)
        } else {
            None
        };
        let body = self.parse_block()?;
        Ok(FnDecl {
            name,
            params,
            ret,
            body,
            pos,
        })
    }

    fn parse_block(&mut self) -> Result<Block, ParseError> {
        let pos = self.peek_pos();
        self.expect(&TokenKind::LBrace)?;
        let mut stmts = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            stmts.push(self.parse_stmt()?);
        }
        if !self.eat(&TokenKind::RBrace) {
            return Err(ParseError {
                pos,
                message: "代码块缺少结束 '}'".to_owned(),
            });
        }
        Ok(Block { stmts })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        match self.peek() {
            TokenKind::Let => {
                let decl = self.parse_var_decl()?;
                self.expect(&TokenKind::Semicolon)?;
                Ok(Stmt::Let(decl))
            }
            TokenKind::Return => {
                self.bump();
                let value = if self.check(&TokenKind::Semicolon) {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.expect(&TokenKind::Semicolon)?;
                Ok(Stmt::Return { value, pos })
            }
            TokenKind::If => self.parse_if_stmt(),
            TokenKind::While => self.parse_while_stmt(),
            _ => {
                let expr = self.parse_expr()?;
                self.expect(&TokenKind::Semicolon)?;
                Ok(Stmt::Expr(expr))
            }
        }
    }

    fn parse_if_stmt(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.bump(); // if
        let cond = self.parse_expr()?;
        let then = self.parse_block()?;
        let otherwise = if self.eat(&TokenKind::Else) {
            if self.check(&TokenKind::If) {
                let nested = self.parse_if_stmt()?;
                Some(Block { stmts: vec![nested] })
            } else {
                Some(self.parse_block()?)
            }
        } else {
            None
        };
        Ok(Stmt::If {
            cond,
            then,
            otherwise,
            pos,
        })
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.bump(); // while
        let cond = self.parse_expr()?;
        let body = self.parse_block()?;
        Ok(Stmt::While { cond, body, pos })
    }

    fn parse_expr(&mut self) -> Result<Expr, ParseError> {
        self.parse_binary(1)
    }

    fn parse_binary(&mut self, min_prec: u8) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_unary()?;
        while let Some((prec, op)) = binary_precedence(self.peek()) {
            if prec < min_prec {
                break;
            }
            self.bump();
            let rhs = self.parse_binary(prec + 1)?;
            let pos = lhs.pos;
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                pos,
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        let pos = self.peek_pos();
        match self.peek() {
            TokenKind::Bang => {
                self.bump();
                let operand = self.parse_unary()?;
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnOp::Not,
                        operand: Box::new(operand),
                    },
                    pos,
                })
            }
            TokenKind::Minus => {
                self.bump();
                let operand = self.parse_unary()?;
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnOp::Neg,
                        operand: Box::new(operand),
                    },
                    pos,
                })
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        let pos = self.peek_pos();
        match self.peek().clone() {
            TokenKind::Int(v) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::IntLit(v),
                    pos,
                })
            }
            TokenKind::Str(s) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::StrLit(s),
                    pos,
                })
            }
            TokenKind::True => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::BoolLit(true),
                    pos,
                })
            }
            TokenKind::False => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::BoolLit(false),
                    pos,
                })
            }
            TokenKind::Ident(name) => {
                self.bump();
                // 路径调用：host::list() / mem::read(...) → 名称拼接为 "host::list"。
                let mut path = name;
                while self.eat(&TokenKind::ColonColon) {
                    let (seg, _) = self.expect_ident()?;
                    path.push_str("::");
                    path.push_str(&seg);
                }
                if self.eat(&TokenKind::LParen) {
                    let mut args = Vec::new();
                    if !self.check(&TokenKind::RParen) {
                        loop {
                            args.push(self.parse_expr()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                    }
                    self.expect(&TokenKind::RParen)?;
                    Ok(Expr {
                        kind: ExprKind::Call { name: path, args },
                        pos,
                    })
                } else {
                    Ok(Expr {
                        kind: ExprKind::Var(path),
                        pos,
                    })
                }
            }
            TokenKind::LParen => {
                self.bump();
                let expr = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                Ok(expr)
            }
            other => Err(ParseError {
                pos,
                message: format!("此处需要表达式，发现 {}", other),
            }),
        }
    }
}

fn binary_precedence(kind: &TokenKind) -> Option<(u8, BinOp)> {
    Some(match kind {
        TokenKind::Assign => (1, BinOp::Assign),
        TokenKind::OrOr => (2, BinOp::Or),
        TokenKind::AndAnd => (3, BinOp::And),
        TokenKind::EqEq => (4, BinOp::Eq),
        TokenKind::NotEq => (4, BinOp::Ne),
        TokenKind::Lt => (5, BinOp::Lt),
        TokenKind::Gt => (5, BinOp::Gt),
        TokenKind::Le => (5, BinOp::Le),
        TokenKind::Ge => (5, BinOp::Ge),
        TokenKind::Plus => (6, BinOp::Add),
        TokenKind::Minus => (6, BinOp::Sub),
        TokenKind::Star => (7, BinOp::Mul),
        TokenKind::Slash => (7, BinOp::Div),
        TokenKind::Percent => (7, BinOp::Mod),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use injex_lexer::Lexer;

    #[test]
    fn parses_variable_and_function() {
        let src = "let x: i32 = 42; fn add(a: i32, b: i32) -> i32 { return a + b; }";
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        assert_eq!(program.items.len(), 2);
        match &program.items[0] {
            Item::Var(v) => assert_eq!(v.name, "x"),
            other => panic!("expected Var, got {:?}", other),
        }
        match &program.items[1] {
            Item::Fn(f) => {
                assert_eq!(f.name, "add");
                assert_eq!(f.params.len(), 2);
                assert_eq!(f.ret, Some(Type::I32));
            }
            other => panic!("expected Fn, got {:?}", other),
        }
    }

    #[test]
    fn reports_parse_error_with_position() {
        let tokens = Lexer::new("let = 1;").tokenize().unwrap();
        let err = Parser::new(tokens).parse_program().unwrap_err();
        assert_eq!(err.pos, Position::new(1, 5));
    }
}
