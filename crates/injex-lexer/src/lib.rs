//! Injex 词法分析器。
//!
//! 将 `.ix` 源码转换为带位置（行/列）的 token 流，供 `injex-parser` 使用。

use std::fmt;

/// 源码位置，行号与列号均从 1 开始。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Position {
    /// 行号，从 1 开始。
    pub line: usize,
    /// 列号，从 1 开始。
    pub column: usize,
}

impl Position {
    /// 构造一个位置。
    pub fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

/// Token 种类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    /// 文件结束。
    Eof,
    /// 标识符。
    Ident(String),
    /// 整数字面量。
    Int(i64),
    /// u8 整数字面量（`0u8` 后缀）。
    IntU8(u8),
    /// i64 整数字面量（`0i64` 后缀）。
    IntI64(i64),
    /// 自创标量整数字面量（如 `100u12` / `-5i7`）；保存值与原始后缀串。
    IntCustom(i64, String),
    /// f64 浮点字面量（如 `1.5` / `1e3` / `1.5e-2`）。
    /// 保存 `f64::to_bits()` 的位模式而非 `f64` 本身，以维持 `TokenKind: Eq`
    /// 与 `.ixlib` token codec；消费端用 `f64::from_bits` 还原。
    Float(u64),
    /// 字符串字面量（已解码转义）。
    Str(String),

    /// `let`
    Let,
    /// `fn`
    Fn,
    /// `return`
    Return,
    /// `if`
    If,
    /// `else`
    Else,
    /// `while`
    While,
    /// `use`（僵尸槽位：语法已禁用，仅为历史 token 编码兼容保留）
    Use,
    /// `import`（模块导入语句，后于 use 引入；码值 59）
    Import,
    /// `struct`
    Struct,
    /// `class`（与 `struct` 等价）
    Class,
    /// `permission`（库自定义权限类定义）
    Permission,
    /// `throw`
    Throw,
    /// `try`
    Try,
    /// `catch`
    Catch,
    /// `impl`
    Impl,
    /// `Vec`
    Vec,
    /// `true`
    True,
    /// `false`
    False,

    /// `i32`
    KwI32,
    /// `u8`
    KwU8,
    /// `i64`
    KwI64,
    /// `f64`
    KwF64,
    /// `bool`
    KwBool,
    /// `string`
    KwString,

    // --- std_types 别名关键字（A 方案：映射到现有类型，IR 零改动）---
    /// `int`（别名 → i32）
    KwInt,
    /// `unsigned_int`（别名 → i64；仅名字语义，无运行时无符号行为）
    KwUnsignedInt,
    /// `float`（别名 → f64；与 double 同义）
    KwFloat,
    /// `double`（别名 → f64）
    KwDouble,
    /// `char`（别名 → u8；定宽 8 位）
    KwChar,

    /// `const`（顶层静态常量声明）
    KwConst,
    /// `type`（自创标量类型声明；码值 66）
    KwType,
    /// `as`（显式类型转换；码值 74）
    KwAs,
    /// `extern`（外部函数声明；码值 75）
    KwExtern,
    /// `#`（属性前缀；码值 76）
    Hash,
    /// `mut`（指针可变性；码值 77）
    KwMut,
    /// `u32`（无符号 32 位；码值 78）
    KwU32,
    /// `u16`（无符号 16 位；码值 79）
    KwU16,
    /// `pub`（导出可见性；码值 80）
    KwPub,

    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `*`
    Star,
    /// `/`
    Slash,
    /// `%`
    Percent,
    /// `==`
    EqEq,
    /// `!=`
    NotEq,
    /// `<`
    Lt,
    /// `>`
    Gt,
    /// `<=`
    Le,
    /// `>=`
    Ge,
    /// `&&`
    AndAnd,
    /// `||`
    OrOr,
    /// `&`（按位与；码值 68）
    BitAnd,
    /// `|`（按位或；码值 69）
    BitOr,
    /// `^`（按位异或；码值 70）
    BitXor,
    /// `<<`（左移；码值 71）
    Shl,
    /// `>>`（算术右移；码值 72）
    Shr,
    /// `!`
    Bang,
    /// `$`（声明宏片段引用）
    Dollar,
    /// `=>`
    FatArrow,
    /// `=`
    Assign,
    /// `->`
    Arrow,

    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `[`
    LBracket,
    /// `]`
    RBracket,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// `,`
    Comma,
    /// `;`
    Semicolon,
    /// `:`
    Colon,
    /// `::`（路径分隔符，如 host::list）
    ColonColon,
    /// `.`（字段访问，如 p.name）
    Dot,
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenKind::Eof => write!(f, "文件结束"),
            TokenKind::Ident(s) => write!(f, "标识符 '{}'", s),
            TokenKind::Int(v) => write!(f, "整数 '{}'", v),
            TokenKind::IntU8(v) => write!(f, "u8 整数 '{}u8'", v),
            TokenKind::IntI64(v) => write!(f, "i64 整数 '{}i64'", v),
            TokenKind::IntCustom(v, s) => write!(f, "自定义整数 '{}{}'", v, s),
            TokenKind::Float(bits) => write!(f, "浮点数 '{}'", f64::from_bits(*bits)),
            TokenKind::Str(s) => write!(f, "字符串 \"{}\"", s),
            TokenKind::Let => write!(f, "`let`"),
            TokenKind::Fn => write!(f, "`fn`"),
            TokenKind::Return => write!(f, "`return`"),
            TokenKind::If => write!(f, "`if`"),
            TokenKind::Else => write!(f, "`else`"),
            TokenKind::While => write!(f, "`while`"),
            TokenKind::Use => write!(f, "`use`"),
            TokenKind::Import => write!(f, "`import`"),
            TokenKind::Struct => write!(f, "`struct`"),
            TokenKind::Class => write!(f, "`class`"),
            TokenKind::Permission => write!(f, "`permission`"),
            TokenKind::Throw => write!(f, "`throw`"),
            TokenKind::Try => write!(f, "`try`"),
            TokenKind::Catch => write!(f, "`catch`"),
            TokenKind::Impl => write!(f, "`impl`"),
            TokenKind::Vec => write!(f, "`Vec`"),
            TokenKind::True => write!(f, "`true`"),
            TokenKind::False => write!(f, "`false`"),
            TokenKind::KwI32 => write!(f, "类型 `i32`"),
            TokenKind::KwU8 => write!(f, "类型 `u8`"),
            TokenKind::KwI64 => write!(f, "类型 `i64`"),
            TokenKind::KwF64 => write!(f, "类型 `f64`"),
            TokenKind::KwBool => write!(f, "类型 `bool`"),
            TokenKind::KwString => write!(f, "类型 `string`"),
            TokenKind::KwInt => write!(f, "类型 `int`（i32 别名）"),
            TokenKind::KwUnsignedInt => write!(f, "类型 `unsigned_int`（i64 别名）"),
            TokenKind::KwFloat => write!(f, "类型 `float`（f64 别名）"),
            TokenKind::KwDouble => write!(f, "类型 `double`（f64 别名）"),
            TokenKind::KwChar => write!(f, "类型 `char`（u8 别名）"),
            TokenKind::KwConst => write!(f, "`const`"),
            TokenKind::KwType => write!(f, "`type`"),
            TokenKind::KwAs => write!(f, "`as`"),
            TokenKind::KwExtern => write!(f, "`extern`"),
            TokenKind::Hash => write!(f, "`#`"),
            TokenKind::KwMut => write!(f, "`mut`"),
            TokenKind::KwU32 => write!(f, "`u32`"),
            TokenKind::KwU16 => write!(f, "`u16`"),
            TokenKind::KwPub => write!(f, "`pub`"),
            TokenKind::Plus => write!(f, "`+`"),
            TokenKind::Minus => write!(f, "`-`"),
            TokenKind::Star => write!(f, "`*`"),
            TokenKind::Slash => write!(f, "`/`"),
            TokenKind::Percent => write!(f, "`%`"),
            TokenKind::EqEq => write!(f, "`==`"),
            TokenKind::NotEq => write!(f, "`!=`"),
            TokenKind::Lt => write!(f, "`<`"),
            TokenKind::Gt => write!(f, "`>`"),
            TokenKind::Le => write!(f, "`<=`"),
            TokenKind::Ge => write!(f, "`>=`"),
            TokenKind::AndAnd => write!(f, "`&&`"),
            TokenKind::OrOr => write!(f, "`||`"),
            TokenKind::BitAnd => write!(f, "`&`"),
            TokenKind::BitOr => write!(f, "`|`"),
            TokenKind::BitXor => write!(f, "`^`"),
            TokenKind::Shl => write!(f, "`<<`"),
            TokenKind::Shr => write!(f, "`>>`"),
            TokenKind::Bang => write!(f, "`!`"),
            TokenKind::Dollar => write!(f, "`$`"),
            TokenKind::FatArrow => write!(f, "`=>`"),
            TokenKind::Assign => write!(f, "`=`"),
            TokenKind::Arrow => write!(f, "`->`"),
            TokenKind::LParen => write!(f, "`(`"),
            TokenKind::RParen => write!(f, "`)`"),
            TokenKind::LBracket => write!(f, "`[`"),
            TokenKind::RBracket => write!(f, "`]`"),
            TokenKind::LBrace => write!(f, "`{{`"),
            TokenKind::RBrace => write!(f, "`}}`"),
            TokenKind::Comma => write!(f, "`,`"),
            TokenKind::Semicolon => write!(f, "`;`"),
            TokenKind::Colon => write!(f, "`:`"),
            TokenKind::ColonColon => write!(f, "`::`"),
            TokenKind::Dot => write!(f, "`.`"),
        }
    }
}

impl TokenKind {
    /// 返回该 token 种类在 `.ixlib` 宏表 codec v1 下的稳定数值编码。
    ///
    /// 编号一经发布不得改动；新增 variant 只能追加新编号并递增 codec 版本，
    /// 以保证旧版 `.ixlib` 产物仍可被读取。带载荷 variant 仅编码种类，
    /// payload 由格式层按下面的 variant 单独写入。
    pub fn code(&self) -> u8 {
        match self {
            TokenKind::Eof => 1,
            TokenKind::Ident(_) => 2,
            TokenKind::Int(_) => 3,
            TokenKind::IntU8(_) => 4,
            TokenKind::IntI64(_) => 5,
            TokenKind::Str(_) => 6,
            TokenKind::Let => 7,
            TokenKind::Fn => 8,
            TokenKind::Return => 9,
            TokenKind::If => 10,
            TokenKind::Else => 11,
            TokenKind::While => 12,
            TokenKind::Use => 13,
            TokenKind::Struct => 14,
            TokenKind::Class => 15,
            TokenKind::Permission => 16,
            TokenKind::Throw => 17,
            TokenKind::Try => 18,
            TokenKind::Catch => 19,
            TokenKind::Impl => 20,
            TokenKind::Vec => 21,
            TokenKind::True => 22,
            TokenKind::False => 23,
            TokenKind::KwI32 => 24,
            TokenKind::KwU8 => 25,
            TokenKind::KwI64 => 26,
            TokenKind::KwF64 => 27,
            TokenKind::KwBool => 28,
            TokenKind::KwString => 29,
            TokenKind::Plus => 30,
            TokenKind::Minus => 31,
            TokenKind::Star => 32,
            TokenKind::Slash => 33,
            TokenKind::Percent => 34,
            TokenKind::EqEq => 35,
            TokenKind::NotEq => 36,
            TokenKind::Lt => 37,
            TokenKind::Gt => 38,
            TokenKind::Le => 39,
            TokenKind::Ge => 40,
            TokenKind::AndAnd => 41,
            TokenKind::OrOr => 42,
            TokenKind::Bang => 43,
            TokenKind::Dollar => 44,
            TokenKind::FatArrow => 45,
            TokenKind::Assign => 46,
            TokenKind::Arrow => 47,
            TokenKind::LParen => 48,
            TokenKind::RParen => 49,
            TokenKind::LBracket => 50,
            TokenKind::RBracket => 51,
            TokenKind::LBrace => 52,
            TokenKind::RBrace => 53,
            TokenKind::Comma => 54,
            TokenKind::Semicolon => 55,
            TokenKind::Colon => 56,
            TokenKind::ColonColon => 57,
            TokenKind::Dot => 58,
            TokenKind::Import => 59,
            TokenKind::KwInt => 60,
            TokenKind::KwUnsignedInt => 61,
            TokenKind::KwFloat => 62,
            TokenKind::KwDouble => 63,
            TokenKind::KwChar => 64,
            TokenKind::KwConst => 65,
            TokenKind::KwType => 66,
            TokenKind::IntCustom(_, _) => 67,
            TokenKind::BitAnd => 68,
            TokenKind::BitOr => 69,
            TokenKind::BitXor => 70,
            TokenKind::Shl => 71,
            TokenKind::Shr => 72,
            TokenKind::Float(_) => 73,
            TokenKind::KwAs => 74,
            TokenKind::KwExtern => 75,
            TokenKind::Hash => 76,
            TokenKind::KwMut => 77,
            TokenKind::KwU32 => 78,
            TokenKind::KwU16 => 79,
            TokenKind::KwPub => 80,
        }
    }

    /// 由 codec v1 编码还原 token 种类。
    ///
    /// 带载荷的 variant（`Ident`/`Int`/`IntU8`/`IntI64`/`Str`）返回空载荷占位，
    /// 调用方需按 variant 读取并填入实际 payload；无载荷 variant 可直接使用。
    /// 未知编码返回 `None`。
    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => TokenKind::Eof,
            2 => TokenKind::Ident(String::new()),
            3 => TokenKind::Int(0),
            4 => TokenKind::IntU8(0),
            5 => TokenKind::IntI64(0),
            6 => TokenKind::Str(String::new()),
            7 => TokenKind::Let,
            8 => TokenKind::Fn,
            9 => TokenKind::Return,
            10 => TokenKind::If,
            11 => TokenKind::Else,
            12 => TokenKind::While,
            13 => TokenKind::Use,
            14 => TokenKind::Struct,
            15 => TokenKind::Class,
            16 => TokenKind::Permission,
            17 => TokenKind::Throw,
            18 => TokenKind::Try,
            19 => TokenKind::Catch,
            20 => TokenKind::Impl,
            21 => TokenKind::Vec,
            22 => TokenKind::True,
            23 => TokenKind::False,
            24 => TokenKind::KwI32,
            25 => TokenKind::KwU8,
            26 => TokenKind::KwI64,
            27 => TokenKind::KwF64,
            28 => TokenKind::KwBool,
            29 => TokenKind::KwString,
            30 => TokenKind::Plus,
            31 => TokenKind::Minus,
            32 => TokenKind::Star,
            33 => TokenKind::Slash,
            34 => TokenKind::Percent,
            35 => TokenKind::EqEq,
            36 => TokenKind::NotEq,
            37 => TokenKind::Lt,
            38 => TokenKind::Gt,
            39 => TokenKind::Le,
            40 => TokenKind::Ge,
            41 => TokenKind::AndAnd,
            42 => TokenKind::OrOr,
            43 => TokenKind::Bang,
            44 => TokenKind::Dollar,
            45 => TokenKind::FatArrow,
            46 => TokenKind::Assign,
            47 => TokenKind::Arrow,
            48 => TokenKind::LParen,
            49 => TokenKind::RParen,
            50 => TokenKind::LBracket,
            51 => TokenKind::RBracket,
            52 => TokenKind::LBrace,
            53 => TokenKind::RBrace,
            54 => TokenKind::Comma,
            55 => TokenKind::Semicolon,
            56 => TokenKind::Colon,
            57 => TokenKind::ColonColon,
            58 => TokenKind::Dot,
            59 => TokenKind::Import,
            60 => TokenKind::KwInt,
            61 => TokenKind::KwUnsignedInt,
            62 => TokenKind::KwFloat,
            63 => TokenKind::KwDouble,
            64 => TokenKind::KwChar,
            65 => TokenKind::KwConst,
            66 => TokenKind::KwType,
            67 => TokenKind::IntCustom(0, String::new()),
            68 => TokenKind::BitAnd,
            69 => TokenKind::BitOr,
            70 => TokenKind::BitXor,
            71 => TokenKind::Shl,
            72 => TokenKind::Shr,
            73 => TokenKind::Float(0), // +0.0 的 bits
            74 => TokenKind::KwAs,
            75 => TokenKind::KwExtern,
            76 => TokenKind::Hash,
            77 => TokenKind::KwMut,
            78 => TokenKind::KwU32,
            79 => TokenKind::KwU16,
            80 => TokenKind::KwPub,
            _ => return None,
        })
    }
}

/// 一个带位置信息的 token。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// token 种类。
    pub kind: TokenKind,
    /// token 在源码中的位置。
    pub pos: Position,
}

/// 词法错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    /// 错误位置。
    pub pos: Position,
    /// 错误描述。
    pub message: String,
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "词法错误 at {}: {}", self.pos, self.message)
    }
}

/// 词法分析器。
pub struct Lexer {
    chars: Vec<char>,
    idx: usize,
    line: usize,
    col: usize,
}

impl Lexer {
    /// 从源码字符串构造词法分析器。
    pub fn new(src: &str) -> Self {
        Self {
            chars: src.chars().collect(),
            idx: 0,
            line: 1,
            col: 1,
        }
    }

    /// 将全部源码转换为 token 流（末尾始终包含一个 [`TokenKind::Eof`]）。
    pub fn tokenize(&mut self) -> Result<Vec<Token>, LexError> {
        let mut out = Vec::new();
        loop {
            self.skip_trivia();
            let pos = Position::new(self.line, self.col);
            let c = match self.peek() {
                Some(c) => c,
                None => {
                    out.push(Token { kind: TokenKind::Eof, pos });
                    break;
                }
            };

            if c.is_ascii_digit() {
                // 浮点优先于整数后缀：先记录整数起始游标，若构成合法小数/指数则
                // 回滚并整体按浮点扫描；否则回滚到旧整数路径，后缀逻辑完全不变。
                let num_idx = self.idx;
                let num_col = self.col;
                let value = self.lex_int(pos)?;
                if self.starts_float() {
                    self.idx = num_idx;
                    self.col = num_col;
                    let text = self.lex_float_text();
                    let v = text.parse::<f64>().map_err(|_| LexError {
                        pos,
                        message: format!("浮点字面量 '{}' 无效", text),
                    })?;
                    out.push(Token { kind: TokenKind::Float(v.to_bits()), pos });
                    continue;
                }
                // 后缀探测：`uN` / `iN`，其中 N 为十进制位宽。
                // 先保存游标，若不构成合法后缀则整体回滚，保持"数字后紧跟标识符"的旧行为。
                let save_idx = self.idx;
                let save_col = self.col;
                let suffix = match (self.peek(), self.peek2()) {
                    (Some(u @ ('u' | 'i')), Some(first)) if first.is_ascii_digit() => {
                        self.bump(); // u / i
                        let mut digits = String::new();
                        while matches!(self.peek(), Some(d) if d.is_ascii_digit()) {
                            digits.push(self.bump().unwrap());
                        }
                        // 后缀后若仍紧跟字母/下划线则不合法（如 100u12x），整体回滚。
                        if matches!(self.peek(), Some(ch) if ch.is_alphabetic() || ch == '_') {
                            self.idx = save_idx;
                            self.col = save_col;
                            None
                        } else {
                            Some(format!("{}{}", u, digits))
                        }
                    }
                    _ => None,
                };
                match suffix.as_deref() {
                    Some("u8") => {
                        let byte = u8::try_from(value).map_err(|_| LexError {
                            pos,
                            message: format!("u8 字面量 '{}' 超出范围 0..=255", value),
                        })?;
                        out.push(Token { kind: TokenKind::IntU8(byte), pos });
                    }
                    Some("i64") => out.push(Token { kind: TokenKind::IntI64(value), pos }),
                    Some(s) => out.push(Token {
                        kind: TokenKind::IntCustom(value, s.to_owned()),
                        pos,
                    }),
                    None => {
                        self.idx = save_idx;
                        self.col = save_col;
                        out.push(Token { kind: TokenKind::Int(value), pos });
                    }
                }
                continue;
            }
            if c.is_alphabetic() || c == '_' {
                let ident = self.lex_ident();
                let kind = keyword_kind(&ident).unwrap_or(TokenKind::Ident(ident));
                out.push(Token { kind, pos });
                continue;
            }
            if c == '"' {
                let text = self.lex_string(pos)?;
                out.push(Token { kind: TokenKind::Str(text), pos });
                continue;
            }

            let kind = self.lex_symbol(pos)?;
            out.push(Token { kind, pos });
        }
        Ok(out)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.idx).copied()
    }

    fn peek2(&self) -> Option<char> {
        self.chars.get(self.idx + 1).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.idx += 1;
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn skip_trivia(&mut self) {
        loop {
            match (self.peek(), self.peek2()) {
                (Some(c), _) if c.is_whitespace() => {
                    self.bump();
                }
                (Some('/'), Some('/')) => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                _ => break,
            }
        }
    }

    fn lex_int(&mut self, pos: Position) -> Result<i64, LexError> {
        let mut text = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                text.push(c);
                self.bump();
            } else {
                break;
            }
        }
        text.parse::<i64>().map_err(|_| LexError {
            pos,
            message: format!("整数字面量 '{}' 超出 i64 范围", text),
        })
    }

    /// 当前游标位于整数数字之后：`.` 后须紧跟数字，或 `e/E` 后可选符号且至少一位数字。
    /// 这样 `x.field` 不受影响，`1e` / `1.` 仍按旧行为拆成整数与后继 token。
    fn starts_float(&self) -> bool {
        match (self.peek(), self.peek2()) {
            (Some('.'), Some(c)) if c.is_ascii_digit() => true,
            (Some('e' | 'E'), _) => {
                let mut i = self.idx + 1;
                if matches!(self.chars.get(i), Some('+' | '-')) {
                    i += 1;
                }
                matches!(self.chars.get(i), Some(c) if c.is_ascii_digit())
            }
            _ => false,
        }
    }

    /// 从整数起始游标整体扫描浮点文本；调用前 [`Self::starts_float`] 已保证形态合法。
    fn lex_float_text(&mut self) -> String {
        let mut text = String::new();
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            text.push(self.bump().unwrap());
        }
        if self.peek() == Some('.') && matches!(self.peek2(), Some(c) if c.is_ascii_digit()) {
            text.push(self.bump().unwrap());
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                text.push(self.bump().unwrap());
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            text.push(self.bump().unwrap());
            if matches!(self.peek(), Some('+' | '-')) {
                text.push(self.bump().unwrap());
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                text.push(self.bump().unwrap());
            }
        }
        text
    }

    fn lex_ident(&mut self) -> String {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if c.is_alphanumeric() || c == '_' {
                s.push(c);
                self.bump();
            } else {
                break;
            }
        }
        s
    }

    fn lex_string(&mut self, pos: Position) -> Result<String, LexError> {
        self.bump();
        let mut s = String::new();
        loop {
            match self.bump() {
                None => {
                    return Err(LexError {
                        pos,
                        message: "字符串字面量缺少结束引号".to_owned(),
                    });
                }
                Some('"') => return Ok(s),
                Some('\n') => {
                    return Err(LexError {
                        pos,
                        message: "字符串字面量不能跨行".to_owned(),
                    });
                }
                Some('\\') => {
                    let esc_pos = Position::new(self.line, self.col);
                    let esc = self.bump().ok_or_else(|| LexError {
                        pos: esc_pos,
                        message: "字符串转义不完整".to_owned(),
                    })?;
                    match esc {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        other => {
                            return Err(LexError {
                                pos: esc_pos,
                                message: format!("不支持的转义序列 '\\{}'", other),
                            });
                        }
                    }
                }
                Some(c) => s.push(c),
            }
        }
    }

    fn lex_symbol(&mut self, pos: Position) -> Result<TokenKind, LexError> {
        let c = self.bump().expect("peek 已确保有字符");
        let kind = match c {
            '+' => TokenKind::Plus,
            '-' => {
                if self.peek() == Some('>') {
                    self.bump();
                    TokenKind::Arrow
                } else {
                    TokenKind::Minus
                }
            }
            '*' => TokenKind::Star,
            '/' => TokenKind::Slash,
            '%' => TokenKind::Percent,
            '=' => {
                if self.peek() == Some('=') {
                    self.bump();
                    TokenKind::EqEq
                } else if self.peek() == Some('>') {
                    self.bump();
                    TokenKind::FatArrow
                } else {
                    TokenKind::Assign
                }
            }
            '!' => {
                if self.peek() == Some('=') {
                    self.bump();
                    TokenKind::NotEq
                } else {
                    TokenKind::Bang
                }
            }
            '<' => {
                if self.peek() == Some('=') {
                    self.bump();
                    TokenKind::Le
                } else if self.peek() == Some('<') {
                    self.bump();
                    TokenKind::Shl
                } else {
                    TokenKind::Lt
                }
            }
            '>' => {
                if self.peek() == Some('=') {
                    self.bump();
                    TokenKind::Ge
                } else if self.peek() == Some('>') {
                    self.bump();
                    TokenKind::Shr
                } else {
                    TokenKind::Gt
                }
            }
            '&' => {
                if self.peek() == Some('&') {
                    self.bump();
                    TokenKind::AndAnd
                } else {
                    TokenKind::BitAnd
                }
            }
            '|' => {
                if self.peek() == Some('|') {
                    self.bump();
                    TokenKind::OrOr
                } else {
                    TokenKind::BitOr
                }
            }
            '^' => TokenKind::BitXor,
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            '[' => TokenKind::LBracket,
            ']' => TokenKind::RBracket,
            '{' => TokenKind::LBrace,
            '}' => TokenKind::RBrace,
            ',' => TokenKind::Comma,
            ';' => TokenKind::Semicolon,
            ':' => {
                if self.peek() == Some(':') {
                    self.bump();
                    TokenKind::ColonColon
                } else {
                    TokenKind::Colon
                }
            }
            '.' => TokenKind::Dot,
            '$' => TokenKind::Dollar,
            '#' => TokenKind::Hash,
            other => {
                return Err(LexError {
                    pos,
                    message: format!("无法识别的字符 '{}'", other),
                });
            }
        };
        Ok(kind)
    }
}

fn keyword_kind(s: &str) -> Option<TokenKind> {
    Some(match s {
        "let" => TokenKind::Let,
        "fn" => TokenKind::Fn,
        "return" => TokenKind::Return,
        "if" => TokenKind::If,
        "else" => TokenKind::Else,
        "while" => TokenKind::While,
        "use" => TokenKind::Use,
        "import" => TokenKind::Import,
        "struct" => TokenKind::Struct,
        "class" => TokenKind::Class,
        "permission" => TokenKind::Permission,
        "throw" => TokenKind::Throw,
        "try" => TokenKind::Try,
        "catch" => TokenKind::Catch,
        "impl" => TokenKind::Impl,
        "Vec" => TokenKind::Vec,
        "true" => TokenKind::True,
        "false" => TokenKind::False,
        "i32" => TokenKind::KwI32,
        "u8" => TokenKind::KwU8,
        "i64" => TokenKind::KwI64,
        "f64" => TokenKind::KwF64,
        "bool" => TokenKind::KwBool,
        "string" => TokenKind::KwString,
        "int" => TokenKind::KwInt,
        "unsigned_int" => TokenKind::KwUnsignedInt,
        "float" => TokenKind::KwFloat,
        "double" => TokenKind::KwDouble,
        "char" => TokenKind::KwChar,
        "const" => TokenKind::KwConst,
        "type" => TokenKind::KwType,
        "as" => TokenKind::KwAs,
        "extern" => TokenKind::KwExtern,
        "mut" => TokenKind::KwMut,
        "u32" => TokenKind::KwU32,
        "u16" => TokenKind::KwU16,
        "pub" => TokenKind::KwPub,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_simple_program() {
        let tokens = Lexer::new("let x: i32 = 42;").tokenize().unwrap();
        let kinds: Vec<_> = tokens.iter().map(|t| t.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                TokenKind::Let,
                TokenKind::Ident("x".into()),
                TokenKind::Colon,
                TokenKind::KwI32,
                TokenKind::Assign,
                TokenKind::Int(42),
                TokenKind::Semicolon,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn tokenizes_u8_suffix_and_struct_keyword() {
        let tokens = Lexer::new("struct P { n: u8 = 255u8; }").tokenize().unwrap();
        let kinds: Vec<_> = tokens.iter().map(|t| t.kind.clone()).collect();
        assert!(kinds.contains(&TokenKind::Struct));
        assert!(kinds.contains(&TokenKind::KwU8));
        assert!(kinds.contains(&TokenKind::IntU8(255)));
        assert!(Lexer::new("256u8").tokenize().is_err());
    }

    #[test]
    fn tokenizes_class_keyword() {
        let tokens = Lexer::new("class P { n: i32 }").tokenize().unwrap();
        assert_eq!(tokens[0].kind, TokenKind::Class);
    }

    #[test]
    fn tokenizes_permission_keyword() {
        let tokens = Lexer::new("permission NetProxy {}").tokenize().unwrap();
        assert_eq!(tokens[0].kind, TokenKind::Permission);
    }

    #[test]
    fn tokenizes_exception_keywords() {
        let tokens = Lexer::new("try {} catch (e: Error) {} throw e;")
            .tokenize()
            .unwrap();
        let kinds: Vec<_> = tokens.iter().map(|t| t.kind.clone()).collect();
        assert!(kinds.contains(&TokenKind::Try));
        assert!(kinds.contains(&TokenKind::Catch));
        assert!(kinds.contains(&TokenKind::Throw));
    }

    #[test]
    fn tokenizes_float_literals_without_touching_ints_or_fields() {
        let tokens = Lexer::new("1.5 -2.25 1e3 1.5e-2 255u8 7i64 x.field")
            .tokenize()
            .unwrap();
        let kinds: Vec<_> = tokens.iter().map(|t| t.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                TokenKind::Float(1.5f64.to_bits()),
                TokenKind::Minus,
                TokenKind::Float(2.25f64.to_bits()),
                TokenKind::Float(1000.0f64.to_bits()),
                TokenKind::Float(0.015f64.to_bits()),
                TokenKind::IntU8(255),
                TokenKind::IntI64(7),
                TokenKind::Ident("x".into()),
                TokenKind::Dot,
                TokenKind::Ident("field".into()),
                TokenKind::Eof,
            ]
        );
        // 非法形态仍按旧行为拆分，不吞掉后继标识符。
        let partial = Lexer::new("1e 1. x").tokenize().unwrap();
        let partial_kinds: Vec<_> = partial.iter().map(|t| t.kind.clone()).collect();
        assert!(partial_kinds.contains(&TokenKind::Int(1)));
        assert!(partial_kinds.contains(&TokenKind::Ident("e".into())));
        assert!(partial_kinds.contains(&TokenKind::Dot));
    }

    #[test]
    fn skips_comments_and_tracks_position() {
        let tokens = Lexer::new("// hi\nx").tokenize().unwrap();
        assert_eq!(tokens[0].kind, TokenKind::Ident("x".into()));
        assert_eq!(tokens[0].pos, Position::new(2, 1));
    }

    #[test]
    fn tokenizes_macro_syntax() {
        let tokens = Lexer::new("macro_rules! m { ($x:expr) => { $x } }")
            .tokenize()
            .unwrap();
        let kinds: Vec<_> = tokens.iter().map(|t| t.kind.clone()).collect();
        assert!(kinds.contains(&TokenKind::Bang));
        assert!(kinds.contains(&TokenKind::Dollar));
        assert!(kinds.contains(&TokenKind::FatArrow));
    }

    #[test]
    fn reports_unknown_character_position() {
        let err = Lexer::new("a\n@").tokenize().unwrap_err();
        assert_eq!(err.pos, Position::new(2, 1));
        assert!(err.message.contains('@'));
    }
}
