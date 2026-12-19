//! 字符串内建的宿主侧纯字节计算（与 injex-interp::str_builtins 逐字对齐）。
//!
//! 语义按 `docs/STRING_API_DESIGN.md` 用户拍板：UTF-8 字节序列、索引按字节、
//! `Vec<u8>` 互转不校验、越界/解析失败返回 Err（由调用方写 ERR 错误槽）、
//! `str_find` 未命中 -1、f64 格式化固定 6 位。
//!
//! 本模块只做字节运算，不接触 wasm 线性内存；结果通过 `StrResult` 交回注册层写槽。

use injex_std::{MAX_STR_SLOT, MAX_STR_VEC_SEGMENTS};

/// 宿主侧字符串内建结果：区分写入 string 槽 / i32 / i64 / f64 / u8 值。
#[derive(Debug, Clone, PartialEq)]
pub enum StrResult {
    Str(Vec<u8>),
    I32(i32),
    I64(i64),
    F64(f64),
    U8(u8),
    /// `str_bytes`：Vec<u8> 元素字节。
    VecBytes(Vec<u8>),
    /// `str_split`：Vec<string>，每个元素是一个独立 string 槽内容。
    VecStrings(Vec<Vec<u8>>),
}

/// wasm string 槽内容容量（长度字段在偏移 252），与 codegen/runtime 共享。
pub const STR_SLOT_CAPACITY: usize = MAX_STR_SLOT;

/// 从字节槽内容取 string 参数（这里已是 `&[u8]`，仅做类型边界检查占位）。
fn bytes_arg<'a>(args: &'a [Vec<u8>], idx: usize, name: &str) -> Result<&'a [u8], String> {
    args.get(idx)
        .map(|v| v.as_slice())
        .ok_or_else(|| format!("内建函数 '{}' 缺少第 {} 个 string 参数", name, idx + 1))
}

fn i32_arg(args: &[i32], idx: usize, name: &str) -> Result<i64, String> {
    args.get(idx)
        .map(|v| *v as i64)
        .ok_or_else(|| format!("内建函数 '{}' 缺少第 {} 个 i32 参数", name, idx + 1))
}

fn i64_arg(args: &[i64], idx: usize, name: &str) -> Result<i64, String> {
    args.get(idx)
        .copied()
        .ok_or_else(|| format!("内建函数 '{}' 缺少第 {} 个 i64 参数", name, idx + 1))
}

/// 执行一个字符串内建。
///
/// `sargs` 为 string 字节参数，`iargs` 为 i32 参数，`i64args` 为 i64 参数，`fargs` 为 f64 参数。
/// 具体 callee 用哪些参数由注册层按签名填好，本函数按下标取用。
pub fn call(
    name: &str,
    sargs: &[Vec<u8>],
    iargs: &[i32],
    i64args: &[i64],
    fargs: &[f64],
) -> Result<StrResult, String> {
    match name {
        "strlen" => Ok(StrResult::I32(bytes_arg(sargs, 0, name)?.len() as i32)),

        "str_at" => {
            let bytes = bytes_arg(sargs, 0, name)?;
            let i = i32_arg(iargs, 0, name)?;
            if i < 0 || i as usize >= bytes.len() {
                return Err(format!("str_at 下标 {} 越界（长度 {}）", i, bytes.len()));
            }
            Ok(StrResult::U8(bytes[i as usize]))
        }

        "str_slice" => {
            let bytes = bytes_arg(sargs, 0, name)?;
            let a = i32_arg(iargs, 0, name)?;
            let b = i32_arg(iargs, 1, name)?;
            if a < 0 || b < a || b as usize > bytes.len() {
                return Err(format!(
                    "str_slice 区间 [{}, {}) 越界（长度 {}）",
                    a,
                    b,
                    bytes.len()
                ));
            }
            Ok(StrResult::Str(bytes[a as usize..b as usize].to_vec()))
        }

        "str_find" => {
            let bytes = bytes_arg(sargs, 0, name)?;
            let sub = bytes_arg(sargs, 1, name)?;
            let pos = if sub.is_empty() {
                0
            } else if sub.len() > bytes.len() {
                usize::MAX
            } else {
                bytes
                    .windows(sub.len())
                    .position(|w| w == sub)
                    .unwrap_or(usize::MAX)
            };
            Ok(StrResult::I32(if pos == usize::MAX { -1 } else { pos as i32 }))
        }

        "str_split" => {
            let bytes = bytes_arg(sargs, 0, name)?;
            let sep = bytes_arg(sargs, 1, name)?;
            if sep.is_empty() {
                return Err("str_split 分隔符不能为空串".to_owned());
            }
            let mut parts: Vec<Vec<u8>> = Vec::new();
            let mut start = 0usize;
            while start + sep.len() <= bytes.len() {
                match bytes[start..].windows(sep.len()).position(|w| w == sep) {
                    Some(rel) => {
                        let at = start + rel;
                        parts.push(bytes[start..at].to_vec());
                        start = at + sep.len();
                    }
                    None => break,
                }
            }
            parts.push(bytes[start..].to_vec());
            if parts.len() > MAX_STR_VEC_SEGMENTS {
                return Err(format!(
                    "str_split 结果 {} 段超过固定结果区上限 {}",
                    parts.len(),
                    MAX_STR_VEC_SEGMENTS
                ));
            }
            for part in &parts {
                if part.len() > STR_SLOT_CAPACITY {
                    return Err(format!(
                        "str_split 单段长度 {} 超过 string 槽上限 {}",
                        part.len(),
                        STR_SLOT_CAPACITY
                    ));
                }
            }
            Ok(StrResult::VecStrings(parts))
        }

        "str_bytes" => Ok(StrResult::VecBytes(bytes_arg(sargs, 0, name)?.to_vec())),

        "str_trim" => {
            let bytes = bytes_arg(sargs, 0, name)?;
            let is_ws = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c);
            let mut lo = 0usize;
            let mut hi = bytes.len();
            while lo < hi && is_ws(bytes[lo]) {
                lo += 1;
            }
            while hi > lo && is_ws(bytes[hi - 1]) {
                hi -= 1;
            }
            Ok(StrResult::Str(bytes[lo..hi].to_vec()))
        }

        "parse_i32" => parse_int::<i32>(bytes_arg(sargs, 0, name)?, "parse_i32").map(StrResult::I32),
        "parse_i64" => parse_int::<i64>(bytes_arg(sargs, 0, name)?, "parse_i64").map(StrResult::I64),
        "parse_f64" => {
            let s = as_utf8(bytes_arg(sargs, 0, name)?, "parse_f64")?;
            reject_prefix_space(s, "parse_f64")?;
            s.parse::<f64>()
                .map(StrResult::F64)
                .map_err(|_| format!("parse_f64 无法解析: '{}'", s))
        }

        "to_string_i32" => Ok(StrResult::Str(
            i32_arg(iargs, 0, name)?.to_string().into_bytes(),
        )),
        "to_string_i64" => Ok(StrResult::Str(
            i64_arg(i64args, 0, name)?.to_string().into_bytes(),
        )),
        "to_string_u8" => Ok(StrResult::Str(
            i32_arg(iargs, 0, name)?.to_string().into_bytes(),
        )),
        "to_string_f64" => {
            let v = fargs.first().copied().ok_or_else(|| "to_string_f64 缺少参数".to_owned())?;
            Ok(StrResult::Str(format!("{:.6}", v).into_bytes()))
        }
        "to_string_bool" => {
            let v = i32_arg(iargs, 0, name)? != 0;
            Ok(StrResult::Str(v.to_string().into_bytes()))
        }

        "str_escape" => {
            let bytes = bytes_arg(sargs, 0, name)?;
            let mut out: Vec<u8> = Vec::new();
            for b in bytes {
                match *b {
                    b'\n' => out.extend_from_slice(b"\\n"),
                    b'\t' => out.extend_from_slice(b"\\t"),
                    b'\r' => out.extend_from_slice(b"\\r"),
                    b'"' => out.extend_from_slice(b"\\\""),
                    b'\\' => out.extend_from_slice(b"\\\\"),
                    _ => out.push(*b),
                }
            }
            Ok(StrResult::Str(out))
        }

        "str_unescape" => {
            let bytes = bytes_arg(sargs, 0, name)?;
            let mut out: Vec<u8> = Vec::new();
            let mut i = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i >= bytes.len() {
                        return Err("str_unescape 末尾转义不完整".to_owned());
                    }
                    match bytes[i] {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        other => {
                            return Err(format!(
                                "str_unescape 不支持的转义序列 '\\{}'",
                                other as char
                            ))
                        }
                    }
                } else {
                    out.push(bytes[i]);
                }
                i += 1;
            }
            Ok(StrResult::Str(out))
        }

        "str_from_bytes" => {
            let bytes = bytes_arg(sargs, 0, name)?;
            if bytes.len() > STR_SLOT_CAPACITY {
                return Err(format!(
                    "str_from_bytes 长度 {} 超过 string 槽上限 {}",
                    bytes.len(),
                    STR_SLOT_CAPACITY
                ));
            }
            Ok(StrResult::Str(bytes.to_vec()))
        }

        _ => Err(format!("未知的字符串内建 '{}'", name)),
    }
}

fn as_utf8<'a>(bytes: &'a [u8], name: &str) -> Result<&'a str, String> {
    std::str::from_utf8(bytes).map_err(|_| format!("{} 输入含非法 UTF-8 字节", name))
}

fn reject_prefix_space(s: &str, name: &str) -> Result<(), String> {
    if s.starts_with('+') || s.starts_with(char::is_whitespace) || s.ends_with(char::is_whitespace) {
        Err(format!("{} 不接受首尾空白或 '+' 前缀: '{}'", name, s))
    } else {
        Ok(())
    }
}

fn parse_int<T: std::str::FromStr>(bytes: &[u8], name: &str) -> Result<T, String> {
    let s = as_utf8(bytes, name)?;
    reject_prefix_space(s, name)?;
    s.parse::<T>()
        .map_err(|_| format!("{} 无法解析: '{}'", name, s))
}
