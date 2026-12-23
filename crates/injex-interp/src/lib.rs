//! Injex 树遍历解释器（v0.1）。
//!
//! 直接遍历 AST 执行，支持变量、函数、条件、循环与内置 `print`。
//! `use` 语句在语法层接受但运行时忽略（注入语法 v0.1 不实现）。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

pub use injex_lexer::Position;
use injex_parser::{
    BinOp, Block, Expr, ExprKind, FnDecl, Item, Program, Stmt, StructDef, Type as AstType, UnOp,
};
pub use injex_std::{PermissionSet, ProcessInfo};
use injex_std::{Error as StdError, HostContext, Result as StdResult};

mod str_builtins;

/// 内部标记：RuntimeError 携带该消息时表示有一个 Injex 异常待传播，值在 `pending_throw` 中。
const THROW_MARKER: &str = "\0injex-throw\0";

/// 运行时错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeError {
    /// 错误位置。
    pub pos: Position,
    /// 错误描述。
    pub message: String,
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "运行时错误 at {}: {}", self.pos, self.message)
    }
}

/// 运行时值。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// 整数。
    Int(i64),
    /// 8 位无符号整数。
    U8(u8),
    /// 64 位整数。
    I64(i64),
    /// 64 位浮点；打印统一为固定 6 位小数。
    F64(f64),
    /// 布尔值。
    Bool(bool),
    /// 字符串。
    Str(String),
    /// 结构体实例（按声明顺序的槽位向量；字段名经 struct 定义映射为索引）。
    Struct(String, Vec<Value>),
    /// 动态数组（引用语义：多个变量共享同一底层数据）。
    Vec(Rc<RefCell<Vec<Value>>>),
    /// 无返回值。
    Void,
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Int(v) => write!(f, "{}", v),
            Value::U8(v) => write!(f, "{}", v),
            Value::I64(v) => write!(f, "{}", v),
            Value::F64(v) => write!(f, "{:.6}", v),
            Value::Bool(v) => write!(f, "{}", v),
            Value::Str(v) => write!(f, "{}", v),
            Value::Vec(items) => {
                let vals: Vec<_> = items.borrow().iter().map(ToString::to_string).collect();
                write!(f, "[{}]", vals.join(", "))
            }
            Value::Struct(name, slots) => {
                write!(f, "{} {{", name)?;
                for (i, v) in slots.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", v)?;
                }
                write!(f, "}}")
            }
            Value::Void => write!(f, "void"),
        }
    }
}

impl Value {
    fn type_name(&self) -> String {
        match self {
            Value::Int(_) => "i32".to_owned(),
            Value::U8(_) => "u8".to_owned(),
            Value::I64(_) => "i64".to_owned(),
            Value::F64(_) => "f64".to_owned(),
            Value::Bool(_) => "bool".to_owned(),
            Value::Str(_) => "string".to_owned(),
            Value::Struct(name, _) => name.clone(),
            Value::Vec(_) => "Vec".to_owned(),
            Value::Void => "void".to_owned(),
        }
    }
}

/// 语句执行后的控制流。
enum Flow {
    Normal,
    Return(Value),
    /// 正在传播的 Injex 异常。
    Throw(Value),
    /// 普通运行时错误（非 Injex 异常）。
    Error(RuntimeError),
}

/// 解释器的一个作用域。
type Scope = HashMap<String, Value>;

/// 树遍历解释器。
pub struct Interpreter {
    funcs: HashMap<String, FnDecl>,
    /// 外部函数名：解释器不承诺调用，命中时给事实性诊断。
    externs: HashSet<String>,
    structs: HashMap<String, StructDef>,
    /// 规范布局注册表；`size_of()` 与字段槽位索引的唯一来源。
    struct_infos: Vec<injex_ir::StructInfo>,
    /// 自创标量注册表：逻辑 bit 宽 → `size_of` 与字面量掩码。
    custom_scalars: Vec<injex_ir::CustomScalarInfo>,
    globals: Scope,
    /// `const` 声明的全局名集合；赋值时拒绝。
    const_globals: HashSet<String>,
    output: Vec<String>,
    /// symbiosis 宿主上下文（权限 + 句柄表）。默认全拒绝。
    host: HostContext,
    /// 正在传播的 Injex 异常（与 THROW_MARKER 配合，避免改动所有 RuntimeError 构造点）。
    pending_throw: Option<Value>,
    /// caller() 当前帧的直接调用者名；由调用点静态注入，不做运行时栈反射。
    caller_name: String,
    /// 当前执行函数名，供调用点注入直接调用者名。
    current_fn: String,
    /// 当前函数是否为源码库包装函数：调用点应转发其收到的 caller 名。
    current_forwarding: bool,
}

impl Interpreter {
    /// 从 AST 构造解释器：收集函数定义并初始化全局变量（symbiosis 默认全拒绝）。
    pub fn new(program: &Program) -> Result<Self, RuntimeError> {
        Self::with_permissions(program, PermissionSet::deny_all())
    }

    /// 从 AST 构造解释器，并指定 symbiosis 权限集合。
    pub fn with_permissions(
        program: &Program,
        permissions: PermissionSet,
    ) -> Result<Self, RuntimeError> {
        let mut funcs = HashMap::new();
        for item in &program.items {
            if let Item::Fn(f) = item {
                if funcs.insert(f.name.clone(), f.clone()).is_some() {
                    return Err(RuntimeError {
                        pos: f.pos,
                        message: format!("函数 '{}' 重复定义", f.name),
                    });
                }
            }
        }
        // impl 方法注册为普通函数（名字已修饰），self 参数解析为所属 struct 类型。
        for item in &program.items {
            if let Item::Impl(block) = item {
                for m in &block.methods {
                    let mut method = m.clone();
                    method.name = injex_parser::mangle_method(&block.type_name, &m.name);
                    for p in &mut method.params {
                        if p.ty == AstType::SelfType {
                            p.ty = AstType::Named(block.type_name.clone());
                        }
                    }
                    if funcs.insert(method.name.clone(), method.clone()).is_some() {
                        return Err(RuntimeError {
                            pos: method.pos,
                            message: format!("方法 '{}' 与函数重名", method.name),
                        });
                    }
                }
            }
        }

        let externs: HashSet<String> = program
            .items
            .iter()
            .filter_map(|item| match item {
                Item::ExternFn(f) => Some(f.name.clone()),
                _ => None,
            })
            .collect();

        let mut structs = HashMap::new();
        for item in &program.items {
            if let Item::Struct(def) = item {
                structs.insert(def.name.clone(), def.clone());
            }
        }

        // 规范布局失败不阻断解释执行（--no-typecheck 兼容）；只有真正求值 size_of 时才报错。
        let custom_scalars = injex_ir::collect_custom_scalar_infos(program).unwrap_or_default();
        let struct_infos =
            injex_ir::collect_struct_infos_with_customs(program, &custom_scalars).unwrap_or_default();
        let mut interp = Self {
            funcs,
            externs,
            structs,
            struct_infos,
            custom_scalars,
            globals: HashMap::new(),
            const_globals: HashSet::new(),
            output: Vec::new(),
            host: HostContext::new(permissions),
            pending_throw: None,
            caller_name: String::new(),
            current_fn: String::new(),
            current_forwarding: false,
        };
        for item in &program.items {
            if let Item::Var(v) = item {
                let value = interp.eval(&v.init)?;
                interp.globals.insert(v.name.clone(), value);
                if v.is_const {
                    interp.const_globals.insert(v.name.clone());
                }
            }
        }
        Ok(interp)
    }

    /// 运行 `fn main()`，返回 `print` 产生的输出行。
    pub fn run(&mut self) -> Result<Vec<String>, RuntimeError> {
        let main = self.funcs.get("main").cloned().ok_or_else(|| RuntimeError {
            pos: Position::default(),
            message: "缺少入口函数 fn main()".to_owned(),
        })?;
        // 顶层入口没有调用者：caller() 在 main 中恒为空串。
        self.caller_name.clear();
        match self.call_user(&main, Vec::new()) {
            Ok(_) => Ok(self.output.clone()),
            Err(err) if err.message == THROW_MARKER => {
                let value = self.pending_throw.take().unwrap_or(Value::Void);
                Err(RuntimeError {
                    pos: Position::default(),
                    message: self.uncaught_message(&value),
                })
            }
            Err(err) => Err(err),
        }
    }

    fn lookup(&self, name: &str) -> Option<Value> {
        self.globals.get(name).cloned()
    }

    fn raise(&mut self, value: Value, pos: Position) -> RuntimeError {
        self.pending_throw = Some(value);
        RuntimeError { pos, message: THROW_MARKER.to_owned() }
    }

    fn eval_value(&mut self, expr: &Expr) -> Result<Value, Flow> {
        match self.eval(expr) {
            Ok(v) => Ok(v),
            Err(err) if err.message == THROW_MARKER => {
                let v = self.pending_throw.take().unwrap_or(Value::Void);
                Err(Flow::Throw(v))
            }
            Err(err) => Err(Flow::Error(err)),
        }
    }

    /// 字段名 -> 声明顺序槽位索引（struct 定义是唯一映射来源）。
    fn field_index(&self, type_name: &str, field: &str, pos: Position) -> Result<usize, RuntimeError> {
        let def = self.structs.get(type_name).ok_or_else(|| RuntimeError {
            pos,
            message: format!("未定义的 struct '{}'", type_name),
        })?;
        def.fields
            .iter()
            .position(|f| f.name == field)
            .ok_or_else(|| RuntimeError {
                pos,
                message: format!("struct '{}' 无字段 '{}'", type_name, field),
            })
    }

    fn uncaught_message(&self, value: &Value) -> String {
        match value {
            Value::Struct(name, slots) => {
                let msg = self
                    .field_index(name, "message", Position::default())
                    .ok()
                    .and_then(|i| slots.get(i))
                    .map(|v| match v {
                        Value::Str(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default();
                format!("Uncaught {}: {}", name, msg)
            }
            other => format!("Uncaught {}", other.type_name()),
        }
    }

    fn is_struct_subclass(&self, actual: &str, expected: &str) -> bool {
        let mut current = Some(actual.to_owned());
        while let Some(name) = current {
            if name == expected {
                return true;
            }
            current = self.structs.get(&name).and_then(|def| def.parent.clone());
        }
        false
    }

    fn is_error_subclass(&self, actual: &str, expected: &str) -> bool {
        expected == "Error" || self.is_struct_subclass(actual, expected)
    }

    fn std_error_value(err: StdError) -> Value {
        let class = match &err {
            StdError::PermissionDenied { .. } => "PermissionDenied",
            StdError::ProcessNotFound { .. } => "ProcessNotFound",
            StdError::InvalidHandle { .. } => "InvalidHandle",
            StdError::NotImplemented { .. } => "NotImplemented",
            StdError::UnsupportedPlatform { .. } => "UnsupportedPlatform",
            StdError::Io(_) => "Io",
            StdError::InvalidArgument(_) => "InvalidArgument",
        };
        let text = err.to_string();
        let prefix = format!("{}: ", class);
        let message = text.strip_prefix(&prefix).unwrap_or(&text).to_owned();
        // Error.message 是 prelude 中 Error 的首字段，子类继承后被平铺到索引 0。
        Value::Struct(class.to_owned(), vec![Value::Str(message)])
    }

    /// 将更新后的 struct 写回其存储位置（当前仅支持变量路径，嵌套字段需逐层展开）。
    fn assign_field(&mut self, target: &Expr, value: Value, pos: Position) -> Result<(), RuntimeError> {
        match &target.kind {
            ExprKind::Var(name) => {
                if !self.globals.contains_key(name) {
                    return Err(RuntimeError {
                        pos,
                        message: format!("未定义的变量 '{}'", name),
                    });
                }
                self.globals.insert(name.clone(), value);
                Ok(())
            }
            ExprKind::FieldAccess { object, field } => {
                let mut parent = self.eval(object)?;
                match &mut parent {
                    Value::Struct(type_name, slots) => {
                        let idx = self.field_index(type_name, field, pos)?;
                        if let Some(slot) = slots.get_mut(idx) {
                            *slot = value;
                        } else {
                            return Err(RuntimeError {
                                pos,
                                message: format!("struct '{}' 字段 '{}' 槽位越界", type_name, field),
                            });
                        }
                    }
                    other => {
                        return Err(RuntimeError {
                            pos,
                            message: format!("字段赋值需要 struct 值，发现 {}", other.type_name()),
                        });
                    }
                }
                self.assign_field(object, parent, pos)
            }
            _ => Err(RuntimeError {
                pos,
                message: "字段赋值的目标路径非法".to_owned(),
            }),
        }
    }

    fn call_user(&mut self, f: &FnDecl, args: Vec<Value>) -> Result<Value, RuntimeError> {
        if args.len() != f.params.len() {
            return Err(RuntimeError {
                pos: f.pos,
                message: format!(
                    "函数 '{}' 需要 {} 个参数，实际传入 {} 个",
                    f.name,
                    f.params.len(),
                    args.len()
                ),
            });
        }
        // 完整局部变量帧隔离：参数与函数体内所有 let / catch 绑定一并保存、返回后完整恢复。
        // 与 wasm 后端“全局变量在每个函数入口初始化为独立副本”语义一致（wasm.rs::encode_function）：
        // 调用期间写入的任何局部变量都不泄漏到调用方；仅 print 输出（self.output）与宿主副作用
        // （self.host）保留。Vec 值是 Rc 引用语义，快照只复制槽位映射，push/set 仍共享底层数据，
        // 因此被调函数对传入 Vec 的修改对调用方可见（json/yaml 源码库依赖此语义）。
        let saved_globals = self.globals.clone();
        let saved_consts = self.const_globals.clone();
        for (p, v) in f.params.iter().zip(args) {
            self.globals.insert(p.name.clone(), v);
        }
        let saved_fn = std::mem::replace(&mut self.current_fn, f.name.clone());
        let saved_forwarding =
            std::mem::replace(&mut self.current_forwarding, f.caller_forwarding);
        let flow = self.exec_block(&f.body);
        self.current_fn = saved_fn;
        self.current_forwarding = saved_forwarding;
        self.globals = saved_globals;
        self.const_globals = saved_consts;
        match flow {
            Flow::Normal => Ok(Value::Void),
            Flow::Return(v) => Ok(match &f.ret {
                Some(ty) => coerce_to_type(v, ty, f.pos, &self.custom_scalars)?,
                None => v,
            }),
            Flow::Throw(v) => Err(self.raise(v, f.pos)),
            Flow::Error(err) => Err(err),
        }
    }

    /// 调用 symbiosis 宿主函数（v0.3 结构化 API）。
    fn call_symbiosis(
        &mut self,
        name: &str,
        args: &[Value],
        pos: Position,
    ) -> Result<Value, RuntimeError> {
        let result: StdResult<Value> = match name {
            "host::list" => injex_std::host_list(&self.host).map(|procs| {
                let mut out = Vec::new();
                for p in procs {
                    // Process 声明顺序：pid, name。
                    out.push(Value::Struct(
                        "Process".to_owned(),
                        vec![Value::I64(p.pid as i64), Value::Str(p.name)],
                    ));
                }
                Value::Vec(Rc::new(RefCell::new(out)))
            }),
            "host::attach" => {
                let pid = as_i64(args.first(), pos)?;
                injex_std::host_attach(&mut self.host, pid as u32).map(handle_to_value)
            }
            "host::spawn" => {
                let path = as_str(args.first(), pos)?;
                injex_std::host_spawn(&mut self.host, &path).map(handle_to_value)
            }
            "__handle_stat" => {
                let id = handle_id(args.first(), pos)?;
                injex_std::handle_stat(&self.host, id).map(Value::Str)
            }
            "__handle_read" => {
                let id = handle_id(args.first(), pos)?;
                let addr = as_i64(args.get(1), pos)? as u64;
                let len = as_i64(args.get(2), pos)? as usize;
                injex_std::mem_read(&self.host, id, addr, len).map(|bytes| {
                    Value::Vec(Rc::new(RefCell::new(
                        bytes.into_iter().map(Value::U8).collect(),
                    )))
                })
            }
            "__handle_write" => {
                let id = handle_id(args.first(), pos)?;
                let addr = as_i64(args.get(1), pos)? as u64;
                let data = as_vec_bytes(args.get(2), pos)?;
                injex_std::mem_write(&self.host, id, addr, &data).map(|_| Value::Void)
            }
            "inject::library" => {
                let id = handle_id(args.first(), pos)?;
                let path = as_str(args.get(1), pos)?;
                injex_std::inject_library(&self.host, id, &path).map(|_| Value::Void)
            }
            "net::request" => {
                let url = as_str(args.first(), pos)?;
                injex_std::net_request(&self.host, &url).map(Value::Str)
            }
            _ => Err(injex_std::Error::InvalidArgument(format!(
                "未知的 symbiosis API '{}'",
                name
            ))),
        };
        match result {
            Ok(value) => Ok(value),
            Err(err) => {
                let value = Self::std_error_value(err);
                Err(self.raise(value, pos))
            }
        }
    }

    fn exec_block(&mut self, block: &Block) -> Flow {
        for stmt in &block.stmts {
            match self.exec_stmt(stmt) {
                Flow::Normal => {}
                flow => return flow,
            }
        }
        Flow::Normal
    }

    fn exec_stmt(&mut self, stmt: &Stmt) -> Flow {
        match stmt {
            Stmt::Let(decl) => {
                let value = match self.eval_value(&decl.init) {
                    Ok(v) => v,
                    Err(flow) => return flow,
                };
                let value = match coerce_to_type(value, &decl.ty, decl.pos, &self.custom_scalars) {
                    Ok(v) => v,
                    Err(e) => return Flow::Error(e),
                };
                // struct 为 Copy 语义：clone 保证后续字段赋值不别名。
                let value = match &value {
                    Value::Struct(_, _) => value.clone(),
                    _ => value,
                };
                // 局部 let 遮蔽同名全局 const 后，该名字在作用域内变为可变。
                self.const_globals.remove(&decl.name);
                self.globals.insert(decl.name.clone(), value);
                Flow::Normal
            }
            Stmt::Return { value, .. } => {
                let v = match value {
                    Some(expr) => match self.eval_value(expr) {
                        Ok(v) => v,
                        Err(flow) => return flow,
                    },
                    None => Value::Void,
                };
                Flow::Return(v)
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                pos,
            } => {
                let cv = match self.eval_value(cond) {
                    Ok(v) => v,
                    Err(flow) => return flow,
                };
                let branch = match cv {
                    Value::Bool(true) => Some(then),
                    Value::Bool(false) => otherwise.as_ref(),
                    other => {
                        return Flow::Error(RuntimeError {
                            pos: *pos,
                            message: format!("if 条件需要 bool，发现 {}", other.type_name()),
                        });
                    }
                };
                match branch {
                    Some(b) => self.exec_block(b),
                    None => Flow::Normal,
                }
            }
            Stmt::While { cond, body, pos } => loop {
                let cv = match self.eval_value(cond) {
                    Ok(v) => v,
                    Err(flow) => return flow,
                };
                match cv {
                    Value::Bool(true) => match self.exec_block(body) {
                        Flow::Normal => {}
                        flow => return flow,
                    },
                    Value::Bool(false) => return Flow::Normal,
                    other => {
                        return Flow::Error(RuntimeError {
                            pos: *pos,
                            message: format!("while 条件需要 bool，发现 {}", other.type_name()),
                        });
                    }
                }
            },
            Stmt::Throw { value, .. } => match self.eval_value(value) {
                Ok(v) => Flow::Throw(v),
                Err(flow) => flow,
            },
            Stmt::Try { body, catches, .. } => {
                match self.exec_block(body) {
                    Flow::Throw(value) => {
                        let name = value.type_name();
                        for clause in catches {
                            let AstType::Named(expected) = &clause.ty else {
                                continue;
                            };
                            if self.is_error_subclass(&name, expected) {
                                let old = self.globals.insert(clause.var.clone(), value.clone());
                                let flow = self.exec_block(&clause.body);
                                match old {
                                    Some(v) => {
                                        self.globals.insert(clause.var.clone(), v);
                                    }
                                    None => {
                                        self.globals.remove(&clause.var);
                                    }
                                }
                                return flow;
                            }
                        }
                        Flow::Throw(value)
                    }
                    other => other,
                }
            }
            Stmt::Expr(expr) => match self.eval_value(expr) {
                Ok(_) => Flow::Normal,
                Err(flow) => flow,
            },
        }
    }

    /// struct 无显式 `__fmt__` 时的默认格式：`{field: value, ...}`（与 IR 内联输出一致）。
    fn default_fmt_value(&self, value: &Value) -> String {
        match value {
            Value::Struct(name, slots) => {
                let names: Vec<String> = self
                    .structs
                    .get(name)
                    .map(|def| def.fields.iter().map(|f| f.name.clone()).collect())
                    .unwrap_or_default();
                let parts: Vec<String> = slots
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let key = names.get(i).cloned().unwrap_or_else(|| i.to_string());
                        format!("{}: {}", key, self.default_fmt_value(v))
                    })
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            other => other.to_string(),
        }
    }

    fn mask_scalar(bits: u32, signed: bool, value: i64) -> i64 {
        if bits >= 64 { return value; }
        let modulus = 1i128 << bits;
        let mut masked = (value as i128) & (modulus - 1);
        if signed && masked >= (1i128 << (bits - 1)) {
            masked -= modulus;
        }
        masked as i64
    }

    /// 自定义后缀字面量按逻辑位宽裁剪；>32 位物理承载为 i64。
    fn custom_value(&self, value: i64, suffix: &str, pos: Position) -> Result<Value, RuntimeError> {
        let Some(custom) = injex_ir::custom_by_suffix(&self.custom_scalars, suffix) else {
            return Err(RuntimeError {
                pos,
                message: format!("未定义的自创标量后缀 '{}'", suffix),
            });
        };
        let masked = custom.mask(value);
        Ok(if custom.bits > 32 { Value::I64(masked) } else { Value::Int(masked) })
    }

    fn eval(&mut self, expr: &Expr) -> Result<Value, RuntimeError> {
        match &expr.kind {
            ExprKind::MethodCall { .. } => Err(RuntimeError {
                pos: expr.pos,
                message: "方法调用未归一化：请检查 parser 校验".to_owned(),
            }),
            ExprKind::IntLit(v) => Ok(Value::Int(*v)),
            ExprKind::U8Lit(v) => Ok(Value::U8(*v)),
            ExprKind::I64Lit(v) => Ok(Value::I64(*v)),
            ExprKind::FloatLit(v) => Ok(Value::F64(*v)),
            ExprKind::WideStrLit(_) => Err(RuntimeError {
                pos: expr.pos,
                message: "宽字符串仅用于 native extern W 系列".to_owned(),
            }),
            ExprKind::NullPtr => Err(RuntimeError {
                pos: expr.pos,
                message: "null 仅用于 native extern 指针参数".to_owned(),
            }),
            // 自创标量字面量第①步按 i32 承载。
            ExprKind::CustomLit { value, suffix } => self.custom_value(*value, suffix, expr.pos),
            ExprKind::Cast { expr: inner, ty, src_scalar, dst_scalar, .. } => {
                let value = self.eval(inner)?;
                let raw = match value {
                    Value::Int(n) | Value::I64(n) => n,
                    Value::U8(n) => n as i64,
                    other => return Err(RuntimeError {
                        pos: expr.pos,
                        message: format!("as 不支持值类型 {}", other.type_name()),
                    }),
                };
                match (src_scalar, dst_scalar) {
                    (Some((bits, signed)), None) => {
                        let masked = Self::mask_scalar(*bits, *signed, raw);
                        match ty.as_ref() {
                            AstType::I32 => Ok(Value::Int(masked)),
                            AstType::U8 => Ok(Value::U8(masked as u8)),
                            AstType::I64 => Ok(Value::I64(masked)),
                            _ => Err(RuntimeError {
                                pos: expr.pos,
                                message: "as 仅支持内建整型(i32/u8/i64) ↔ 自创标量".to_owned(),
                            }),
                        }
                    }
                    (None, Some((bits, signed))) => {
                        let masked = Self::mask_scalar(*bits, *signed, raw);
                        Ok(if *bits > 32 { Value::I64(masked) } else { Value::Int(masked) })
                    }
                    (Some(from), Some(to)) => {
                        let masked = Self::mask_scalar(from.0, from.1, raw);
                        let out = Self::mask_scalar(to.0, to.1, masked);
                        Ok(if to.0 > 32 { Value::I64(out) } else { Value::Int(out) })
                    }
                    _ => Err(RuntimeError {
                        pos: expr.pos,
                        message: "as 仅支持内建整型(i32/u8/i64) ↔ 自创标量".to_owned(),
                    }),
                }
            }
            ExprKind::StrLit(s) => Ok(Value::Str(s.clone())),
            ExprKind::VecLiteral { items } => {
                let mut vals = Vec::new();
                for it in items { vals.push(self.eval(it)?); }
                Ok(Value::Vec(Rc::new(RefCell::new(vals))))
            }
            ExprKind::BoolLit(v) => Ok(Value::Bool(*v)),
            ExprKind::Var(name) => self.lookup(name).ok_or_else(|| RuntimeError {
                pos: expr.pos,
                message: if self.funcs.contains_key(name) {
                    "函数值仅 native 后端支持".to_owned()
                } else {
                    format!("未定义的变量 '{}'", name)
                },
            }),
            ExprKind::SizeOf(ty) => {
                if let AstType::Named(name) = &**ty {
                    if let Some(custom) = self.custom_scalars.iter().find(|c| c.name == *name) {
                        return Ok(Value::Int(custom.logical_bytes() as i64));
                    }
                }
                let size = injex_ir::ast_logical_size_with_customs(
                    ty,
                    &self.struct_infos,
                    &self.custom_scalars,
                )
                .ok_or_else(|| RuntimeError {
                    pos: expr.pos,
                    message: format!("size_of 不支持类型 '{}'", ty),
                })?;
                Ok(Value::Int(size as i64))
            }
            ExprKind::StructLiteral { name, fields } => {
                let def = self.structs.get(name).cloned().ok_or_else(|| RuntimeError {
                    pos: expr.pos,
                    message: format!("未定义的 struct 类型 '{}'", name),
                })?;
                if fields.len() != def.fields.len() {
                    return Err(RuntimeError {
                        pos: expr.pos,
                        message: format!(
                            "struct '{}' 需要 {} 个字段，实际提供 {} 个",
                            name,
                            def.fields.len(),
                            fields.len()
                        ),
                    });
                }
                let mut values = vec![Value::Void; def.fields.len()];
                for (fname, fexpr) in fields {
                    let idx = def.fields.iter().position(|f| f.name == *fname).ok_or_else(|| {
                        RuntimeError {
                            pos: expr.pos,
                            message: format!("struct '{}' 无字段 '{}'", name, fname),
                        }
                    })?;
                    let v = self.eval(fexpr)?;
                    let v = coerce_to_type(v, &def.fields[idx].ty, fexpr.pos, &self.custom_scalars)?;
                    values[idx] = v;
                }
                Ok(Value::Struct(name.clone(), values))
            }
            ExprKind::FieldAccess { object, field } => {
                let base = self.eval(object)?;
                match base {
                    Value::Struct(name, slots) => {
                        let idx = self.field_index(&name, field, expr.pos)?;
                        slots.get(idx).cloned().ok_or_else(|| RuntimeError {
                            pos: expr.pos,
                            message: format!("struct '{}' 字段 '{}' 槽位越界", name, field),
                        })
                    }
                    other => Err(RuntimeError {
                        pos: expr.pos,
                        message: format!("字段访问需要 struct 值，发现 {}", other.type_name()),
                    }),
                }
            }
            ExprKind::Unary { op, operand } => {
                // 自创标量的负号按逻辑位宽裁剪（与 IR 常量路径一致）。
                if *op == UnOp::Neg {
                    if let ExprKind::CustomLit { value, suffix } = &operand.kind {
                        return self.custom_value(-value, suffix, expr.pos);
                    }
                }
                let v = self.eval(operand)?;
                match op {
                    UnOp::Neg => match v {
                        Value::Int(n) => Ok(Value::Int(-n)),
                        Value::I64(n) => Ok(Value::I64(n.wrapping_neg())),
                        Value::F64(n) => Ok(Value::F64(-n)),
                        other => Err(RuntimeError {
                            pos: expr.pos,
                            message: format!("'-' 需要 i32 / i64 / f64 操作数，发现 {}", other.type_name()),
                        }),
                    },
                    UnOp::Not => match v {
                        Value::Bool(b) => Ok(Value::Bool(!b)),
                        other => Err(RuntimeError {
                            pos: expr.pos,
                            message: format!("'!' 需要 bool 操作数，发现 {}", other.type_name()),
                        }),
                    },
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if *op == BinOp::Assign {
                    match &lhs.kind {
                        ExprKind::Var(n) => {
                            let value = self.eval(rhs)?;
                            if !self.globals.contains_key(n) {
                                return Err(RuntimeError {
                                    pos: expr.pos,
                                    message: format!("未定义的变量 '{}'", n),
                                });
                            }
                            if self.const_globals.contains(n) {
                                return Err(RuntimeError {
                                    pos: expr.pos,
                                    message: format!("常量 '{}' 不可赋值", n),
                                });
                            }
                            self.globals.insert(n.clone(), value.clone());
                            return Ok(value);
                        }
                        ExprKind::FieldAccess { object, field } => {
                            let base = self.eval(object)?;
                            let value = self.eval(rhs)?;
                            let updated = match base {
                                Value::Struct(name, mut slots) => {
                                    let idx = self.field_index(&name, field, expr.pos)?;
                                    let slot = slots.get_mut(idx).ok_or_else(|| RuntimeError {
                                        pos: expr.pos,
                                        message: format!("struct '{}' 字段 '{}' 槽位越界", name, field),
                                    })?;
                                    *slot = value.clone();
                                    Value::Struct(name, slots)
                                }
                                other => {
                                    return Err(RuntimeError {
                                        pos: expr.pos,
                                        message: format!("字段赋值需要 struct 值，发现 {}", other.type_name()),
                                    });
                                }
                            };
                            // 将更新后的 struct 写回对象变量（支持 p 与 p.field 隔离语义）。
                            self.assign_field(object, updated, expr.pos)?;
                            return Ok(value);
                        }
                        _ => {
                            return Err(RuntimeError {
                                pos: expr.pos,
                                message: "赋值运算符左侧必须是变量或结构体字段".to_owned(),
                            });
                        }
                    }
                }

                let l = self.eval(lhs)?;
                match op {
                    BinOp::And => {
                        let lb = as_bool(&l, expr.pos)?;
                        if !lb {
                            return Ok(Value::Bool(false));
                        }
                        let r = self.eval(rhs)?;
                        Ok(Value::Bool(as_bool(&r, expr.pos)?))
                    }
                    BinOp::Or => {
                        let lb = as_bool(&l, expr.pos)?;
                        if lb {
                            return Ok(Value::Bool(true));
                        }
                        let r = self.eval(rhs)?;
                        Ok(Value::Bool(as_bool(&r, expr.pos)?))
                    }
                    _ => {
                        let r = self.eval(rhs)?;
                        apply_binop(*op, l, r, expr.pos)
                    }
                }
            }
            ExprKind::Call { name, args } => {
                let mut values = Vec::new();
                for arg in args {
                    values.push(self.eval(arg)?);
                }
                // caller() 读取调用点注入的直接调用者名；无异常路径。
                if name == "caller" {
                    if !values.is_empty() {
                        return Err(RuntimeError {
                            pos: expr.pos,
                            message: format!("内建函数 'caller' 不接受参数，实际传入 {} 个", values.len()),
                        });
                    }
                    return Ok(Value::Str(self.caller_name.clone()));
                }
                // Vec 内置方法（parser 归一化为 __vec_* 调用）。
                if name.starts_with("__vec_") {
                    let base = values.first().ok_or_else(|| RuntimeError {
                        pos: expr.pos,
                        message: "Vec 方法缺少接收者".to_owned(),
                    })?;
                    let vec = match base {
                        Value::Vec(v) => v.clone(),
                        other => {
                            return Err(RuntimeError {
                                pos: expr.pos,
                                message: format!("Vec 方法需要 Vec 接收者，发现 {}", other.type_name()),
                            });
                        }
                    };
                    return match name.as_str() {
                        "__vec_len" => Ok(Value::Int(vec.borrow().len() as i64)),
                        "__vec_get" => {
                            let i = as_i64(values.get(1), expr.pos)?;
                            let items = vec.borrow();
                            if i < 0 || i as usize >= items.len() {
                                let msg = format!("Vec 下标越界: {}（长度 {}）", i, items.len());
                                let value = Value::Struct(
                                    "InvalidArgument".to_owned(),
                                    vec![Value::Str(msg)],
                                );
                                return Err(self.raise(value, expr.pos));
                            }
                            Ok(items[i as usize].clone())
                        }
                        "__vec_push" => {
                            let item = values.get(1).cloned().ok_or_else(|| RuntimeError {
                                pos: expr.pos, message: "push 缺少元素".to_owned(),
                            })?;
                            vec.borrow_mut().push(item);
                            Ok(Value::Void)
                        }
                        "__vec_set" => {
                            let i = as_i64(values.get(1), expr.pos)?;
                            let item = values.get(2).cloned().ok_or_else(|| RuntimeError {
                                pos: expr.pos, message: "set 缺少元素".to_owned(),
                            })?;
                            let mut items = vec.borrow_mut();
                            if i < 0 || i as usize >= items.len() {
                                return Err(RuntimeError {
                                    pos: expr.pos,
                                    message: format!("Vec 下标越界: {}（长度 {}）", i, items.len()),
                                });
                            }
                            items[i as usize] = item;
                            Ok(Value::Void)
                        }
                        _ => Err(RuntimeError {
                            pos: expr.pos,
                            message: format!("未知 Vec 方法 {}", name),
                        }),
                    };
                }
                // WinApi 最小 FFI 原语：解释器不承诺 Win32 调用，警告后返回撤载值。
                if let Some((params, _)) = injex_ir::winapi_signature(name) {
                    if values.len() != params.len() {
                        return Err(RuntimeError {
                            pos: expr.pos,
                            message: format!(
                                "内建函数 '{}' 需要 {} 个参数，实际传入 {} 个",
                                name,
                                params.len(),
                                values.len()
                            ),
                        });
                    }
                    if name == "ffi_winapi_available" {
                        eprintln!(
                            "injex: 警告: WinApi 原语 '{}' 仅 Windows native exe 支持，已取消调用",
                            name
                        );
                    }
                    return Ok(match name.as_str() {
                        "ffi_winapi_available" => Value::Bool(false),
                        "ffi_win_get_std_handle" => Value::I64(0),
                        "ffi_win_message_box_a" => Value::Int(0),
                        other => {
                            return Err(RuntimeError {
                                pos: expr.pos,
                                message: format!("未知的内建函数 '{}'", other),
                            })
                        }
                    });
                }
                // math_* 内建：签名与 IR 共享，内建优先于用户同名函数；不做隐式转换。
                if let Some((params, _)) = injex_ir::math_signature(name) {
                    if values.len() != params.len() {
                        return Err(RuntimeError {
                            pos: expr.pos,
                            message: format!(
                                "内建函数 '{}' 需要 {} 个参数，实际传入 {} 个",
                                name,
                                params.len(),
                                values.len()
                            ),
                        });
                    }
                    let mut nums = Vec::with_capacity(values.len());
                    for (i, v) in values.iter().enumerate() {
                        match v {
                            Value::F64(n) => nums.push(*n),
                            other => {
                                return Err(RuntimeError {
                                    pos: expr.pos,
                                    message: format!(
                                        "内建函数 '{}' 第 {} 个参数需要 f64，发现 {}",
                                        name,
                                        i + 1,
                                        other.type_name()
                                    ),
                                });
                            }
                        }
                    }
                    let result = match name.as_str() {
                        "math_sqrt" => nums[0].sqrt(),
                        "math_pow" => nums[0].powf(nums[1]),
                        "math_abs" => nums[0].abs(),
                        "math_floor" => nums[0].floor(),
                        "math_ceil" => nums[0].ceil(),
                        "math_sin" => nums[0].sin(),
                        "math_cos" => nums[0].cos(),
                        "math_tan" => nums[0].tan(),
                        _ => {
                            return Err(RuntimeError {
                                pos: expr.pos,
                                message: format!("未知的内建函数 '{}'", name),
                            });
                        }
                    };
                    return Ok(Value::F64(result));
                }
                // 字符串内建：签名与 IR 共享；纯字节语义。错误转可 catch 的 InvalidArgument。
                if injex_ir::str_signature(name).is_some()
                    || name == "to_string"
                    || name.starts_with("to_string_")
                {
                    return str_builtins::call(name, &values).map_err(|msg| {
                        let value = Value::Struct(
                            "InvalidArgument".to_owned(),
                            vec![Value::Str(msg)],
                        );
                        self.raise(value, expr.pos)
                    });
                }
                if name == "u8_to_i32" || name == "i32_to_u8" {
                    if values.len() != 1 {
                        return Err(RuntimeError {
                            pos: expr.pos,
                            message: format!("'{}' 需要 1 个参数", name),
                        });
                    }
                    return match (name.as_str(), &values[0]) {
                        ("u8_to_i32", Value::U8(v)) => Ok(Value::Int(*v as i64)),
                        ("i32_to_u8", Value::Int(v)) if (0..=255).contains(v) => {
                            Ok(Value::U8(*v as u8))
                        }
                        ("i32_to_u8", Value::Int(v)) => Err(RuntimeError {
                            pos: expr.pos,
                            message: format!("i32 值 {} 超出 u8 范围 0..=255（需显式处理）", v),
                        }),
                        (_, other) => Err(RuntimeError {
                            pos: expr.pos,
                            message: format!(
                                "'{}' 参数类型错误，发现 {}",
                                name,
                                other.type_name()
                            ),
                        }),
                    };
                }
                if name == "print" {
                    let line = values
                        .iter()
                        .map(|v| self.default_fmt_value(v))
                        .collect::<Vec<_>>()
                        .join(" ");
                    self.output.push(line);
                    return Ok(Value::Void);
                }
                if injex_std::is_symbiosis_api(name) {
                    return self.call_symbiosis(name, &values, expr.pos);
                }
                if self.externs.contains(name) {
                    return Err(RuntimeError {
                        pos: expr.pos,
                        message: format!("extern fn '{}' 仅 native 后端支持", name),
                    });
                }
                let f = self.funcs.get(name).cloned().ok_or_else(|| RuntimeError {
                    pos: expr.pos,
                    message: format!("调用未定义的函数 '{}'", name),
                })?;
                // 按形参类型做校验 / 上下文推断；struct clone 保证值拷贝语义。
                // 继承方法脱糖后的 `__impl_*` 调用允许祖先 struct 实参；用户函数仍严格匹配。
                let mut checked = Vec::new();
                for (v, p) in values.iter().zip(f.params.iter()) {
                    let cv = if name.starts_with("__impl_") {
                        match (v, &p.ty) {
                            (Value::Struct(actual, _), AstType::Named(expected))
                                if self.is_struct_subclass(actual, expected) =>
                            {
                                v.clone()
                            }
                            _ => coerce_to_type(v.clone(), &p.ty, expr.pos, &self.custom_scalars)?,
                        }
                    } else {
                        coerce_to_type(v.clone(), &p.ty, expr.pos, &self.custom_scalars)?
                    };
                    checked.push(match cv {
                        Value::Struct(_, _) => cv.clone(),
                        other => other,
                    });
                }
                // 与 IR/native/wasm 一致：调用点静态注入直接调用者名；源码库包装函数转发。
                let injected = if name == "main" {
                    String::new()
                } else if self.current_forwarding {
                    self.caller_name.clone()
                } else {
                    self.current_fn.clone()
                };
                let saved_caller = std::mem::replace(&mut self.caller_name, injected);
                let result = self.call_user(&f, checked);
                self.caller_name = saved_caller;
                result
            }
        }
    }
}

fn as_bool(v: &Value, pos: Position) -> Result<bool, RuntimeError> {
    match v {
        Value::Bool(b) => Ok(*b),
        other => Err(RuntimeError {
            pos,
            message: format!("此处需要 bool，发现 {}", other.type_name()),
        }),
    }
}

fn as_str(v: Option<&Value>, pos: Position) -> Result<String, RuntimeError> {
    match v {
        Some(Value::Str(s)) => Ok(s.clone()),
        Some(other) => Err(RuntimeError {
            pos,
            message: format!("此处需要 string 参数，发现 {}", other.type_name()),
        }),
        None => Err(RuntimeError {
            pos,
            message: "symbiosis 函数缺少必需参数".to_owned(),
        }),
    }
}

#[allow(dead_code)]
fn as_i32(v: Option<&Value>, pos: Position) -> Result<i32, RuntimeError> {
    match v {
        Some(Value::Int(n)) => Ok(*n as i32),
        Some(other) => Err(RuntimeError {
            pos,
            message: format!("此处需要 i32 参数，发现 {}", other.type_name()),
        }),
        None => Err(RuntimeError {
            pos,
            message: "symbiosis 函数缺少必需参数".to_owned(),
        }),
    }
}

fn as_i64(v: Option<&Value>, pos: Position) -> Result<i64, RuntimeError> {
    match v {
        Some(Value::Int(n)) => Ok(*n),
        Some(Value::I64(n)) => Ok(*n),
        Some(other) => Err(RuntimeError {
            pos,
            message: format!("此处需要 i64 参数，发现 {}", other.type_name()),
        }),
        None => Err(RuntimeError {
            pos,
            message: "symbiosis 函数缺少必需参数".to_owned(),
        }),
    }
}

fn apply_binop(op: BinOp, l: Value, r: Value, pos: Position) -> Result<Value, RuntimeError> {
    let err = |message: String| RuntimeError { pos, message };

    // f64 不做隐式转换：两侧必须同为 f64，否则给出明确诊断。
    if matches!(&l, Value::F64(_)) != matches!(&r, Value::F64(_)) {
        return Err(err(format!(
            "'{}' 不支持 {} 与 {}（f64 不做隐式转换）",
            op_symbol(op),
            l.type_name(),
            r.type_name()
        )));
    }

    match op {
        BinOp::Add => match (l, r) {
            (Value::Int(a), Value::Int(b)) => a
                .checked_add(b)
                .map(Value::Int)
                .ok_or_else(|| err("整数加法溢出".to_owned())),
            (Value::I64(a), Value::I64(b)) => a
                .checked_add(b)
                .map(Value::I64)
                .ok_or_else(|| err("整数加法溢出".to_owned())),
            (Value::F64(a), Value::F64(b)) => Ok(Value::F64(a + b)),
            (Value::Str(a), Value::Str(b)) => Ok(Value::Str(format!("{}{}", a, b))),
            (a, b) => Err(err(format!(
                "'+' 不支持 {} 与 {}",
                a.type_name(),
                b.type_name()
            ))),
        },
        BinOp::Sub => {
            if let (&Value::F64(a), &Value::F64(b)) = (&l, &r) {
                return Ok(Value::F64(a - b));
            }
            int_op(op, l, r, pos, i64::checked_sub)
        }
        BinOp::Mul => {
            if let (&Value::F64(a), &Value::F64(b)) = (&l, &r) {
                return Ok(Value::F64(a * b));
            }
            int_op(op, l, r, pos, i64::checked_mul)
        }
        BinOp::Div => {
            if let (&Value::F64(a), &Value::F64(b)) = (&l, &r) {
                return Ok(Value::F64(a / b));
            }
            if matches!(&r, Value::Int(0) | Value::I64(0)) {
                return Err(err("除数为零".to_owned()));
            }
            int_op(op, l, r, pos, i64::checked_div)
        }
        BinOp::Mod => {
            if matches!(&r, Value::Int(0) | Value::I64(0)) {
                return Err(err("取模运算的除数为零".to_owned()));
            }
            int_op(op, l, r, pos, i64::checked_rem)
        }
        BinOp::Eq => Ok(Value::Bool(l == r)),
        BinOp::Ne => Ok(Value::Bool(l != r)),
        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => match (l, r) {
            (Value::Int(a), Value::Int(b)) => Ok(Value::Bool(match op {
                BinOp::Lt => a < b,
                BinOp::Gt => a > b,
                BinOp::Le => a <= b,
                BinOp::Ge => a >= b,
                _ => unreachable!(),
            })),
            (Value::I64(a), Value::I64(b)) => Ok(Value::Bool(match op {
                BinOp::Lt => a < b,
                BinOp::Gt => a > b,
                BinOp::Le => a <= b,
                BinOp::Ge => a >= b,
                _ => unreachable!(),
            })),
            (Value::F64(a), Value::F64(b)) => Ok(Value::Bool(match op {
                BinOp::Lt => a < b,
                BinOp::Gt => a > b,
                BinOp::Le => a <= b,
                BinOp::Ge => a >= b,
                _ => unreachable!(),
            })),
            (a, b) => Err(err(format!(
                "比较运算符不支持 {} 与 {}",
                a.type_name(),
                b.type_name()
            ))),
        },
        // 位运算按 i32 物理宽度求值；移位计数按 wasm/LLVM 的 mod 32 语义。
        BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
            let (a, b) = match (l, r) {
                (Value::Int(a), Value::Int(b)) => (a as i32, b as i32),
                (a, b) => {
                    return Err(err(format!(
                        "位运算符不支持 {} 与 {}",
                        a.type_name(),
                        b.type_name()
                    )))
                }
            };
            let result = match op {
                BinOp::BitAnd => a & b,
                BinOp::BitOr => a | b,
                BinOp::BitXor => a ^ b,
                BinOp::Shl => a.wrapping_shl(b as u32),
                BinOp::Shr => a.wrapping_shr(b as u32),
                _ => unreachable!(),
            };
            Ok(Value::Int(result as i64))
        }
        BinOp::And | BinOp::Or | BinOp::Assign => {
            Err(err("内部错误：该运算符不应在此处求值".to_owned()))
        }
    }
}

fn int_op(
    op: BinOp,
    l: Value,
    r: Value,
    pos: Position,
    f: fn(i64, i64) -> Option<i64>,
) -> Result<Value, RuntimeError> {
    match (l, r) {
        (Value::Int(a), Value::Int(b)) => f(a, b)
            .map(Value::Int)
            .ok_or_else(|| RuntimeError {
                pos,
                message: format!("整数运算 '{}' 溢出", op_symbol(op)),
            }),
        (Value::I64(a), Value::I64(b)) => f(a, b)
            .map(Value::I64)
            .ok_or_else(|| RuntimeError {
                pos,
                message: format!("整数运算 '{}' 溢出", op_symbol(op)),
            }),
        (a, b) => Err(RuntimeError {
            pos,
            message: format!(
                "'{}' 需要 i32 操作数，发现 {} 与 {}",
                op_symbol(op),
                a.type_name(),
                b.type_name()
            ),
        }),
    }
}

fn op_symbol(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Gt => ">",
        BinOp::Le => "<=",
        BinOp::Ge => ">=",
        BinOp::And => "&&",
        BinOp::Or => "||",
        BinOp::BitAnd => "&",
        BinOp::BitOr => "|",
        BinOp::BitXor => "^",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::Assign => "=",
    }
}

/// HostHandle → 语言层 Handle 结构值。
fn handle_to_value(h: injex_std::HostHandle) -> Value {
    // Handle 声明顺序：pid, id。
    Value::Struct(
        "Handle".to_owned(),
        vec![Value::I64(h.pid as i64), Value::I64(h.id)],
    )
}

/// 从 Handle 结构值取出句柄表 id。
fn handle_id(v: Option<&Value>, pos: Position) -> Result<i32, RuntimeError> {
    match v {
        Some(Value::Struct(name, slots)) if name == "Handle" => {
            // Handle 声明顺序：pid(0), id(1)。
            match slots.get(1) {
                Some(Value::I64(id)) => Ok(*id as i32),
                _ => Err(RuntimeError {
                    pos,
                    message: "Handle.id 缺少或类型错误".to_owned(),
                }),
            }
        }
        Some(other) => Err(RuntimeError {
            pos,
            message: format!("需要 Handle 参数，发现 {}", other.type_name()),
        }),
        None => Err(RuntimeError {
            pos,
            message: "缺少 Handle 参数".to_owned(),
        }),
    }
}

/// 从 Vec<u8> 值提取字节。
fn as_vec_bytes(v: Option<&Value>, pos: Position) -> Result<Vec<u8>, RuntimeError> {
    match v {
        Some(Value::Vec(items)) => {
            let mut out = Vec::new();
            for item in items.borrow().iter() {
                match item {
                    Value::U8(b) => out.push(*b),
                    _ => {
                        return Err(RuntimeError {
                            pos,
                            message: format!("需要 Vec<u8>，发现元素 {}", item.type_name()),
                        });
                    }
                }
            }
            Ok(out)
        }
        Some(other) => Err(RuntimeError {
            pos,
            message: format!("需要 Vec<u8>，发现 {}", other.type_name()),
        }),
        None => Err(RuntimeError {
            pos,
            message: "缺少 Vec<u8> 参数".to_owned(),
        }),
    }
}

/// 递归校验运行时值是否匹配声明类型（用于 Vec 元素等复合类型）。
///
/// 与 `coerce_to_type` 的区别：这里只做形状匹配、不做字面量上下文推断，
/// 且支持 Named（struct，含 Process/Handle 等预置类型）与嵌套 Vec。
fn value_matches_type(
    value: &Value,
    ty: &AstType,
    customs: &[injex_ir::CustomScalarInfo],
) -> bool {
    match ty {
        AstType::I32 => matches!(value, Value::Int(_)),
        AstType::I64 => matches!(value, Value::I64(_) | Value::Int(_)),
        AstType::F64 => matches!(value, Value::F64(_)),
        AstType::U8 => matches!(value, Value::U8(_)),
        AstType::Bool => matches!(value, Value::Bool(_)),
        AstType::Str => matches!(value, Value::Str(_)),
        AstType::Named(name) => {
            if let Some(custom) = customs.iter().find(|c| c.name == *name) {
                match custom.physical_type() {
                    injex_ir::IrType::I32 => matches!(value, Value::Int(_)),
                    injex_ir::IrType::I64 => matches!(value, Value::I64(_) | Value::Int(_)),
                    _ => false,
                }
            } else {
                matches!(value, Value::Struct(n, _) if n == name)
            }
        }
        AstType::Vec(inner) => match value {
            Value::Vec(items) => items.borrow().iter().all(|v| value_matches_type(v, inner, customs)),
            _ => false,
        },
        // self 在方法注册时已替换为具体 struct 类型。
        AstType::SelfType => false,
        AstType::Fn(_, _) | AstType::Ptr(_, _) | AstType::U16 | AstType::U32 => false, // 仅 native extern 使用
    }
}

/// 将运行时值按声明类型做一致性校验 / 上下文推断（不做跨语义隐式转换）。
fn coerce_to_type(
    value: Value,
    ty: &AstType,
    pos: Position,
    customs: &[injex_ir::CustomScalarInfo],
) -> Result<Value, RuntimeError> {
    // 上下文推断：整数字面量按 u8 声明推断（仅 0..=255）。
    if let (AstType::U8, Value::Int(v)) = (ty, &value) {
        if (0..=255).contains(v) {
            return Ok(Value::U8(*v as u8));
        }
        return Err(RuntimeError {
            pos,
            message: format!("整数字面量 {} 超出 u8 范围 0..=255", v),
        });
    }
    // 上下文推断：整数字面量按 i64 声明推断。
    if let (AstType::I64, Value::Int(v)) = (ty, &value) {
        return Ok(Value::I64(*v));
    }
    let ok = match ty {
        AstType::I32 => matches!(value, Value::Int(_)),
        AstType::I64 => matches!(value, Value::I64(_)),
        AstType::F64 => matches!(value, Value::F64(_)),
        AstType::U8 => matches!(value, Value::U8(_)),
        AstType::Bool => matches!(value, Value::Bool(_)),
        AstType::Str => matches!(value, Value::Str(_)),
        AstType::Named(name) => {
            if let Some(custom) = customs.iter().find(|c| c.name == *name) {
                // 自创标量按物理槽校验；不做跨语义隐式转换，仅沿用既有的 int→i64 上下文推断。
                match (&value, custom.physical_type()) {
                    (Value::Int(_), injex_ir::IrType::I32)
                    | (Value::I64(_), injex_ir::IrType::I64) => true,
                    (Value::Int(v), injex_ir::IrType::I64) => return Ok(Value::I64(*v)),
                    _ => false,
                }
            } else {
                matches!(&value, Value::Struct(n, _) if n == name)
            }
        }
        AstType::Vec(inner) => match &value {
            Value::Vec(items) => items.borrow().iter().all(|v| value_matches_type(v, inner, customs)),
            _ => false,
        },
        AstType::SelfType => false, // self 参数在方法注册时已替换为具体 struct 类型
        AstType::Fn(_, _) | AstType::Ptr(_, _) | AstType::U16 | AstType::U32 => false, // 仅 native extern 使用
    };
    if ok {
        Ok(value)
    } else {
        Err(RuntimeError {
            pos,
            message: format!("类型不匹配：需要 {}，发现 {}", ty, value.type_name()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use injex_lexer::Lexer;
    use injex_parser::Parser;

    fn run(src: &str) -> Result<Vec<String>, RuntimeError> {
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        Interpreter::new(&program)?.run()
    }

    #[test]
    fn runs_struct_basic() {
        let src = r#"
            struct P { pid: i32, tag: u8 }
            fn make(n: i32) -> P { return P { pid: n, tag: 7u8 }; }
            fn main() {
                let p: P = P { pid: 1, tag: 3 };
                print(p.pid);
                p.pid = 42;
                print(p.pid);
                let q: P = make(100);
                print(q.pid);
                print(u8_to_i32(q.tag));
                print(i32_to_u8(200));
            }
        "#;
        assert_eq!(
            run(src).unwrap(),
            vec!["1", "42", "100", "7", "200"]
        );
    }

    #[test]
    fn struct_copy_is_by_value() {
        let src = r#"
            struct P { n: i32 }
            fn main() {
                let a: P = P { n: 1 };
                let b: P = a;
                b.n = 2;
                print(a.n);
                print(b.n);
            }
        "#;
        assert_eq!(run(src).unwrap(), vec!["1", "2"]);
    }

    #[test]
    fn runs_impl_methods() {
        let src = r#"
            struct Counter { count: i32 }
            impl Counter {
                fn new(n: i32) -> Counter { return Counter { count: n }; }
                fn get(self) -> i32 { return self.count; }
                fn inc(self) -> Counter { self.count = self.count + 1; return self; }
                fn twice(self) -> i32 { return self.get() * 2; }
            }
            fn main() {
                let c: Counter = Counter::new(5);
                print(c.get());
                let c2: Counter = c.inc();
                print(c.get());
                print(c2.get());
                print(c2.twice());
            }
        "#;
        assert_eq!(run(src).unwrap(), vec!["5", "5", "6", "12"]);
    }

    #[test]
    fn vec_of_struct_type_check() {
        // 回归：coerce_to_type 曾只认基础类型元素，非空 Vec<Named> 校验失败；
        // 空 Vec 因 all() 空集为真而侥幸通过，故这里显式构造非空结构体 Vec。
        let src = r#"
            struct P { n: i32 }
            fn main() {
                let a: Vec<P> = [P { n: 1 }, P { n: 2 }];
                print(a.len());
                let b: Vec<P> = [];
                print(b.len());
            }
        "#;
        assert_eq!(run(src).unwrap(), vec!["2", "0"]);
    }

    #[test]
    fn runs_hello_example() {
        let src = r#"
            let x: i32 = 42;
            fn add(a: i32, b: i32) -> i32 { return a + b; }
            fn main() {
                if x > 10 { print("big"); }
                print(add(x, 3));
            }
        "#;
        assert_eq!(run(src).unwrap(), vec!["big", "45"]);
    }

    #[test]
    fn supports_while_and_assignment() {
        let src = r#"
            fn main() {
                let n: i32 = 0;
                while n < 3 {
                    print(n);
                    n = n + 1;
                }
            }
        "#;
        assert_eq!(run(src).unwrap(), vec!["0", "1", "2"]);
    }

    #[test]
    fn reports_undefined_variable() {
        let src = "fn main() { print(nope); }";
        let err = run(src).unwrap_err();
        assert!(err.message.contains("未定义的变量"));
    }

    // ISSUE-14 回归：以下三例在"只保存/恢复参数名"的旧 call_user 下会失败——
    // 被调函数的局部 let 覆盖调用方同名槽且返回不恢复。
    #[test]
    fn callee_local_does_not_clobber_caller() {
        let src = r#"
            fn f() -> i32 { let i: i32 = 100; return i; }
            fn main() {
                let i: i32 = 5;
                let r: i32 = f();
                print(i);
                print(r);
            }
        "#;
        assert_eq!(run(src).unwrap(), vec!["5", "100"]);
    }

    #[test]
    fn recursion_keeps_each_frames_locals() {
        let src = r#"
            fn rec(n: i32) -> i32 {
                let tag: i32 = n * 10;
                if n <= 0 { return tag; }
                let child: i32 = rec(n - 1);
                return tag + child;
            }
            fn main() { print(rec(3)); }
        "#;
        assert_eq!(run(src).unwrap(), vec!["60"]);
    }

    #[test]
    fn nested_calls_isolate_same_name_locals() {
        let src = r#"
            fn inner() -> i32 { let x: i32 = 7; return x; }
            fn outer() -> i32 {
                let x: i32 = 2;
                let y: i32 = inner();
                print(x);
                return x + y;
            }
            fn main() {
                let x: i32 = 100;
                print(outer());
                print(x);
            }
        "#;
        assert_eq!(run(src).unwrap(), vec!["2", "9", "100"]);
    }
}
