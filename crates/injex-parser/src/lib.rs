//! Injex 语法分析器。
//!
//! 将 token 流解析为 AST，使用手写递归下降算法，错误携带行列号。

use std::collections::{HashMap, HashSet};
use std::fmt;

pub use injex_lexer::Position;
use injex_lexer::{Token, TokenKind};

mod macros;
pub use macros::{
    append_macro_trace, register_source_files, MacroDef, MacroRule, SourcePos,
};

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
    /// 方法接收者 `self`（仅在 impl 块方法参数中合法，类型由所属 struct 推导）。
    SelfType,
    /// 动态数组 `Vec<T>`（T 为标量或已定义 struct，允许嵌套）。
    Vec(Box<Type>),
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
            Type::SelfType => write!(f, "self"),
            Type::Vec(inner) => write!(f, "Vec<{}>", inner),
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
    /// `&`（按位与）
    BitAnd,
    /// `|`（按位或）
    BitOr,
    /// `^`（按位异或）
    BitXor,
    /// `<<`（左移）
    Shl,
    /// `>>`（算术右移）
    Shr,
    /// `=`（赋值，v0.1 作为表达式支持，使 while 循环可用）
    Assign,
}

/// 白名单运算符：仅这些语法形式脱糖为同名的自定义类型方法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Mod,
    /// `&` → `and`
    And,
    /// `|` → `or`
    Or,
    /// `^` → `xor`
    Xor,
    /// `<<` → `shl`
    Shl,
    /// `>>` → `shr`
    Shr,
    Neg,
    Index,
}

impl Operator {
    /// 对应的方法名（固定白名单，不提供运算符镜像 fallback）。
    pub fn method_name(self) -> &'static str {
        match self {
            Operator::Add => "add",
            Operator::Sub => "sub",
            Operator::Mul => "mul",
            Operator::Div => "div",
            Operator::Eq => "eq",
            Operator::Ne => "ne",
            Operator::Lt => "lt",
            Operator::Le => "le",
            Operator::Gt => "gt",
            Operator::Ge => "ge",
            Operator::Mod => "mod",
            Operator::And => "and",
            Operator::Or => "or",
            Operator::Xor => "xor",
            Operator::Shl => "shl",
            Operator::Shr => "shr",
            Operator::Neg => "neg",
            Operator::Index => "index",
        }
    }

    /// 面向用户的合法写法示例，用于替代内部修饰名出现在错误里。
    pub fn example(self) -> &'static str {
        match self {
            Operator::Add => "p + 1",
            Operator::Sub => "p - 1",
            Operator::Mul => "p * 1",
            Operator::Div => "p / 1",
            Operator::Eq => "p == 1",
            Operator::Ne => "p != 1",
            Operator::Lt => "p < 1",
            Operator::Le => "p <= 1",
            Operator::Gt => "p > 1",
            Operator::Ge => "p >= 1",
            Operator::Mod => "p % 1",
            Operator::And => "p & 1",
            Operator::Or => "p | 1",
            Operator::Xor => "p ^ 1",
            Operator::Shl => "p << 1",
            Operator::Shr => "p >> 1",
            Operator::Neg => "-p",
            Operator::Index => "p[0]",
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Operator::Add => "+",
            Operator::Sub => "-",
            Operator::Mul => "*",
            Operator::Div => "/",
            Operator::Eq => "==",
            Operator::Ne => "!=",
            Operator::Lt => "<",
            Operator::Le => "<=",
            Operator::Gt => ">",
            Operator::Ge => ">=",
            Operator::Mod => "%",
            Operator::And => "&",
            Operator::Or => "|",
            Operator::Xor => "^",
            Operator::Shl => "<<",
            Operator::Shr => ">>",
            Operator::Neg => "-",
            Operator::Index => "[]",
        }
    }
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
    /// i64 字面量。
    I64Lit(i64),
    /// f64 浮点字面量（普通小数 / 指数形式）。
    FloatLit(f64),
    /// 自创标量字面量（如 `100u12`）：值 + 原始后缀串（`u12`/`i7`）。
    /// 第①步物理上按 i32 承载，类型身份由后缀携带，bit 宽/符号语义在后续步骤兑现。
    CustomLit { value: i64, suffix: String },
    /// 字符串字面量。
    StrLit(String),
    /// 布尔字面量。
    BoolLit(bool),
    /// 变量引用。
    Var(String),
    /// 内置 `size_of(Type)`：语言级逻辑字节数，三后端共用规范布局。
    SizeOf(Box<Type>),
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
    /// Vec 字面量 `[expr, ...]`。
    VecLiteral {
        /// 元素表达式。
        items: Vec<Expr>,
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
    /// 函数调用（也承载关联函数 `Type::func(...)`）。
    Call {
        /// 函数名。
        name: String,
        /// 实参列表。
        args: Vec<Expr>,
    },
    /// 方法调用 `obj.method(...)`（parser 校验后归一化为对修饰名的 `Call`）。
    MethodCall {
        /// 接收者表达式。
        object: Box<Expr>,
        /// 方法名。
        name: String,
        /// 除 self 外的实参。
        args: Vec<Expr>,
        /// 语法来源：白名单运算符脱糖时带有原运算符，用于给出“请写 p + 1”诊断。
        op: Option<Operator>,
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
    /// 抛出异常。
    Throw {
        /// 异常值表达式（类型必须是 Error 或其子类）。
        value: Expr,
        /// 位置。
        pos: Position,
    },
    /// try/catch 语句。
    Try {
        /// try 块。
        body: Block,
        /// catch 子句（按书写顺序匹配）。
        catches: Vec<CatchClause>,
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

/// `catch e: Type { ... }` 子句。
#[derive(Debug, Clone, PartialEq)]
pub struct CatchClause {
    /// 捕获值绑定的变量名。
    pub var: String,
    /// 捕获类型（必须是 Error 或其子类）。
    pub ty: Type,
    /// 子句体。
    pub body: Block,
    /// 位置。
    pub pos: Position,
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
    /// 是否为 `const` 静态常量（顶层；声明必须初始化且不可再赋值）。
    pub is_const: bool,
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
    /// 是否为源码库的限定名包装函数：其 caller() 语义应转发给被包装函数。
    pub caller_forwarding: bool,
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
    /// 字段列表（按声明顺序；子类含平铺后的父类字段）。
    pub fields: Vec<StructField>,
    /// 位置。
    pub pos: Position,
    /// 是否为不透明类型（预置 Handle：禁止用户构造字面量）。
    pub opaque: bool,
    /// 父类名；只允许 `Error` 或其子类，普通 struct 为 `None`。
    pub parent: Option<String>,
    /// 是否为预置异常基类 `Error` 或其内置子类。
    pub is_error: bool,
}

/// impl 块（为顶层 struct 绑定方法）。
#[derive(Debug, Clone, PartialEq)]
pub struct ImplBlock {
    /// 绑定的 struct 名。
    pub type_name: String,
    /// 方法定义（可能含 self 参数）。
    pub methods: Vec<FnDecl>,
    /// 位置。
    pub pos: Position,
}

/// `import "模块名";` 声明（模块系统第一版，替代已废弃的 `use`）。
#[derive(Debug, Clone, PartialEq)]
pub struct ImportDecl {
    /// 模块名（字符串字面量，为将来路径/版本化模块留出口）。
    pub module: String,
    /// 位置。
    pub pos: Position,
}

/// 库自定义权限类定义：`permission Name { }`。
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionDef {
    /// 权限类名。
    pub name: String,
    /// 位置。
    pub pos: Position,
}

/// 自创标量类型声明：`type U12 = scalar(bits: 12, signed: false);`。
#[derive(Debug, Clone, PartialEq)]
pub struct TypeDecl {
    /// 类型名（如 `U12`）。
    pub name: String,
    /// 逻辑 bit 宽。
    pub bits: u32,
    /// 是否有符号。
    pub signed: bool,
    /// 位置。
    pub pos: Position,
}

/// 顶层项。
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// `import` 声明。
    Import(ImportDecl),
    /// 库自定义权限类定义。
    Permission(PermissionDef),
    /// 自创标量类型声明。
    TypeDecl(TypeDecl),
    /// 结构体定义。
    Struct(StructDef),
    /// impl 方法块。
    Impl(ImplBlock),
    /// 全局变量声明。
    Var(VarDecl),
    /// 函数声明。
    Fn(FnDecl),
    /// `macro_rules!` 定义；展开前收集，最终 Program 中不会保留。
    Macro(MacroDef),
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
        self.parse_program_with_macros(&[])
    }

    /// 解析整个程序，并在宏展开前注入库导出的宏（库系统节 3/4）。
    ///
    /// `external_macros` 为已装载 `.ixlib` 的导出宏（限定名 `库名::宏名`）。
    /// 同名本地宏优先并覆盖库宏、不报错；本地宏之间的重复定义仍拒绝。
    pub fn parse_program_with_macros(
        &mut self,
        external_macros: &[MacroDef],
    ) -> Result<Program, ParseError> {
        macros::reset_traces();
        let mut parsed = Vec::new();
        while !self.check(&TokenKind::Eof) {
            parsed.push(self.parse_item()?);
        }

        // 本地宏先收集并检查重复（同名本地宏重复定义直接拒绝）。
        let mut local_defs: HashMap<String, MacroDef> = HashMap::new();
        let mut items = Vec::new();
        for item in parsed {
            if let Item::Macro(def) = item {
                if local_defs.insert(def.name.clone(), def.clone()).is_some() {
                    return Err(ParseError {
                        pos: def.pos,
                        message: format!("宏 '{}' 重复定义", def.name),
                    });
                }
            } else {
                items.push(item);
            }
        }

        // 先注入库宏（限定名），再用本地宏覆盖——本地优先，不报错。
        let mut defs: HashMap<String, MacroDef> = HashMap::new();
        for m in external_macros {
            defs.insert(m.name.clone(), m.clone());
        }
        for (name, def) in local_defs {
            defs.insert(name, def);
        }

        // 注入标准环境预置类型（用户无需自行定义；不透明 Handle 禁止字面量构造）。
        let mut all = prelude_structs();
        all.extend(items);
        let mut program = Program { items: all };

        // 展开位于 AST 生成之后、继承/校验/归一化之前；展开后的错误附宏调用链。
        // 关键（ISSUE-4）：展开发生在消费者侧、调用点，产物类型由消费者上下文推断。
        macros::expand_program(&mut program, &defs)?;
        let validated = (|| -> Result<(), ParseError> {
            prepare_inheritance(&mut program.items)?;
            validate_program(&program)?;
            normalize_calls(&mut program)?;
            validate_throw_types(&program)?;
            Ok(())
        })();
        validated.map_err(|e| ParseError {
            pos: e.pos,
            message: append_macro_trace(e.pos, &e.message),
        })?;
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
        let is_macro_rules = matches!(self.peek(), TokenKind::Ident(name) if name == "macro_rules")
            && matches!(
                self.tokens.get(self.idx + 1).map(|t| &t.kind),
                Some(TokenKind::Bang)
            );
        if is_macro_rules {
            return Ok(Item::Macro(self.parse_macro_def()?));
        }
        match self.peek() {
            // `use` 已废弃（模块系统第一版，零过渡）：直接报确定性错误并提示 import 形态。
            TokenKind::Use => Err(ParseError {
                pos: self.peek_pos(),
                message: "use 已废弃，请改用 import \"模块名\";（如 import \"std\";）".to_owned(),
            }),
            TokenKind::Import => Ok(Item::Import(self.parse_import()?)),
            TokenKind::Permission => Ok(Item::Permission(self.parse_permission_def()?)),
            TokenKind::KwType => Ok(Item::TypeDecl(self.parse_type_decl()?)),
            TokenKind::Struct | TokenKind::Class => Ok(Item::Struct(self.parse_struct_def()?)),
            TokenKind::Impl => Ok(Item::Impl(self.parse_impl_block()?)),
            TokenKind::Let | TokenKind::KwConst => {
                let decl = self.parse_var_decl()?;
                self.expect(&TokenKind::Semicolon)?;
                Ok(Item::Var(decl))
            }
            TokenKind::Fn => Ok(Item::Fn(self.parse_fn_decl()?)),
            other => Err(ParseError {
                pos,
                message: format!(
                    "顶层只支持 import / permission / type / struct / class / impl / let / const / fn，发现 {}",
                    other
                ),
            }),
        }
    }

    fn parse_permission_def(&mut self) -> Result<PermissionDef, ParseError> {
        let pos = self.peek_pos();
        self.expect(&TokenKind::Permission)?;
        let (name, _) = self.expect_ident()?;
        // 本阶段权限类无成员、无继承、无参数；只接受空体。
        self.expect(&TokenKind::LBrace)?;
        self.expect(&TokenKind::RBrace)?;
        self.eat(&TokenKind::Semicolon);
        Ok(PermissionDef { name, pos })
    }

    /// 解析 `type U12 = scalar(bits: 12, signed: false);`。
    /// `scalar` / `bits` / `signed` 均为普通标识符，按字符串校验，不额外占用 token 码值。
    fn parse_type_decl(&mut self) -> Result<TypeDecl, ParseError> {
        let pos = self.peek_pos();
        self.expect(&TokenKind::KwType)?;
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::Assign)?;
        match self.bump() {
            TokenKind::Ident(s) if s == "scalar" => {}
            other => {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!("type 声明右侧须为 scalar(...)，发现 {}", other),
                })
            }
        }
        self.expect(&TokenKind::LParen)?;
        match self.bump() {
            TokenKind::Ident(s) if s == "bits" => {}
            other => {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!("scalar 首个参数须为 bits，发现 {}", other),
                })
            }
        }
        self.expect(&TokenKind::Colon)?;
        let bits = match self.bump() {
            TokenKind::Int(n) if n > 0 && n <= u32::MAX as i64 => n as u32,
            other => {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!("bits 须为正整数字面量，发现 {}", other),
                })
            }
        };
        self.expect(&TokenKind::Comma)?;
        match self.bump() {
            TokenKind::Ident(s) if s == "signed" => {}
            other => {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!("scalar 第二个参数须为 signed，发现 {}", other),
                })
            }
        }
        self.expect(&TokenKind::Colon)?;
        let signed = match self.bump() {
            TokenKind::True => true,
            TokenKind::False => false,
            other => {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!("signed 须为 true 或 false，发现 {}", other),
                })
            }
        };
        self.expect(&TokenKind::RParen)?;
        self.eat(&TokenKind::Semicolon);
        Ok(TypeDecl { name, bits, signed, pos })
    }

    fn parse_macro_def(&mut self) -> Result<MacroDef, ParseError> {
        let pos = self.peek_pos();
        match self.bump() {
            TokenKind::Ident(name) if name == "macro_rules" => {}
            _ => unreachable!("parse_item 已确认 macro_rules"),
        }
        self.expect(&TokenKind::Bang)?;
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut rules = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let rule_pos = self.peek_pos();
            let pattern = self.take_group(TokenKind::LParen, TokenKind::RParen)?;
            self.expect(&TokenKind::FatArrow)?;
            let template = self.take_group(TokenKind::LBrace, TokenKind::RBrace)?;
            rules.push(MacroRule {
                pattern,
                template,
                pos: rule_pos,
                src: macros::SourcePos::local(rule_pos),
            });
            if !self.eat(&TokenKind::Semicolon) && !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace)?;
        self.eat(&TokenKind::Semicolon);
        Ok(MacroDef {
            name,
            rules,
            pos,
            src: macros::SourcePos::local(pos),
        })
    }

    /// 取一组完整 token（去掉最外层括号/花括号），内部嵌套分隔符成对保留。
    fn take_group(&mut self, open: TokenKind, close: TokenKind) -> Result<Vec<Token>, ParseError> {
        self.expect(&open)?;
        let mut depth = 1usize;
        let mut out = Vec::new();
        while depth > 0 {
            if self.check(&TokenKind::Eof) {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!("宏定义中 '{}' 缺少配对的 '{}'", open, close),
                });
            }
            let token = self.tokens[self.idx].clone();
            self.bump();
            if token.kind == open {
                depth += 1;
                out.push(token);
            } else if token.kind == close {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                out.push(token);
            } else {
                out.push(token);
            }
        }
        Ok(out)
    }

    fn parse_struct_def(&mut self) -> Result<StructDef, ParseError> {
        let pos = self.peek_pos();
        self.bump(); // struct / class
        let (name, _) = self.expect_ident()?;
        // `class Child : Parent { ... }`：本阶段只允许 Parent 为 Error 或其子类。
        let parent = if self.eat(&TokenKind::Colon) {
            Some(self.expect_ident()?.0)
        } else {
            None
        };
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
        Ok(StructDef { name, fields, pos, opaque: false, parent, is_error: false })
    }

    fn parse_impl_block(&mut self) -> Result<ImplBlock, ParseError> {
        let pos = self.peek_pos();
        self.bump(); // impl
        let (type_name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut methods = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            if !self.check(&TokenKind::Fn) {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!(
                        "impl '{}' 块内只支持 fn 方法，发现 {}",
                        type_name,
                        self.peek()
                    ),
                });
            }
            methods.push(self.parse_fn_decl()?);
        }
        self.expect(&TokenKind::RBrace)?;
        self.eat(&TokenKind::Semicolon);
        Ok(ImplBlock { type_name, methods, pos })
    }

    /// `import "模块名";`：模块名是字符串字面量，为将来路径/版本化留出口。
    fn parse_import(&mut self) -> Result<ImportDecl, ParseError> {
        let pos = self.peek_pos();
        self.bump();
        let module_pos = self.peek_pos();
        let module = match self.peek() {
            TokenKind::Str(s) => s.clone(),
            other => {
                return Err(ParseError {
                    pos: module_pos,
                    message: format!(
                        "import 的模块名必须是字符串字面量（如 import \"std\";），发现 {}",
                        other
                    ),
                })
            }
        };
        self.bump();
        self.expect(&TokenKind::Semicolon)?;
        if module.is_empty() {
            return Err(ParseError {
                pos,
                message: "import 的模块名不能为空字符串".to_owned(),
            });
        }
        Ok(ImportDecl { module, pos })
    }

    fn parse_var_decl(&mut self) -> Result<VarDecl, ParseError> {
        let pos = self.peek_pos();
        let is_const = self.check(&TokenKind::KwConst);
        self.bump(); // let / const
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::Colon)?;
        let ty = self.parse_type()?;
        // const 声明必须初始化；let 沿用既有规则（同样要求初值）。
        self.expect(&TokenKind::Assign)?;
        let init = self.parse_expr()?;
        Ok(VarDecl { name, ty, init, is_const, pos })
    }

    fn parse_type(&mut self) -> Result<Type, ParseError> {
        let pos = self.peek_pos();
        let ty = match self.peek().clone() {
            TokenKind::Vec => {
                self.bump(); // Vec
                self.expect(&TokenKind::Lt)?;
                let inner = self.parse_type()?;
                self.expect(&TokenKind::Gt)?;
                // Vec 分支自行消费了所有 token；直接返回避免尾部重复 bump。
                return Ok(Type::Vec(Box::new(inner)));
            }
            TokenKind::KwI32 => Type::I32,
            TokenKind::KwU8 => Type::U8,
            TokenKind::KwI64 => Type::I64,
            TokenKind::KwF64 => Type::F64,
            TokenKind::KwBool => Type::Bool,
            TokenKind::KwString => Type::Str,
            // std_types 别名（A 方案：直接落到现有 Type，IR 零改动）。
            TokenKind::KwInt => Type::I32,
            TokenKind::KwUnsignedInt => Type::I64,
            TokenKind::KwFloat => Type::F64,
            TokenKind::KwDouble => Type::F64,
            TokenKind::KwChar => Type::U8,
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
                // `self` 可省略类型标注（推导为 SelfType，仅 impl 方法合法）。
                let ty = if pname == "self" && !self.check(&TokenKind::Colon) {
                    Type::SelfType
                } else {
                    self.expect(&TokenKind::Colon)?;
                    self.parse_type()?
                };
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
            caller_forwarding: false,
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
        for (i, stmt) in stmts.iter().enumerate() {
            if let Stmt::Throw { pos, .. } = stmt {
                if i + 1 < stmts.len() {
                    eprintln!("警告 at {}: throw 后的语句不可达", pos);
                }
            }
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
            TokenKind::KwConst => Err(ParseError {
                pos,
                message: "const 仅支持顶层静态常量，函数内请用 let".to_owned(),
            }),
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
            TokenKind::Throw => {
                self.bump();
                let value = self.parse_expr()?;
                self.expect(&TokenKind::Semicolon)?;
                Ok(Stmt::Throw { value, pos })
            }
            TokenKind::Try => self.parse_try_stmt(),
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

    fn parse_try_stmt(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.bump(); // try
        let body = self.parse_block()?;
        let mut catches = Vec::new();
        while self.eat(&TokenKind::Catch) {
            let cpos = self.peek_pos();
            let parenthesized = self.eat(&TokenKind::LParen);
            let (var, _) = self.expect_ident()?;
            self.expect(&TokenKind::Colon)?;
            let ty = self.parse_type()?;
            if parenthesized {
                self.expect(&TokenKind::RParen)?;
            }
            let cbody = self.parse_block()?;
            catches.push(CatchClause { var, ty, body: cbody, pos: cpos });
        }
        if catches.is_empty() {
            return Err(ParseError {
                pos,
                message: "try 块至少需要一个 catch 子句".to_owned(),
            });
        }
        Ok(Stmt::Try { body, catches, pos })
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
        // 后缀：索引 p[i] / 字段访问 p.name / 方法调用 p.method(args) / 链式 a.b.c()
        loop {
            if self.eat(&TokenKind::LBracket) {
                let index = self.parse_expr()?;
                self.expect(&TokenKind::RBracket)?;
                let epos = expr.pos;
                expr = Expr {
                    kind: ExprKind::MethodCall {
                        object: Box::new(expr),
                        name: Operator::Index.method_name().to_owned(),
                        args: vec![index],
                        op: Some(Operator::Index),
                    },
                    pos: epos,
                };
                continue;
            }
            if !self.eat(&TokenKind::Dot) {
                break;
            }
            let (name, _) = self.expect_ident()?;
            let epos = expr.pos;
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
                expr = Expr {
                    kind: ExprKind::MethodCall {
                        object: Box::new(expr),
                        name,
                        args,
                        op: None,
                    },
                    pos: epos,
                };
            } else {
                expr = Expr {
                    kind: ExprKind::FieldAccess {
                        object: Box::new(expr),
                        field: name,
                    },
                    pos: epos,
                };
            }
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
            TokenKind::IntI64(v) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::I64Lit(v),
                    pos,
                })
            }
            TokenKind::Float(bits) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::FloatLit(f64::from_bits(bits)),
                    pos,
                })
            }
            TokenKind::IntCustom(v, ref suffix) => {
                let suffix = suffix.clone();
                self.bump();
                Ok(Expr {
                    kind: ExprKind::CustomLit { value: v, suffix },
                    pos,
                })
            }
            TokenKind::LBracket => {
                self.bump();
                let mut items = Vec::new();
                if !self.check(&TokenKind::RBracket) {
                    loop {
                        items.push(self.parse_expr()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RBracket)?;
                Ok(Expr {
                    kind: ExprKind::VecLiteral { items },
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
                // 内置 size_of(Type)：此处只解析类型语法，字节数由 IR 规范布局统一计算。
                if name == "size_of"
                    && self.tokens.get(self.idx + 1).map(|t| &t.kind) == Some(&TokenKind::LParen)
                {
                    self.bump(); // size_of
                    self.bump(); // (
                    let ty = self.parse_type()?;
                    self.expect(&TokenKind::RParen)?;
                    return Ok(Expr {
                        kind: ExprKind::SizeOf(Box::new(ty)),
                        pos,
                    });
                }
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
                if self.eat(&TokenKind::Bang) {
                    let args = self.take_group(TokenKind::LParen, TokenKind::RParen)?;
                    let marker = macros::record_call(path, args, pos);
                    return Ok(Expr {
                        kind: ExprKind::Var(marker),
                        pos,
                    });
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

/// 校验 Vec 元素类型：标量 / 已定义 struct / 嵌套 Vec（禁止 self；f64 标量已支持，但 Vec<f64> 布局未改造）。
fn check_vec_elem(
    ty: &Type,
    defs: &HashMap<String, &StructDef>,
    customs: &HashSet<String>,
    pos: Position,
) -> Result<(), ParseError> {
    match ty {
        Type::I32 | Type::U8 | Type::I64 | Type::Bool | Type::Str => Ok(()),
        Type::Named(name) if defs.contains_key(name) || customs.contains(name) => Ok(()),
        Type::Vec(inner) => check_vec_elem(inner, defs, customs, pos),
        Type::Named(name) => Err(ParseError {
            pos,
            message: format!("Vec 元素类型 '{}' 未定义", name),
        }),
        Type::SelfType => Err(ParseError {
            pos,
            message: "Vec 元素不能使用 self 类型".to_owned(),
        }),
        Type::F64 => Err(ParseError {
            pos,
            message: "Vec 元素类型 f64 暂不支持（标量 f64 已支持，Vec 布局未改造）".to_owned(),
        }),
    }
}

/// 处理异常类单继承：把 Error 的 `message` 字段平铺到子类字段表，并标记 `is_error`。
/// 本阶段只允许直接继承 `Error`。
fn prepare_inheritance(items: &mut [Item]) -> Result<(), ParseError> {
    let error_fields = items
        .iter()
        .find_map(|it| match it {
            Item::Struct(def) if def.name == "Error" => Some(def.fields.clone()),
            _ => None,
        })
        .ok_or_else(|| ParseError {
            pos: Position::default(),
            message: "预置异常基类 Error 缺失".to_owned(),
        })?;
    for item in items.iter_mut() {
        if let Item::Struct(def) = item {
            match def.parent.as_deref() {
                Some("Error") => {
                    let mut fields = error_fields.clone();
                    fields.append(&mut def.fields);
                    def.fields = fields;
                    def.is_error = true;
                }
                Some(other) => {
                    return Err(ParseError {
                        pos: def.pos,
                        message: format!("class '{}' 只能继承 Error，发现 '{}'", def.name, other),
                    });
                }
                None => {}
            }
        }
    }
    Ok(())
}

/// 对程序做 struct 相关的静态校验：
/// - struct 名重复
/// - 字段重复
/// - 未知类型（含未定义的 struct）
/// - 递归定义（含间接递归）
fn validate_program(program: &Program) -> Result<(), ParseError> {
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

    // 1a. 自创标量声明：bit 宽 1..=64，重名/同后缀及与 struct 同名一并拒绝。
    let mut customs: HashSet<String> = HashSet::new();
    let mut suffixes: HashSet<String> = HashSet::new();
    for item in &program.items {
        if let Item::TypeDecl(decl) = item {
            if !(1..=64).contains(&decl.bits) {
                return Err(ParseError {
                    pos: decl.pos,
                    message: format!("自创标量 '{}' 的 bit 宽须在 1..=64，发现 {}", decl.name, decl.bits),
                });
            }
            if defs.contains_key(&decl.name) || !customs.insert(decl.name.clone()) {
                return Err(ParseError {
                    pos: decl.pos,
                    message: format!("类型 '{}' 重复定义（struct 与自创标量不可同名）", decl.name),
                });
            }
            let suffix = format!("{}{}", if decl.signed { 'i' } else { 'u' }, decl.bits);
            if !suffixes.insert(suffix.clone()) {
                return Err(ParseError {
                    pos: decl.pos,
                    message: format!("自创标量后缀 '{}' 与已有声明冲突", suffix),
                });
            }
        }
    }

    // 1b. 自定义权限类：内置名不可重定义，自定义名不可重复。
    let mut seen_permissions = HashSet::new();
    for item in &program.items {
        if let Item::Permission(def) = item {
            if matches!(def.name.as_str(), "ProcessRead" | "Inject" | "Network") {
                return Err(ParseError {
                    pos: def.pos,
                    message: format!("内置权限类 '{}' 不可重定义", def.name),
                });
            }
            if !seen_permissions.insert(def.name.clone()) {
                return Err(ParseError {
                    pos: def.pos,
                    message: format!("permission '{}' 重复定义", def.name),
                });
            }
        }
    }

    // 2. 校验所有类型标注（struct 字段、变量、函数参数与返回值）中的命名类型。
    let check_ty = |ty: &Type, pos: Position| -> Result<(), ParseError> {
        match ty {
            Type::Named(name) if !defs.contains_key(name) && !customs.contains(name) => Err(ParseError {
                pos,
                message: format!("未知类型 '{}'（未定义的 struct 或自创标量）", name),
            }),
            Type::Vec(inner) => check_vec_elem(inner, &defs, &customs, pos),
            // 标量 f64 已支持；struct 字段的 f64 由 IR simple_field_type 明确拒绝。
            Type::F64 => Ok(()),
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
            Item::Impl(block) => {
                if !defs.contains_key(&block.type_name) && !customs.contains(&block.type_name) {
                    return Err(ParseError {
                        pos: block.pos,
                        message: format!("impl '{}' 但 struct / 自创标量 '{}' 未定义", block.type_name, block.type_name),
                    });
                }
                let mut seen = HashSet::new();
                for m in &block.methods {
                    if !seen.insert(m.name.clone()) {
                        return Err(ParseError {
                            pos: m.pos,
                            message: format!("impl '{}' 中方法 '{}' 重复定义", block.type_name, m.name),
                        });
                    }
                    for p in &m.params {
                        if p.ty == Type::SelfType && (p.name != "self" || p != m.params.first().unwrap()) {
                            return Err(ParseError {
                                pos: p.pos,
                                message: format!("方法 '{}' 的 self 参数必须是第一个参数且名为 self", m.name),
                            });
                        }
                        if p.name == "self" && p.ty != Type::SelfType {
                            return Err(ParseError {
                                pos: p.pos,
                                message: format!("方法 '{}' 的参数 'self' 必须为 Self 类型", m.name),
                            });
                        }
                        if p.ty != Type::SelfType {
                            check_ty(&p.ty, p.pos)?;
                        }
                    }
                    if let Some(ret) = &m.ret {
                        check_ty(ret, m.pos)?;
                    }
                    if m.name == "__fmt__"
                        && (m.params.len() != 1
                            || m.params[0].ty != Type::SelfType
                            || m.ret.as_ref() != Some(&Type::Str))
                    {
                        return Err(ParseError {
                            pos: m.pos,
                            message: "__fmt__ 必须是 `fn __fmt__(self) -> string`".to_owned(),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    // 2b. 异常静态校验：catch 类型必须是 Error/子类；throw 字面量必须是异常类。
    fn check_error_block(block: &Block, defs: &HashMap<String, &StructDef>) -> Result<(), ParseError> {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Throw { value, .. } => {
                    if let ExprKind::StructLiteral { name, .. } = &value.kind {
                        match defs.get(name) {
                            Some(def) if def.is_error => {}
                            _ => {
                                return Err(ParseError {
                                    pos: value.pos,
                                    message: format!("throw 的类型 '{}' 不是 Error 或其子类", name),
                                });
                            }
                        }
                    }
                }
                Stmt::Try { body, catches, .. } => {
                    check_error_block(body, defs)?;
                    for c in catches {
                        if let Type::Named(name) = &c.ty {
                            match defs.get(name) {
                                Some(def) if def.is_error => {}
                                _ => {
                                    return Err(ParseError {
                                        pos: c.pos,
                                        message: format!("catch 类型 '{}' 不是 Error 或其子类", name),
                                    });
                                }
                            }
                        } else {
                            return Err(ParseError {
                                pos: c.pos,
                                message: format!("catch 类型 '{}' 必须是 Error 或其子类", c.ty),
                            });
                        }
                        check_error_block(&c.body, defs)?;
                    }
                }
                Stmt::If { then, otherwise, .. } => {
                    check_error_block(then, defs)?;
                    if let Some(o) = otherwise { check_error_block(o, defs)?; }
                }
                Stmt::While { body, .. } => check_error_block(body, defs)?,
                _ => {}
            }
        }
        Ok(())
    }
    for item in &program.items {
        match item {
            Item::Fn(f) => check_error_block(&f.body, &defs)?,
            Item::Impl(block) => {
                for m in &block.methods { check_error_block(&m.body, &defs)?; }
            }
            Item::Var(v) => {
                if let ExprKind::StructLiteral { name, .. } = &v.init.kind {
                    if let Some(def) = defs.get(name) {
                        if def.is_error {
                            return Err(ParseError {
                                pos: v.pos,
                                message: format!("异常类型 '{}' 只能由 throw 抛出", name),
                            });
                        }
                    }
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

    // 4. 不透明类型禁止字面量构造（Handle 只能由 attach/spawn 产生）。
    fn walk_expr_check_opaque(expr: &Expr, defs: &HashMap<String, &StructDef>) -> Result<(), ParseError> {
        match &expr.kind {
            ExprKind::StructLiteral { name, fields } => {
                if defs.get(name).map(|d| d.opaque).unwrap_or(false) {
                    return Err(ParseError {
                        pos: expr.pos,
                        message: format!("类型 '{}' 为不透明类型，不能手工构造字面量", name),
                    });
                }
                for (_, v) in fields {
                    walk_expr_check_opaque(v, defs)?;
                }
            }
            ExprKind::VecLiteral { items } => {
                for v in items { walk_expr_check_opaque(v, defs)?; }
            }
            ExprKind::FieldAccess { object, .. } => walk_expr_check_opaque(object, defs)?,
            ExprKind::MethodCall { object, args, .. } => {
                walk_expr_check_opaque(object, defs)?;
                for a in args { walk_expr_check_opaque(a, defs)?; }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                walk_expr_check_opaque(lhs, defs)?;
                walk_expr_check_opaque(rhs, defs)?;
            }
            ExprKind::Unary { operand, .. } => walk_expr_check_opaque(operand, defs)?,
            ExprKind::Call { args, .. } => {
                for a in args { walk_expr_check_opaque(a, defs)?; }
            }
            _ => {}
        }
        Ok(())
    }
    fn walk_block_check_opaque(block: &Block, defs: &HashMap<String, &StructDef>) -> Result<(), ParseError> {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Let(d) => walk_expr_check_opaque(&d.init, defs)?,
                Stmt::Return { value: Some(e), .. } => walk_expr_check_opaque(e, defs)?,
                Stmt::If { cond, then, otherwise, .. } => {
                    walk_expr_check_opaque(cond, defs)?;
                    walk_block_check_opaque(then, defs)?;
                    if let Some(o) = otherwise { walk_block_check_opaque(o, defs)?; }
                }
                Stmt::While { cond, body, .. } => {
                    walk_expr_check_opaque(cond, defs)?;
                    walk_block_check_opaque(body, defs)?;
                }
                Stmt::Throw { value, .. } => walk_expr_check_opaque(value, defs)?,
                Stmt::Try { body, catches, .. } => {
                    walk_block_check_opaque(body, defs)?;
                    for c in catches {
                        walk_block_check_opaque(&c.body, defs)?;
                    }
                }
                Stmt::Expr(e) => walk_expr_check_opaque(e, defs)?,
                _ => {}
            }
        }
        Ok(())
    }
    for item in &program.items {
        match item {
            Item::Fn(f) => walk_block_check_opaque(&f.body, &defs)?,
            Item::Impl(b) => for m in &b.methods { walk_block_check_opaque(&m.body, &defs)?; },
            Item::Var(v) => walk_expr_check_opaque(&v.init, &defs)?,
            _ => {}
        }
    }
    Ok(())
}

/// 方法信息（用于调用归一化与语义校验）。
#[derive(Debug, Clone)]
struct MethodInfo {
    has_self: bool,
    ret: Option<Type>,
    mangled: String,
    pos: Position,
}

/// 从 token 流扫描顶层 `import "<name>";` 声明的模块名（模块系统第一版）。
///
/// 与 [`Parser::parse_program`] 分离：库装载必须在 parse（含宏展开）之前完成，
/// 否则库宏还未注册就会被当成未定义宏。只识别顶层（`{}` 深度为 0）的声明，
/// 顺序保持源码出现顺序，重复模块名去重。`use` 已废弃，不在扫描范围（由 parser 报错）。
pub fn scan_use_modules(tokens: &[Token]) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        match &tokens[i].kind {
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => depth = depth.saturating_sub(1),
            TokenKind::Import if depth == 0 => {
                if let Some(TokenKind::Str(name)) = tokens.get(i + 1).map(|t| &t.kind) {
                    if !out.contains(name) {
                        out.push(name.clone());
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// 从 token 流提取所有 `macro_rules!` 定义（库系统节 4 `build --lib` 用）。
///
/// 复用私有 `parse_item`，停在宏展开之前——返回的是原始 `MacroDef`（含 pattern/template
/// token 流），供 CLI 转成 `ExportedMacro` 写入 `.ixlib`。本地宏的 `src.file_id = 0`。
pub fn collect_macro_defs(tokens: &[Token]) -> Result<Vec<MacroDef>, ParseError> {
    let mut parser = Parser::new(tokens.to_vec());
    let mut out = Vec::new();
    while !parser.check(&TokenKind::Eof) {
        if let Item::Macro(def) = parser.parse_item()? {
            out.push(def);
        }
    }
    Ok(out)
}

/// 生成方法的唯一内部名（避免与用户函数冲突）。
pub fn mangle_method(type_name: &str, method: &str) -> String {
    format!("__impl_{}_{}", type_name, method)
}

/// 收集所有 impl 方法，键为 (struct 名, 方法名)。
fn collect_methods(program: &Program) -> HashMap<(String, String), MethodInfo> {
    let mut out = HashMap::new();
    for item in &program.items {
        if let Item::Impl(block) = item {
            for m in &block.methods {
                out.insert(
                    (block.type_name.clone(), m.name.clone()),
                    MethodInfo {
                        has_self: m.params.first().map(|p| p.ty == Type::SelfType).unwrap_or(false),
                        ret: m.ret.clone(),
                        mangled: mangle_method(&block.type_name, &m.name),
                        pos: m.pos,
                    },
                );
            }
        }
    }
    out
}

/// 从顶层定义收集 struct 字段表。
fn collect_struct_fields(program: &Program) -> HashMap<String, HashMap<String, Type>> {
    let mut out: HashMap<String, HashMap<String, Type>> = HashMap::new();
    for item in &program.items {
        if let Item::Struct(def) = item {
            out.insert(
                def.name.clone(),
                def.fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect(),
            );
        }
    }
    out
}

/// 简易表达式类型推导（仅用于方法调用的语义校验）。
fn infer_type(
    expr: &Expr,
    env: &HashMap<String, Type>,
    methods: &HashMap<(String, String), MethodInfo>,
    fields: &HashMap<String, HashMap<String, Type>>,
) -> Option<Type> {
    match &expr.kind {
        ExprKind::IntLit(_) => Some(Type::I32),
        ExprKind::U8Lit(_) => Some(Type::U8),
        ExprKind::I64Lit(_) => Some(Type::I64),
        ExprKind::FloatLit(_) => Some(Type::F64),
        // 自创标量字面量第①步物理按 i32 承载；后缀类型身份留待后续步骤兑现。
        ExprKind::CustomLit { .. } => Some(Type::I32),
        ExprKind::StrLit(_) => Some(Type::Str),
        ExprKind::VecLiteral { items } => {
            let first = items.first().and_then(|e| infer_type(e, env, methods, fields))?;
            Some(Type::Vec(Box::new(first)))
        }
        ExprKind::BoolLit(_) => Some(Type::Bool),
        ExprKind::Var(n) => env.get(n).cloned(),
        ExprKind::SizeOf(_) => Some(Type::I32),
        ExprKind::StructLiteral { name, .. } => Some(Type::Named(name.clone())),
        ExprKind::FieldAccess { object, field } => {
            let base = infer_type(object, env, methods, fields)?;
            let name = match base { Type::Named(n) => n, _ => return None };
            fields.get(&name)?.get(field).cloned()
        }
        ExprKind::MethodCall { object, name, .. } => {
            let base = infer_type(object, env, methods, fields)?;
            // Vec 内置方法与 struct 方法走不同分派，这里只补返回类型推断。
            if let Type::Vec(inner) = &base {
                return match name.as_str() {
                    "len" => Some(Type::I32),
                    "get" => Some(inner.as_ref().clone()),
                    _ => None,
                };
            }
            let tname = match base { Type::Named(n) => n, _ => return None };
            methods.get(&(tname, name.clone()))?.ret.clone()
        }
        ExprKind::Call { name, args } => {
            // Vec 内置方法归一化后的调用名：__vec_get 返回元素类型，__vec_len 返回 i32。
            // 链式如 rows.get(0).len() 在归一化时需要对内层 Call 推断出 Vec<...>。
            match name.as_str() {
                "__vec_len" => return Some(Type::I32),
                "__vec_get" => {
                    let receiver = args.first().and_then(|e| infer_type(e, env, methods, fields))?;
                    if let Type::Vec(inner) = receiver {
                        return Some(*inner);
                    }
                    return None;
                }
                _ => {}
            }
            // 关联函数 / 修饰名：从方法表查返回类型。
            if let Some(info) = methods.values().find(|m| m.mangled == *name) {
                return info.ret.clone();
            }
            if let Some((ty, method)) = name.split_once("::") {
                return methods.get(&(ty.to_owned(), method.to_owned()))?.ret.clone();
            }
            None
        }
        ExprKind::Binary { op, lhs, .. } => match op {
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge
            | BinOp::And | BinOp::Or => Some(Type::Bool),
            _ => infer_type(lhs, env, methods, fields),
        },
        ExprKind::Unary { op, operand } => match op {
            UnOp::Not => Some(Type::Bool),
            UnOp::Neg => infer_type(operand, env, methods, fields),
        },
    }
}

/// throw 表达式的静态类型校验：解释器路径不经过 IR，因此必须在解析阶段拒绝非 Error 类型。
/// 推断不出类型时交给 IR lowering 兜底，避免误伤返回异常类型的方法调用。
fn validate_throw_types(program: &Program) -> Result<(), ParseError> {
    use std::collections::HashMap;

    let defs: HashMap<String, &StructDef> = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Struct(def) => Some((def.name.clone(), def)),
            _ => None,
        })
        .collect();
    let methods = collect_methods(program);
    let fields = collect_struct_fields(program);

    fn is_error_type(ty: &Type, defs: &HashMap<String, &StructDef>) -> bool {
        matches!(ty, Type::Named(name) if defs.get(name).is_some_and(|def| def.is_error))
    }

    fn walk_block(
        block: &Block,
        env: &HashMap<String, Type>,
        defs: &HashMap<String, &StructDef>,
        methods: &HashMap<(String, String), MethodInfo>,
        fields: &HashMap<String, HashMap<String, Type>>,
    ) -> Result<(), ParseError> {
        let mut local = env.clone();
        for stmt in &block.stmts {
            match stmt {
                Stmt::Let(decl) => {
                    local.insert(decl.name.clone(), decl.ty.clone());
                }
                Stmt::Throw { value, pos } => {
                    if let Some(ty) = infer_type(value, &local, methods, fields) {
                        if !is_error_type(&ty, defs) {
                            return Err(ParseError {
                                pos: *pos,
                                message: format!("throw 需要 Error 或其子类，发现 {}", ty),
                            });
                        }
                    }
                }
                Stmt::Try { body, catches, .. } => {
                    walk_block(body, &local, defs, methods, fields)?;
                    for clause in catches {
                        let mut cenv = local.clone();
                        cenv.insert(clause.var.clone(), clause.ty.clone());
                        walk_block(&clause.body, &cenv, defs, methods, fields)?;
                    }
                }
                Stmt::If { then, otherwise, .. } => {
                    walk_block(then, &local, defs, methods, fields)?;
                    if let Some(other) = otherwise {
                        walk_block(other, &local, defs, methods, fields)?;
                    }
                }
                Stmt::While { body, .. } => {
                    walk_block(body, &local, defs, methods, fields)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    let empty = HashMap::new();
    for item in &program.items {
        match item {
            Item::Fn(func) => {
                let mut local = empty.clone();
                for param in &func.params {
                    local.insert(param.name.clone(), param.ty.clone());
                }
                walk_block(&func.body, &local, &defs, &methods, &fields)?;
            }
            Item::Impl(block) => {
                for method in &block.methods {
                    let mut local = empty.clone();
                    for param in &method.params {
                        let ty = if param.ty == Type::SelfType {
                            Type::Named(block.type_name.clone())
                        } else {
                            param.ty.clone()
                        };
                        local.insert(param.name.clone(), ty);
                    }
                    walk_block(&method.body, &local, &defs, &methods, &fields)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// 将方法调用 / 关联函数调用归一化为对修饰名的普通 `Call`。
fn normalize_calls(program: &mut Program) -> Result<(), ParseError> {
    use std::collections::HashMap;

    let methods = collect_methods(program);
    let struct_fields = collect_struct_fields(program);
    // 运算符 dispatch 覆盖自定义类型类别：struct ∪ 自创标量（candidate A 的类型类别谓词）。
    let mut custom_type_names: std::collections::HashSet<String> =
        struct_fields.keys().cloned().collect();
    let mut custom_scalar_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    for item in &program.items {
        if let Item::TypeDecl(decl) = item {
            custom_type_names.insert(decl.name.clone());
            custom_scalar_names.insert(decl.name.clone());
        }
    }
    let fmt_methods: std::collections::HashSet<String> = methods
        .iter()
        .filter(|((_ty, method), _)| method == "__fmt__")
        .map(|((ty, _), _)| ty.clone())
        .collect();
    // 修饰名不得与顶层函数重名。
    let fn_names: std::collections::HashSet<String> = program
        .items
        .iter()
        .filter_map(|it| match it { Item::Fn(f) => Some(f.name.clone()), _ => None })
        .collect();
    for info in methods.values() {
        if fn_names.contains(&info.mangled) {
            return Err(ParseError {
                pos: info.pos,
                message: format!("方法内部名 '{}' 与顶层函数重名", info.mangled),
            });
        }
    }

    fn operator_for_binop(op: BinOp) -> Option<Operator> {
        Some(match op {
            BinOp::Add => Operator::Add,
            BinOp::Sub => Operator::Sub,
            BinOp::Mul => Operator::Mul,
            BinOp::Div => Operator::Div,
            BinOp::Eq => Operator::Eq,
            BinOp::Ne => Operator::Ne,
            BinOp::Lt => Operator::Lt,
            BinOp::Le => Operator::Le,
            BinOp::Gt => Operator::Gt,
            BinOp::Ge => Operator::Ge,
            BinOp::Mod => Operator::Mod,
            BinOp::BitAnd => Operator::And,
            BinOp::BitOr => Operator::Or,
            BinOp::BitXor => Operator::Xor,
            BinOp::Shl => Operator::Shl,
            BinOp::Shr => Operator::Shr,
            // 白名单外（&&/||/=）一律不映射；&&/|| 因短路=控制流而挂账。
            _ => return None,
        })
    }

    fn operator_for_unop(op: UnOp) -> Option<Operator> {
        match op {
            UnOp::Neg => Some(Operator::Neg),
            UnOp::Not => None,
        }
    }

    fn norm_expr(
        expr: &mut Expr,
        env: &HashMap<String, Type>,
        methods: &HashMap<(String, String), MethodInfo>,
        fields: &HashMap<String, HashMap<String, Type>>,
        structs: &std::collections::HashSet<String>,
        fmt_methods: &std::collections::HashSet<String>,
        custom_scalar_names: &std::collections::HashSet<String>,
    ) -> Result<(), ParseError> {
        // 白名单运算符脱糖：左侧为自定义类型（struct ∪ 自创标量）时映射为同名方法调用（a1）。
        // 脱糖发生在 parser 归一化阶段，IR / 解释器看到的仍是普通 Call（修饰名自由函数）。
        if let ExprKind::Binary { op, lhs, rhs } = &expr.kind {
            if let Some(operator) = operator_for_binop(*op) {
                let mut object = (**lhs).clone();
                let mut arg = (**rhs).clone();
                norm_expr(&mut object, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                norm_expr(&mut arg, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                let lhs_ty = infer_type(&object, env, methods, fields);
                let rhs_ty = infer_type(&arg, env, methods, fields);
                let is_custom_type = |ty: &Option<Type>| {
                    matches!(ty, Some(Type::Named(n)) if structs.contains(n))
                };
                if is_custom_type(&lhs_ty) {
                    let Type::Named(type_name) = lhs_ty.clone().unwrap() else {
                        unreachable!()
                    };
                    if !methods.contains_key(&(type_name.clone(), operator.method_name().to_owned())) {
                        return Err(ParseError {
                            pos: expr.pos,
                            message: format!(
                                "类型 '{}' 未定义运算符 '{}' 对应的方法 '{}'；请写 {}",
                                type_name, operator.symbol(), operator.method_name(), operator.example()
                            ),
                        });
                    }
                    expr.kind = ExprKind::MethodCall {
                        object: Box::new(object),
                        name: operator.method_name().to_owned(),
                        args: vec![arg],
                        op: Some(operator),
                    };
                    return norm_expr(expr, env, methods, fields, structs, fmt_methods, custom_scalar_names);
                }
                if is_custom_type(&rhs_ty) {
                    return Err(ParseError {
                        pos: expr.pos,
                        message: format!(
                            "运算符 '{}' 左侧为 {}，不支持与 {} 运算；请写 {}（仅左侧自定义类型参与运算符方法）",
                            operator.symbol(),
                            lhs_ty.map(|t| t.to_string()).unwrap_or_else(|| "未知类型".to_owned()),
                            rhs_ty.unwrap(),
                            operator.example()
                        ),
                    });
                }
                // 两侧都不是自定义类型：把已归一化的操作数写回，保持原 Binary 走标量 lowering。
                expr.kind = ExprKind::Binary {
                    op: *op,
                    lhs: Box::new(object),
                    rhs: Box::new(arg),
                };
                return Ok(());
            }
        }
        if let ExprKind::Unary { op, operand } = &expr.kind {
            if let Some(operator) = operator_for_unop(*op) {
                let mut object = (**operand).clone();
                norm_expr(&mut object, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                let ty = infer_type(&object, env, methods, fields);
                if !matches!(&ty, Some(Type::Named(n)) if structs.contains(n)) {
                    expr.kind = ExprKind::Unary {
                        op: *op,
                        operand: Box::new(object),
                    };
                    return Ok(());
                }
                {
                    let Type::Named(type_name) = ty.clone().unwrap() else { unreachable!() };
                    if !methods.contains_key(&(type_name.clone(), operator.method_name().to_owned())) {
                        return Err(ParseError {
                            pos: expr.pos,
                            message: format!(
                                "类型 '{}' 未定义运算符 '{}' 对应的方法 '{}'；请写 {}",
                                type_name, operator.symbol(), operator.method_name(), operator.example()
                            ),
                        });
                    }
                    expr.kind = ExprKind::MethodCall {
                        object: Box::new(object),
                        name: operator.method_name().to_owned(),
                        args: Vec::new(),
                        op: Some(operator),
                    };
                    return norm_expr(expr, env, methods, fields, structs, fmt_methods, custom_scalar_names);
                }
            }
        }
        match &mut expr.kind {
            ExprKind::MethodCall { object, name, args, op } => {
                let origin = *op;
                norm_expr(object, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                for a in args.iter_mut() {
                    norm_expr(a, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                }
                let receiver = infer_type(object, env, methods, fields).ok_or_else(|| ParseError {
                    pos: expr.pos,
                    message: format!("无法确定方法调用 '{}' 的接收者类型", name),
                })?;
                // Vec 内置方法：len / get / push / set（不占 impl 机制）。
                if let Type::Vec(_) = &receiver {
                    let builtin = match name.as_str() {
                        "len" => Some(("__vec_len", 0)),
                        "get" => Some(("__vec_get", 1)),
                        "push" => Some(("__vec_push", 1)),
                        "set" => Some(("__vec_set", 2)),
                        _ => None,
                    };
                    if let Some((callee, arity)) = builtin {
                        if args.len() != arity {
                            return Err(ParseError {
                                pos: expr.pos,
                                message: format!("Vec.{} 需要 {} 个参数，实际 {} 个", name, arity, args.len()),
                            });
                        }
                        let mut all = Vec::with_capacity(args.len() + 1);
                        all.push((**object).clone());
                        all.append(args);
                        expr.kind = ExprKind::Call {
                            name: callee.to_owned(),
                            args: all,
                        };
                        return Ok(());
                    }
                }
                // Handle 内置方法：read / write / stat（归一化到 symbiosis 调用）。
                if receiver == Type::Named("Handle".to_owned()) {
                    let builtin = match name.as_str() {
                        "read" => Some(("__handle_read", 2)),
                        "write" => Some(("__handle_write", 2)),
                        "stat" => Some(("__handle_stat", 0)),
                        _ => None,
                    };
                    if let Some((callee, arity)) = builtin {
                        if args.len() != arity {
                            return Err(ParseError {
                                pos: expr.pos,
                                message: format!("Handle.{} 需要 {} 个参数，实际 {} 个", name, arity, args.len()),
                            });
                        }
                        let mut all = Vec::with_capacity(args.len() + 1);
                        all.push((**object).clone());
                        all.append(args);
                        expr.kind = ExprKind::Call {
                            name: callee.to_owned(),
                            args: all,
                        };
                        return Ok(());
                    }
                }
                let ty_name = match receiver {
                    Type::Named(n) => n,
                    other => {
                        let message = match origin {
                            Some(op) => format!(
                                "运算符 '{}' 不能用于类型 '{}'；请写 {}",
                                op.symbol(), other, op.example()
                            ),
                            None => format!("类型 '{}' 没有方法 '{}'（方法只能用于 struct）", other, name),
                        };
                        return Err(ParseError { pos: expr.pos, message });
                    }
                };
                let info = methods.get(&(ty_name.clone(), name.clone())).ok_or_else(|| {
                    let message = match origin {
                        Some(op) => format!(
                            "类型 '{}' 未定义运算符 '{}' 对应的方法 '{}'；请写 {}",
                            ty_name, op.symbol(), op.method_name(), op.example()
                        ),
                        None => format!("struct '{}' 没有方法 '{}'", ty_name, name),
                    };
                    ParseError { pos: expr.pos, message }
                })?;
                if !info.has_self {
                    return Err(ParseError {
                        pos: expr.pos,
                        message: format!("关联函数 '{}' 须用 '{}::{}()' 调用，不能用 '.'", name, ty_name, name),
                    });
                }
                let mut all = Vec::with_capacity(args.len() + 1);
                all.push((**object).clone());
                all.append(args);
                expr.kind = ExprKind::Call {
                    name: info.mangled.clone(),
                    args: all,
                };
            }
            ExprKind::Call { name, args } => {
                for a in args.iter_mut() {
                    norm_expr(a, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                }
                if name == "print" {
                    // `__fmt__`：有显式方法则脱糖为字符串调用；struct 无方法走 IR/解释器默认格式；
                    // 自创标量无方法则直接拒绝（输出形式由用户定义）。
                    let print_pos = expr.pos;
                    for a in args.iter_mut() {
                        if let Some(Type::Named(ty)) = infer_type(a, env, methods, fields) {
                            if fmt_methods.contains(&ty) {
                                let object = Box::new(a.clone());
                                *a = Expr {
                                    kind: ExprKind::MethodCall {
                                        object,
                                        name: "__fmt__".to_owned(),
                                        args: Vec::new(),
                                        op: None,
                                    },
                                    pos: print_pos,
                                };
                                norm_expr(a, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                            } else if custom_scalar_names.contains(&ty) {
                                return Err(ParseError {
                                    pos: print_pos,
                                    message: format!(
                                        "自创标量 '{}' 必须显式声明 `__fmt__` 才能 print",
                                        ty
                                    ),
                                });
                            }
                        }
                    }
                }
                if let Some((ty_name, method)) = name.split_once("::") {
                    if structs.contains(ty_name) {
                        let info = methods.get(&(ty_name.to_owned(), method.to_owned())).ok_or_else(|| {
                            ParseError {
                                pos: expr.pos,
                                message: format!("struct '{}' 没有关联函数 '{}'", ty_name, method),
                            }
                        })?;
                        if info.has_self {
                            return Err(ParseError {
                                pos: expr.pos,
                                message: format!("方法 '{}' 须用 'obj.{}()' 调用，不能用 '::'", method, method),
                            });
                        }
                        *name = info.mangled.clone();
                    }
                    // 非 struct 路径（host::list 等）保持原样，按宿主 API 处理。
                }
            }
            ExprKind::FieldAccess { object, .. }
            | ExprKind::Unary { operand: object, .. } => {
                norm_expr(object, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                norm_expr(lhs, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                norm_expr(rhs, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
            }
            ExprKind::StructLiteral { fields: inits, .. } => {
                for (_, v) in inits.iter_mut() {
                    norm_expr(v, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                }
            }
            ExprKind::VecLiteral { items } => {
                for v in items.iter_mut() {
                    norm_expr(v, env, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn norm_block(
        block: &mut Block,
        env: &HashMap<String, Type>,
        methods: &HashMap<(String, String), MethodInfo>,
        fields: &HashMap<String, HashMap<String, Type>>,
        structs: &std::collections::HashSet<String>,
        fmt_methods: &std::collections::HashSet<String>,
        custom_scalar_names: &std::collections::HashSet<String>,
    ) -> Result<(), ParseError> {
        let mut local = env.clone();
        for stmt in &mut block.stmts {
            match stmt {
                Stmt::Let(decl) => {
                    norm_expr(&mut decl.init, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                    local.insert(decl.name.clone(), decl.ty.clone());
                }
                Stmt::Return { value: Some(e), .. } => norm_expr(e, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?,
                Stmt::If { cond, then, otherwise, .. } => {
                    norm_expr(cond, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                    norm_block(then, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                    if let Some(o) = otherwise {
                        norm_block(o, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                    }
                }
                Stmt::While { cond, body, .. } => {
                    norm_expr(cond, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                    norm_block(body, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                }
                Stmt::Throw { value, .. } => norm_expr(value, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?,
                Stmt::Try { body, catches, .. } => {
                    norm_block(body, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                    for c in catches {
                        let mut cenv = local.clone();
                        cenv.insert(c.var.clone(), c.ty.clone());
                        norm_block(&mut c.body, &cenv, methods, fields, structs, fmt_methods, custom_scalar_names)?;
                    }
                }
                Stmt::Expr(e) => norm_expr(e, &local, methods, fields, structs, fmt_methods, custom_scalar_names)?,
                _ => {}
            }
        }
        Ok(())
    }

    let empty = HashMap::new();
    for item in &mut program.items {
        match item {
            Item::Fn(f) => {
                let mut env = empty.clone();
                for p in &f.params {
                    env.insert(p.name.clone(), p.ty.clone());
                }
                norm_block(&mut f.body, &env, &methods, &struct_fields, &custom_type_names, &fmt_methods, &custom_scalar_names)?;
            }
            Item::Impl(block) => {
                for m in &mut block.methods {
                    let mut env = empty.clone();
                    for p in &m.params {
                        let ty = if p.ty == Type::SelfType {
                            Type::Named(block.type_name.clone())
                        } else {
                            p.ty.clone()
                        };
                        env.insert(p.name.clone(), ty);
                    }
                    norm_block(&mut m.body, &env, &methods, &struct_fields, &custom_type_names, &fmt_methods, &custom_scalar_names)?;
                }
            }
            Item::Var(v) => norm_expr(&mut v.init, &empty, &methods, &struct_fields, &custom_type_names, &fmt_methods, &custom_scalar_names)?,
            _ => {}
        }
    }
    Ok(())
}

/// 标准环境预置 struct：异常基类/内置异常类，以及 Process / Handle。
fn prelude_structs() -> Vec<Item> {
    let p = Position::default();
    let error_field = || StructField { name: "message".to_owned(), ty: Type::Str, pos: p };
    let builtin_error = |name: &str| {
        Item::Struct(StructDef {
            name: name.to_owned(),
            fields: Vec::new(),
            pos: p,
            opaque: false,
            parent: Some("Error".to_owned()),
            is_error: true,
        })
    };
    vec![
        Item::Struct(StructDef {
            name: "Error".to_owned(),
            fields: vec![error_field()],
            pos: p,
            opaque: false,
            parent: None,
            is_error: true,
        }),
        builtin_error("PermissionDenied"),
        builtin_error("ProcessNotFound"),
        builtin_error("InvalidHandle"),
        builtin_error("NotImplemented"),
        builtin_error("Io"),
        builtin_error("InvalidArgument"),
        Item::Struct(StructDef {
            name: "Process".to_owned(),
            fields: vec![
                StructField { name: "pid".to_owned(), ty: Type::I64, pos: p },
                StructField { name: "name".to_owned(), ty: Type::Str, pos: p },
            ],
            pos: p,
            opaque: false,
            parent: None,
            is_error: false,
        }),
        Item::Struct(StructDef {
            name: "Handle".to_owned(),
            fields: vec![
                StructField { name: "pid".to_owned(), ty: Type::I64, pos: p },
                StructField { name: "id".to_owned(), ty: Type::I64, pos: p },
            ],
            pos: p,
            opaque: true,
            parent: None,
            is_error: false,
        }),
        // 追加在末尾，避免改变既有 struct / 异常 ID（runtime 的 EXC_* 常量依赖固定顺序）。
        builtin_error("UnsupportedPlatform"),
    ]
}

fn binary_precedence(kind: &TokenKind) -> Option<(u8, BinOp)> {
    Some(match kind {
        TokenKind::Assign => (1, BinOp::Assign),
        TokenKind::OrOr => (2, BinOp::Or),
        TokenKind::AndAnd => (3, BinOp::And),
        TokenKind::BitOr => (4, BinOp::BitOr),
        TokenKind::BitXor => (5, BinOp::BitXor),
        TokenKind::BitAnd => (6, BinOp::BitAnd),
        TokenKind::EqEq => (7, BinOp::Eq),
        TokenKind::NotEq => (7, BinOp::Ne),
        TokenKind::Lt => (8, BinOp::Lt),
        TokenKind::Gt => (8, BinOp::Gt),
        TokenKind::Le => (8, BinOp::Le),
        TokenKind::Ge => (8, BinOp::Ge),
        TokenKind::Shl => (9, BinOp::Shl),
        TokenKind::Shr => (9, BinOp::Shr),
        TokenKind::Plus => (10, BinOp::Add),
        TokenKind::Minus => (10, BinOp::Sub),
        TokenKind::Star => (11, BinOp::Mul),
        TokenKind::Slash => (11, BinOp::Div),
        TokenKind::Percent => (11, BinOp::Mod),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use injex_lexer::Lexer;

    #[test]
    fn import_statement_parses_string_module() {
        let src = "import \"std\"; fn main() {}";
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let import = program
            .items
            .iter()
            .find_map(|it| match it {
                Item::Import(d) => Some(d),
                _ => None,
            })
            .expect("应解析出 import 声明");
        assert_eq!(import.module, "std");
    }

    #[test]
    fn import_rejects_non_string_module() {
        // 拍板：import 用字符串形态；裸标识符（import std;）须在解析期报错。
        let src = "import std;";
        let tokens = Lexer::new(src).tokenize().unwrap();
        let err = Parser::new(tokens).parse_program().unwrap_err();
        assert!(
            err.message.contains("字符串"),
            "错误信息应提示字符串形态: {}",
            err.message
        );
    }

    #[test]
    fn scan_imports_top_level_only() {
        // use 已废弃：扫描只识别顶层 import，函数体内的 import 不参与库装载。
        let src = "import \"a\"; fn f() { import \"skip\"; } import \"a\";";
        let tokens = Lexer::new(src).tokenize().unwrap();
        let mods = scan_use_modules(&tokens);
        assert_eq!(mods, vec!["a".to_owned()]);
    }

    #[test]
    fn use_statement_is_rejected_with_import_hint() {
        // 拍板：use 当轮即报错、零过渡；诊断须指向 import 字符串形态。
        let src = "use symbiosis; fn main() {}";
        let tokens = Lexer::new(src).tokenize().unwrap();
        let err = Parser::new(tokens).parse_program().unwrap_err();
        assert!(
            err.message.contains("use 已废弃") && err.message.contains("import"),
            "错误信息应提示 use 废弃并指向 import: {}",
            err.message
        );
    }

    #[test]
    fn parses_variable_and_function() {
        let src = "let x: i32 = 42; fn add(a: i32, b: i32) -> i32 { return a + b; }";
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        // 预置 8 个异常类（含 UnsupportedPlatform）+ Process/Handle 两个 struct，加上用户的 let 与 fn，共 12 项。
        assert_eq!(program.items.len(), 12);
        match &program.items[10] {
            Item::Var(v) => assert_eq!(v.name, "x"),
            other => panic!("expected Var, got {:?}", other),
        }
        match &program.items[11] {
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
    fn parses_permission_def_and_rejects_reserved() {
        let tokens = Lexer::new("permission NetProxy {} fn main() {}")
            .tokenize()
            .unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        assert!(program.items.iter().any(
            |item| matches!(item, Item::Permission(def) if def.name == "NetProxy")
        ));

        let tokens = Lexer::new("permission Inject {}").tokenize().unwrap();
        let err = Parser::new(tokens).parse_program().unwrap_err();
        assert!(err.message.contains("不可重定义"), "{}", err.message);

        let tokens = Lexer::new("permission NetProxy {} permission NetProxy {}")
            .tokenize()
            .unwrap();
        let err = Parser::new(tokens).parse_program().unwrap_err();
        assert!(err.message.contains("重复定义"), "{}", err.message);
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
    fn parses_impl_and_normalizes_calls() {
        let src = r#"
            struct C { n: i32 }
            impl C {
                fn new() -> C { return C { n: 0 }; }
                fn get(self) -> i32 { return self.n; }
            }
            fn main() {
                let c: C = C::new();
                print(c.get());
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        assert!(program.items.iter().any(|it| matches!(it, Item::Impl(_))));
        // 归一化后方法调用为对修饰名的普通 Call。
        let text = format!("{:?}", program);
        assert!(text.contains("__impl_C_get"));
    }

    #[test]
    fn impl_call_errors() {
        let cases = [
            "struct P { n: i32 } impl P { fn get(self) -> i32 { return self.n; } } fn main() { let p: P = P { n: 1 }; print(p.nope()); }",
            "struct P { n: i32 } impl P { fn make() -> P { return P { n: 1 }; } } fn main() { let p: P = P { n: 0 }; print(p.make()); }",
            "struct P { n: i32 } impl P { fn get(self) -> i32 { return self.n; } } fn main() { print(P::get()); }",
            "struct P { n: i32 } impl Q { fn get(self) {} } fn main() {}",
        ];
        for src in cases {
            let tokens = Lexer::new(src).tokenize().unwrap();
            assert!(Parser::new(tokens).parse_program().is_err(), "src={}", src);
        }
    }

    #[test]
    fn class_is_equivalent_to_struct() {
        let src = r#"
        class A { n: i32 }
        struct B { n: i32 }
        impl A {
            fn new(n: i32) -> A { return A { n: n }; }
            fn get(self) -> i32 { return self.n; }
        }
        impl B {
            fn new(n: i32) -> B { return B { n: n }; }
            fn get(self) -> i32 { return self.n; }
        }
        fn main() {
            let a: A = A::new(1);
            let b: B = B::new(2);
            print(a.get() + b.get());
        }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let names: Vec<_> = program
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Struct(def) => Some(def.name.clone()),
                _ => None,
            })
            .collect();
        assert!(names.contains(&"A".to_owned()));
        assert!(names.contains(&"B".to_owned()));
        let text = format!("{:?}", program);
        assert!(text.contains("__impl_A_get"));
        assert!(text.contains("__impl_B_get"));
    }

    #[test]
    fn parses_exceptions_and_rejects_bad_types() {
        let src = r#"
        class NotFound : Error { code: i32 }
        fn main() {
            try {
                throw NotFound { code: 404, message: "missing" };
            } catch e: NotFound {
                print(e.code);
            } catch (e: Error) {
                print(e.message);
            }
        }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let def = program.items.iter().find_map(|it| match it {
            Item::Struct(d) if d.name == "NotFound" => Some(d),
            _ => None,
        }).unwrap();
        assert!(def.is_error);
        assert_eq!(def.parent.as_deref(), Some("Error"));
        assert_eq!(def.fields.len(), 2); // message + code

        for bad in [
            "class Bad : Process { } fn main() {}",
            "fn main() { throw Process { pid: 1i64, name: \"x\" }; }",
        ] {
            let tokens = Lexer::new(bad).tokenize().unwrap();
            assert!(Parser::new(tokens).parse_program().is_err(), "src={}", bad);
        }
    }

    #[test]
    fn expands_macro_before_validation() {
        let src = r#"
            macro_rules! one { ($x:expr) => { $x } }
            fn main() { let x: i32 = one!(42); }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        assert!(!program.items.iter().any(|it| matches!(it, Item::Macro(_))));
        let main = program.items.iter().find_map(|it| match it {
            Item::Fn(f) if f.name == "main" => Some(f),
            _ => None,
        }).unwrap();
        let Stmt::Let(decl) = &main.body.stmts[0] else {
            panic!("expected let statement");
        };
        assert_eq!(decl.init.kind, ExprKind::IntLit(42));
    }

    #[test]
    fn reports_parse_error_with_position() {
        let tokens = Lexer::new("let = 1;").tokenize().unwrap();
        let err = Parser::new(tokens).parse_program().unwrap_err();
        assert_eq!(err.pos, Position::new(1, 5));
    }

    #[test]
    fn nested_vec_chain_methods_infer_element_types() {
        let src = r#"
            fn main() {
                let rows: Vec<Vec<string> > = [["a", "bb"], ["ccc", "d"]];
                print(rows.get(0).len());
                print(rows.get(0).get(1));
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let main = program.items.iter().find_map(|it| match it {
            Item::Fn(f) if f.name == "main" => Some(f),
            _ => None,
        }).unwrap();
        assert_eq!(main.body.stmts.len(), 3, "链式 Vec 方法不应再报接收者类型错误");
    }
}
