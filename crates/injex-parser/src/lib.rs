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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    /// 32 位有符号整数。
    I32,
    /// 8 位无符号整数。
    U8,
    /// 64 位有符号整数（预留，解释器暂不支持）。
    I64,
    /// 双精度浮点（预留，解释器暂不支持）。
    F64,
    /// 布尔值。
    Bool,
    /// 字符串。
    Str,
    /// 用户自定义 struct 类型（按名称引用）。
    Named(String),
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::I32 => write!(f, "i32"),
            Type::U8 => write!(f, "u8"),
            Type::I64 => write!(f, "i64"),
            Type::F64 => write!(f, "f64"),
            Type::Bool => write!(f, "bool"),
            Type::Str => write!(f, "string"),
            Type::Named(n) => write!(f, "{}", n),
        }
    }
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
    /// u8 字面量。
    U8Lit(u8),
    /// 字符串字面量。
    StrLit(String),
    /// 布尔字面量。
    BoolLit(bool),
    /// 变量引用。
    Var(String),
    /// 结构体字面量 `Name { field: expr, ... }`。
    StructLiteral {
        /// 结构体名。
        name: String,
        /// 按源码顺序的字段初始化列表。
        fields: Vec<(String, Expr)>,
    },
    /// 字段访问 `obj.field`。
    FieldAccess {
        /// 对象表达式。
        object: Box<Expr>,
        /// 字段名。
        field: String,
    },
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

/// 结构体字段定义。
#[derive(Debug, Clone, PartialEq)]
pub struct StructField {
    /// 字段名。
    pub name: String,
    /// 字段类型。
    pub ty: Type,
    /// 位置。
    pub pos: Position,
}

/// 结构体定义。
#[derive(Debug, Clone, PartialEq)]
pub struct StructDef {
    /// 结构体名。
    pub name: String,
    /// 字段列表（按声明顺序）。
    pub fields: Vec<StructField>,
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
    /// 结构体定义。
    Struct(StructDef),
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

    /// 解析整个程序，并在返回前做 struct 静态校验。
    pub fn parse_program(&mut self) -> Result<Program, ParseError> {
        let mut items = Vec::new();
        while !self.check(&TokenKind::Eof) {
            items.push(self.parse_item()?);
        }
        let program = Program { items };
        validate_program(&program)?;
        Ok(program)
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
            TokenKind::Struct => Ok(Item::Struct(self.parse_struct_def()?)),
            TokenKind::Let => {
                let decl = self.parse_var_decl()?;
                self.expect(&TokenKind::Semicolon)?;
                Ok(Item::Var(decl))
            }
            TokenKind::Fn => Ok(Item::Fn(self.parse_fn_decl()?)),
            other => Err(ParseError {
                pos,
                message: format!("顶层只支持 use / struct / let / fn，发现 {}", other),
            }),
        }
    }

    fn parse_struct_def(&mut self) -> Result<StructDef, ParseError> {
        let pos = self.peek_pos();
        self.bump(); // struct
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut fields: Vec<StructField> = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let fpos = self.peek_pos();
            let (fname, _) = self.expect_ident()?;
            self.expect(&TokenKind::Colon)?;
            let ty = self.parse_type()?;
            fields.push(StructField {
                name: fname,
                ty,
                pos: fpos,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace)?;
        // 结构体定义是语句，允许可选分号。
        self.eat(&TokenKind::Semicolon);
        Ok(StructDef { name, fields, pos })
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
        let ty = match self.peek().clone() {
            TokenKind::KwI32 => Type::I32,
            TokenKind::KwU8 => Type::U8,
            TokenKind::KwI64 => Type::I64,
            TokenKind::KwF64 => Type::F64,
            TokenKind::KwBool => Type::Bool,
            TokenKind::KwString => Type::Str,
            TokenKind::Ident(name) => Type::Named(name),
            other => {
                return Err(ParseError {
                    pos,
                    message: format!(
                        "此处需要类型标注（i32 / u8 / i64 / f64 / bool / string / 自定义 struct），发现 {}",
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
        let mut expr = match self.peek() {
            TokenKind::Bang => {
                self.bump();
                let operand = self.parse_unary()?;
                Expr {
                    kind: ExprKind::Unary {
                        op: UnOp::Not,
                        operand: Box::new(operand),
                    },
                    pos,
                }
            }
            TokenKind::Minus => {
                self.bump();
                let operand = self.parse_unary()?;
                Expr {
                    kind: ExprKind::Unary {
                        op: UnOp::Neg,
                        operand: Box::new(operand),
                    },
                    pos,
                }
            }
            _ => self.parse_primary()?,
        };
        // 后缀字段访问：p.name、a.b.c
        while self.eat(&TokenKind::Dot) {
            let (field, _) = self.expect_ident()?;
            let fpos = expr.pos;
            expr = Expr {
                kind: ExprKind::FieldAccess {
                    object: Box::new(expr),
                    field,
                },
                pos: fpos,
            };
        }
        Ok(expr)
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
            TokenKind::IntU8(v) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::U8Lit(v),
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
                let mut is_path = false;
                while self.eat(&TokenKind::ColonColon) {
                    let (seg, _) = self.expect_ident()?;
                    path.push_str("::");
                    path.push_str(&seg);
                    is_path = true;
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
                } else if !is_path && self.check(&TokenKind::LBrace) {
                    // 结构体字面量：Name { field: expr, ... }
                    self.bump();
                    let mut fields: Vec<(String, Expr)> = Vec::new();
                    while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
                        let (fname, _) = self.expect_ident()?;
                        self.expect(&TokenKind::Colon)?;
                        let value = self.parse_expr()?;
                        fields.push((fname, value));
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RBrace)?;
                    Ok(Expr {
                        kind: ExprKind::StructLiteral { name: path, fields },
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

/// 对程序做 struct 相关的静态校验：
/// - struct 名重复
/// - 字段重复
/// - 未知类型（含未定义的 struct）
/// - 递归定义（含间接递归）
fn validate_program(program: &Program) -> Result<(), ParseError> {
    use std::collections::{HashMap, HashSet};

    // 1. 收集 struct 定义，检查重名与字段重复。
    let mut defs: HashMap<String, &StructDef> = HashMap::new();
    for item in &program.items {
        if let Item::Struct(def) = item {
            if defs.insert(def.name.clone(), def).is_some() {
                return Err(ParseError {
                    pos: def.pos,
                    message: format!("struct '{}' 重复定义", def.name),
                });
            }
            let mut seen = HashSet::new();
            for field in &def.fields {
                if !seen.insert(field.name.clone()) {
                    return Err(ParseError {
                        pos: field.pos,
                        message: format!(
                            "struct '{}' 中字段 '{}' 重复定义",
                            def.name, field.name
                        ),
                    });
                }
            }
        }
    }

    // 2. 校验所有类型标注（struct 字段、变量、函数参数与返回值）中的命名类型。
    let check_ty = |ty: &Type, pos: Position| -> Result<(), ParseError> {
        match ty {
            Type::Named(name) if !defs.contains_key(name) => Err(ParseError {
                pos,
                message: format!("未知类型 '{}'（未定义的 struct）", name),
            }),
            Type::I64 | Type::F64 => Err(ParseError {
                pos,
                message: format!("类型 '{}' 尚未实现", ty),
            }),
            _ => Ok(()),
        }
    };
    for def in defs.values() {
        for field in &def.fields {
            check_ty(&field.ty, field.pos)?;
        }
    }
    for item in &program.items {
        match item {
            Item::Var(v) => check_ty(&v.ty, v.pos)?,
            Item::Fn(f) => {
                for p in &f.params {
                    check_ty(&p.ty, p.pos)?;
                }
                if let Some(ret) = &f.ret {
                    check_ty(ret, f.pos)?;
                }
            }
            _ => {}
        }
    }

    // 3. 检测递归定义（含间接递归）：在字段类型图上做 DFS。
    fn visit(
        name: &str,
        defs: &HashMap<String, &StructDef>,
        state: &mut HashMap<String, u8>,
        stack: &mut Vec<String>,
    ) -> Result<(), ParseError> {
        state.insert(name.to_owned(), 1);
        stack.push(name.to_owned());
        if let Some(def) = defs.get(name) {
            for field in &def.fields {
                if let Type::Named(next) = &field.ty {
                    match state.get(next).copied().unwrap_or(0) {
                        1 => {
                            let cycle_start = stack.iter().position(|n| n == next).unwrap_or(0);
                            let mut cycle: Vec<String> =
                                stack[cycle_start..].to_vec();
                            cycle.push(next.clone());
                            return Err(ParseError {
                                pos: field.pos,
                                message: format!(
                                    "struct 递归定义不被允许: {}",
                                    cycle.join(" -> ")
                                ),
                            });
                        }
                        0 => visit(next, defs, state, stack)?,
                        _ => {}
                    }
                }
            }
        }
        stack.pop();
        state.insert(name.to_owned(), 2);
        Ok(())
    }
    let mut state: HashMap<String, u8> = HashMap::new();
    let mut stack: Vec<String> = Vec::new();
    for name in defs.keys() {
        if state.get(name).copied().unwrap_or(0) == 0 {
            visit(name, &defs, &mut state, &mut stack)?;
        }
    }
    Ok(())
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
    fn struct_validation_errors() {
        let cases = [
            "struct A { a: i32, a: i32 } fn main() {}",
            "struct A { a: Nope } fn main() {}",
            "struct A { b: B } struct B { a: A } fn main() {}",
        ];
        for src in cases {
            let tokens = Lexer::new(src).tokenize().unwrap();
            assert!(Parser::new(tokens).parse_program().is_err(), "src={}", src);
        }
    }

    #[test]
    fn parses_struct_literal_and_field_access() {
        let src = r#"
            struct P { pid: i32, name: string }
            fn main() {
                let p: P = P { pid: 1, name: "init" };
                print(p.pid);
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        assert!(matches!(program.items[0], Item::Struct(_)));
    }

    #[test]
    fn reports_parse_error_with_position() {
        let tokens = Lexer::new("let = 1;").tokenize().unwrap();
        let err = Parser::new(tokens).parse_program().unwrap_err();
        assert_eq!(err.pos, Position::new(1, 5));
    }
}
