//! `.ixlib` 库包格式（见 docs/INJX_FORMAT.md 的 Foreign libraries 章节）：ZIP 容器，包含
//!   - `manifest.toml`：库元数据、宏模型、限定名导出表、宏表 hash、权限声明
//!   - `macros.bin`：导出宏的**原始 token 流**（非 AST / IR，不含任何类型信息）
//!   - `sources.toml`：`FileId -> 库源文件路径` 映射，供“调用点 + 库内规则位置”双定位
//!
//! 这是库系统节 2 的格式层实现：只定义物理容器与序列化，不装载 `use`、不在库侧展开宏、
//! 不实现链接与缓存。强制架构约束（ISSUE-4）：宏以原始 token 流保存，类型由消费者上下文推断，
//! 本模块绝不为展开产物写入任何类型信息。
//!
//! manifest 仍手写 TOML（延续 pkg.rs 的设计，不引入 toml/serde 依赖）；
//! `macros.bin` 用显式小端编码，与运行时线性内存字节序一致。

use std::io::{Cursor, Read, Write};

use injex_lexer::{Position, Token, TokenKind};
use zip::write::{FileOptions, ZipWriter};
use zip::{CompressionMethod, DateTime, ZipArchive};

use crate::{CodegenError, MANIFEST_NAME};

/// `.ixlib` 内宏表二进制文件名。
pub const MACROS_NAME: &str = "macros.bin";
/// `.ixlib` 内源文件映射文件名。
pub const SOURCES_NAME: &str = "sources.toml";
/// `.ixlib` 格式版本（独立于 `.injx` 的 `FORMAT_VERSION`）。
pub const IXLIB_FORMAT_VERSION: &str = "0.1";
/// `macros.bin` 编码版本。
pub const MACRO_CODEC_VERSION: u32 = 1;
/// `macros.bin`  magic，用于快速识别与版本损坏检测。
const MACRO_MAGIC: &[u8; 8] = b"IXMACRO1";

fn err(msg: impl Into<String>) -> CodegenError {
    CodegenError { message: msg.into() }
}

/// 序列化位置：`FileId + line + column`（F3）。`file_id` 由 `sources.toml` 映射到库源文件路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SrcPos {
    pub file_id: u32,
    pub line: usize,
    pub column: usize,
}

impl SrcPos {
    pub fn new(file_id: u32, pos: Position) -> Self {
        Self {
            file_id,
            line: pos.line,
            column: pos.column,
        }
    }
}

/// 一条导出的宏规则：pattern 与 template 均为原始 token 流（F6），`pos` 为库中规则位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedRule {
    pub pattern: Vec<Token>,
    pub template: Vec<Token>,
    pub pos: SrcPos,
}

/// 一个导出的宏定义。`name` 为限定名 `库名::宏名`（F4）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedMacro {
    pub name: String,
    pub rules: Vec<ExportedRule>,
    pub pos: SrcPos,
}

/// 宏模型（F1）。首期采纳 `Full`；`None` 表示包内不含宏，消费者必须忽略宏段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroModel {
    None,
    Restricted,
    Full,
}

impl MacroModel {
    pub fn as_str(self) -> &'static str {
        match self {
            MacroModel::None => "none",
            MacroModel::Restricted => "restricted",
            MacroModel::Full => "full",
        }
    }

    pub fn parse(s: &str) -> Result<Self, CodegenError> {
        match s {
            "none" => Ok(MacroModel::None),
            "restricted" => Ok(MacroModel::Restricted),
            "full" => Ok(MacroModel::Full),
            other => Err(err(format!("未知 macro_model: '{}'", other))),
        }
    }
}

/// 构建 `.ixlib` 的输入。`macros` 中的名字必须已带库名前缀；`exports` 为其它限定名导出符号。
#[derive(Debug, Clone)]
pub struct LibraryInput<'a> {
    /// 库名（同时是宏名与符号的限定前缀）。
    pub name: &'a str,
    /// 宏模型。
    pub macro_model: MacroModel,
    /// 导出的宏定义（原始 token 流）。
    pub macros: &'a [ExportedMacro],
    /// 其它导出符号的限定名（函数/类型等），可为空。
    pub exports: &'a [String],
    /// 定义的权限名（未限定）。
    pub defined_permissions: &'a [String],
    /// 导出的权限名（未限定，必须是 defined 的子集）。
    pub exported_permissions: &'a [String],
    /// `FileId -> 源路径`，索引即 file_id。
    pub source_files: &'a [String],
}

/// 从 `.ixlib` 读出的完整内容（供消费者装载，节 3/4 使用；本阶段仅用于往返校验）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryPackage {
    pub name: String,
    pub macro_model: MacroModel,
    pub macros: Vec<ExportedMacro>,
    pub exports: Vec<String>,
    pub source_files: Vec<String>,
    pub macro_hash: String,
    pub format_version: String,
}

fn toml_string_array(items: &[String]) -> String {
    let joined = items
        .iter()
        .map(|s| format!("\"{}\"", s))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{}]", joined)
}

/// 生成 `.ixlib` 的完整 manifest.toml（含宏模型、限定名导出表、宏表 hash、源文件表）。
pub fn make_library_manifest_full(input: &LibraryInput<'_>, hash: &str) -> String {
    let macros_lit = toml_string_array(
        &input
            .macros
            .iter()
            .map(|m| m.name.clone())
            .collect::<Vec<_>>(),
    );
    let exports_lit = toml_string_array(input.exports);
    let defined_lit = toml_string_array(input.defined_permissions);
    let exported_lit = toml_string_array(input.exported_permissions);
    let sources_lit = toml_string_array(input.source_files);
    format!(
        "[injex]\nversion = \"{}\"\nmacro_model = \"{}\"\n\n\
         [package]\nname = \"{}\"\nauthors = []\n\n\
         [exports]\nmodules = []\nmacros = {}\nsymbols = {}\npermissions = {}\n\n\
         [macros]\ncodec = {}\ncount = {}\nhash = \"{}\"\n\n\
         [sources]\nfiles = {}\n\n\
         [permissions]\nprocess_read = false\ninject = false\nnetwork = false\ndefined = {}\n\n\
         [target]\nos = \"any\"\n",
        IXLIB_FORMAT_VERSION,
        input.macro_model.as_str(),
        input.name,
        macros_lit,
        exports_lit,
        exported_lit,
        MACRO_CODEC_VERSION,
        input.macros.len(),
        hash,
        sources_lit,
        defined_lit,
    )
}

// ---- macros.bin 小端编解码 -------------------------------------------------

fn write_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn write_usize(out: &mut Vec<u8>, v: usize) {
    write_u32(out, v as u32);
}

fn write_str(out: &mut Vec<u8>, s: &str) {
    write_usize(out, s.len());
    out.extend_from_slice(s.as_bytes());
}

fn write_pos(out: &mut Vec<u8>, pos: &SrcPos) {
    write_u32(out, pos.file_id);
    write_usize(out, pos.line);
    write_usize(out, pos.column);
}

fn write_token(out: &mut Vec<u8>, token: &Token) {
    out.push(token.kind.code());
    match &token.kind {
        TokenKind::Ident(s) | TokenKind::Str(s) => write_str(out, s),
        TokenKind::Int(v) => out.extend_from_slice(&v.to_le_bytes()),
        TokenKind::IntU8(v) => out.push(*v),
        TokenKind::IntI64(v) => out.extend_from_slice(&v.to_le_bytes()),
        TokenKind::Float(bits) => out.extend_from_slice(&bits.to_le_bytes()),
        TokenKind::IntCustom(v, s) => {
            out.extend_from_slice(&v.to_le_bytes());
            write_str(out, s);
        }
        _ => {}
    }
    write_usize(out, token.pos.line);
    write_usize(out, token.pos.column);
}

fn encode_macros(macros: &[ExportedMacro]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MACRO_MAGIC);
    write_u32(&mut out, MACRO_CODEC_VERSION);
    write_usize(&mut out, macros.len());
    for m in macros {
        write_str(&mut out, &m.name);
        write_pos(&mut out, &m.pos);
        write_usize(&mut out, m.rules.len());
        for r in &m.rules {
            write_pos(&mut out, &r.pos);
            write_usize(&mut out, r.pattern.len());
            for t in &r.pattern {
                write_token(&mut out, t);
            }
            write_usize(&mut out, r.template.len());
            for t in &r.template {
                write_token(&mut out, t);
            }
        }
    }
    out
}

struct BinReader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], CodegenError> {
        let end = self.at.checked_add(n).ok_or_else(|| err("宏表偏移溢出"))?;
        if end > self.data.len() {
            return Err(err("宏表数据截断"));
        }
        let slice = &self.data[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, CodegenError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, CodegenError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn usize_val(&mut self) -> Result<usize, CodegenError> {
        Ok(self.u32()? as usize)
    }

    fn i64(&mut self) -> Result<i64, CodegenError> {
        let b = self.take(8)?;
        Ok(i64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    fn u64(&mut self) -> Result<u64, CodegenError> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    fn str_val(&mut self) -> Result<String, CodegenError> {
        let n = self.usize_val()?;
        let bytes = self.take(n)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| err("宏表字符串非法 UTF-8"))
    }

    fn pos(&mut self) -> Result<SrcPos, CodegenError> {
        Ok(SrcPos {
            file_id: self.u32()?,
            line: self.usize_val()?,
            column: self.usize_val()?,
        })
    }

    fn token(&mut self) -> Result<Token, CodegenError> {
        let code = self.u8()?;
        let kind = TokenKind::from_code(code)
            .ok_or_else(|| err(format!("未知的 token 编码 {}", code)))?;
        let kind = match kind {
            TokenKind::Ident(_) => TokenKind::Ident(self.str_val()?),
            TokenKind::Str(_) => TokenKind::Str(self.str_val()?),
            TokenKind::Int(_) => TokenKind::Int(self.i64()?),
            TokenKind::IntU8(_) => TokenKind::IntU8(self.u8()?),
            TokenKind::IntI64(_) => TokenKind::IntI64(self.i64()?),
            TokenKind::Float(_) => TokenKind::Float(self.u64()?),
            TokenKind::IntCustom(_, _) => TokenKind::IntCustom(self.i64()?, self.str_val()?),
            other => other,
        };
        let line = self.usize_val()?;
        let column = self.usize_val()?;
        Ok(Token {
            kind,
            pos: Position::new(line, column),
        })
    }
}

fn decode_macros(data: &[u8]) -> Result<Vec<ExportedMacro>, CodegenError> {
    let mut r = BinReader::new(data);
    let magic = r.take(8)?;
    if magic != MACRO_MAGIC {
        return Err(err("宏表 magic 不匹配"));
    }
    let codec = r.u32()?;
    if codec != MACRO_CODEC_VERSION {
        return Err(err(format!("不支持的宏表 codec 版本 {}", codec)));
    }
    let count = r.usize_val()?;
    let mut macros = Vec::with_capacity(count.min(1_000_000));
    for _ in 0..count {
        let name = r.str_val()?;
        let pos = r.pos()?;
        let rule_count = r.usize_val()?;
        let mut rules = Vec::with_capacity(rule_count.min(1_000_000));
        for _ in 0..rule_count {
            let rule_pos = r.pos()?;
            let pattern_len = r.usize_val()?;
            let mut pattern = Vec::with_capacity(pattern_len.min(1_000_000));
            for _ in 0..pattern_len {
                pattern.push(r.token()?);
            }
            let template_len = r.usize_val()?;
            let mut template = Vec::with_capacity(template_len.min(1_000_000));
            for _ in 0..template_len {
                template.push(r.token()?);
            }
            rules.push(ExportedRule {
                pattern,
                template,
                pos: rule_pos,
            });
        }
        macros.push(ExportedMacro { name, rules, pos });
    }
    if r.at != data.len() {
        return Err(err("宏表存在多余字节"));
    }
    Ok(macros)
}

/// 确定性 FNV-1a 64 摘要，覆盖宏表字节与限定名导出表，供节 5 增量编译判断失效（F5）。
pub fn macro_table_hash(macros_bin: &[u8], exports: &[String]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut mix = |bytes: &[u8]| {
        for b in bytes {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    };
    mix(macros_bin);
    mix(b"\0");
    for name in exports {
        mix(name.as_bytes());
        mix(b"\0");
    }
    format!("{:016x}", hash)
}

// ---- manifest / sources 解析（手写，供 read_library） ----------------------

fn read_section(manifest: &str, section: &str, field: &str) -> Option<String> {
    let mut in_section = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line == format!("[{}]", section);
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == field {
                return Some(v.trim().trim_matches('"').to_owned());
            }
        }
    }
    None
}

fn read_string_array(manifest: &str, section: &str, field: &str) -> Vec<String> {
    let raw = read_section(manifest, section, field).unwrap_or_default();
    let raw = raw.trim().trim_start_matches('[').trim_end_matches(']');
    if raw.trim().is_empty() {
        return Vec::new();
    }
    raw.split(',')
        .map(|s| s.trim().trim_matches('"').to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 将导出宏列表打包为 `.ixlib` 字节。
pub fn build_library(input: &LibraryInput<'_>) -> Result<Vec<u8>, CodegenError> {
    if !input.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || input.name.is_empty() {
        return Err(err(format!("非法库名 '{}'（须为 ASCII 字母数字或下划线）", input.name)));
    }
    if input.macro_model == MacroModel::None && !input.macros.is_empty() {
        return Err(err("macro_model=none 的库不得包含宏"));
    }
    let prefix = format!("{}::", input.name);
    for m in input.macros {
        if !m.name.starts_with(&prefix) {
            return Err(err(format!("宏 '{}' 缺少库名前缀 '{}'", m.name, prefix)));
        }
    }
    for sym in input.exports {
        if !sym.starts_with(&prefix) {
            return Err(err(format!("导出符号 '{}' 缺少库名前缀 '{}'", sym, prefix)));
        }
    }

    let macros_bin = encode_macros(input.macros);
    let hash = macro_table_hash(&macros_bin, input.exports);
    let manifest = make_library_manifest_full(input, &hash);
    // 复用 injex-std 的权威权限校验（导出必须是定义的子集）。
    injex_std::LibraryPermissions::parse(&manifest).map_err(|e| err(e.to_string()))?;

    let sources = toml_string_array(input.source_files);
    let sources_toml = format!("[files]\nfiles = {}\n", sources);

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip: ZipWriter<&mut Cursor<Vec<u8>>> = ZipWriter::new(&mut cursor);
        let options: FileOptions<'_, ()> = FileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());
        for (name, bytes) in [
            (MANIFEST_NAME, manifest.as_bytes()),
            (MACROS_NAME, macros_bin.as_slice()),
            (SOURCES_NAME, sources_toml.as_bytes()),
        ] {
            zip.start_file(name, options)
                .map_err(|e| err(format!("写入 '{}' 失败: {}", name, e)))?;
            zip.write_all(bytes)
                .map_err(|e| err(format!("写入 '{}' 失败: {}", name, e)))?;
        }
        zip.finish().map_err(|e| err(format!("完成打包失败: {}", e)))?;
    }
    Ok(cursor.into_inner())
}

/// 从 `.ixlib` 字节读出完整内容，并校验 manifest hash 与宏表一致。
pub fn read_library(bytes: &[u8]) -> Result<LibraryPackage, CodegenError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| err(format!("打开 .ixlib 失败: {}", e)))?;
    let mut read_entry = |name: &str| -> Result<Vec<u8>, CodegenError> {
        let mut entry = archive
            .by_name(name)
            .map_err(|e| err(format!("缺少 '{}': {}", name, e)))?;
        let mut buf = Vec::new();
        entry
            .read_to_end(&mut buf)
            .map_err(|e| err(format!("读取 '{}' 失败: {}", name, e)))?;
        Ok(buf)
    };

    let manifest = String::from_utf8(read_entry(MANIFEST_NAME)?)
        .map_err(|_| err("manifest 非法 UTF-8"))?;
    let format_version = read_section(&manifest, "injex", "version")
        .ok_or_else(|| err("manifest 缺少 [injex].version"))?;
    let macro_model = MacroModel::parse(
        &read_section(&manifest, "injex", "macro_model")
            .ok_or_else(|| err("manifest 缺少 [injex].macro_model"))?,
    )?;
    let name = read_section(&manifest, "package", "name")
        .ok_or_else(|| err("manifest 缺少 [package].name"))?;
    let exports = read_string_array(&manifest, "exports", "symbols");
    let export_names = read_string_array(&manifest, "exports", "macros");
    let source_files = read_string_array(&manifest, "sources", "files");
    let expected_hash = read_section(&manifest, "macros", "hash")
        .ok_or_else(|| err("manifest 缺少 [macros].hash"))?;

    let macros_bin = read_entry(MACROS_NAME)?;
    let actual_hash = macro_table_hash(&macros_bin, &exports);
    if actual_hash != expected_hash {
        return Err(err(format!(
            "宏表 hash 不匹配（manifest={}, 实际={}）",
            expected_hash, actual_hash
        )));
    }
    let macros = decode_macros(&macros_bin)?;
    if macro_model == MacroModel::None && !macros.is_empty() {
        return Err(err("macro_model=none 但宏表非空"));
    }
    let manifest_names: Vec<String> = macros.iter().map(|m| m.name.clone()).collect();
    if manifest_names != export_names {
        return Err(err("[exports].macros 与宏表内容不一致"));
    }

    // 防篡改复核（节 4）：限定名导出表的每一项都必须带「声明名::」前缀。
    // 独立于 hash 校验——只改 [package].name 不会破坏 hash，但会让导出前缀自相矛盾；
    // 这类错误与普通“两个库导出同名符号”不同，单独用明确的“损坏/篡改”措辞拒绝。
    let prefix = format!("{}::", name);
    let mut offenders: Vec<String> = Vec::new();
    for m in &macros {
        if !m.name.starts_with(&prefix) {
            offenders.push(m.name.clone());
        }
    }
    for sym in &exports {
        if !sym.starts_with(&prefix) {
            offenders.push(sym.clone());
        }
    }
    if !offenders.is_empty() {
        return Err(err(format!(
            "库包声明名与导出前缀不一致，可能已损坏/被篡改：声明名 '{}'，异常条目 {:?}",
            name, offenders
        )));
    }

    Ok(LibraryPackage {
        name,
        macro_model,
        macros,
        exports,
        source_files,
        macro_hash: expected_hash,
        format_version,
    })
}

/// 将 `.ixlib` 字节写入文件。
pub fn write_library(input: &LibraryInput<'_>, path: &std::path::Path) -> Result<(), CodegenError> {
    let bytes = build_library(input)?;
    std::fs::write(path, bytes)
        .map_err(|e| err(format!("写入 .ixlib '{}' 失败: {}", path.display(), e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(kind: TokenKind, line: usize, column: usize) -> Token {
        Token {
            kind,
            pos: Position::new(line, column),
        }
    }

    fn empty_vec_macro() -> ExportedMacro {
        ExportedMacro {
            name: "mylib::empty_vec".to_owned(),
            pos: SrcPos::new(0, Position::new(3, 1)),
            rules: vec![ExportedRule {
                pos: SrcPos::new(0, Position::new(4, 5)),
                pattern: vec![
                    tok(TokenKind::LParen, 4, 14),
                    tok(TokenKind::RParen, 4, 15),
                ],
                template: vec![
                    tok(TokenKind::LBracket, 4, 20),
                    tok(TokenKind::RBracket, 4, 21),
                ],
            }],
        }
    }

    fn sample_input<'a>(
        macros: &'a [ExportedMacro],
        exports: &'a [String],
        sources: &'a [String],
    ) -> LibraryInput<'a> {
        LibraryInput {
            name: "mylib",
            macro_model: MacroModel::Full,
            macros,
            exports,
            defined_permissions: &[],
            exported_permissions: &[],
            source_files: sources,
        }
    }

    #[test]
    fn token_kind_codes_are_stable_and_roundtrip() {
        let samples = [
            TokenKind::Eof,
            TokenKind::Ident("x".to_owned()),
            TokenKind::Int(-7),
            TokenKind::IntU8(255),
            TokenKind::IntI64(i64::MIN),
            TokenKind::Float(1.5f64.to_bits()),
            TokenKind::Str("hi".to_owned()),
            TokenKind::Let,
            TokenKind::ColonColon,
            TokenKind::Dollar,
            TokenKind::FatArrow,
            TokenKind::Dot,
            TokenKind::Use,    // 僵尸槽位：编码对称仍须保持
            TokenKind::Import,
            TokenKind::KwInt,
            TokenKind::KwUnsignedInt,
            TokenKind::KwFloat,
            TokenKind::KwDouble,
            TokenKind::KwChar,
            TokenKind::KwConst,
            TokenKind::KwType,
            TokenKind::KwAs,
            TokenKind::KwExtern,
            TokenKind::Hash,
            TokenKind::IntCustom(42, "u12".to_owned()),
            TokenKind::BitAnd,
            TokenKind::BitOr,
            TokenKind::BitXor,
            TokenKind::Shl,
            TokenKind::Shr,
        ];
        for kind in samples {
            let code = kind.code();
            let back = TokenKind::from_code(code).unwrap();
            assert_eq!(back.code(), code, "编码 {} 往返不一致", code);
        }
        assert_eq!(TokenKind::Eof.code(), 1);
        assert_eq!(TokenKind::Use.code(), 13); // 僵尸槽位：保留编码兼容
        assert_eq!(TokenKind::Dot.code(), 58);
        assert_eq!(TokenKind::Import.code(), 59); // 追加码值，不改变既有语义，不 bump ixlib 版本
        assert_eq!(TokenKind::KwInt.code(), 60);
        assert_eq!(TokenKind::KwChar.code(), 64);
        assert_eq!(TokenKind::KwConst.code(), 65);
        assert_eq!(TokenKind::KwType.code(), 66);
        assert_eq!(TokenKind::IntCustom(0, String::new()).code(), 67);
        assert_eq!(TokenKind::BitAnd.code(), 68);
        assert_eq!(TokenKind::Shr.code(), 72);
        assert_eq!(TokenKind::Float(0).code(), 73); // 新增稳定码值，不复用旧码值
        assert_eq!(TokenKind::KwAs.code(), 74); // `as` 追加码值，既有编码不变，不 bump ixlib 版本
        assert_eq!(TokenKind::KwExtern.code(), 75); // `extern` 追加码值，不 bump ixlib 版本
        assert_eq!(TokenKind::Hash.code(), 76); // `#[repr(C)]` 属性前缀，追加码值
        assert!(TokenKind::from_code(0).is_none());
        assert!(TokenKind::from_code(77).is_none());
    }

    #[test]
    fn manifest_has_format_version_and_macro_model() {
        let macros = vec![empty_vec_macro()];
        let sources = ["src/lib.ix".to_owned()];
        let input = sample_input(&macros, &[], &sources);
        let manifest = make_library_manifest_full(&input, "0123456789abcdef");
        assert!(manifest.contains("version = \"0.1\""), "{}", manifest);
        assert!(manifest.contains("macro_model = \"full\""), "{}", manifest);
        assert!(manifest.contains("macros = [\"mylib::empty_vec\"]"), "{}", manifest);
        assert!(manifest.contains("hash = \"0123456789abcdef\""), "{}", manifest);
    }

    #[test]
    fn library_roundtrip_preserves_macro_token_stream_and_positions() {
        let macros = vec![empty_vec_macro()];
        let exports = vec!["mylib::helper".to_owned()];
        let sources = vec!["src/lib.ix".to_owned(), "src/util.ix".to_owned()];
        let input = sample_input(&macros, &exports, &sources);
        let bytes = build_library(&input).unwrap();
        let pkg = read_library(&bytes).unwrap();

        assert_eq!(pkg.name, "mylib");
        assert_eq!(pkg.format_version, IXLIB_FORMAT_VERSION);
        assert_eq!(pkg.macro_model, MacroModel::Full);
        assert_eq!(pkg.exports, exports);
        assert_eq!(pkg.source_files, sources);
        assert_eq!(pkg.macros, macros);
        assert_eq!(pkg.macro_hash.len(), 16);
    }

    #[test]
    fn macro_table_hash_is_deterministic_and_export_sensitive() {
        let macros_bin = encode_macros(&[empty_vec_macro()]);
        let h1 = macro_table_hash(&macros_bin, &["a::x".to_owned()]);
        let h2 = macro_table_hash(&macros_bin, &["a::x".to_owned()]);
        let h3 = macro_table_hash(&macros_bin, &["a::y".to_owned()]);
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
    }

    #[test]
    fn macro_table_stores_raw_tokens_only_no_type_info() {
        // 展开产物若混入类型关键字会被当作原始 token 保存；这里确认读回的 token 序列
        // 与写入完全一致——格式层不注入、不改写任何 token（F7/F8）。
        let macros = vec![empty_vec_macro()];
        let sources = ["src/lib.ix".to_owned()];
        let input = sample_input(&macros, &[], &sources);
        let bytes = build_library(&input).unwrap();
        let pkg = read_library(&bytes).unwrap();
        let template = &pkg.macros[0].rules[0].template;
        assert_eq!(template[0].kind, TokenKind::LBracket);
        assert_eq!(template[1].kind, TokenKind::RBracket);
        assert_eq!(template.len(), 2);
    }

    #[test]
    fn rejects_unqualified_macro_name() {
        let mut m = empty_vec_macro();
        m.name = "empty_vec".to_owned();
        let macros = vec![m];
        let sources = ["src/lib.ix".to_owned()];
        let input = sample_input(&macros, &[], &sources);
        assert!(build_library(&input).is_err());
    }

    #[test]
    fn rejects_macro_model_none_with_macros() {
        let macros = vec![empty_vec_macro()];
        let sources = ["src/lib.ix".to_owned()];
        let mut input = sample_input(&macros, &[], &sources);
        input.macro_model = MacroModel::None;
        assert!(build_library(&input).is_err());
    }

    #[test]
    fn rejects_corrupted_macro_table_hash() {
        let macros = vec![empty_vec_macro()];
        let sources = ["src/lib.ix".to_owned()];
        let input = sample_input(&macros, &[], &sources);
        let bytes = build_library(&input).unwrap();

        // 解出三个条目；篡改 manifest 中的 hash 后重新打包，读回必须拒绝。
        let (manifest_bytes, macros_bytes, sources_bytes) = {
            let mut archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
            let mut m = Vec::new();
            archive.by_name(MANIFEST_NAME).unwrap().read_to_end(&mut m).unwrap();
            let mut c = Vec::new();
            archive.by_name(MACROS_NAME).unwrap().read_to_end(&mut c).unwrap();
            let mut s = Vec::new();
            archive.by_name(SOURCES_NAME).unwrap().read_to_end(&mut s).unwrap();
            (m, c, s)
        };
        let mut manifest = String::from_utf8(manifest_bytes).unwrap();
        let needle = "hash = \"";
        let start = manifest.find(needle).expect("manifest 应含 hash 字段") + needle.len();
        let end = start + manifest[start..].find('"').unwrap();
        manifest.replace_range(start..end, "deadbeefdeadbeef");

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut cursor);
            let options: FileOptions<'_, ()> = FileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .last_modified_time(DateTime::default());
            for (name, data) in [
                (MANIFEST_NAME, manifest.as_bytes()),
                (MACROS_NAME, macros_bytes.as_slice()),
                (SOURCES_NAME, sources_bytes.as_slice()),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        assert!(read_library(&cursor.into_inner()).is_err());
    }

    #[test]
    fn rejects_package_name_inconsistent_with_export_prefix() {
        // 只改 manifest 的 [package].name（保留所有条目、hash 不变）：读回必须以
        // “损坏/篡改”措辞拒绝，区别于普通符号冲突。
        let macros = vec![empty_vec_macro()];
        let exports = vec!["mylib::helper".to_owned()];
        let sources = ["src/lib.ix".to_owned()];
        let input = sample_input(&macros, &exports, &sources);
        let bytes = build_library(&input).unwrap();

        let (manifest_bytes, macros_bytes, sources_bytes) = {
            let mut archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
            let mut m = Vec::new();
            archive.by_name(MANIFEST_NAME).unwrap().read_to_end(&mut m).unwrap();
            let mut c = Vec::new();
            archive.by_name(MACROS_NAME).unwrap().read_to_end(&mut c).unwrap();
            let mut s = Vec::new();
            archive.by_name(SOURCES_NAME).unwrap().read_to_end(&mut s).unwrap();
            (m, c, s)
        };
        let manifest = String::from_utf8(manifest_bytes)
            .unwrap()
            .replace("name = \"mylib\"", "name = \"evil\"");
        assert!(manifest.contains("name = \"evil\""));

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut cursor);
            let options: FileOptions<'_, ()> = FileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .last_modified_time(DateTime::default());
            for (name, data) in [
                (MANIFEST_NAME, manifest.as_bytes()),
                (MACROS_NAME, macros_bytes.as_slice()),
                (SOURCES_NAME, sources_bytes.as_slice()),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        let err = read_library(&cursor.into_inner()).unwrap_err();
        assert!(
            err.message.contains("库包声明名与导出前缀不一致，可能已损坏/被篡改"),
            "{}",
            err.message
        );
    }
}
