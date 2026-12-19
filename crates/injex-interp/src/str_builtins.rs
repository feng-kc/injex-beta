//! 字符串内建函数的纯字节语义实现（供解释器分派调用）。
//!
//! 语义按 `docs/STRING_API_DESIGN.md` 用户拍板：
//! - string 是 UTF-8 **字节序列**，索引 / 切片一律按字节；
//! - `Vec<u8>` ↔ string 零成本互转（不做 UTF-8 校验，字节即有效）；
//! - 越界 / 解析失败 / 非法转义返回 `Err(message)`，由解释层转成可 catch 的
//!   `InvalidArgument` 异常；
//! - `str_find` 未命中返回 `-1`，不报错。
//!
//! 本模块只处理 `Value` 到标量的提取与字节运算，不接触异常槽 —— 异常语义由
//! `Interp::eval` 的调用点统一处理，保证与 symbiosis 失败路径一致。

use super::Value;
use std::rc::Rc;
use std::cell::RefCell;

use injex_std::{MAX_STR_SLOT, MAX_STR_VEC_SEGMENTS};

/// wasm/native string 槽的内容容量；Vec<string> 分段与 Vec<u8>→string 都按此上限校验。
const STR_SLOT_CAPACITY: usize = MAX_STR_SLOT;

/// 提取 string 参数的字节序列。
fn bytes_arg(v: Option<&Value>, name: &str) -> Result<Vec<u8>, String> {
    match v {
        Some(Value::Str(s)) => Ok(s.as_bytes().to_vec()),
        Some(other) => Err(format!(
            "内建函数 '{}' 需要 string 参数，发现 {}",
            name,
            other.type_name()
        )),
        None => Err(format!("内建函数 '{}' 缺少 string 参数", name)),
    }
}

fn checked_str(bytes: Vec<u8>, name: &str) -> Result<String, String> {
    if bytes.len() > STR_SLOT_CAPACITY {
        return Err(format!(
            "{} 结果长度 {} 超过 string 槽上限 {}",
            name,
            bytes.len(),
            STR_SLOT_CAPACITY
        ));
    }
    Ok(bytes_to_string(&bytes))
}

/// 提取 i32（解释器用 Value::Int 承载 i32/i64 语义）。
fn int_arg(v: Option<&Value>, name: &str) -> Result<i64, String> {
    match v {
        Some(Value::Int(n)) | Some(Value::I64(n)) => Ok(*n),
        Some(other) => Err(format!(
            "内建函数 '{}' 需要 i32 参数，发现 {}",
            name,
            other.type_name()
        )),
        None => Err(format!("内建函数 '{}' 缺少 i32 参数", name)),
    }
}

/// 从字节序列构造 string。拍板选 A（字节即有效、不校验 UTF-8），因此这里
/// 用 `from_utf8_lossy` 仅作为 runtime 侧的安全兜底：合法 UTF-8 原样返回；
/// 非法字节替换为 U+FFFD，避免 Rust `String` 持有非法序列导致未定义行为。
/// 语言语义上这些字节仍被视为有效，替换只影响显示形态。
fn bytes_to_string(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap_or_else(|_| String::from_utf8_lossy(bytes).into_owned())
}

/// 执行一个字符串内建。返回 `Ok(Value)` 或 `Err(消息)`。
///
/// `name` 为源码名（`strlen` 等）或 `to_string` 改写后的具体名（`to_string_i32` 等）。
pub fn call(name: &str, args: &[Value]) -> Result<Value, String> {
    match name {
        "strlen" => Ok(Value::Int(bytes_arg(args.first(), name)?.len() as i64)),

        "str_at" => {
            let bytes = bytes_arg(args.first(), name)?;
            let i = int_arg(args.get(1), name)?;
            if i < 0 || i as usize >= bytes.len() {
                return Err(format!(
                    "str_at 下标 {} 越界（长度 {}）",
                    i,
                    bytes.len()
                ));
            }
            Ok(Value::U8(bytes[i as usize]))
        }

        "str_slice" => {
            let bytes = bytes_arg(args.first(), name)?;
            let a = int_arg(args.get(1), name)?;
            let b = int_arg(args.get(2), name)?;
            if a < 0 || b < a || b as usize > bytes.len() {
                return Err(format!(
                    "str_slice 区间 [{}, {}) 越界（长度 {}）",
                    a,
                    b,
                    bytes.len()
                ));
            }
            checked_str(bytes[a as usize..b as usize].to_vec(), name).map(Value::Str)
        }

        // 朴素字节查找，返回首次出现的字节下标；sub 为空时约定返回 0。
        "str_find" => {
            let bytes = bytes_arg(args.first(), name)?;
            let sub = bytes_arg(args.get(1), name)?;
            let pos = if sub.is_empty() {
                0
            } else if sub.len() > bytes.len() {
                usize::MAX
            } else {
                bytes
                    .windows(sub.len())
                    .position(|w| w == sub.as_slice())
                    .unwrap_or(usize::MAX)
            };
            Ok(Value::Int(if pos == usize::MAX { -1 } else { pos as i64 }))
        }

        "str_split" => {
            let bytes = bytes_arg(args.first(), name)?;
            let sep = bytes_arg(args.get(1), name)?;
            if sep.is_empty() {
                return Err("str_split 分隔符不能为空串".to_owned());
            }
            let mut parts: Vec<Value> = Vec::new();
            let mut start = 0usize;
            while start + sep.len() <= bytes.len() {
                match bytes[start..]
                    .windows(sep.len())
                    .position(|w| w == sep.as_slice())
                {
                    Some(rel) => {
                        let at = start + rel;
                        parts.push(Value::Str(bytes_to_string(&bytes[start..at])));
                        start = at + sep.len();
                    }
                    None => break,
                }
            }
            parts.push(Value::Str(bytes_to_string(&bytes[start..])));
            if parts.len() > MAX_STR_VEC_SEGMENTS {
                return Err(format!(
                    "str_split 结果 {} 段超过固定结果区上限 {}",
                    parts.len(),
                    MAX_STR_VEC_SEGMENTS
                ));
            }
            for part in &parts {
                if let Value::Str(s) = part {
                    if s.len() > STR_SLOT_CAPACITY {
                        return Err(format!(
                            "str_split 单段长度 {} 超过 string 槽上限 {}",
                            s.len(),
                            STR_SLOT_CAPACITY
                        ));
                    }
                }
            }
            Ok(Value::Vec(Rc::new(RefCell::new(parts))))
        }

        // 去除首尾 ASCII 空白（与拍板 §2 的 ASCII 空白口径一致）。
        "str_trim" => {
            let bytes = bytes_arg(args.first(), name)?;
            let is_ws = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c);
            let mut lo = 0usize;
            let mut hi = bytes.len();
            while lo < hi && is_ws(bytes[lo]) {
                lo += 1;
            }
            while hi > lo && is_ws(bytes[hi - 1]) {
                hi -= 1;
            }
            checked_str(bytes[lo..hi].to_vec(), name).map(Value::Str)
        }

        "parse_i32" => {
            let s = String::from_utf8(bytes_arg(args.first(), name)?)
                .map_err(|_| "parse_i32 输入含非法 UTF-8 字节".to_owned())?;
            if s.starts_with('+') || s.starts_with(char::is_whitespace)
                || s.ends_with(char::is_whitespace)
            {
                return Err(format!("parse_i32 不接受首尾空白或 '+' 前缀: '{}'", s));
            }
            s.parse::<i32>()
                .map(|v| Value::Int(v as i64))
                .map_err(|_| format!("parse_i32 无法解析: '{}'", s))
        }

        "parse_i64" => {
            let s = String::from_utf8(bytes_arg(args.first(), name)?)
                .map_err(|_| "parse_i64 输入含非法 UTF-8 字节".to_owned())?;
            if s.starts_with('+') || s.starts_with(char::is_whitespace)
                || s.ends_with(char::is_whitespace)
            {
                return Err(format!("parse_i64 不接受首尾空白或 '+' 前缀: '{}'", s));
            }
            s.parse::<i64>()
                .map(Value::I64)
                .map_err(|_| format!("parse_i64 无法解析: '{}'", s))
        }

        "parse_f64" => {
            let s = String::from_utf8(bytes_arg(args.first(), name)?)
                .map_err(|_| "parse_f64 输入含非法 UTF-8 字节".to_owned())?;
            if s.starts_with('+') || s.starts_with(char::is_whitespace)
                || s.ends_with(char::is_whitespace)
            {
                return Err(format!("parse_f64 不接受首尾空白或 '+' 前缀: '{}'", s));
            }
            s.parse::<f64>()
                .map(Value::F64)
                .map_err(|_| format!("parse_f64 无法解析: '{}'", s))
        }

        // to_string 具体名：格式化不抛异常；f64 固定 6 位与 print 逐字节对齐。
        // 解释器直接按 AST 分派，源码名 `to_string` 需按实参实际类型选择格式化；
        // IR/native/wasm 侧已在 lowering 时改写为具体 callee。
        "to_string" => match args.first() {
            Some(Value::Int(n)) | Some(Value::I64(n)) => Ok(Value::Str(n.to_string())),
            Some(Value::U8(n)) => Ok(Value::Str(n.to_string())),
            Some(Value::F64(n)) => Ok(Value::Str(format!("{:.6}", n))),
            Some(Value::Bool(b)) => Ok(Value::Str(b.to_string())),
            Some(other) => Err(format!("to_string 不支持类型 {}", other.type_name())),
            None => Err("to_string 缺少参数".to_owned()),
        },
        "to_string_i32" => match args.first() {
            Some(Value::Int(n)) => Ok(Value::Str(n.to_string())),
            Some(other) => Err(format!("to_string 不支持类型 {}", other.type_name())),
            None => Err("to_string 缺少参数".to_owned()),
        },
        "to_string_i64" => match args.first() {
            Some(Value::I64(n)) => Ok(Value::Str(n.to_string())),
            Some(other) => Err(format!("to_string 不支持类型 {}", other.type_name())),
            None => Err("to_string 缺少参数".to_owned()),
        },
        "to_string_u8" => match args.first() {
            Some(Value::U8(n)) => Ok(Value::Str(n.to_string())),
            Some(other) => Err(format!("to_string 不支持类型 {}", other.type_name())),
            None => Err("to_string 缺少参数".to_owned()),
        },
        "to_string_f64" => match args.first() {
            Some(Value::F64(n)) => Ok(Value::Str(format!("{:.6}", n))),
            Some(other) => Err(format!("to_string 不支持类型 {}", other.type_name())),
            None => Err("to_string 缺少参数".to_owned()),
        },
        "to_string_bool" => match args.first() {
            Some(Value::Bool(b)) => Ok(Value::Str(b.to_string())),
            Some(other) => Err(format!("to_string 不支持类型 {}", other.type_name())),
            None => Err("to_string 缺少参数".to_owned()),
        },

        // 转义 / 反转义：仅字面量现有的 5 种转义（\n \t \r \" \\），本轮不引入 \u{}。
        "str_escape" => {
            let bytes = bytes_arg(args.first(), name)?;
            // 字节级累积：非特殊字节原样保留，避免 `b as char` 破坏 UTF-8 多字节序列。
            let mut out: Vec<u8> = Vec::new();
            for b in bytes {
                match b {
                    b'\n' => out.extend_from_slice(b"\\n"),
                    b'\t' => out.extend_from_slice(b"\\t"),
                    b'\r' => out.extend_from_slice(b"\\r"),
                    b'"' => out.extend_from_slice(b"\\\""),
                    b'\\' => out.extend_from_slice(b"\\\\"),
                    _ => out.push(b),
                }
            }
            checked_str(out, name).map(Value::Str)
        }

        "str_unescape" => {
            let bytes = bytes_arg(args.first(), name)?;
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
            checked_str(out, name).map(Value::Str)
        }

        "str_bytes" => {
            let bytes = bytes_arg(args.first(), name)?;
            Ok(Value::Vec(Rc::new(RefCell::new(
                bytes.into_iter().map(Value::U8).collect(),
            ))))
        }

        "str_from_bytes" => {
            let bytes = match args.first() {
                Some(Value::Vec(items)) => {
                    let mut out = Vec::with_capacity(items.borrow().len());
                    for item in items.borrow().iter() {
                        match item {
                            Value::U8(b) => out.push(*b),
                            other => {
                                return Err(format!(
                                    "str_from_bytes 需要 Vec<u8>，发现元素 {}",
                                    other.type_name()
                                ))
                            }
                        }
                    }
                    out
                }
                Some(other) => {
                    return Err(format!(
                        "str_from_bytes 需要 Vec<u8>，发现 {}",
                        other.type_name()
                    ))
                }
                None => return Err("str_from_bytes 缺少参数".to_owned()),
            };
            if bytes.len() > STR_SLOT_CAPACITY {
                return Err(format!(
                    "str_from_bytes 长度 {} 超过 string 槽上限 {}",
                    bytes.len(),
                    STR_SLOT_CAPACITY
                ));
            }
            Ok(Value::Str(bytes_to_string(&bytes)))
        }

        _ => Err(format!("未知的字符串内建函数 '{}'", name)),
    }
}
