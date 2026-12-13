//! 统一转译 AST：C/Python 前端都降为 `TransNode`，再由 emit 生成 `.ix` 文本。

use std::fmt;

/// 源位置（1-based 行/列）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Position {
    /// 行号，从 1 开始。
    pub line: usize,
    /// 列号，从 1 开始。
    pub col: usize,
}

impl Position {
    /// 构造位置。
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}

/// 二元运算符。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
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
}

impl BinaryOp {
    /// Injex 运算符文本。
    pub fn as_str(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Mod => "%",
            BinaryOp::Eq => "==",
            BinaryOp::Ne => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Gt => ">",
            BinaryOp::Le => "<=",
            BinaryOp::Ge => ">=",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
        }
    }
}

/// 函数参数。
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    /// 参数名。
    pub name: String,
    /// Injex 类型标注。
    pub ty: String,
}

/// 转译节点：既可表示语句，也可表示表达式。
#[derive(Debug, Clone, PartialEq)]
pub struct TransNode {
    /// 节点种类。
    pub kind: TransNodeKind,
    /// 源位置。
    pub pos: Position,
}

impl TransNode {
    /// 构造节点。
    pub fn new(kind: TransNodeKind, pos: Position) -> Self {
        Self { kind, pos }
    }

    /// 构造 TODO 注释节点；`text` 为原始源码行。
    pub fn todo(line: usize, text: impl Into<String>) -> Self {
        Self::new(
            TransNodeKind::Todo {
                line,
                text: text.into(),
            },
            Position::new(line, 1),
        )
    }
}

/// 转译节点种类。
#[derive(Debug, Clone, PartialEq)]
pub enum TransNodeKind {
    /// 函数定义。
    Function {
        /// 函数名。
        name: String,
        /// 参数列表。
        params: Vec<Param>,
        /// 返回类型；`None` 表示无返回值。
        ret: Option<String>,
        /// 函数体。
        body: Vec<TransNode>,
    },
    /// `let` 变量声明。
    Var {
        /// 变量名。
        name: String,
        /// Injex 类型。
        ty: String,
        /// 初值。
        init: Option<Box<TransNode>>,
    },
    /// 赋值。
    Assign {
        /// 目标变量名。
        target: String,
        /// 右值。
        value: Box<TransNode>,
    },
    /// `if / else`。
    If {
        /// 条件。
        cond: Box<TransNode>,
        /// 真分支。
        then_body: Vec<TransNode>,
        /// 假分支。
        else_body: Vec<TransNode>,
    },
    /// `while`。
    While {
        /// 条件。
        cond: Box<TransNode>,
        /// 循环体。
        body: Vec<TransNode>,
    },
    /// `return`。
    Return {
        /// 返回值；`None` 表示裸 `return;`。
        value: Option<Box<TransNode>>,
    },
    /// 表达式语句。
    Expr(Box<TransNode>),
    /// 函数调用。
    Call {
        /// 函数名。
        name: String,
        /// 实参。
        args: Vec<TransNode>,
    },
    /// 二元表达式。
    Binary {
        /// 运算符。
        op: BinaryOp,
        /// 左操作数。
        lhs: Box<TransNode>,
        /// 右操作数。
        rhs: Box<TransNode>,
    },
    /// 一元表达式。
    Unary {
        /// 运算符（`!` / `-`）。
        op: &'static str,
        /// 操作数。
        expr: Box<TransNode>,
    },
    /// 整数字面量。`suffix` 为 `i64` 后缀。
    Int {
        /// 数值。
        value: i64,
        /// 是否输出 i64 后缀。
        i64: bool,
    },
    /// 字符串字面量（已解码）。
    Str(String),
    /// 布尔字面量。
    Bool(bool),
    /// 标识符。
    Ident(String),
    /// Vec 字面量。
    VecLiteral {
        /// 元素类型。
        elem_ty: String,
        /// 元素。
        items: Vec<TransNode>,
    },
    /// 保留注释。
    Comment(String),
    /// 不可转译代码：输出 TODO 注释并计入报告。
    Todo {
        /// 源行号。
        line: usize,
        /// 原代码。
        text: String,
    },
}
