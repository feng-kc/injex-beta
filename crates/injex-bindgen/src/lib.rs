//! 绑定生成器：从手写最小 C 头生成 Injex `.ix` 源码库。
//! 只解析四类构造（extern 函数声明、基本类型、#define 整数常量、可映射 struct），
//! 其余逐条给中文诊断并指明行号。详见 `docs/BINDGEN.md`。

use std::fmt;

/// 绑定生成错误（带行号与中文诊断）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindgenError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for BindgenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "第 {} 行: {}", self.line, self.message)
    }
}

impl std::error::Error for BindgenError {}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind {
    Directive(String),
    Ident(String),
    Number(String),
    Sym(char),
    Unknown(char),
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokKind,
    line: usize,
}

fn tokenize(src: &str) -> Vec<Tok> {
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut line = 1usize;
    let mut out: Vec<Tok> = Vec::new();

    while i < n {
        let c = chars[i];
        // 换行
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        // 行注释
        if c == '/' && i + 1 < n && chars[i + 1] == '/' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // 块注释（保留换行以推进行号）
        if c == '/' && i + 1 < n && chars[i + 1] == '*' {
            i += 2;
            while i < n {
                if chars[i] == '*' && i + 1 < n && chars[i + 1] == '/' {
                    i += 2;
                    break;
                }
                if chars[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            continue;
        }
        // 预处理指令：# 为行首首个非空白字符时，读取整行（含 \ 续行）
        if c == '#' {
            let directive_line = line;
            let mut text = String::new();
            while i < n {
                if chars[i] == '\\' && i + 1 < n && chars[i + 1] == '\n' {
                    text.push(' ');
                    line += 1;
                    i += 2;
                    continue;
                }
                if chars[i] == '\n' {
                    break;
                }
                text.push(chars[i]);
                i += 1;
            }
            out.push(Tok { kind: TokKind::Directive(text), line: directive_line });
            continue;
        }
        // 标识符
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            out.push(Tok { kind: TokKind::Ident(s), line });
            continue;
        }
        // 数字（含 0x 十六进制与后缀）
        if c.is_ascii_digit() {
            let start = i;
            while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.') {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            out.push(Tok { kind: TokKind::Number(s), line });
            continue;
        }
        // 字符串字面量（#include "..." 已在指令里跳过；其余报不支持）
        if c == '"' || c == '\'' {
            let start = i;
            i += 1;
            while i < n && chars[i] != c && chars[i] != '\n' {
                i += 1;
            }
            if i < n {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            out.push(Tok { kind: TokKind::Unknown('"'), line });
            let _ = s;
            continue;
        }
        if ";(),{}*[]=<>+-:".contains(c) {
            out.push(Tok { kind: TokKind::Sym(c), line });
            i += 1;
            continue;
        }
        out.push(Tok { kind: TokKind::Unknown(c), line });
        i += 1;
    }
    out
}

/// 基本 C 类型 → Injex 类型；返回 `None` 表示未映射。
fn map_base_type(words: &[String]) -> Option<&'static str> {
    let joined = words.join(" ");
    match joined.as_str() {
        "void" => Some("void"),
        "char" | "signed char" | "unsigned char" => Some("u8"),
        "short" | "short int" | "signed short" | "unsigned short" | "unsigned short int" => Some("u16"),
        "int" | "signed" | "signed int" | "long" | "long int" | "signed long" => Some("i32"),
        "unsigned" | "unsigned int" | "unsigned long" | "unsigned long int" => Some("u32"),
        "long long" | "long long int" | "signed long long" => Some("i64"),
        "unsigned long long" | "unsigned long long int" => Some("i64"),
        "float" | "double" => Some("f64"),
        _ => None,
    }
}

/// 解析一个 C 类型说明（若干基础类型词 + 可选指针星号 + 可选 const）。
/// 返回 `(injex_type_str, 是否为 void)`。
fn parse_type(
    toks: &[Tok],
    pos: &mut usize,
    known_structs: &[String],
    typedefs: &std::collections::HashMap<String, String>,
    line: usize,
) -> Result<(String, bool), BindgenError> {
    let mut base_words: Vec<String> = Vec::new();
    let mut base_const = false;
    let mut ptr_const: Option<bool> = None; // Some(true)=const 指针, Some(false)=mut 指针
    while *pos < toks.len() {
        match &toks[*pos].kind {
            // C 中 `struct Foo` 可作为类型说明：跳过 struct 关键字，用 Foo 作类型名
            TokKind::Ident(w) if w == "struct" => {
                *pos += 1;
            }
            TokKind::Ident(w)
                if matches!(w.as_str(), "const" | "void" | "char" | "short" | "int"
                    | "long" | "unsigned" | "signed" | "float" | "double") =>
            {
                if w == "const" {
                    base_const = true;
                } else {
                    base_words.push(w.clone());
                }
                *pos += 1;
            }
            // 未知类型名（如 MyType、FILE）：收下以便报「未映射的 C 类型」
            TokKind::Ident(w) if base_words.is_empty() && ptr_const.is_none() => {
                base_words.push(w.clone());
                *pos += 1;
            }
            TokKind::Sym('*') => {
                if ptr_const.is_some() {
                    return Err(BindgenError { line, message: "暂不支持多级指针".to_owned() });
                }
                *pos += 1;
                // const 在 * 之后：T const * 或 const T *
                let is_const = matches!(
                    toks.get(*pos).map(|t| &t.kind),
                    Some(TokKind::Ident(w)) if w == "const"
                );
                ptr_const = Some(is_const);
                if is_const {
                    *pos += 1;
                }
            }
            _ => break,
        }
    }
    let is_void = base_words.iter().any(|w| w == "void") && ptr_const.is_none();
    let base = if let Some(mapped) = map_base_type(&base_words) {
        mapped.to_owned()
    } else if base_words.len() == 1 && known_structs.contains(&base_words[0]) {
        base_words[0].clone()
    } else if base_words.len() == 1 && typedefs.contains_key(&base_words[0]) {
        // typedef 别名链：定义时已展开为底层 Injex 类型，直接取用。
        typedefs[&base_words[0]].clone()
    } else {
        let raw = if base_words.is_empty() { "（空）".to_owned() } else { base_words.join(" ") };
        return Err(BindgenError {
            line,
            message: format!("未映射的 C 类型 '{}'", raw),
        });
    };
    let ty = match ptr_const {
        None => {
            if is_void {
                // void 只能作为返回类型或指针目标；此处由调用方决定
                "void".to_owned()
            } else {
                base
            }
        }
        Some(is_const) => {
            let pointee = if base == "void" { "u8" } else { &base };
            // C 中 const 修饰被指对象时（`const char*` 或 `char const*`）映射为 `*const T`；
            // 只有指针自身 const（`char* const`）才保留 `*mut T`。
            format!("*{} {}", if is_const || base_const { "const" } else { "mut" }, pointee)
        }
    };
    Ok((ty, is_void))
}

fn expect_ident(toks: &[Tok], pos: &mut usize, line: usize) -> Result<String, BindgenError> {
    match toks.get(*pos).map(|t| &t.kind) {
        Some(TokKind::Ident(name)) => {
            let name = name.clone();
            *pos += 1;
            Ok(name)
        }
        _ => Err(BindgenError { line, message: "此处需要标识符".to_owned() }),
    }
}

fn expect_sym(toks: &[Tok], pos: &mut usize, ch: char, line: usize) -> Result<(), BindgenError> {
    match toks.get(*pos).map(|t| &t.kind) {
        Some(TokKind::Sym(c)) if *c == ch => {
            *pos += 1;
            Ok(())
        }
        _ => Err(BindgenError { line, message: format!("此处需要 '{}'", ch) }),
    }
}

fn parse_define(text: &str, line: usize) -> Result<Option<String>, BindgenError> {
    let rest = text.trim_start_matches('#').trim_start();
    let rest = rest.strip_prefix("define").map(|s| s.trim_start()).unwrap_or(rest);
    let mut parts = rest.splitn(2, char::is_whitespace);
    let name = parts.next().unwrap_or("").trim();
    let value = parts.next().unwrap_or("").trim();
    if name.is_empty() {
        return Err(BindgenError { line, message: "不支持的 #define 语法".to_owned() });
    }
    if name.contains('(') {
        return Err(BindgenError { line, message: "不支持函数式宏".to_owned() });
    }
    // 整数常量：十进制 / 十六进制 / 可选负号 / 可选整数后缀
    let core = value.trim_end_matches(['u', 'U', 'l', 'L']);
    let (neg, digits) = match core.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, core),
    };
    let parsed = if let Some(hex) = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).ok()
    } else {
        digits.parse::<i64>().ok()
    };
    let number = match parsed {
        Some(v) => if neg { -v } else { v },
        None => return Err(BindgenError { line, message: format!("不支持的 #define 常量 '{}'（仅整数）", value) }),
    };
    let ty = if number.abs() <= i32::MAX as i64 { "i32" } else { "i64" };
    Ok(Some(format!("const {}: {} = {};", name, ty, number)))
}

/// `typedef <基本类型> <别名>;` → 记录别名到typedefs，返回 None（不产出额外 .ix 行）。
/// 基本类型别名在后续声明中展开为底层 Injex 类型，无需生成新类型。
/// `enum [Name] { A = 1, B, C = 0x10 };` → 逐项输出 `const NAME: i32 = val;`。
/// 只收整数枚举常量，不做类型系统枚举；未显式赋值者自增。
fn parse_enum(toks: &[Tok], pos: &mut usize, line: usize) -> Result<Vec<String>, BindgenError> {
    *pos += 1; // enum
    // 可选枚举名
    if matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Ident(_))) {
        *pos += 1;
    }
    expect_sym(toks, pos, '{', line)?;
    let mut out = Vec::new();
    let mut next_val: i64 = 0;
    while *pos < toks.len() && !matches!(toks[*pos].kind, TokKind::Sym('}')) {
        let eline = toks[*pos].line;
        let name = expect_ident(toks, pos, eline)?;
        let value = if matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym('='))) {
            *pos += 1;
            let neg = if matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym('-'))) {
                *pos += 1;
                true
            } else {
                false
            };
            let raw = match toks.get(*pos).map(|t| &t.kind) {
                Some(TokKind::Number(s)) => { let s = s.clone(); *pos += 1; s }
                _ => return Err(BindgenError { line: eline, message: "仅支持整数枚举常量".to_owned() }),
            };
            let digits = raw.trim_end_matches(['u', 'U', 'l', 'L']);
            let parsed = if let Some(hex) = digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
                i64::from_str_radix(hex, 16).ok()
            } else {
                digits.parse::<i64>().ok()
            };
            match parsed {
                Some(v) => if neg { -v } else { v },
                None => return Err(BindgenError { line: eline, message: "仅支持整数枚举常量".to_owned() }),
            }
        } else {
            next_val
        };
        next_val = value + 1;
        let ty = if value.abs() <= i32::MAX as i64 { "i32" } else { "i64" };
        out.push(format!("const {}: {} = {};", name, ty, value));
        if !matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym(','))) {
            break;
        }
        *pos += 1;
    }
    expect_sym(toks, pos, '}', line)?;
    expect_sym(toks, pos, ';', line)?;
    if out.is_empty() {
        return Err(BindgenError { line, message: "不支持空 enum".to_owned() });
    }
    Ok(out)
}

/// 探测 `typedef <ret> (*<alias>)(...)` 形态（函数指针 typedef）。
fn is_fn_ptr_typedef(toks: &[Tok], start: usize) -> bool {
    let mut i = start;
    while i < toks.len() && !matches!(toks[i].kind, TokKind::Sym(';')) {
        if matches!(toks[i].kind, TokKind::Sym('('))
            && matches!(toks.get(i + 1).map(|t| &t.kind), Some(TokKind::Sym('*')))
            && matches!(toks.get(i + 2).map(|t| &t.kind), Some(TokKind::Ident(_)))
            && matches!(toks.get(i + 3).map(|t| &t.kind), Some(TokKind::Sym(')')))
            && matches!(toks.get(i + 4).map(|t| &t.kind), Some(TokKind::Sym('(')))
        {
            return true;
        }
        i += 1;
    }
    false
}

fn parse_typedef(
    toks: &[Tok],
    pos: &mut usize,
    known_structs: &[String],
    typedefs: &mut std::collections::HashMap<String, String>,
    line: usize,
) -> Result<Option<String>, BindgenError> {
    if is_fn_ptr_typedef(toks, *pos) {
        // `typedef <ret> (*<alias>)(<params>);` → `type <alias> = fn(<params>) -> <ret>;`
        let (ret_ty, is_void) = parse_type(toks, pos, known_structs, typedefs, line)?;
        if is_void {
            return Err(BindgenError { line, message: "函数指针返回类型不能是 void（请用 void*）".to_owned() });
        }
        expect_sym(toks, pos, '(', line)?;
        expect_sym(toks, pos, '*', line)?;
        let alias = expect_ident(toks, pos, line)?;
        expect_sym(toks, pos, ')', line)?;
        expect_sym(toks, pos, '(', line)?;
        let mut params: Vec<String> = Vec::new();
        if !matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym(')'))) {
            loop {
                let pline = toks.get(*pos).map(|t| t.line).unwrap_or(line);
                let (pty, pvoid) = parse_type(toks, pos, known_structs, typedefs, pline)?;
                if pvoid {
                    return Err(BindgenError { line: pline, message: "void 不能作为参数类型".to_owned() });
                }
                params.push(pty);
                // 可选形参名
                if matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Ident(_))) {
                    *pos += 1;
                }
                if matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym(','))) {
                    *pos += 1;
                    continue;
                }
                break;
            }
        }
        expect_sym(toks, pos, ')', line)?;
        expect_sym(toks, pos, ';', line)?;
        let fn_ty = format!("fn({}) -> {}", params.join(", "), ret_ty);
        let decl = format!("type {} = {};", alias, fn_ty);
        typedefs.insert(alias, fn_ty);
        return Ok(Some(decl));
    }
    let (ty, is_void) = parse_type(toks, pos, known_structs, typedefs, line)?;
    if is_void {
        return Err(BindgenError { line, message: "typedef 不能是 void".to_owned() });
    }
    let alias = expect_ident(toks, pos, line)?;
    expect_sym(toks, pos, ';', line)?;
    typedefs.insert(alias, ty);
    Ok(None)
}

fn parse_struct(
    toks: &[Tok],
    pos: &mut usize,
    known_structs: &mut Vec<String>,
    typedefs: &std::collections::HashMap<String, String>,
    line: usize,
) -> Result<String, BindgenError> {
    let name = expect_ident(toks, pos, line)?;
    expect_sym(toks, pos, '{', line)?;
    let mut fields: Vec<String> = Vec::new();
    while *pos < toks.len() && !matches!(toks[*pos].kind, TokKind::Sym('}')) {
        let fline = toks[*pos].line;
        let (ty, is_void) = parse_type(toks, pos, known_structs, typedefs, fline)?;
        if is_void {
            return Err(BindgenError { line: fline, message: "struct 字段不能是 void".to_owned() });
        }
        let fname = expect_ident(toks, pos, fline)?;
        // 固定长度数组字段：展开为 N 个标量字段以保持 C 物理布局（仅标量元素）。
        if matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym('['))) {
            *pos += 1;
            let len_tok = match toks.get(*pos).map(|t| &t.kind) {
                Some(TokKind::Number(s)) => s.clone(),
                _ => return Err(BindgenError { line: fline, message: "数组长度必须是整数字面量".to_owned() }),
            };
            *pos += 1;
            expect_sym(toks, pos, ']', fline)?;
            expect_sym(toks, pos, ';', fline)?;
            let count = len_tok.parse::<usize>().ok()
                .filter(|&n| n > 0 && n <= 256 && !ty.starts_with('*'))
                .ok_or_else(|| BindgenError {
                    line: fline,
                    message: format!("暂不支持的数组长度或元素类型 '{}[{}]'", ty, len_tok),
                })?;
            for idx in 0..count {
                fields.push(format!("{}_{}: {}", fname, idx, ty));
            }
        } else if matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym(':'))) {
            return Err(BindgenError {
                line: fline,
                message: "位域请手写声明".to_owned(),
            });
        } else {
            expect_sym(toks, pos, ';', fline)?;
            fields.push(format!("{}: {}", fname, ty));
        }
    }
    expect_sym(toks, pos, '}', line)?;
    expect_sym(toks, pos, ';', line)?;
    if fields.is_empty() {
        return Err(BindgenError { line, message: "不支持空 struct".to_owned() });
    }
    known_structs.push(name.clone());
    Ok(format!("#[repr(C)]\nstruct {} {{ {} }}", name, fields.join(", ")))
}

fn parse_function(
    toks: &[Tok],
    pos: &mut usize,
    known_structs: &[String],
    typedefs: &std::collections::HashMap<String, String>,
    line: usize,
) -> Result<String, BindgenError> {
    let (ret_ty, _) = parse_type(toks, pos, known_structs, typedefs, line)?;
    let name = expect_ident(toks, pos, line)?;
    expect_sym(toks, pos, '(', line)?;
    let mut params: Vec<String> = Vec::new();
    if !matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym(')'))) {
        loop {
            let pline = toks.get(*pos).map(|t| t.line).unwrap_or(line);
            if matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym('.'))) {
                return Err(BindgenError { line: pline, message: "暂不支持变长参数 '...'".to_owned() });
            }
            let (pty, is_void) = parse_type(toks, pos, known_structs, typedefs, pline)?;
            if is_void && params.is_empty() && matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym(')'))) {
                break; // `(void)` 表示无参数
            }
            if is_void {
                return Err(BindgenError { line: pline, message: "void 不能作为参数类型".to_owned() });
            }
            let pname = expect_ident(toks, pos, pline)?;
            params.push(format!("{}: {}", pname, pty));
            if matches!(toks.get(*pos).map(|t| &t.kind), Some(TokKind::Sym(','))) {
                *pos += 1;
                continue;
            }
            break;
        }
    }
    expect_sym(toks, pos, ')', line)?;
    match toks.get(*pos).map(|t| &t.kind) {
        Some(TokKind::Sym(';')) => *pos += 1,
        Some(TokKind::Sym('{')) => {
            return Err(BindgenError { line, message: "不支持函数定义，只接受 extern 函数声明".to_owned() });
        }
        _ => return Err(BindgenError { line, message: "函数声明结尾需要 ';'".to_owned() }),
    }
    let ret = if ret_ty == "void" { String::new() } else { format!(" -> {}", ret_ty) };
    Ok(format!("extern fn {}({}){};", name, params.join(", "), ret))
}

/// 从手写最小 C 头生成 Injex `.ix` 源码库文本。
pub fn generate(header: &str, source_name: &str) -> Result<String, BindgenError> {
    let toks = tokenize(header);
    let mut pos = 0;
    let mut known_structs: Vec<String> = Vec::new();
    let mut typedefs: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut out: Vec<String> = Vec::new();

    while pos < toks.len() {
        let line = toks[pos].line;
        match &toks[pos].kind {
            TokKind::Directive(text) => {
                let t = text.trim().trim_start_matches('#').trim_start();
                if t.starts_with("pragma") || t.starts_with("include") {
                    pos += 1;
                    continue;
                }
                if t.starts_with("ifdef") || t.starts_with("ifndef") || t.starts_with("if ")
                    || t.starts_with("elif") || t.starts_with("else") || t.starts_with("endif")
                    || t.starts_with("undef") || t.starts_with("error") || t.starts_with("warning")
                {
                    return Err(BindgenError {
                        line,
                        message: "不支持条件编译预处理指令".to_owned(),
                    });
                }
                if t.starts_with("define") {
                    if let Some(item) = parse_define(t, line)? {
                        out.push(item);
                    }
                    pos += 1;
                    continue;
                }
                return Err(BindgenError { line, message: format!("不支持的预处理指令 '{}'", t) });
            }
            TokKind::Ident(kw) if matches!(kw.as_str(), "typedef" | "enum" | "union" | "class" | "template" | "namespace" | "inline" | "static") => {
                match kw.as_str() {
                    "typedef" => {
                        pos += 1;
                        if let Some(decl) = parse_typedef(&toks, &mut pos, &known_structs, &mut typedefs, line)? {
                            out.push(decl);
                        }
                    }
                    "enum" => {
                        out.extend(parse_enum(&toks, &mut pos, line)?);
                    }
                    "class" | "template" | "namespace" =>
                        return Err(BindgenError { line, message: format!("不支持的 C++ 构造 '{}'", kw) }),
                    _ => return Err(BindgenError { line, message: format!("暂不支持的声明语法 '{}'", kw) }),
                }
            }
            TokKind::Ident(kw) if kw == "extern" && matches!(toks.get(pos + 1).map(|t| &t.kind), Some(TokKind::Unknown('"'))) => {
                // `extern "C"` 链接约定前缀：跳过到下一个声明
                pos += 2; // extern + "..."
                if matches!(toks.get(pos).map(|t| &t.kind), Some(TokKind::Sym('{'))) {
                    pos += 1;
                }
                continue;
            }
            TokKind::Ident(kw) if kw == "extern" => {
                pos += 1;
                let decl = parse_function(&toks, &mut pos, &known_structs, &typedefs, line)?;
                out.push(decl);
            }
            TokKind::Ident(kw) if kw == "struct" => {
                pos += 1;
                let decl = parse_struct(&toks, &mut pos, &mut known_structs, &typedefs, line)?;
                out.push(decl);
            }
            TokKind::Ident(_) => {
                let decl = parse_function(&toks, &mut pos, &known_structs, &typedefs, line)?;
                out.push(decl);
            }
            other => {
                let snippet = match other {
                    TokKind::Unknown(c) => format!("'{}'", c),
                    TokKind::Sym(c) => format!("'{}'", c),
                    TokKind::Number(s) => format!("'{}'", s),
                    TokKind::Ident(s) => format!("'{}'", s),
                    TokKind::Directive(s) => format!("'{}'", s),
                };
                return Err(BindgenError {
                    line,
                    message: format!("未识别的声明，起始于 {}", snippet),
                });
            }
        }
    }

    let mut result = format!(
        "// 由 injex bindgen 从 '{}' 生成；命名直通 C 原名，靠库名命名空间隔离。\n",
        source_name
    );
    if !out.is_empty() {
        result.push('\n');
        result.push_str(&out.join("\n\n"));
        result.push('\n');
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_minimal_surface() {
        let header = r#"
            #pragma once
            #define ADD_BASE 100
            #define FLAG 0x10
            struct Pair { int x; double y; };
            int add(int a, int b);
            const char* name(void);
        "#;
        let out = generate(header, "example.h").unwrap();
        assert!(out.contains("const ADD_BASE: i32 = 100;"), "{}", out);
        assert!(out.contains("const FLAG: i32 = 16;"), "{}", out);
        assert!(out.contains("#[repr(C)]\nstruct Pair { x: i32, y: f64 }"), "{}", out);
        assert!(out.contains("extern fn add(a: i32, b: i32) -> i32;"), "{}", out);
        assert!(out.contains("extern fn name() -> *const u8;"), "{}", out);
    }

    #[test]
    fn rejects_ifdef_with_chinese_diagnostic() {
        let err = generate("#ifdef WIN32\nint f(void);\n#endif\n", "bad.h").unwrap_err();
        assert_eq!(err.line, 1);
        assert!(err.message.contains("不支持条件编译"), "{}", err.message);
    }

    #[test]
    fn rejects_function_macro() {
        let err = generate("#define MAX(a, b) ((a)>(b)?(a):(b))\n", "bad.h").unwrap_err();
        assert_eq!(err.line, 1);
        assert!(err.message.contains("不支持函数式宏"), "{}", err.message);
    }

    #[test]
    fn rejects_cpp_class() {
        let err = generate("class Foo { int x; };\n", "bad.h").unwrap_err();
        assert_eq!(err.line, 1);
        assert!(err.message.contains("不支持的 C++ 构造"), "{}", err.message);
    }

    #[test]
    fn rejects_unknown_type_with_line() {
        let err = generate("int a(void);\nMyType b(int x);\n", "bad.h").unwrap_err();
        assert_eq!(err.line, 2);
        assert!(err.message.contains("未映射的 C 类型 'MyType'"), "{}", err.message);
    }

    #[test]
    fn typedef_chain_expands_to_base_type() {
        let header = r#"
            typedef unsigned int u32;
            typedef u32 DWORD;
            typedef DWORD HANDLE;
            HANDLE open(int fd);
        "#;
        let out = generate(header, "td.h").unwrap();
        assert!(out.contains("extern fn open(fd: i32) -> u32;"), "{}", out);
        assert!(!out.contains("typedef"), "{}", out);
    }

    #[test]
    fn enum_constants_named_and_anonymous() {
        let header = r#"
            enum Color { RED = 1, GREEN, BLUE = 0x10 };
            enum { FLAG_A = 0, FLAG_B };
        "#;
        let out = generate(header, "e.h").unwrap();
        assert!(out.contains("const RED: i32 = 1;"), "{}", out);
        assert!(out.contains("const GREEN: i32 = 2;"), "{}", out);
        assert!(out.contains("const BLUE: i32 = 16;"), "{}", out);
        assert!(out.contains("const FLAG_A: i32 = 0;"), "{}", out);
        assert!(out.contains("const FLAG_B: i32 = 1;"), "{}", out);
        let err = generate("enum E { X = 1.5 };\n", "e.h").unwrap_err();
        assert!(err.message.contains("仅支持整数枚举常量"), "{}", err.message);
    }

    #[test]
    fn fn_ptr_typedef_and_bitfield_diagnostic() {
        let header = r#"
            typedef int (*Cmp)(const void *a, const void *b);
            int qsort(void *base, unsigned int n, Cmp cmp);
        "#;
        let out = generate(header, "q.h").unwrap();
        assert!(out.contains("type Cmp = fn(*const u8, *const u8) -> i32;"), "{}", out);
        assert!(out.contains("extern fn qsort(base: *mut u8, n: u32, cmp: fn(*const u8, *const u8) -> i32) -> i32;"), "{}", out);
        let err = generate("struct F { int a : 3; };\n", "f.h").unwrap_err();
        assert!(err.message.contains("位域请手写声明"), "{}", err.message);
        assert_eq!(err.line, 1);
    }

    #[test]
    fn long_and_fixed_array_fields() {
        let header = r#"
            #define FLAG 0x10
            struct S { unsigned long a; long b; unsigned char pad[2]; };
            int f(const struct S *s);
        "#;
        let out = generate(header, "gdi.h").unwrap();
        assert!(out.contains("const FLAG: i32 = 16;"), "{}", out);
        assert!(out.contains("a: u32, b: i32, pad_0: u8, pad_1: u8"), "{}", out);
        assert!(out.contains("extern fn f(s: *const S) -> i32;"), "{}", out);
    }
}
