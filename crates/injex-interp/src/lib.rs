//! Injex 树遍历解释器（v0.1）。
//!
//! 直接遍历 AST 执行，支持变量、函数、条件、循环与内置 `print`。
//! `use` 语句在语法层接受但运行时忽略（注入语法 v0.1 不实现）。

use std::collections::HashMap;
use std::fmt;

pub use injex_lexer::Position;
use injex_parser::{BinOp, Block, Expr, ExprKind, FnDecl, Item, Program, Stmt, UnOp};
pub use injex_std::{PermissionSet, ProcessInfo};
use injex_std::{HostContext, Result as StdResult};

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
    /// 布尔值。
    Bool(bool),
    /// 字符串。
    Str(String),
    /// 无返回值。
    Void,
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Int(v) => write!(f, "{}", v),
            Value::Bool(v) => write!(f, "{}", v),
            Value::Str(v) => write!(f, "{}", v),
            Value::Void => write!(f, "void"),
        }
    }
}

impl Value {
    fn type_name(&self) -> &'static str {
        match self {
            Value::Int(_) => "i32",
            Value::Bool(_) => "bool",
            Value::Str(_) => "string",
            Value::Void => "void",
        }
    }
}

/// 语句执行后的控制流。
enum Flow {
    Normal,
    Return(Value),
}

/// 解释器的一个作用域。
type Scope = HashMap<String, Value>;

/// 树遍历解释器。
pub struct Interpreter {
    funcs: HashMap<String, FnDecl>,
    globals: Scope,
    output: Vec<String>,
    /// symbiosis 宿主上下文（权限 + 句柄表）。默认全拒绝。
    host: HostContext,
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

        let mut interp = Self {
            funcs,
            globals: HashMap::new(),
            output: Vec::new(),
            host: HostContext::new(permissions),
        };
        for item in &program.items {
            if let Item::Var(v) = item {
                let value = interp.eval(&v.init)?;
                interp.globals.insert(v.name.clone(), value);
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
        self.call_user(&main, Vec::new())?;
        Ok(self.output.clone())
    }

    fn lookup(&self, name: &str) -> Option<Value> {
        self.globals.get(name).cloned()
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
        let mut saved = Vec::new();
        for (p, v) in f.params.iter().zip(args) {
            let old = self.globals.insert(p.name.clone(), v);
            saved.push((p.name.clone(), old));
        }
        let flow = self.exec_block(&f.body)?;
        for (name, old) in saved {
            match old {
                Some(v) => {
                    self.globals.insert(name, v);
                }
                None => {
                    self.globals.remove(&name);
                }
            }
        }
        Ok(match flow {
            Flow::Return(v) => v,
            Flow::Normal => Value::Void,
        })
    }

    /// 调用 symbiosis 宿主函数：参数/返回值在 v0.1 用标量类型承载。
    fn call_symbiosis(
        &mut self,
        name: &str,
        args: &[Value],
        pos: Position,
    ) -> Result<Value, RuntimeError> {
        let result: StdResult<Value> = match name {
            "host::list" => injex_std::host_list(&self.host).map(|procs| {
                let lines = procs.iter().map(ProcessInfo::to_line).collect::<Vec<_>>();
                Value::Str(lines.join("\n"))
            }),
            "host::attach" => {
                let pid = as_i32(args.first(), pos)?;
                injex_std::host_attach(&mut self.host, pid as u32)
                    .map(|h| Value::Int(self.host.insert_handle(h) as i64))
            }
            "mem::read" => {
                let handle = as_i32(args.first(), pos)?;
                let addr = as_i64(args.get(1), pos)? as u64;
                let len = as_i32(args.get(2), pos)? as usize;
                injex_std::mem_read(&self.host, handle, addr, len)
                    .map(|bytes| Value::Str(injex_std::to_hex(&bytes)))
            }
            "mem::write" => {
                let handle = as_i32(args.first(), pos)?;
                let addr = as_i64(args.get(1), pos)? as u64;
                let data = as_str(args.get(2), pos)?;
                injex_std::mem_write(&self.host, handle, addr, data.as_bytes())
                    .map(|_| Value::Void)
            }
            "inject::library" => {
                let handle = as_i32(args.first(), pos)?;
                let path = as_str(args.get(1), pos)?;
                injex_std::inject_library(&self.host, handle, &path).map(|_| Value::Void)
            }
            "host::spawn" => {
                let path = as_str(args.first(), pos)?;
                injex_std::host_spawn(&mut self.host, &path).map(|h| Value::Int(h as i64))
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
        result.map_err(|e| RuntimeError {
            pos,
            message: e.to_string(),
        })
    }

    fn exec_block(&mut self, block: &Block) -> Result<Flow, RuntimeError> {
        for stmt in &block.stmts {
            match self.exec_stmt(stmt)? {
                Flow::Normal => {}
                flow => return Ok(flow),
            }
        }
        Ok(Flow::Normal)
    }

    fn exec_stmt(&mut self, stmt: &Stmt) -> Result<Flow, RuntimeError> {
        match stmt {
            Stmt::Let(decl) => {
                let value = self.eval(&decl.init)?;
                self.globals.insert(decl.name.clone(), value);
                Ok(Flow::Normal)
            }
            Stmt::Return { value, .. } => {
                let v = match value {
                    Some(expr) => self.eval(expr)?,
                    None => Value::Void,
                };
                Ok(Flow::Return(v))
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                pos,
            } => {
                let cv = self.eval(cond)?;
                let branch = match cv {
                    Value::Bool(true) => Some(then),
                    Value::Bool(false) => otherwise.as_ref(),
                    other => {
                        return Err(RuntimeError {
                            pos: *pos,
                            message: format!("if 条件需要 bool，发现 {}", other.type_name()),
                        });
                    }
                };
                match branch {
                    Some(b) => self.exec_block(b),
                    None => Ok(Flow::Normal),
                }
            }
            Stmt::While { cond, body, pos } => loop {
                let cv = self.eval(cond)?;
                match cv {
                    Value::Bool(true) => {
                        if let Flow::Return(v) = self.exec_block(body)? {
                            return Ok(Flow::Return(v));
                        }
                    }
                    Value::Bool(false) => return Ok(Flow::Normal),
                    other => {
                        return Err(RuntimeError {
                            pos: *pos,
                            message: format!("while 条件需要 bool，发现 {}", other.type_name()),
                        });
                    }
                }
            },
            Stmt::Expr(expr) => {
                self.eval(expr)?;
                Ok(Flow::Normal)
            }
        }
    }

    fn eval(&mut self, expr: &Expr) -> Result<Value, RuntimeError> {
        match &expr.kind {
            ExprKind::IntLit(v) => Ok(Value::Int(*v)),
            ExprKind::StrLit(s) => Ok(Value::Str(s.clone())),
            ExprKind::BoolLit(v) => Ok(Value::Bool(*v)),
            ExprKind::Var(name) => self.lookup(name).ok_or_else(|| RuntimeError {
                pos: expr.pos,
                message: format!("未定义的变量 '{}'", name),
            }),
            ExprKind::Unary { op, operand } => {
                let v = self.eval(operand)?;
                match op {
                    UnOp::Neg => match v {
                        Value::Int(n) => Ok(Value::Int(-n)),
                        other => Err(RuntimeError {
                            pos: expr.pos,
                            message: format!("'-' 需要 i32 操作数，发现 {}", other.type_name()),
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
                    let name = match &lhs.kind {
                        ExprKind::Var(n) => n.clone(),
                        _ => {
                            return Err(RuntimeError {
                                pos: expr.pos,
                                message: "赋值运算符左侧必须是变量".to_owned(),
                            });
                        }
                    };
                    let value = self.eval(rhs)?;
                    if !self.globals.contains_key(&name) {
                        return Err(RuntimeError {
                            pos: expr.pos,
                            message: format!("未定义的变量 '{}'", name),
                        });
                    }
                    self.globals.insert(name, value.clone());
                    return Ok(value);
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
                if name == "print" {
                    let line = values
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(" ");
                    self.output.push(line);
                    return Ok(Value::Void);
                }
                if injex_std::is_symbiosis_api(name) {
                    return self.call_symbiosis(name, &values, expr.pos);
                }
                let f = self.funcs.get(name).cloned().ok_or_else(|| RuntimeError {
                    pos: expr.pos,
                    message: format!("调用未定义的函数 '{}'", name),
                })?;
                self.call_user(&f, values)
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

fn apply_binop(op: BinOp, l: Value, r: Value, pos: Position) -> Result<Value, RuntimeError> {
    let err = |message: String| RuntimeError { pos, message };

    match op {
        BinOp::Add => match (l, r) {
            (Value::Int(a), Value::Int(b)) => a
                .checked_add(b)
                .map(Value::Int)
                .ok_or_else(|| err("整数加法溢出".to_owned())),
            (Value::Str(a), Value::Str(b)) => Ok(Value::Str(format!("{}{}", a, b))),
            (a, b) => Err(err(format!(
                "'+' 不支持 {} 与 {}",
                a.type_name(),
                b.type_name()
            ))),
        },
        BinOp::Sub => int_op(op, l, r, pos, i64::checked_sub),
        BinOp::Mul => int_op(op, l, r, pos, i64::checked_mul),
        BinOp::Div => {
            if matches!(&r, Value::Int(0)) {
                return Err(err("除数为零".to_owned()));
            }
            int_op(op, l, r, pos, i64::checked_div)
        }
        BinOp::Mod => {
            if matches!(&r, Value::Int(0)) {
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
            (a, b) => Err(err(format!(
                "比较运算符不支持 {} 与 {}",
                a.type_name(),
                b.type_name()
            ))),
        },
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
        BinOp::Assign => "=",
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
}
