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
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    /// 32 位有符号整数。
    I32,
    /// 8 位无符号整数。
    U8,
    /// 16 位无符号整数（WinApi）。
    U16,
    /// 32 位无符号整数（WinApi）。
    U32,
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
    /// 函数指针类型 `fn(A, B) -> R`（仅 extern 形参与 repr(C) 字段位置）。
    Fn(Vec<Type>, Box<Type>),
    /// C 指针 `*const T` / `*mut T`（仅 extern 与 repr(C) 字段位置）。
    Ptr(Box<Type>, bool),
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::I32 => write!(f, "i32"),
            Type::U8 => write!(f, "u8"),
            Type::U16 => write!(f, "u16"),
            Type::U32 => write!(f, "u32"),
            Type::I64 => write!(f, "i64"),
            Type::F64 => write!(f, "f64"),
            Type::Bool => write!(f, "bool"),
            Type::Str => write!(f, "string"),
            Type::Named(n) => write!(f, "{}", n),
            Type::SelfType => write!(f, "self"),
            Type::Vec(inner) => write!(f, "Vec<{}>", inner),
            Type::Fn(params, ret) => {
                let ps = params.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", ");
                write!(f, "fn({}) -> {}", ps, ret)
            }
            Type::Ptr(inner, mutable) => {
                write!(f, "*{} {}", if *mutable { "mut" } else { "const" }, inner)
            }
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
    /// 宽字符串字面量 `L"..."`（编译期 UTF-16LE）。
    WideStrLit(String),
    /// 布尔字面量。
    BoolLit(bool),
    /// 空指针字面量 `null`（仅 extern 指针参数）。
    NullPtr,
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
    /// 显式类型转换 `x as T`（仅内建整型 ↔ 自创标量，不进重载机制）。
    Cast {
        /// 被转换表达式。
        expr: Box<Expr>,
        /// 目标类型。
        ty: Box<Type>,
        /// 源侧若是自创标量，携带 (bits, signed)。
        src_scalar: Option<(u32, bool)>,
        /// 目标侧若是自创标量，携带 (bits, signed)。
        dst_scalar: Option<(u32, bool)>,
        /// parser 为隐式转换插入的 Cast；显式 `as` 为 false。
        implicit: bool,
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
    /// 是否声明 `pub`（DLL 导出面要求 pub + #[export]）。
    pub is_pub: bool,
    /// 是否声明 `#[export]`（进入 DLL 导出表）。
    pub is_export: bool,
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
    /// 是否声明 `#[repr(C)]`（native 按 C ABI 排布）。
    pub repr_c: bool,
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
    /// 声明式隐式转换直接目标（类型名，收集后解析）。
    pub implicit_to: Vec<String>,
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
    /// 外部函数声明：仅 native exe 后端可调用。
    ExternFn(FnDecl),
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
    /// 函数指针类型别名（`type Name = fn(...) -> T;`），在 parse_type 中展开。
    type_aliases: std::collections::HashMap<String, Type>,
}

impl Parser {
    /// 从 token 流构造语法分析器。
    pub fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, idx: 0, type_aliases: std::collections::HashMap::new() }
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
        self.parse_program_with_macros_and_items(external_macros, &[])
    }

    /// 同 [`Self::parse_program_with_macros`]，但在校验/归一化前注入源码库导出的 AST 项。
    /// 这样消费者侧的 `lib::Type` 方法调用能在 parser 阶段看到库 impl 表。
    pub fn parse_program_with_macros_and_items(
        &mut self,
        external_macros: &[MacroDef],
        external_items: &[Item],
    ) -> Result<Program, ParseError> {
        macros::reset_traces();
        self.collect_fn_type_aliases()?;
        let mut parsed = Vec::new();
        while !self.check(&TokenKind::Eof) {
            parsed.extend(self.parse_items()?);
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
        all.extend(external_items.iter().cloned());
        all.extend(items);
        let mut program = Program { items: all };

        // 展开位于 AST 生成之后、继承/校验/归一化之前；展开后的错误附宏调用链。
        // 关键（ISSUE-4）：展开发生在消费者侧、调用点，产物类型由消费者上下文推断。
        macros::expand_program(&mut program, &defs)?;
        let validated = (|| -> Result<(), ParseError> {
            prepare_inheritance(&mut program.items)?;
            prepare_default_ctors(&mut program.items)?;
            validate_program(&program)?;
            validate_implicit_to(&program)?;
            validate_overrides(&program)?;
            normalize_calls(&mut program)?;
            validate_no_inheritance_cast(&program)?;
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

    /// 解析顶层属性（`#![...]` 之外的 `#[repr(C)]` / `#[export]`）；其它属性按语法错误拒绝。
    /// 返回 `(repr_c, export)`。
    fn parse_top_attrs(&mut self) -> Result<(bool, bool), ParseError> {
        let (mut repr_c, mut export) = (false, false);
        while self.check(&TokenKind::Hash) {
            let pos = self.peek_pos();
            self.expect(&TokenKind::Hash)?;
            self.expect(&TokenKind::LBracket)?;
            let (name, _) = self.expect_ident()?;
            match name.as_str() {
                "repr" => {
                    self.expect(&TokenKind::LParen)?;
                    let (r, _) = self.expect_ident()?;
                    if r != "C" {
                        return Err(ParseError { pos, message: format!("只支持 repr(C)，发现 repr({})", r) });
                    }
                    self.expect(&TokenKind::RParen)?;
                    repr_c = true;
                }
                "export" => {
                    export = true;
                }
                _ => return Err(ParseError { pos, message: format!("不支持的属性 '{}'", name) }),
            }
            self.expect(&TokenKind::RBracket)?;
        }
        Ok((repr_c, export))
    }

    /// 解析一个顶层单元。内联方法的 struct/class 会展开成 `StructDef` + `ImplBlock` 两项。
    fn parse_items(&mut self) -> Result<Vec<Item>, ParseError> {
        let pos = self.peek_pos();
        let (repr_c, export) = self.parse_top_attrs()?;
        let is_macro_rules = matches!(self.peek(), TokenKind::Ident(name) if name == "macro_rules")
            && matches!(
                self.tokens.get(self.idx + 1).map(|t| &t.kind),
                Some(TokenKind::Bang)
            );
        if is_macro_rules {
            return Ok(vec![Item::Macro(self.parse_macro_def()?)]);
        }
        if repr_c && !matches!(self.peek(), TokenKind::Struct | TokenKind::Class) {
            return Err(ParseError {
                pos,
                message: "repr(C) 只能用于 struct / class".to_owned(),
            });
        }
        if export && !matches!(self.peek(), TokenKind::KwPub | TokenKind::Fn) {
            return Err(ParseError {
                pos,
                message: "export 只能用于 pub fn".to_owned(),
            });
        }
        match self.peek() {
            // `use` 已废弃（模块系统第一版，零过渡）：直接报确定性错误并提示 import 形态。
            TokenKind::Use => Err(ParseError {
                pos: self.peek_pos(),
                message: "use 已废弃，请改用 import \"模块名\";（如 import \"std\";）".to_owned(),
            }),
            TokenKind::Import => Ok(vec![Item::Import(self.parse_import()?)]),
            TokenKind::Permission => Ok(vec![Item::Permission(self.parse_permission_def()?)]),
            TokenKind::KwType => {
                // 函数指针类型别名已在预扫描中登记，此处消费声明但不产出 IR 项。
                if let Some(TokenKind::Ident(name)) = self.tokens.get(self.idx + 1).map(|t| &t.kind) {
                    if self.type_aliases.contains_key(name) {
                        self.bump(); // type
                        self.bump(); // name
                        self.expect(&TokenKind::Assign)?;
                        self.parse_type()?;
                        self.eat(&TokenKind::Semicolon);
                        return Ok(vec![]);
                    }
                }
                Ok(vec![Item::TypeDecl(self.parse_type_decl()?)])
            }
            TokenKind::Struct | TokenKind::Class => {
                let (mut def, methods) = self.parse_struct_def_with_methods()?;
                def.repr_c = repr_c;
                let mut out = vec![Item::Struct(def.clone())];
                if !methods.is_empty() {
                    out.push(Item::Impl(ImplBlock {
                        type_name: def.name,
                        methods,
                        pos: def.pos,
                    }));
                }
                Ok(out)
            }
            TokenKind::Impl => Ok(vec![Item::Impl(self.parse_impl_block()?)]),
            TokenKind::Let | TokenKind::KwConst => {
                let decl = self.parse_var_decl()?;
                self.expect(&TokenKind::Semicolon)?;
                Ok(vec![Item::Var(decl)])
            }
            TokenKind::KwPub | TokenKind::Fn => {
                let is_pub = self.eat(&TokenKind::KwPub);
                if !self.check(&TokenKind::Fn) {
                    return Err(ParseError {
                        pos,
                        message: "pub 只能用于 fn".to_owned(),
                    });
                }
                let mut f = self.parse_fn_decl()?;
                f.is_pub = is_pub;
                if export && !is_pub {
                    return Err(ParseError {
                        pos,
                        message: "#[export] 必须搭配 pub fn".to_owned(),
                    });
                }
                f.is_export = export;
                Ok(vec![Item::Fn(f)])
            }
            TokenKind::KwExtern => Ok(vec![Item::ExternFn(self.parse_extern_fn_decl()?)]),
            other => Err(ParseError {
                pos,
                message: format!(
                    "顶层只支持 import / permission / type / struct / class / impl / let / const / fn / extern fn，发现 {}",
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
    /// 预扫描顶层 `type Name = fn(...) -> T;` 别名，登记到 `type_aliases`。
    /// 仅支持函数指针类型别名（ISSUE-34 一等函数值）；`type Name = scalar(...)` 仍走 TypeDecl。
    fn collect_fn_type_aliases(&mut self) -> Result<(), ParseError> {
        let mut scan = 0usize;
        while scan < self.tokens.len() {
            if self.tokens[scan].kind != TokenKind::KwType {
                scan += 1;
                continue;
            }
            // 形态：type <ident> = fn ...
            let name = match (self.tokens.get(scan + 1).map(|t| &t.kind), self.tokens.get(scan + 2).map(|t| &t.kind)) {
                (Some(TokenKind::Ident(n)), Some(TokenKind::Assign)) => n.clone(),
                _ => { scan += 1; continue; }
            };
            let is_fn = self.tokens.get(scan + 3).map(|t| &t.kind) == Some(&TokenKind::Fn);
            if !is_fn {
                scan += 1;
                continue;
            }
            let mut sub = Parser::new(self.tokens[scan + 3..].to_vec());
            let ty = sub.parse_type()?;
            if !matches!(ty, Type::Fn(_, _)) {
                return Err(ParseError {
                    pos: self.tokens[scan + 3].pos,
                    message: format!("类型别名 '{}' 右侧须为 fn(...) -> T", name),
                });
            }
            sub.eat(&TokenKind::Semicolon);
            if self.type_aliases.insert(name.clone(), ty).is_some() {
                return Err(ParseError {
                    pos: self.tokens[scan + 1].pos,
                    message: format!("类型别名 '{}' 重复定义", name),
                });
            }
            scan += 3 + sub.idx;
        }
        Ok(())
    }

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
        let mut implicit_to = Vec::new();
        if self.eat(&TokenKind::Comma) {
            match self.bump() {
                TokenKind::Ident(s) if s == "implicit_to" => {}
                other => {
                    return Err(ParseError {
                        pos: self.peek_pos(),
                        message: format!("scalar 第三个参数须为 implicit_to，发现 {}", other),
                    })
                }
            }
            self.expect(&TokenKind::Colon)?;
            self.expect(&TokenKind::LBracket)?;
            if !self.check(&TokenKind::RBracket) {
                loop {
                    match self.bump() {
                        TokenKind::Ident(target) => implicit_to.push(target),
                        other => {
                            return Err(ParseError {
                                pos: self.peek_pos(),
                                message: format!("implicit_to 目标须为自创标量类型名，发现 {}", other),
                            })
                        }
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
            }
            self.expect(&TokenKind::RBracket)?;
        }
        self.expect(&TokenKind::RParen)?;
        self.eat(&TokenKind::Semicolon);
        Ok(TypeDecl { name, bits, signed, implicit_to, pos })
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

    /// 解析 struct / class 定义，并把声明体内的内联 `fn` 一并取出。
    /// 字段必须写在方法之前；返回的两项在 `parse_items` 中归一化为 `StructDef` + `ImplBlock`。
    fn parse_struct_def_with_methods(&mut self) -> Result<(StructDef, Vec<FnDecl>), ParseError> {
        let pos = self.peek_pos();
        self.bump(); // struct / class
        let (name, _) = self.expect_ident()?;
        // `class Child : Parent { ... }`：只支持单继承，Parent 在继承展开阶段统一校验。
        let parent = if self.eat(&TokenKind::Colon) {
            let parent_name = self.expect_ident()?.0;
            if self.check(&TokenKind::Comma) {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!("class '{}' 只支持单继承，不能写多个父类", name),
                });
            }
            Some(parent_name)
        } else {
            None
        };
        self.expect(&TokenKind::LBrace)?;
        let mut fields: Vec<StructField> = Vec::new();
        let mut methods: Vec<FnDecl> = Vec::new();
        let mut seen_method = false;
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            if self.check(&TokenKind::Fn) {
                seen_method = true;
                methods.push(self.parse_fn_decl()?);
                continue;
            }
            if seen_method {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!("struct '{}' 的字段必须写在方法之前", name),
                });
            }
            let fpos = self.peek_pos();
            let (fname, _) = self.expect_ident()?;
            self.expect(&TokenKind::Colon)?;
            let ty = self.parse_type()?;
            fields.push(StructField {
                name: fname.clone(),
                ty,
                pos: fpos,
            });
            if !self.eat(&TokenKind::Comma)
                && !self.check(&TokenKind::RBrace)
                && !self.check(&TokenKind::Fn)
            {
                return Err(ParseError {
                    pos: self.peek_pos(),
                    message: format!(
                        "字段 '{}' 后需要 ','、下一个字段或方法声明，发现 {}",
                        fname,
                        self.peek()
                    ),
                });
            }
        }
        self.expect(&TokenKind::RBrace)?;
        // 结构体定义是语句，允许可选分号。
        self.eat(&TokenKind::Semicolon);
        Ok((
            StructDef { name, fields, pos, opaque: false, parent, is_error: false, repr_c: false },
            methods,
        ))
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
            TokenKind::Star => {
                self.bump();
                let mutable = if self.eat(&TokenKind::KwMut) {
                    true
                } else {
                    self.expect(&TokenKind::KwConst)?;
                    false
                };
                let inner = self.parse_type()?;
                return Ok(Type::Ptr(Box::new(inner), mutable));
            }
            TokenKind::KwU16 => Type::U16,
            TokenKind::KwU32 => Type::U32,
            TokenKind::Fn => {
                self.bump();
                self.expect(&TokenKind::LParen)?;
                let mut params = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    loop {
                        params.push(self.parse_type()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                }
                self.expect(&TokenKind::RParen)?;
                self.expect(&TokenKind::Arrow)?;
                let ret = Box::new(self.parse_type()?);
                return Ok(Type::Fn(params, ret));
            }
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
            TokenKind::Ident(name) => {
                self.bump();
                let mut path = name;
                while self.eat(&TokenKind::ColonColon) {
                    let (seg, _) = self.expect_ident()?;
                    path.push_str("::");
                    path.push_str(&seg);
                }
                if let Some(alias) = self.type_aliases.get(&path) {
                    return Ok(alias.clone());
                }
                return Ok(Type::Named(path));
            }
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
            is_pub: false,
            is_export: false,
        })
    }

    fn parse_extern_fn_decl(&mut self) -> Result<FnDecl, ParseError> {
        let pos = self.peek_pos();
        self.bump(); // extern
        self.expect(&TokenKind::Fn)?;
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LParen)?;
        let mut params = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                let ppos = self.peek_pos();
                let (pname, _) = self.expect_ident()?;
                if pname == "self" {
                    return Err(ParseError {
                        pos: ppos,
                        message: "extern fn 不接受 self 参数".to_owned(),
                    });
                }
                self.expect(&TokenKind::Colon)?;
                params.push(Param {
                    name: pname,
                    ty: self.parse_type()?,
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
        self.expect(&TokenKind::Semicolon)?;
        Ok(FnDecl {
            name,
            params,
            ret,
            body: Block { stmts: Vec::new() },
            pos,
            caller_forwarding: false,
            is_pub: false,
            is_export: false,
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
        // 后缀：转换 x as T / 索引 p[i] / 字段访问 p.name / 方法调用 p.method(args) / 链式 a.b.c()
        loop {
            if self.eat(&TokenKind::KwAs) {
                let ty = self.parse_type()?;
                let epos = expr.pos;
                expr = Expr {
                    kind: ExprKind::Cast {
                        expr: Box::new(expr),
                        ty: Box::new(ty),
                        src_scalar: None,
                        dst_scalar: None,
                        implicit: false,
                    },
                    pos: epos,
                };
                continue;
            }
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
                if name == "L" && matches!(self.tokens.get(self.idx + 1).map(|t| &t.kind), Some(TokenKind::Str(_))) {
                    self.bump(); // L
                    if let TokenKind::Str(s) = self.tokens[self.idx].kind.clone() {
                        self.bump();
                        return Ok(Expr { kind: ExprKind::WideStrLit(s), pos });
                    }
                }
                if name == "null" {
                    self.bump();
                    return Ok(Expr { kind: ExprKind::NullPtr, pos });
                }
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
                while self.eat(&TokenKind::ColonColon) {
                    let (seg, _) = self.expect_ident()?;
                    path.push_str("::");
                    path.push_str(&seg);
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
                } else if self.check(&TokenKind::LBrace)
                    && matches!(self.tokens.get(self.idx + 1).map(|t| &t.kind), Some(TokenKind::Ident(_)))
                    && matches!(self.tokens.get(self.idx + 2).map(|t| &t.kind), Some(TokenKind::Colon))
                {
                    // 结构体字面量：Name { field: expr, ... }。
                    // 仅在 `{` 后紧跟 `Ident :` 时判定，避免把 `while x < n { ... }` /
                    // `if flag { ... }` 条件末尾标识符 + 语句块误判为结构体字面量。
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
        Type::I32 | Type::U8 | Type::U16 | Type::U32 | Type::I64 | Type::Bool | Type::Str => Ok(()),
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
        Type::Fn(params, ret) => {
            for p in params {
                check_vec_elem(p, defs, customs, pos)?;
            }
            check_vec_elem(ret, defs, customs, pos)
        }
        Type::Ptr(_, _) => Err(ParseError {
            pos,
            message: "Vec 元素类型指针暂不支持（指针仅用于 extern 与 repr(C) 字段）".to_owned(),
        }),
    }
}

/// 归一化后的 default 构造函数信息。
#[derive(Debug, Clone)]
struct DefaultCtorInfo {
    /// 内部修饰名，直接作为 IR 函数名（如 `__impl_Config_default$1`）。
    mangled: String,
    /// 参数类型序列（不含 `default(X, ...)` 的类型名首参）。
    param_types: Vec<Type>,
    /// 面向诊断的可读签名（如 `default(i32, string)`）。
    signature: String,
}

/// 从归一化后的程序收集每个类型的 default 构造函数。
fn collect_default_ctors(program: &Program) -> HashMap<String, Vec<DefaultCtorInfo>> {
    let mut out: HashMap<String, Vec<DefaultCtorInfo>> = HashMap::new();
    for item in &program.items {
        if let Item::Impl(block) = item {
            for m in &block.methods {
                let Some(suffix) = m.name.strip_prefix("default$") else { continue };
                if suffix.parse::<usize>().is_err() {
                    continue;
                }
                let param_types: Vec<Type> = m.params.iter().map(|p| p.ty.clone()).collect();
                let signature = format!(
                    "default({})",
                    param_types
                        .iter()
                        .map(|t| t.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                out.entry(block.type_name.clone()).or_default().push(DefaultCtorInfo {
                    mangled: mangle_method(&block.type_name, &m.name),
                    param_types,
                    signature,
                });
            }
        }
    }
    out
}

/// 校验并脱糖 `fn default(...)` 构造函数。
/// 必须在 `prepare_inheritance` 之后运行：异常类的 `message` 字段此时才已平铺进字段表。
fn prepare_default_ctors(items: &mut [Item]) -> Result<(), ParseError> {
    let fields_by_type: HashMap<String, Vec<String>> = items
        .iter()
        .filter_map(|it| match it {
            Item::Struct(def) => Some((
                def.name.clone(),
                def.fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
            )),
            _ => None,
        })
        .collect();

    /// 识别函数体顶层的 `self.field = expr;`，取出字段名与右值。
    fn field_assignment(stmt: &Stmt) -> Option<(&str, Expr)> {
        if let Stmt::Expr(expr) = stmt {
            if let ExprKind::Binary { op: BinOp::Assign, lhs, rhs } = &expr.kind {
                if let ExprKind::FieldAccess { object, field } = &lhs.kind {
                    if let ExprKind::Var(name) = &object.kind {
                        if name == "self" {
                            return Some((field.as_str(), (**rhs).clone()));
                        }
                    }
                }
            }
        }
        None
    }

    fn stmt_pos(stmt: &Stmt) -> Position {
        match stmt {
            Stmt::Let(d) => d.pos,
            Stmt::Return { pos, .. }
            | Stmt::If { pos, .. }
            | Stmt::While { pos, .. }
            | Stmt::Throw { pos, .. }
            | Stmt::Try { pos, .. } => *pos,
            Stmt::Expr(e) => e.pos,
        }
    }

    /// 构造体中禁止读取 self / 构造自身类型 / 调用自身 default。
    fn check_expr(expr: &Expr, type_name: &str) -> Result<(), ParseError> {
        match &expr.kind {
            ExprKind::Var(n) if n == "self" => {
                return Err(ParseError {
                    pos: expr.pos,
                    message: "default 构造函数中不能读取 self（只能写顶层 self.field = expr;）".to_owned(),
                });
            }
            ExprKind::StructLiteral { name, fields } => {
                if name == type_name {
                    return Err(ParseError {
                        pos: expr.pos,
                        message: format!("default 构造函数 '{}' 中不能构造自身类型", type_name),
                    });
                }
                for (_, e) in fields {
                    check_expr(e, type_name)?;
                }
            }
            ExprKind::Call { name, args } => {
                if name == "default" {
                    if let Some(Expr { kind: ExprKind::Var(t), .. }) = args.first() {
                        if t == type_name {
                            return Err(ParseError {
                                pos: expr.pos,
                                message: format!(
                                    "default 构造函数 '{}' 中不能调用自身 default 构造函数",
                                    type_name
                                ),
                            });
                        }
                    }
                }
                for a in args {
                    check_expr(a, type_name)?;
                }
            }
            ExprKind::MethodCall { object, args, .. } => {
                check_expr(object, type_name)?;
                for a in args {
                    check_expr(a, type_name)?;
                }
            }
            ExprKind::FieldAccess { object, .. } => check_expr(object, type_name)?,
            ExprKind::VecLiteral { items } => {
                for e in items {
                    check_expr(e, type_name)?;
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                check_expr(lhs, type_name)?;
                check_expr(rhs, type_name)?;
            }
            ExprKind::Unary { operand, .. } => check_expr(operand, type_name)?,
            _ => {}
        }
        Ok(())
    }

    fn check_nested_block(block: &Block, type_name: &str) -> Result<(), ParseError> {
        for stmt in &block.stmts {
            if field_assignment(stmt).is_some() {
                return Err(ParseError {
                    pos: stmt_pos(stmt),
                    message: "default 构造函数中的字段赋值必须写在函数体顶层".to_owned(),
                });
            }
            check_stmt(stmt, type_name)?;
        }
        Ok(())
    }

    fn check_stmt(stmt: &Stmt, type_name: &str) -> Result<(), ParseError> {
        match stmt {
            Stmt::Let(d) => check_expr(&d.init, type_name),
            Stmt::Return { value: Some(e), .. } => check_expr(e, type_name),
            Stmt::Return { value: None, .. } => Ok(()),
            Stmt::If { cond, then, otherwise, .. } => {
                check_expr(cond, type_name)?;
                check_nested_block(then, type_name)?;
                if let Some(other) = otherwise {
                    check_nested_block(other, type_name)?;
                }
                Ok(())
            }
            Stmt::While { cond, body, .. } => {
                check_expr(cond, type_name)?;
                check_nested_block(body, type_name)
            }
            Stmt::Throw { value, .. } => check_expr(value, type_name),
            Stmt::Try { body, catches, .. } => {
                check_nested_block(body, type_name)?;
                for c in catches {
                    check_nested_block(&c.body, type_name)?;
                }
                Ok(())
            }
            Stmt::Expr(e) => check_expr(e, type_name),
        }
    }

    for item in items.iter_mut() {
        let Item::Impl(block) = item else { continue };
        let defaults: Vec<usize> = block
            .methods
            .iter()
            .enumerate()
            .filter_map(|(i, m)| (m.name == "default").then_some(i))
            .collect();
        if defaults.is_empty() {
            continue;
        }

        // 重载签名必须按参数类型区分；重复签名直接拒绝。
        let mut signatures: HashMap<Vec<Type>, Position> = HashMap::new();
        for &i in &defaults {
            let m = &block.methods[i];
            let types: Vec<Type> = m.params.iter().map(|p| p.ty.clone()).collect();
            if signatures.insert(types, m.pos).is_some() {
                return Err(ParseError {
                    pos: m.pos,
                    message: format!(
                        "struct '{}' 的 default 构造函数参数签名重复",
                        block.type_name
                    ),
                });
            }
        }

        for (ord, &i) in defaults.iter().enumerate() {
            let m = &mut block.methods[i];
            if m.params.iter().any(|p| p.ty == Type::SelfType || p.name == "self") {
                return Err(ParseError {
                    pos: m.pos,
                    message: "default 构造函数不能有 self 参数".to_owned(),
                });
            }
            if m.ret.is_some() {
                return Err(ParseError {
                    pos: m.pos,
                    message: "default 构造函数不能有返回类型".to_owned(),
                });
            }
            if m.body.stmts.iter().any(|s| matches!(s, Stmt::Return { value: Some(_), .. })) {
                return Err(ParseError {
                    pos: m.pos,
                    message: "default 构造函数不能返回值".to_owned(),
                });
            }
            let expected = fields_by_type.get(&block.type_name).ok_or_else(|| ParseError {
                pos: m.pos,
                message: format!("struct '{}' 未定义，无法校验 default 构造函数", block.type_name),
            })?;

            let mut assigned: HashMap<String, Expr> = HashMap::new();
            let mut kept: Vec<Stmt> = Vec::new();
            for stmt in m.body.stmts.drain(..) {
                if let Some((field, value)) = field_assignment(&stmt) {
                    check_expr(&value, &block.type_name)?;
                    if assigned.insert(field.to_owned(), value).is_some() {
                        return Err(ParseError {
                            pos: stmt_pos(&stmt),
                            message: format!("default 构造函数中字段 '{}' 被重复赋值", field),
                        });
                    }
                    continue;
                }
                check_stmt(&stmt, &block.type_name)?;
                kept.push(stmt);
            }

            let missing: Vec<String> = expected
                .iter()
                .filter(|f| !assigned.contains_key(*f))
                .cloned()
                .collect();
            if !missing.is_empty() {
                return Err(ParseError {
                    pos: m.pos,
                    message: format!(
                        "default 构造函数必须给所有字段赋值，缺少：{}",
                        missing.join(", ")
                    ),
                });
            }
            let extra: Vec<String> = assigned
                .keys()
                .filter(|k| !expected.contains(k))
                .cloned()
                .collect();
            if !extra.is_empty() {
                return Err(ParseError {
                    pos: m.pos,
                    message: format!(
                        "struct '{}' 无字段 '{}'（default 构造函数）",
                        block.type_name,
                        extra.join(", ")
                    ),
                });
            }

            let fields: Vec<(String, Expr)> = expected
                .iter()
                .map(|f| (f.clone(), assigned.remove(f).unwrap()))
                .collect();
            kept.push(Stmt::Return {
                value: Some(Expr {
                    kind: ExprKind::StructLiteral { name: block.type_name.clone(), fields },
                    pos: m.pos,
                }),
                pos: m.pos,
            });
            m.body = Block { stmts: kept };
            m.name = format!("default${}", ord + 1);
            m.ret = Some(Type::Named(block.type_name.clone()));
        }
    }
    Ok(())
}

/// 处理单继承：沿父链平铺字段、传递 `is_error`。`: Error` 是同一机制的特例。
/// 保持 struct 声明顺序与 id 不变；父类合法性、继承环、跨层字段遮蔽在此统一拒绝。
fn prepare_inheritance(items: &mut [Item]) -> Result<(), ParseError> {
    #[derive(Clone)]
    struct RawDef {
        name: String,
        parent: Option<String>,
        fields: Vec<StructField>,
        pos: Position,
        opaque: bool,
        is_error: bool,
    }

    let mut raw: HashMap<String, RawDef> = HashMap::new();
    let mut custom_names: HashSet<String> = HashSet::new();
    for item in items.iter() {
        match item {
            Item::Struct(def) => {
                if raw.insert(
                    def.name.clone(),
                    RawDef {
                        name: def.name.clone(),
                        parent: def.parent.clone(),
                        fields: def.fields.clone(),
                        pos: def.pos,
                        opaque: def.opaque,
                        is_error: def.is_error,
                    },
                ).is_some() {
                    return Err(ParseError {
                        pos: def.pos,
                        message: format!("struct '{}' 重复定义", def.name),
                    });
                }
            }
            Item::TypeDecl(decl) => {
                custom_names.insert(decl.name.clone());
            }
            _ => {}
        }
    }
    if !raw.contains_key("Error") {
        return Err(ParseError {
            pos: Position::default(),
            message: "预置异常基类 Error 缺失".to_owned(),
        });
    }

    // 父类合法性：必须已定义的非不透明 struct；自创标量 / Handle / Process 不可作父类。
    for def in raw.values() {
        let Some(parent) = &def.parent else { continue };
        if parent == &def.name {
            return Err(ParseError {
                pos: def.pos,
                message: format!("class '{}' 不能继承自身", def.name),
            });
        }
        if custom_names.contains(parent) {
            return Err(ParseError {
                pos: def.pos,
                message: format!("class '{}' 的父类 '{}' 是自创标量，不能继承", def.name, parent),
            });
        }
        let p = raw.get(parent).ok_or_else(|| ParseError {
            pos: def.pos,
            message: format!("class '{}' 的父类 '{}' 未定义", def.name, parent),
        })?;
        if p.opaque || matches!(parent.as_str(), "Handle" | "Process") {
            return Err(ParseError {
                pos: def.pos,
                message: format!("class '{}' 不能继承不可继承类型 '{}'", def.name, parent),
            });
        }
    }

    type Flat = (Vec<StructField>, bool);
    let mut flat: HashMap<String, Flat> = HashMap::new();
    let mut state: HashMap<String, u8> = HashMap::new();
    let mut stack: Vec<String> = Vec::new();

    fn expand(
        name: &str,
        raw: &HashMap<String, RawDef>,
        flat: &mut HashMap<String, Flat>,
        state: &mut HashMap<String, u8>,
        stack: &mut Vec<String>,
    ) -> Result<Flat, ParseError> {
        if let Some(v) = flat.get(name) {
            return Ok(v.clone());
        }
        if state.get(name).copied().unwrap_or(0) == 1 {
            let start = stack.iter().position(|n| n == name).unwrap_or(0);
            let mut cycle = stack[start..].to_vec();
            cycle.push(name.to_owned());
            return Err(ParseError {
                pos: raw.get(name).map(|d| d.pos).unwrap_or_default(),
                message: format!("继承环不被允许: {}", cycle.join(" -> ")),
            });
        }
        let def = raw.get(name).ok_or_else(|| ParseError {
            pos: Position::default(),
            message: format!("父类 '{}' 未定义", name),
        })?;
        state.insert(name.to_owned(), 1);
        stack.push(name.to_owned());

        let (mut fields, mut is_error) = match &def.parent {
            Some(parent) => expand(parent, raw, flat, state, stack)?,
            None => (Vec::new(), false),
        };
        is_error = is_error || def.is_error;
        for f in &def.fields {
            if let Some(existing) = fields.iter().find(|x| x.name == f.name) {
                return Err(ParseError {
                    pos: f.pos,
                    message: format!(
                        "class '{}' 的字段 '{}' 与祖先同名字段冲突（字段遮蔽不被允许，祖先字段在 {}）",
                        def.name, f.name, existing.pos
                    ),
                });
            }
            fields.push(f.clone());
        }

        stack.pop();
        state.insert(name.to_owned(), 2);
        let result = (fields, is_error);
        flat.insert(name.to_owned(), result.clone());
        Ok(result)
    }

    for name in raw.keys() {
        expand(name, &raw, &mut flat, &mut state, &mut stack)?;
    }
    for item in items.iter_mut() {
        if let Item::Struct(def) = item {
            let (fields, is_error) = flat.get(&def.name).expect("继承展开应覆盖所有 struct");
            def.fields = fields.clone();
            def.is_error = *is_error;
        }
    }
    Ok(())
}

/// 对程序做 struct 相关的静态校验：
/// - struct 名重复
/// - 字段重复
/// - 未知类型（含未定义的 struct）
/// - 递归定义（含间接递归）
fn validate_implicit_to(program: &Program) -> Result<(), ParseError> {
    let mut infos: HashMap<String, (u32, bool, Vec<String>, Position)> = HashMap::new();
    for item in &program.items {
        if let Item::TypeDecl(decl) = item {
            infos.insert(
                decl.name.clone(),
                (decl.bits, decl.signed, decl.implicit_to.clone(), decl.pos),
            );
        }
    }
    for (name, (bits, signed, targets, pos)) in &infos {
        let mut seen = HashSet::new();
        for target in targets {
            if target == name {
                return Err(ParseError {
                    pos: *pos,
                    message: format!("自创标量 '{}' 的 implicit_to 含自转换", name),
                });
            }
            if !seen.insert(target.clone()) {
                return Err(ParseError {
                    pos: *pos,
                    message: format!("自创标量 '{}' 的 implicit_to 目标 '{}' 重复", name, target),
                });
            }
            let Some((target_bits, target_signed, _, _)) = infos.get(target) else {
                return Err(ParseError {
                    pos: *pos,
                    message: format!("自创标量 '{}' 的 implicit_to 目标 '{}' 未声明", name, target),
                });
            };
            if *target_signed != *signed {
                return Err(ParseError {
                    pos: *pos,
                    message: format!(
                        "自创标量 '{}' 的 implicit_to 目标 '{}' 跨越 signed/unsigned 边界",
                        name, target
                    ),
                });
            }
            if *target_bits <= *bits {
                return Err(ParseError {
                    pos: *pos,
                    message: format!(
                        "自创标量 '{}' 的 implicit_to 目标 '{}' 不是更宽类型（{} -> {}）",
                        name, target, bits, target_bits
                    ),
                });
            }
        }
        let mut stack: Vec<(String, Vec<String>)> = vec![(name.clone(), vec![name.clone()])];
        while let Some((current, path)) = stack.pop() {
            let Some((_, _, nexts, _)) = infos.get(&current) else { continue };
            for next in nexts {
                if path.contains(next) {
                    let mut cycle = path.clone();
                    cycle.push(next.clone());
                    return Err(ParseError {
                        pos: *pos,
                        message: format!("implicit_to 声明存在环：{}", cycle.join(" -> ")),
                    });
                }
                let mut extended = path.clone();
                extended.push(next.clone());
                stack.push((next.clone(), extended));
            }
        }
    }
    Ok(())
}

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

/// 方法索引：声明方法表 + 父链，支持沿祖先链静态查找。
struct MethodTable {
    methods: HashMap<(String, String), MethodInfo>,
    parents: HashMap<String, String>,
}

impl MethodTable {
    /// 从类型自身开始沿父链查找同名方法。
    fn lookup(&self, type_name: &str, method: &str) -> Option<&MethodInfo> {
        let mut cur = Some(type_name);
        while let Some(t) = cur {
            if let Some(info) = self.methods.get(&(t.to_owned(), method.to_owned())) {
                return Some(info);
            }
            cur = self.parents.get(t).map(|s| s.as_str());
        }
        None
    }

    /// 从父类型开始查找，返回声明类型与方法信息（用于覆盖校验）。
    fn lookup_from_parent(&self, type_name: &str, method: &str) -> Option<(String, &MethodInfo)> {
        let mut cur = self.parents.get(type_name).map(|s| s.as_str());
        while let Some(t) = cur {
            if let Some(info) = self.methods.get(&(t.to_owned(), method.to_owned())) {
                return Some((t.to_owned(), info));
            }
            cur = self.parents.get(t).map(|s| s.as_str());
        }
        None
    }

    fn iter(&self) -> impl Iterator<Item = &MethodInfo> {
        self.methods.values()
    }

    fn has_parent(&self, type_name: &str) -> bool {
        self.parents.contains_key(type_name)
    }
}

/// 调用归一化所需的只读上下文，避免 norm_expr / norm_block 参数过长。
struct NormCtx<'a> {
    methods: &'a MethodTable,
    fields: &'a HashMap<String, HashMap<String, Type>>,
    structs: &'a std::collections::HashSet<String>,
    fmt_methods: &'a std::collections::HashSet<String>,
    custom_scalar_names: &'a std::collections::HashSet<String>,
    custom_scalar_info: &'a HashMap<String, (u32, bool)>,
    implicit_to: &'a HashMap<String, Vec<String>>,
    defaults: &'a HashMap<String, Vec<DefaultCtorInfo>>,
}

/// 方法信息（用于调用归一化、覆盖校验与语义校验）。
#[derive(Debug, Clone)]
struct MethodInfo {
    has_self: bool,
    /// 声明参数类型（self 记为 `SelfType`），用于覆盖签名一致性检查。
    param_types: Vec<Type>,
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
        for item in parser.parse_items()? {
            if let Item::Macro(def) = item {
                out.push(def);
            }
        }
    }
    Ok(out)
}

/// 生成方法的唯一内部名（避免与用户函数冲突）。
pub fn mangle_method(type_name: &str, method: &str) -> String {
    format!("__impl_{}_{}", type_name, method)
}

/// 收集所有 impl 方法与父链，键为 (struct 名, 方法名)。
fn collect_methods(program: &Program) -> MethodTable {
    let mut methods = HashMap::new();
    let mut parents = HashMap::new();
    for item in &program.items {
        match item {
            Item::Struct(def) => {
                if let Some(parent) = &def.parent {
                    parents.insert(def.name.clone(), parent.clone());
                }
            }
            Item::Impl(block) => {
                for m in &block.methods {
                    methods.insert(
                        (block.type_name.clone(), m.name.clone()),
                        MethodInfo {
                            has_self: m.params.first().map(|p| p.ty == Type::SelfType).unwrap_or(false),
                            param_types: m.params.iter().map(|p| p.ty.clone()).collect(),
                            ret: m.ret.clone(),
                            mangled: mangle_method(&block.type_name, &m.name),
                            pos: m.pos,
                        },
                    );
                }
            }
            _ => {}
        }
    }
    MethodTable { methods, parents }
}

/// 覆盖签名校验：子类同名方法必须与祖先签名完全一致，并明确指出父类原签名与差异。
fn validate_overrides(program: &Program) -> Result<(), ParseError> {
    let methods = collect_methods(program);

    fn signature(name: &str, params: &[Type], ret: &Option<Type>) -> String {
        let ps = params.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", ");
        match ret {
            Some(r) => format!("fn {}({}) -> {}", name, ps, r),
            None => format!("fn {}({})", name, ps),
        }
    }

    for item in &program.items {
        let Item::Impl(block) = item else { continue };
        for m in &block.methods {
            // default 构造函数不参与方法覆盖（也不被继承）。
            if m.name.starts_with("default$") {
                continue;
            }
            let Some((parent_name, parent)) = methods.lookup_from_parent(&block.type_name, &m.name)
            else {
                continue;
            };
            let child_params: Vec<Type> = m.params.iter().map(|p| p.ty.clone()).collect();
            if child_params == parent.param_types && m.ret == parent.ret {
                continue;
            }
            let mut diffs = Vec::new();
            if child_params.len() != parent.param_types.len() {
                diffs.push(format!(
                    "参数个数：父类 {} 个、子类 {} 个",
                    parent.param_types.len(),
                    child_params.len()
                ));
            } else {
                for (i, (p, c)) in parent.param_types.iter().zip(child_params.iter()).enumerate() {
                    if p != c {
                        diffs.push(format!("第 {} 个参数：父类 {}、子类 {}", i + 1, p, c));
                    }
                }
            }
            if parent.ret != m.ret {
                diffs.push(format!(
                    "返回类型：父类 {}、子类 {}",
                    parent.ret.as_ref().map(|t| t.to_string()).unwrap_or_else(|| "无".to_owned()),
                    m.ret.as_ref().map(|t| t.to_string()).unwrap_or_else(|| "无".to_owned()),
                ));
            }
            return Err(ParseError {
                pos: m.pos,
                message: format!(
                    "方法 '{}' 覆盖 '{}' 的签名不一致：父类原签名 {}；子类签名 {}；差异：{}",
                    m.name,
                    parent_name,
                    signature(&m.name, &parent.param_types, &parent.ret),
                    signature(&m.name, &child_params, &m.ret),
                    diffs.join("；")
                ),
            });
        }
    }
    Ok(())
}

/// 继承类型间禁止隐式向上/向下转型（无运行时类型标签，静默截断会破坏 Copy 语义）。
fn validate_no_inheritance_cast(program: &Program) -> Result<(), ParseError> {
    let methods = collect_methods(program);
    let fields = collect_struct_fields(program);
    let mut fn_sigs: HashMap<String, Vec<Type>> = HashMap::new();
    for item in &program.items {
        if let Item::Fn(f) = item {
            fn_sigs.insert(
                f.name.clone(),
                f.params.iter().map(|p| p.ty.clone()).collect(),
            );
        }
    }

    fn is_ancestor(a: &str, b: &str, parents: &HashMap<String, String>) -> bool {
        let mut cur = parents.get(b).map(|s| s.as_str());
        while let Some(p) = cur {
            if p == a {
                return true;
            }
            cur = parents.get(p).map(|s| s.as_str());
        }
        false
    }

    fn check_assign(
        expected: &Type,
        expr: &Expr,
        env: &HashMap<String, Type>,
        methods: &MethodTable,
        fields: &HashMap<String, HashMap<String, Type>>,
        parents: &HashMap<String, String>,
    ) -> Result<(), ParseError> {
        let Type::Named(target) = expected else { return Ok(()) };
        let Some(Type::Named(source)) = infer_type(expr, env, methods, fields) else {
            return Ok(());
        };
        if source != *target
            && (is_ancestor(target, &source, parents) || is_ancestor(&source, target, parents))
        {
            return Err(ParseError {
                pos: expr.pos,
                message: format!(
                    "继承类型间无隐式转换：需要 {}，发现 {}（请显式构造目标类型或用继承方法）",
                    target, source
                ),
            });
        }
        Ok(())
    }

    fn check_expr(
        expr: &Expr,
        env: &HashMap<String, Type>,
        methods: &MethodTable,
        fields: &HashMap<String, HashMap<String, Type>>,
        parents: &HashMap<String, String>,
        fn_sigs: &HashMap<String, Vec<Type>>,
    ) -> Result<(), ParseError> {
        // 方法调用归一化后的内部名允许祖先实参；用户函数实参必须精确匹配。
        if let ExprKind::Call { name, args } = &expr.kind {
            if !name.starts_with("__impl_") {
                if let Some(params) = fn_sigs.get(name) {
                    for (expected, arg) in params.iter().zip(args.iter()) {
                        check_assign(expected, arg, env, methods, fields, parents)?;
                    }
                }
            }
        }
        match &expr.kind {
            ExprKind::Call { args, .. } => {
                for a in args {
                    check_expr(a, env, methods, fields, parents, fn_sigs)?;
                }
            }
            ExprKind::MethodCall { object, args, .. } => {
                check_expr(object, env, methods, fields, parents, fn_sigs)?;
                for a in args {
                    check_expr(a, env, methods, fields, parents, fn_sigs)?;
                }
            }
            ExprKind::StructLiteral { fields: inits, .. } => {
                for (_, e) in inits {
                    check_expr(e, env, methods, fields, parents, fn_sigs)?;
                }
            }
            ExprKind::FieldAccess { object, .. } | ExprKind::Unary { operand: object, .. } => {
                check_expr(object, env, methods, fields, parents, fn_sigs)?;
            }
            ExprKind::Cast { expr: inner, .. } => {
                check_expr(inner, env, methods, fields, parents, fn_sigs)?;
            }
            ExprKind::VecLiteral { items } => {
                for e in items {
                    check_expr(e, env, methods, fields, parents, fn_sigs)?;
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                check_expr(lhs, env, methods, fields, parents, fn_sigs)?;
                check_expr(rhs, env, methods, fields, parents, fn_sigs)?;
            }
            ExprKind::IntLit(_)
            | ExprKind::U8Lit(_)
            | ExprKind::I64Lit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::CustomLit { .. }
            | ExprKind::StrLit(_)
            | ExprKind::WideStrLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::NullPtr
            | ExprKind::Var(_)
            | ExprKind::SizeOf(_) => {}
        }
        Ok(())
    }

    fn walk_block(
        block: &Block,
        env: &HashMap<String, Type>,
        methods: &MethodTable,
        fields: &HashMap<String, HashMap<String, Type>>,
        parents: &HashMap<String, String>,
        fn_sigs: &HashMap<String, Vec<Type>>,
    ) -> Result<(), ParseError> {
        let mut local = env.clone();
        for stmt in &block.stmts {
            match stmt {
                Stmt::Let(decl) => {
                    check_assign(&decl.ty, &decl.init, &local, methods, fields, parents)?;
                    check_expr(&decl.init, &local, methods, fields, parents, fn_sigs)?;
                    local.insert(decl.name.clone(), decl.ty.clone());
                }
                Stmt::Expr(e) => {
                    if let ExprKind::Binary { op: BinOp::Assign, lhs, rhs } = &e.kind {
                        if let ExprKind::Var(name) = &lhs.kind {
                            if let Some(ty) = local.get(name).cloned() {
                                check_assign(&ty, rhs, &local, methods, fields, parents)?;
                            }
                        }
                    }
                    check_expr(e, &local, methods, fields, parents, fn_sigs)?;
                }
                Stmt::Return { value: Some(e), .. } => {
                    check_expr(e, &local, methods, fields, parents, fn_sigs)?;
                }
                Stmt::Throw { value, .. } => {
                    check_expr(value, &local, methods, fields, parents, fn_sigs)?;
                }
                Stmt::If { cond, then, otherwise, .. } => {
                    check_expr(cond, &local, methods, fields, parents, fn_sigs)?;
                    walk_block(then, &local, methods, fields, parents, fn_sigs)?;
                    if let Some(o) = otherwise {
                        walk_block(o, &local, methods, fields, parents, fn_sigs)?;
                    }
                }
                Stmt::While { cond, body, .. } => {
                    check_expr(cond, &local, methods, fields, parents, fn_sigs)?;
                    walk_block(body, &local, methods, fields, parents, fn_sigs)?;
                }
                Stmt::Try { body, catches, .. } => {
                    walk_block(body, &local, methods, fields, parents, fn_sigs)?;
                    for c in catches {
                        let mut cenv = local.clone();
                        cenv.insert(c.var.clone(), c.ty.clone());
                        walk_block(&c.body, &cenv, methods, fields, parents, fn_sigs)?;
                    }
                }
                Stmt::Return { value: None, .. } => {}
            }
        }
        Ok(())
    }

    let empty = HashMap::new();
    for item in &program.items {
        match item {
            Item::Fn(f) => {
                let mut env = empty.clone();
                for p in &f.params {
                    env.insert(p.name.clone(), p.ty.clone());
                }
                walk_block(&f.body, &env, &methods, &fields, &methods.parents, &fn_sigs)?;
            }
            Item::Impl(block) => {
                for m in &block.methods {
                    let mut env = empty.clone();
                    for p in &m.params {
                        let ty = if p.ty == Type::SelfType {
                            Type::Named(block.type_name.clone())
                        } else {
                            p.ty.clone()
                        };
                        env.insert(p.name.clone(), ty);
                    }
                    walk_block(&m.body, &env, &methods, &fields, &methods.parents, &fn_sigs)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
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
    methods: &MethodTable,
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
        ExprKind::WideStrLit(_) => Some(Type::Ptr(Box::new(Type::U16), false)),
        ExprKind::VecLiteral { items } => {
            let first = items.first().and_then(|e| infer_type(e, env, methods, fields))?;
            Some(Type::Vec(Box::new(first)))
        }
        ExprKind::BoolLit(_) => Some(Type::Bool),
        ExprKind::NullPtr => None,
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
            methods.lookup(&tname, name)?.ret.clone()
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
            if let Some(info) = methods.iter().find(|m| m.mangled == *name) {
                return info.ret.clone();
            }
            if let Some((ty, method)) = name.rsplit_once("::") {
                return methods.lookup(ty, method)?.ret.clone();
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
        ExprKind::Cast { ty, .. } => Some((**ty).clone()),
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
        methods: &MethodTable,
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
    // default 构造函数表由 prepare_default_ctors 归一化后得到。
    let defaults = collect_default_ctors(program);
    // 运算符 dispatch 覆盖自定义类型类别：struct ∪ 自创标量（candidate A 的类型类别谓词）。
    let mut custom_type_names: std::collections::HashSet<String> =
        struct_fields.keys().cloned().collect();
    let mut custom_scalar_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut custom_scalar_info: HashMap<String, (u32, bool)> = HashMap::new();
    let mut implicit_to: HashMap<String, Vec<String>> = HashMap::new();
    for item in &program.items {
        if let Item::TypeDecl(decl) = item {
            custom_type_names.insert(decl.name.clone());
            custom_scalar_names.insert(decl.name.clone());
            custom_scalar_info.insert(decl.name.clone(), (decl.bits, decl.signed));
            implicit_to.insert(decl.name.clone(), decl.implicit_to.clone());
        }
    }
    // __fmt__ 沿父链继承：任一祖先声明即让后代走格式化脱糖。
    let fmt_methods: std::collections::HashSet<String> = custom_type_names
        .iter()
        .filter(|ty| methods.lookup(ty, "__fmt__").is_some())
        .cloned()
        .collect();
    // 修饰名不得与顶层函数重名。
    let fn_names: std::collections::HashSet<String> = program
        .items
        .iter()
        .filter_map(|it| match it { Item::Fn(f) => Some(f.name.clone()), _ => None })
        .collect();
    for info in methods.iter() {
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

    fn scalar_info_of_type(ty: &Type, ctx: &NormCtx<'_>) -> Option<(String, (u32, bool))> {
        let Type::Named(name) = ty else { return None };
        if !ctx.custom_scalar_names.contains(name) { return None; }
        ctx.custom_scalar_info.get(name).cloned().map(|info| (name.clone(), info))
    }

    fn scalar_info_of_expr(
        expr: &Expr,
        env: &HashMap<String, Type>,
        ctx: &NormCtx<'_>,
    ) -> Option<(String, (u32, bool))> {
        if let ExprKind::CustomLit { suffix, .. } = &expr.kind {
            return ctx.custom_scalar_info.iter().find_map(|(name, (bits, signed))| {
                let lit_suffix = format!("{}{}", if *signed { 'i' } else { 'u' }, bits);
                (lit_suffix == *suffix).then(|| (name.clone(), (*bits, *signed)))
            });
        }
        match infer_type(expr, env, ctx.methods, ctx.fields) {
            Some(Type::Named(name)) => scalar_info_of_type(&Type::Named(name), ctx),
            _ => None,
        }
    }

    fn direct_implicit_info(from: &str, to: &str, ctx: &NormCtx<'_>) -> Option<(u32, bool)> {
        let has_edge = ctx.implicit_to.get(from)?.iter().any(|target| target == to);
        has_edge.then(|| ctx.custom_scalar_info.get(from).copied()).flatten()
    }

    /// 二元标量运算的候选目标：两侧各自精确命中或经一条直接边命中的标量类型。
    fn implicit_binary_targets(lhs: &str, rhs: &str, ctx: &NormCtx<'_>) -> Vec<String> {
        let mut candidates = vec![lhs.to_owned(), rhs.to_owned()];
        for source in [lhs, rhs] {
            if let Some(targets) = ctx.implicit_to.get(source) {
                for target in targets {
                    if !candidates.contains(target) {
                        candidates.push(target.clone());
                    }
                }
            }
        }
        candidates
            .into_iter()
            .filter(|target| {
                (lhs == target || direct_implicit_info(lhs, target, ctx).is_some())
                    && (rhs == target || direct_implicit_info(rhs, target, ctx).is_some())
            })
            .collect()
    }

    fn arg_matches_param(actual: &Option<Type>, param: &Type, ctx: &NormCtx<'_>) -> bool {
        if actual.as_ref() == Some(param) {
            return true;
        }
        matches!((actual, param), (Some(Type::Named(from)), Type::Named(to))
            if direct_implicit_info(from, to, ctx).is_some())
    }

    fn coerce_arg_via_implicit(
        arg: &mut Expr,
        actual: &Option<Type>,
        param: &Type,
        ctx: &NormCtx<'_>,
    ) -> Result<(), ParseError> {
        if actual.as_ref() == Some(param) {
            return Ok(());
        }
        if let (Some(Type::Named(from)), Type::Named(to)) = (actual, param) {
            if let Some(src) = direct_implicit_info(from, to, ctx) {
                let Some(dst) = ctx.custom_scalar_info.get(to).copied() else {
                    return Ok(());
                };
                let inner = arg.clone();
                arg.kind = ExprKind::Cast {
                    expr: Box::new(inner),
                    ty: Box::new(Type::Named(to.clone())),
                    src_scalar: Some(src),
                    dst_scalar: Some(dst),
                    implicit: true,
                };
                return Ok(());
            }
        }
        Ok(())
    }

    fn is_builtin_int(ty: &Type) -> bool {
        matches!(ty, Type::I32 | Type::U8 | Type::I64)
    }

    fn norm_expr(
        expr: &mut Expr,
        env: &HashMap<String, Type>,
        ctx: &NormCtx<'_>,
    ) -> Result<(), ParseError> {
        let methods = ctx.methods;
        let fields = ctx.fields;
        let structs = ctx.structs;
        let fmt_methods = ctx.fmt_methods;
        let custom_scalar_names = ctx.custom_scalar_names;
        let defaults = ctx.defaults;
        // 白名单运算符脱糖：左侧为自定义类型（struct ∪ 自创标量）时映射为同名方法调用（a1）。
        // 脱糖发生在 parser 归一化阶段，IR / 解释器看到的仍是普通 Call（修饰名自由函数）。
        if let ExprKind::Binary { op, lhs, rhs } = &expr.kind {
            if let Some(operator) = operator_for_binop(*op) {
                let mut object = (**lhs).clone();
                let mut arg = (**rhs).clone();
                norm_expr(&mut object, env, ctx)?;
                norm_expr(&mut arg, env, ctx)?;
                let lhs_ty = infer_type(&object, env, methods, fields);
                let rhs_ty = infer_type(&arg, env, methods, fields);
                let lhs_scalar = scalar_info_of_expr(&object, env, ctx);
                let rhs_scalar = scalar_info_of_expr(&arg, env, ctx);

                if let Some((lhs_name, lhs_info)) = lhs_scalar.clone() {
                    let Some((rhs_name, rhs_info)) = rhs_scalar.clone() else {
                        return Err(ParseError {
                            pos: expr.pos,
                            message: format!(
                                "自创标量运算不支持与内建整型或其他标量隐式混合：要求两侧存在直接 implicit_to 边；实际为 {} {} {}（{} 与 {}）",
                                lhs_name,
                                operator.symbol(),
                                rhs_ty.map(|t| t.to_string()).unwrap_or_else(|| "未知类型".to_owned()),
                                lhs_name,
                                "内建类型".to_owned()
                            ),
                        });
                    };
                    let targets = implicit_binary_targets(&lhs_name, &rhs_name, ctx);
                    let target_name = if lhs_name == rhs_name {
                        lhs_name.clone()
                    } else if targets.len() == 1 {
                        targets[0].clone()
                    } else if targets.is_empty() {
                        return Err(ParseError {
                            pos: expr.pos,
                            message: format!(
                                "自创标量运算不支持与内建整型或其他标量隐式混合：要求两侧存在直接 implicit_to 边；实际为 {} {} {}（{} 与 {}）",
                                lhs_name, operator.symbol(), rhs_name, lhs_name, rhs_name
                            ),
                        });
                    } else {
                        return Err(ParseError {
                            pos: expr.pos,
                            message: format!(
                                "自创标量运算歧义：{} {} {}；候选目标：{}",
                                lhs_name,
                                operator.symbol(),
                                rhs_name,
                                targets.join(", ")
                            ),
                        });
                    };
                    let target_info = ctx
                        .custom_scalar_info
                        .get(&target_name)
                        .copied()
                        .unwrap_or(lhs_info);
                    if lhs_name != target_name {
                        let inner = object.clone();
                        object.kind = ExprKind::Cast {
                            expr: Box::new(inner),
                            ty: Box::new(Type::Named(target_name.clone())),
                            src_scalar: Some(lhs_info),
                            dst_scalar: Some(target_info),
                            implicit: true,
                        };
                    }
                    if rhs_name != target_name {
                        let inner = arg.clone();
                        arg.kind = ExprKind::Cast {
                            expr: Box::new(inner),
                            ty: Box::new(Type::Named(target_name.clone())),
                            src_scalar: Some(rhs_info),
                            dst_scalar: Some(target_info),
                            implicit: true,
                        };
                    }
                    let Some(info) = methods.lookup(&target_name, operator.method_name()) else {
                        return Err(ParseError {
                            pos: expr.pos,
                            message: format!(
                                "类型 '{}' 未定义运算符 '{}' 对应的方法 '{}'；请写 {}",
                                target_name, operator.symbol(), operator.method_name(), operator.example()
                            ),
                        });
                    };
                    if matches!(operator, Operator::Eq | Operator::Ne | Operator::Lt | Operator::Le | Operator::Gt | Operator::Ge)
                        && info.ret != Some(Type::Bool)
                    {
                        return Err(ParseError {
                            pos: expr.pos,
                            message: format!(
                                "比较运算符 '{}' 对应的方法 '{}' 必须返回 bool",
                                operator.symbol(), operator.method_name()
                            ),
                        });
                    }
                    expr.kind = ExprKind::MethodCall {
                        object: Box::new(object),
                        name: operator.method_name().to_owned(),
                        args: vec![arg],
                        op: Some(operator),
                    };
                    norm_expr(expr, env, ctx)?;
                    if !matches!(operator, Operator::Eq | Operator::Ne | Operator::Lt | Operator::Le | Operator::Gt | Operator::Ge) {
                        let inner = expr.clone();
                        expr.kind = ExprKind::Cast {
                            expr: Box::new(inner),
                            ty: Box::new(Type::Named(target_name.clone())),
                            src_scalar: None,
                            dst_scalar: Some(target_info),
                            implicit: true,
                        };
                    }
                    return Ok(());
                }

                if let Some(Type::Named(name)) = &lhs_ty {
                    if structs.contains(name) {
                        if methods.lookup(name, operator.method_name()).is_none() {
                            return Err(ParseError {
                                pos: expr.pos,
                                message: format!(
                                    "类型 '{}' 未定义运算符 '{}' 对应的方法 '{}'；请写 {}",
                                    name, operator.symbol(), operator.method_name(), operator.example()
                                ),
                            });
                        }
                        expr.kind = ExprKind::MethodCall {
                            object: Box::new(object),
                            name: operator.method_name().to_owned(),
                            args: vec![arg],
                            op: Some(operator),
                        };
                        return norm_expr(expr, env, ctx);
                    }
                }
                if rhs_ty.as_ref().is_some_and(|t| matches!(t, Type::Named(n) if structs.contains(n))) {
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
                norm_expr(&mut object, env, ctx)?;
                // `-5i7` / `-5u12` 是字面量写法，不是对标量变量调用 `neg`；
                // 负号直接折进 CustomLit，由既有位宽掩码处理（含 unsigned 回卷）。
                if matches!(operator, Operator::Neg) {
                    if let ExprKind::CustomLit { value, suffix } = &object.kind {
                        let value = value.wrapping_neg();
                        let suffix = suffix.clone();
                        expr.kind = ExprKind::CustomLit { value, suffix };
                        return Ok(());
                    }
                }
                let ty = infer_type(&object, env, methods, fields);
                if let Some((type_name, scalar_info)) = scalar_info_of_expr(&object, env, ctx) {
                    if matches!(operator, Operator::Neg) && !scalar_info.1 {
                        return Err(ParseError {
                            pos: expr.pos,
                            message: format!("无符号自创标量 '{}' 不支持一元负号", type_name),
                        });
                    }
                    if methods.lookup(&type_name, operator.method_name()).is_none() {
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
                    norm_expr(expr, env, ctx)?;
                    let inner = expr.clone();
                    expr.kind = ExprKind::Cast {
                        expr: Box::new(inner),
                        ty: Box::new(Type::Named(type_name)),
                        src_scalar: None,
                            dst_scalar: Some(scalar_info),
                            implicit: true,
                        };
                    return Ok(());
                }
                if !matches!(&ty, Some(Type::Named(n)) if structs.contains(n)) {
                    expr.kind = ExprKind::Unary {
                        op: *op,
                        operand: Box::new(object),
                    };
                    return Ok(());
                }
                {
                    let Type::Named(type_name) = ty.clone().unwrap() else { unreachable!() };
                    if methods.lookup(&type_name, operator.method_name()).is_none() {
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
                    return norm_expr(expr, env, ctx);
                }
            }
        }
        if let ExprKind::Cast { expr: inner, ty, src_scalar, dst_scalar, implicit } = &mut expr.kind {
            norm_expr(inner, env, ctx)?;
            let src = scalar_info_of_expr(inner, env, ctx);
            let dst = scalar_info_of_type(ty.as_ref(), ctx);
            let inner_ty = infer_type(inner, env, methods, fields);
            let src_builtin = src.is_none()
                && inner_ty.as_ref().is_some_and(is_builtin_int);
            let dst_builtin = is_builtin_int(ty.as_ref());
            if !*implicit && !((src.is_some() && dst_builtin) || (src_builtin && dst.is_some())) {
                let src_name = src
                    .as_ref()
                    .map(|(n, _)| n.clone())
                    .or_else(|| inner_ty.as_ref().map(|t| t.to_string()))
                    .unwrap_or_else(|| "未知类型".to_owned());
                return Err(ParseError {
                    pos: expr.pos,
                    message: format!(
                        "as 仅支持内建整型(i32/u8/i64) ↔ 自创标量：不支持 '{}' as '{}'（float/string/struct/class 与标量间不可 as）",
                        src_name,
                        ty
                    ),
                });
            }
            *src_scalar = src.map(|(_, info)| info);
            *dst_scalar = dst.map(|(_, info)| info);
            return Ok(());
        }
        match &mut expr.kind {
            ExprKind::MethodCall { object, name, args, op } => {
                let origin = *op;
                norm_expr(object, env, ctx)?;
                for a in args.iter_mut() {
                    norm_expr(a, env, ctx)?;
                }
                // 自创标量字面量的 infer_type 仍是 i32（物理槽），需按后缀恢复其标量身份，
                // 否则 `1u12 + 2u12` 脱糖后会被当成 i32 方法调用。
                let receiver = match scalar_info_of_expr(object, env, ctx) {
                    Some((scalar_name, _)) => Type::Named(scalar_name),
                    None => infer_type(object, env, methods, fields).ok_or_else(|| ParseError {
                        pos: expr.pos,
                        message: format!("无法确定方法调用 '{}' 的接收者类型", name),
                    })?,
                };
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
                if name == "default" && defaults.contains_key(&ty_name) {
                    return Err(ParseError {
                        pos: expr.pos,
                        message: format!("构造函数须用 default({}, ...) 调用，不能用 '.'", ty_name),
                    });
                }
                let info = methods.lookup(&ty_name, name).ok_or_else(|| {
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
                    norm_expr(a, env, ctx)?;
                }
                // `default(X, args...)`：类型名首参不参与运行期传参，按剩余实参静态类型精确重载决议。
                if name == "default" {
                    if let Some(Expr { kind: ExprKind::Var(ty_name), .. }) = args.first() {
                        let arg_types: Vec<Option<Type>> = args[1..]
                            .iter()
                            .map(|a| {
                                scalar_info_of_expr(a, env, ctx)
                                    .map(|(name, _)| Type::Named(name))
                                    .or_else(|| infer_type(a, env, methods, fields))
                            })
                            .collect();
                        let shown_args = arg_types
                            .iter()
                            .map(|t| t.as_ref().map(|x| x.to_string()).unwrap_or_else(|| "?".to_owned()))
                            .collect::<Vec<_>>()
                            .join(", ");
                        if let Some(candidates) = defaults.get(ty_name) {
                            let mut exact: Option<&DefaultCtorInfo> = None;
                            let mut exact_ambiguous = false;
                            let mut converted: Option<&DefaultCtorInfo> = None;
                            let mut converted_ambiguous = false;
                            for c in candidates {
                                if c.param_types.len() != arg_types.len() {
                                    continue;
                                }
                                let pairs = c.param_types.iter().zip(arg_types.iter());
                                if pairs.clone().all(|(p, a)| a.as_ref() == Some(p)) {
                                    if exact.is_some() {
                                        exact_ambiguous = true;
                                    }
                                    exact = Some(c);
                                } else if c.param_types.iter().zip(arg_types.iter())
                                    .all(|(p, a)| arg_matches_param(a, p, ctx))
                                {
                                    if converted.is_some() {
                                        converted_ambiguous = true;
                                    }
                                    converted = Some(c);
                                }
                            }
                            let candidate_list = candidates
                                .iter()
                                .map(|c| c.signature.clone())
                                .collect::<Vec<_>>()
                                .join("、");
                            if exact_ambiguous || (exact.is_none() && converted_ambiguous) {
                                return Err(ParseError {
                                    pos: expr.pos,
                                    message: format!(
                                        "default({}, {}) 匹配多个构造函数；候选：{}",
                                        ty_name, shown_args, candidate_list
                                    ),
                                });
                            }
                            let Some(chosen) = exact.or(converted) else {
                                let parent_hint = if methods.has_parent(ty_name) {
                                    "；父类构造函数不参与匹配"
                                } else {
                                    ""
                                };
                                return Err(ParseError {
                                    pos: expr.pos,
                                    message: format!(
                                        "default({}, {}) 无匹配构造函数；候选：{}{}",
                                        ty_name, shown_args, candidate_list, parent_hint
                                    ),
                                });
                            };
                            let callee = chosen.mangled.clone();
                            let mut rest = args[1..].to_vec();
                            for ((arg, actual), param) in rest
                                .iter_mut()
                                .zip(arg_types.iter())
                                .zip(chosen.param_types.iter())
                            {
                                coerce_arg_via_implicit(arg, actual, param, ctx)?;
                            }
                            *name = callee;
                            *args = rest;
                            return Ok(());
                        }
                        if structs.contains(ty_name) {
                            let parent_hint = if methods.has_parent(ty_name) {
                                "；父类构造函数不参与匹配"
                            } else {
                                ""
                            };
                            return Err(ParseError {
                                pos: expr.pos,
                                message: format!(
                                    "类型 '{}' 没有 default 构造函数{}",
                                    ty_name, parent_hint
                                ),
                            });
                        }
                    }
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
                                norm_expr(a, env, ctx)?;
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
                if let Some((ty_name, method)) = name.rsplit_once("::") {
                    if structs.contains(ty_name) {
                        if method == "default" && defaults.contains_key(ty_name) {
                            return Err(ParseError {
                                pos: expr.pos,
                                message: format!("构造函数须用 default({}, ...) 调用，不能用 '::'", ty_name),
                            });
                        }
                        let info = methods.lookup(ty_name, method).ok_or_else(|| {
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
                norm_expr(object, env, ctx)?;
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                norm_expr(lhs, env, ctx)?;
                norm_expr(rhs, env, ctx)?;
            }
            ExprKind::StructLiteral { fields: inits, .. } => {
                for (_, v) in inits.iter_mut() {
                    norm_expr(v, env, ctx)?;
                }
            }
            ExprKind::VecLiteral { items } => {
                for v in items.iter_mut() {
                    norm_expr(v, env, ctx)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn norm_block(
        block: &mut Block,
        env: &HashMap<String, Type>,
        ctx: &NormCtx<'_>,
    ) -> Result<(), ParseError> {
        let mut local = env.clone();
        for stmt in &mut block.stmts {
            match stmt {
                Stmt::Let(decl) => {
                    norm_expr(&mut decl.init, &local, ctx)?;
                    local.insert(decl.name.clone(), decl.ty.clone());
                }
                Stmt::Return { value: Some(e), .. } => norm_expr(e, &local, ctx)?,
                Stmt::If { cond, then, otherwise, .. } => {
                    norm_expr(cond, &local, ctx)?;
                    norm_block(then, &local, ctx)?;
                    if let Some(o) = otherwise {
                        norm_block(o, &local, ctx)?;
                    }
                }
                Stmt::While { cond, body, .. } => {
                    norm_expr(cond, &local, ctx)?;
                    norm_block(body, &local, ctx)?;
                }
                Stmt::Throw { value, .. } => norm_expr(value, &local, ctx)?,
                Stmt::Try { body, catches, .. } => {
                    norm_block(body, &local, ctx)?;
                    for c in catches {
                        let mut cenv = local.clone();
                        cenv.insert(c.var.clone(), c.ty.clone());
                        norm_block(&mut c.body, &cenv, ctx)?;
                    }
                }
                Stmt::Expr(e) => norm_expr(e, &local, ctx)?,
                _ => {}
            }
        }
        Ok(())
    }

    let ctx = NormCtx {
        methods: &methods,
        fields: &struct_fields,
        structs: &custom_type_names,
        fmt_methods: &fmt_methods,
        custom_scalar_names: &custom_scalar_names,
        custom_scalar_info: &custom_scalar_info,
        implicit_to: &implicit_to,
        defaults: &defaults,
    };
    let empty = HashMap::new();
    for item in &mut program.items {
        match item {
            Item::Fn(f) => {
                let mut env = empty.clone();
                for p in &f.params {
                    env.insert(p.name.clone(), p.ty.clone());
                }
                norm_block(&mut f.body, &env, &ctx)?;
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
                    norm_block(&mut m.body, &env, &ctx)?;
                }
            }
            Item::Var(v) => norm_expr(&mut v.init, &empty, &ctx)?,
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
            repr_c: false,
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
            repr_c: false,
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
            repr_c: false,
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
            repr_c: false,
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
    fn fn_pointer_type_alias_expands_in_signatures() {
        let src = "type Cmp = fn(i32, i32) -> i32; fn apply(f: Cmp, a: i32, b: i32) -> i32 { return f(a, b); }";
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let apply = program.items.iter().find_map(|it| match it {
            Item::Fn(f) if f.name == "apply" => Some(f),
            _ => None,
        }).expect("应解析出 apply");
        assert_eq!(apply.params[0].ty, Type::Fn(vec![Type::I32, Type::I32], Box::new(Type::I32)));
        assert!(!program.items.iter().any(|it| matches!(it, Item::TypeDecl(d) if d.name == "Cmp")));
    }

    #[test]
    fn while_cond_ending_in_ident_does_not_eat_body_as_struct_literal() {
        // 回归：while x < n { x = x + 1; } 中 n 紧邻 {，曾误判为结构体字面量 n { ... }。
        let src = "fn f(n: i32) -> i32 { let x: i32 = 0; while x < n { x = x + 1; } return x; }";
        let tokens = Lexer::new(src).tokenize().unwrap();
        Parser::new(tokens).parse_program().unwrap();
        // 结构体字面量仍正常解析
        let src2 = "struct P { x: i32 } fn main() { let p: P = P { x: 1 }; }";
        let tokens2 = Lexer::new(src2).tokenize().unwrap();
        Parser::new(tokens2).parse_program().unwrap();
    }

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

    #[test]
    fn inline_methods_and_default_desugar_to_struct_and_impl() {
        let src = r#"
            class Point {
                x: i32,
                y: i32,
                fn sum(self) -> i32 { return self.x + self.y; }
                fn default(x: i32, y: i32) {
                    self.x = x;
                    self.y = y;
                }
            }
            fn main() {
                let p: Point = default(Point, 1, 2);
                print(p.sum());
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let text = format!("{:?}", program);
        assert!(text.contains("__impl_Point_sum"), "内联方法应归一化为 impl 方法: {}", text);
        assert!(text.contains("__impl_Point_default$1"), "default 应带签名序号: {}", text);
        let ctor = program.items.iter().find_map(|it| match it {
            Item::Impl(b) if b.type_name == "Point" => b.methods.iter().find(|m| m.name == "default$1"),
            _ => None,
        }).unwrap();
        assert_eq!(ctor.ret, Some(Type::Named("Point".to_owned())));
        assert!(matches!(
            ctor.body.stmts.last(),
            Some(Stmt::Return { value: Some(Expr { kind: ExprKind::StructLiteral { .. }, .. }), .. })
        ), "构造体末尾应补 struct 字面量 return");
    }

    #[test]
    fn default_ctor_rejects_missing_field() {
        let src = "struct P { x: i32, y: i32 } impl P { fn default(x: i32) { self.x = x; } } fn main() {}";
        let tokens = Lexer::new(src).tokenize().unwrap();
        let err = Parser::new(tokens).parse_program().unwrap_err();
        assert!(err.message.contains("缺少") && err.message.contains("y"), "{}", err.message);
    }

    #[test]
    fn default_ctor_rejects_self_construction_and_self_read() {
        let cases = [
            "struct P { x: i32 } impl P { fn default() { let p: P = P { x: 1 }; self.x = p.x; } } fn main() {}",
            "struct P { x: i32 } impl P { fn default() { let p: P = default(P, 1); self.x = 1; } } fn main() {}",
            "struct P { x: i32, y: i32 } impl P { fn default() { self.x = 1; self.y = self.x; } } fn main() {}",
            "struct P { x: i32 } impl P { fn default() { if true { self.x = 1; } } } fn main() {}",
        ];
        for src in cases {
            let tokens = Lexer::new(src).tokenize().unwrap();
            assert!(Parser::new(tokens).parse_program().is_err(), "src={}", src);
        }
    }

    #[test]
    fn default_ctor_overloads_resolve_by_exact_type() {
        let src = r#"
            struct P { v: i32 }
            impl P {
                fn default(n: i32) { self.v = n; }
                fn default(s: string) { self.v = 2; }
                fn default(n: i64) { self.v = 7; }
            }
            fn main() {
                let a: P = default(P, 1);
                let b: P = default(P, "abc");
                let c: P = default(P, 9i64);
                print(a.v + b.v + c.v);
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let text = format!("{:?}", program);
        for n in 1..=3 {
            assert!(
                text.contains(&format!("__impl_P_default${}", n)),
                "应生成 default${} 修饰名: {}",
                n,
                text
            );
        }
    }

    #[test]
    fn default_ctor_overload_errors_list_candidates() {
        let src = r#"
            struct P { v: i32 }
            impl P {
                fn default(n: i32) { self.v = n; }
                fn default(s: string) { self.v = 1; }
            }
            fn main() { let p: P = default(P, true); }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let err = Parser::new(tokens).parse_program().unwrap_err();
        assert!(err.message.contains("候选"), "错误应列候选签名: {}", err.message);
        assert!(err.message.contains("default(i32)"), "{}", err.message);
        assert!(err.message.contains("default(string)"), "{}", err.message);
    }

    #[test]
    fn default_ctor_error_class_assigns_flattened_message() {
        let src = r#"
            class Boom : Error {
                code: i32,
                fn default(code: i32) {
                    self.message = "boom";
                    self.code = code;
                }
            }
            fn main() {
                try {
                    throw default(Boom, 7);
                } catch e: Boom {
                    print(e.message + ":" + to_string(e.code));
                }
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let def = program.items.iter().find_map(|it| match it {
            Item::Struct(d) if d.name == "Boom" => Some(d),
            _ => None,
        }).unwrap();
        assert_eq!(def.fields.len(), 2, "异常类字段含平铺 message");
        let text = format!("{:?}", program);
        assert!(text.contains("__impl_Boom_default$1"), "{}", text);
    }
}
