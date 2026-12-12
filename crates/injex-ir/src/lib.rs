//! IxIR：Injex 自定义 SSA 风格中间表示。
//!
//! 每个指令结果拥有唯一的虚拟寄存器编号（VarId），局部变量通过
//! `Alloca`/`Load`/`Store` 建模（与 LLVM 的 O0 风格一致），控制流用
//! 基本块 + 显式分支表示。`injex-codegen` 负责将其降级到 LLVM IR。

use std::collections::HashMap;
use std::fmt;

pub use injex_lexer::Position;
use injex_parser::{
    BinOp as AstBinOp, Block, Expr, ExprKind, FnDecl, Item, Program, Stmt, Type as AstType,
    UnOp as AstUnOp,
};

/// 虚拟寄存器编号（函数内唯一，由 lowering 分配）。
pub type VarId = usize;
/// 基本块编号（函数内唯一）。
pub type BlockId = usize;

/// IR 值类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrType {
    /// 无返回值。
    Void,
    /// 32 位整数（对应 Injex `i32` 与 `bool` 的运行时表示）。
    I32,
    /// 布尔值。
    Bool,
    /// 字符串（指向全局字符串常量的指针）。
    Str,
}

impl fmt::Display for IrType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrType::Void => write!(f, "void"),
            IrType::I32 => write!(f, "i32"),
            IrType::Bool => write!(f, "bool"),
            IrType::Str => write!(f, "string"),
        }
    }
}

/// 操作数：常量或虚拟寄存器引用。
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    /// 整数字面量。
    ConstI32(i64),
    /// 布尔字面量。
    ConstBool(bool),
    /// 字符串常量在 [`Module::strings`] 中的索引。
    Str(usize),
    /// 虚拟寄存器引用。
    Var(VarId),
    /// 无值（用于 void 调用结果）。
    Void,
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
}

/// 一元运算符。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    /// `!`
    Not,
    /// `-`
    Neg,
}

/// 一条中间指令。每条产生结果的指令都带唯一 `id`，体现 SSA 命名风格。
#[derive(Debug, Clone, PartialEq)]
pub enum Instr {
    /// 在栈上分配局部变量槽。
    Alloca {
        /// 结果槽位编号。
        id: VarId,
        /// 槽位类型。
        ty: IrType,
    },
    /// 从槽位读取值。
    Load {
        /// 结果值编号。
        id: VarId,
        /// 源槽位编号。
        ptr: VarId,
        /// 加载值类型。
        ty: IrType,
    },
    /// 向槽位写入值。
    Store {
        /// 目标槽位编号。
        ptr: VarId,
        /// 待写入值。
        val: Operand,
    },
    /// 二元运算。
    Bin {
        /// 结果值编号。
        id: VarId,
        /// 运算符。
        op: BinOp,
        /// 左操作数。
        lhs: Operand,
        /// 右操作数。
        rhs: Operand,
        /// 结果类型。
        ty: IrType,
    },
    /// 一元运算。
    Unary {
        /// 结果值编号。
        id: VarId,
        /// 运算符。
        op: UnOp,
        /// 操作数。
        val: Operand,
        /// 结果类型。
        ty: IrType,
    },
    /// 函数调用（内置 `print` 会降级为若干辅助函数调用）。
    Call {
        /// 结果值编号；void 调用为 `None`。
        id: Option<VarId>,
        /// 被调用函数名。
        callee: String,
        /// 实参列表。
        args: Vec<Operand>,
        /// 返回类型。
        ty: IrType,
    },
}

/// 基本块终止符。
#[derive(Debug, Clone, PartialEq)]
pub enum Terminator {
    /// 返回。
    Ret(Option<Operand>),
    /// 无条件跳转。
    Br(BlockId),
    /// 条件跳转。
    CondBr {
        /// 条件（bool）。
        cond: Operand,
        /// 真分支。
        then_bb: BlockId,
        /// 假分支。
        else_bb: BlockId,
    },
}

/// 基本块。
#[derive(Debug, Clone, PartialEq)]
pub struct BasicBlock {
    /// 块编号。
    pub id: BlockId,
    /// 指令序列。
    pub instrs: Vec<Instr>,
    /// 终止符（lowering 完成后必为 `Some`）。
    pub term: Option<Terminator>,
}

/// 函数定义。
#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    /// 函数名。
    pub name: String,
    /// 参数名（顺序与签名一致）。
    pub params: Vec<String>,
    /// 参数值对应的虚拟寄存器编号（供 codegen 绑定 LLVM 形参）。
    pub param_ids: Vec<VarId>,
    /// 返回类型。
    pub ret: IrType,
    /// 基本块序列，第 0 块为入口。
    pub blocks: Vec<BasicBlock>,
}

/// 全局变量（顶层 `let`）。
#[derive(Debug, Clone, PartialEq)]
pub struct Global {
    /// 全局槽位的虚拟寄存器编号。
    pub id: VarId,
    /// 变量名。
    pub name: String,
    /// 类型。
    pub ty: IrType,
    /// 常量初值。
    pub init: Operand,
}

/// IxIR 模块。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Module {
    /// 函数列表。
    pub functions: Vec<Function>,
    /// 全局变量列表。
    pub globals: Vec<Global>,
    /// 字符串常量池。
    pub strings: Vec<String>,
}

/// Lowering 错误。
#[derive(Debug, Clone, PartialEq)]
pub struct LowerError {
    /// 错误位置。
    pub pos: Position,
    /// 错误描述。
    pub message: String,
}

impl fmt::Display for LowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "IR lowering 错误 at {}: {}", self.pos, self.message)
    }
}

fn to_ir_type(ty: AstType) -> Result<IrType, LowerError> {
    match ty {
        AstType::I32 => Ok(IrType::I32),
        AstType::Bool => Ok(IrType::Bool),
        AstType::Str => Ok(IrType::Str),
        AstType::I64 | AstType::F64 => Err(LowerError {
            pos: Position::default(),
            message: format!("v0.1 原生后端暂不支持类型 {}", ty_name(ty)),
        }),
    }
}

fn ty_name(ty: AstType) -> &'static str {
    match ty {
        AstType::I32 => "i32",
        AstType::I64 => "i64",
        AstType::F64 => "f64",
        AstType::Bool => "bool",
        AstType::Str => "string",
    }
}

/// 将 AST 程序降级为 IxIR 模块。
pub fn lower_program(program: &Program) -> Result<Module, LowerError> {
    let mut sigs: HashMap<String, (Vec<IrType>, IrType)> = HashMap::new();
    for item in &program.items {
        if let Item::Fn(f) = item {
            let params = f
                .params
                .iter()
                .map(|p| to_ir_type(p.ty))
                .collect::<Result<Vec<_>, _>>()?;
            let ret = match f.ret {
                Some(t) => to_ir_type(t)?,
                None => IrType::Void,
            };
            sigs.insert(f.name.clone(), (params, ret));
        }
    }

    let mut strings: Vec<String> = Vec::new();
    let mut next_var: VarId = 0;
    let mut globals = Vec::new();
    let mut global_map = HashMap::new();

    for item in &program.items {
        if let Item::Var(v) = item {
            let ty = to_ir_type(v.ty)?;
            let init = const_operand(&v.init, &mut strings)?;
            let id = next_var;
            next_var += 1;
            globals.push(Global {
                id,
                name: v.name.clone(),
                ty,
                init,
            });
            global_map.insert(v.name.clone(), id);
        }
    }

    let mut functions = Vec::new();
    for item in &program.items {
        if let Item::Fn(f) = item {
            let mut initial_types: HashMap<VarId, IrType> = HashMap::new();
            for g in &globals {
                initial_types.insert(g.id, g.ty);
            }
            let mut lowerer = FnLowerer {
                strings: &mut strings,
                sigs: &sigs,
                globals: &global_map,
                types: initial_types,
                locals: HashMap::new(),
                var_counter: &mut next_var,
                blocks: vec![BasicBlock {
                    id: 0,
                    instrs: Vec::new(),
                    term: None,
                }],
                current: 0,
            };
            functions.push(lowerer.lower_fn(f)?);
        }
    }

    Ok(Module {
        functions,
        globals,
        strings,
    })
}

fn const_operand(expr: &Expr, strings: &mut Vec<String>) -> Result<Operand, LowerError> {
    match &expr.kind {
        ExprKind::IntLit(v) => Ok(Operand::ConstI32(*v)),
        ExprKind::BoolLit(v) => Ok(Operand::ConstBool(*v)),
        ExprKind::StrLit(s) => {
            let idx = intern(s, strings);
            Ok(Operand::Str(idx))
        }
        ExprKind::Unary {
            op: AstUnOp::Neg,
            operand,
            ..
        } => match &operand.kind {
            ExprKind::IntLit(v) => Ok(Operand::ConstI32(-v)),
            _ => Err(LowerError {
                pos: expr.pos,
                message: "全局变量初值必须是常量".to_owned(),
            }),
        },
        _ => Err(LowerError {
            pos: expr.pos,
            message: "全局变量初值必须是常量（整数 / 布尔 / 字符串）".to_owned(),
        }),
    }
}

fn intern(s: &str, strings: &mut Vec<String>) -> usize {
    if let Some(idx) = strings.iter().position(|x| x == s) {
        idx
    } else {
        strings.push(s.to_owned());
        strings.len() - 1
    }
}

struct FnLowerer<'a> {
    strings: &'a mut Vec<String>,
    sigs: &'a HashMap<String, (Vec<IrType>, IrType)>,
    globals: &'a HashMap<String, VarId>,
    types: HashMap<VarId, IrType>,
    locals: HashMap<String, VarId>,
    var_counter: &'a mut VarId,
    blocks: Vec<BasicBlock>,
    current: BlockId,
}

impl<'a> FnLowerer<'a> {
    fn next_id(&mut self) -> VarId {
        let id = *self.var_counter;
        *self.var_counter += 1;
        id
    }

    fn new_block(&mut self) -> BlockId {
        let id = self.blocks.len();
        self.blocks.push(BasicBlock {
            id,
            instrs: Vec::new(),
            term: None,
        });
        id
    }

    fn emit(&mut self, instr: Instr) {
        if self.blocks[self.current].term.is_none() {
            self.blocks[self.current].instrs.push(instr);
        }
    }

    fn terminate(&mut self, term: Terminator) {
        if self.blocks[self.current].term.is_none() {
            self.blocks[self.current].term = Some(term);
        }
    }

    fn terminated(&self) -> bool {
        self.blocks[self.current].term.is_some()
    }

    fn operand_type(&self, op: &Operand) -> IrType {
        match op {
            Operand::ConstI32(_) => IrType::I32,
            Operand::ConstBool(_) => IrType::Bool,
            Operand::Str(_) => IrType::Str,
            Operand::Var(id) => *self.types.get(id).unwrap_or(&IrType::I32),
            Operand::Void => IrType::Void,
        }
    }

    fn slot_for(&self, name: &str, pos: Position) -> Result<VarId, LowerError> {
        self.locals
            .get(name)
            .copied()
            .or_else(|| self.globals.get(name).copied())
            .ok_or_else(|| LowerError {
                pos,
                message: format!("未定义的变量 '{}'", name),
            })
    }

    fn load(&mut self, ptr: VarId, ty: IrType) -> Operand {
        let id = self.next_id();
        self.types.insert(id, ty);
        self.emit(Instr::Load { id, ptr, ty });
        Operand::Var(id)
    }

    fn lower_fn(&mut self, f: &FnDecl) -> Result<Function, LowerError> {
        let ret = match f.ret {
            Some(t) => to_ir_type(t)?,
            None => IrType::Void,
        };

        let mut param_ids = Vec::new();
        let mut param_names = Vec::new();
        for p in &f.params {
            let ty = to_ir_type(p.ty)?;
            let value_id = self.next_id();
            self.types.insert(value_id, ty);
            let ptr = self.next_id();
            self.types.insert(ptr, ty);
            self.emit(Instr::Alloca { id: ptr, ty });
            self.emit(Instr::Store {
                ptr,
                val: Operand::Var(value_id),
            });
            self.locals.insert(p.name.clone(), ptr);
            param_ids.push(value_id);
            param_names.push(p.name.clone());
        }

        self.lower_block(&f.body)?;
        if !self.terminated() {
            let fallback = if ret == IrType::Void {
                None
            } else {
                Some(Operand::ConstI32(0))
            };
            self.terminate(Terminator::Ret(fallback));
        }
        for block in &mut self.blocks {
            if block.term.is_none() {
                block.term = Some(Terminator::Ret(None));
            }
        }

        Ok(Function {
            name: f.name.clone(),
            params: param_names,
            param_ids,
            ret,
            blocks: std::mem::take(&mut self.blocks),
        })
    }

    fn lower_block(&mut self, block: &Block) -> Result<(), LowerError> {
        for stmt in &block.stmts {
            self.lower_stmt(stmt)?;
        }
        Ok(())
    }

    fn lower_stmt(&mut self, stmt: &Stmt) -> Result<(), LowerError> {
        match stmt {
            Stmt::Let(decl) => {
                let ty = to_ir_type(decl.ty)?;
                let init = self.lower_expr(&decl.init)?;
                let ptr = self.next_id();
                self.types.insert(ptr, ty);
                self.emit(Instr::Alloca { id: ptr, ty });
                self.emit(Instr::Store {
                    ptr,
                    val: init,
                });
                self.locals.insert(decl.name.clone(), ptr);
            }
            Stmt::Return { value, .. } => {
                let val = match value {
                    Some(e) => Some(self.lower_expr(e)?),
                    None => None,
                };
                self.terminate(Terminator::Ret(val));
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                let c = self.lower_expr(cond)?;
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let merge_bb = self.new_block();
                self.terminate(Terminator::CondBr {
                    cond: c,
                    then_bb,
                    else_bb,
                });

                self.current = then_bb;
                self.lower_block(then)?;
                if !self.terminated() {
                    self.terminate(Terminator::Br(merge_bb));
                }

                self.current = else_bb;
                if let Some(o) = otherwise {
                    self.lower_block(o)?;
                }
                if !self.terminated() {
                    self.terminate(Terminator::Br(merge_bb));
                }

                self.current = merge_bb;
            }
            Stmt::While { cond, body, .. } => {
                let cond_bb = self.new_block();
                let body_bb = self.new_block();
                let after_bb = self.new_block();
                self.terminate(Terminator::Br(cond_bb));

                self.current = cond_bb;
                let c = self.lower_expr(cond)?;
                self.terminate(Terminator::CondBr {
                    cond: c,
                    then_bb: body_bb,
                    else_bb: after_bb,
                });

                self.current = body_bb;
                self.lower_block(body)?;
                if !self.terminated() {
                    self.terminate(Terminator::Br(cond_bb));
                }

                self.current = after_bb;
            }
            Stmt::Expr(expr) => {
                self.lower_expr(expr)?;
            }
        }
        Ok(())
    }

    fn lower_expr(&mut self, expr: &Expr) -> Result<Operand, LowerError> {
        match &expr.kind {
            ExprKind::IntLit(v) => Ok(Operand::ConstI32(*v)),
            ExprKind::BoolLit(v) => Ok(Operand::ConstBool(*v)),
            ExprKind::StrLit(s) => {
                let idx = intern(s, self.strings);
                Ok(Operand::Str(idx))
            }
            ExprKind::Var(name) => {
                let slot = self.slot_for(name, expr.pos)?;
                let ty = self.slot_type(slot);
                Ok(self.load(slot, ty))
            }
            ExprKind::Unary { op, operand, .. } => {
                let val = self.lower_expr(operand)?;
                let ty = match op {
                    AstUnOp::Neg => IrType::I32,
                    AstUnOp::Not => IrType::Bool,
                };
                let id = self.next_id();
                self.types.insert(id, ty);
                let op = match op {
                    AstUnOp::Neg => UnOp::Neg,
                    AstUnOp::Not => UnOp::Not,
                };
                self.emit(Instr::Unary { id, op, val, ty });
                Ok(Operand::Var(id))
            }
            ExprKind::Binary { op, lhs, rhs, .. } => {
                if *op == AstBinOp::Assign {
                    let name = match &lhs.kind {
                        ExprKind::Var(n) => n.clone(),
                        _ => {
                            return Err(LowerError {
                                pos: expr.pos,
                                message: "赋值运算符左侧必须是变量".to_owned(),
                            });
                        }
                    };
                    let slot = self.slot_for(&name, expr.pos)?;
                    let val = self.lower_expr(rhs)?;
                    self.emit(Instr::Store { ptr: slot, val: val.clone() });
                    return Ok(val);
                }

                let l = self.lower_expr(lhs)?;
                let r = self.lower_expr(rhs)?;
                let (op, ty) = lower_binop(*op, expr.pos)?;
                let id = self.next_id();
                self.types.insert(id, ty);
                self.emit(Instr::Bin {
                    id,
                    op,
                    lhs: l,
                    rhs: r,
                    ty,
                });
                Ok(Operand::Var(id))
            }
            ExprKind::Call { name, args } => {
                if name == "print" {
                    return self.lower_print(args, expr.pos);
                }
                // symbiosis 宿主 API：签名在此定型，权限由后端/runtime 检查。
                let (param_types, ret) = match symbiosis_signature(name) {
                    Some(sig) => sig,
                    None => self
                        .sigs
                        .get(name)
                        .cloned()
                        .ok_or_else(|| LowerError {
                            pos: expr.pos,
                            message: format!("调用未定义的函数 '{}'", name),
                        })?,
                };
                if param_types.len() != args.len() {
                    return Err(LowerError {
                        pos: expr.pos,
                        message: format!(
                            "函数 '{}' 需要 {} 个参数，实际传入 {} 个",
                            name,
                            param_types.len(),
                            args.len()
                        ),
                    });
                }
                let mut vals = Vec::new();
                for arg in args {
                    vals.push(self.lower_expr(arg)?);
                }
                let id = if ret == IrType::Void {
                    None
                } else {
                    let id = self.next_id();
                    self.types.insert(id, ret);
                    Some(id)
                };
                self.emit(Instr::Call {
                    id,
                    callee: name.clone(),
                    args: vals,
                    ty: ret,
                });
                Ok(match id {
                    Some(id) => Operand::Var(id),
                    None => Operand::Void,
                })
            }
        }
    }

    fn lower_print(&mut self, args: &[Expr], pos: Position) -> Result<Operand, LowerError> {
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                self.emit(Instr::Call {
                    id: None,
                    callee: "ix_print_space".to_owned(),
                    args: Vec::new(),
                    ty: IrType::Void,
                });
            }
            let val = self.lower_expr(arg)?;
            let callee = match self.operand_type(&val) {
                IrType::I32 => "ix_print_i32",
                IrType::Bool => "ix_print_bool",
                IrType::Str => "ix_print_str",
                other => {
                    return Err(LowerError {
                        pos,
                        message: format!("print 不支持类型 {}", other),
                    });
                }
            };
            self.emit(Instr::Call {
                id: None,
                callee: callee.to_owned(),
                args: vec![val],
                ty: IrType::Void,
            });
        }
        self.emit(Instr::Call {
            id: None,
            callee: "ix_print_nl".to_owned(),
            args: Vec::new(),
            ty: IrType::Void,
        });
        Ok(Operand::Void)
    }

    fn slot_type(&self, slot: VarId) -> IrType {
        *self.types.get(&slot).unwrap_or(&IrType::I32)
    }
}

/// symbiosis 宿主 API 的签名表（与 injex-std 的 API_PERMISSIONS 对应）。
///
/// 返回 `(参数类型列表, 返回类型)`。v0.1 用 i32/string 标量承载宿主数据：
/// - `host::list() -> string`：序列化的进程列表
/// - `host::attach(i32) -> i32`：句柄
/// - `mem::read(i32,i32,i32) -> string`：十六进制字节串
/// - 占位 API：`mem::write` / `inject::library` / `net::request` 无返回值
pub fn symbiosis_signature(name: &str) -> Option<(Vec<IrType>, IrType)> {
    let sig = match name {
        "host::list" => (vec![], IrType::Str),
        "host::attach" => (vec![IrType::I32], IrType::I32),
        "mem::read" => (
            vec![IrType::I32, IrType::I32, IrType::I32],
            IrType::Str,
        ),
        "mem::write" => (vec![IrType::I32, IrType::I32, IrType::Str], IrType::Void),
        "inject::library" => (vec![IrType::I32, IrType::Str], IrType::Void),
        "host::spawn" => (vec![IrType::Str], IrType::I32),
        "net::request" => (vec![IrType::Str], IrType::Str),
        _ => return None,
    };
    Some(sig)
}

fn lower_binop(op: AstBinOp, pos: Position) -> Result<(BinOp, IrType), LowerError> {
    let mapped = match op {
        AstBinOp::Add => (BinOp::Add, IrType::I32),
        AstBinOp::Sub => (BinOp::Sub, IrType::I32),
        AstBinOp::Mul => (BinOp::Mul, IrType::I32),
        AstBinOp::Div => (BinOp::Div, IrType::I32),
        AstBinOp::Mod => (BinOp::Mod, IrType::I32),
        AstBinOp::Eq => (BinOp::Eq, IrType::Bool),
        AstBinOp::Ne => (BinOp::Ne, IrType::Bool),
        AstBinOp::Lt => (BinOp::Lt, IrType::Bool),
        AstBinOp::Gt => (BinOp::Gt, IrType::Bool),
        AstBinOp::Le => (BinOp::Le, IrType::Bool),
        AstBinOp::Ge => (BinOp::Ge, IrType::Bool),
        AstBinOp::And => (BinOp::And, IrType::Bool),
        AstBinOp::Or => (BinOp::Or, IrType::Bool),
        AstBinOp::Assign => {
            return Err(LowerError {
                pos,
                message: "内部错误：赋值已单独处理".to_owned(),
            });
        }
    };
    Ok(mapped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use injex_lexer::Lexer;
    use injex_parser::Parser;

    #[test]
    fn lowers_hello_program() {
        let src = r#"
            let x: i32 = 42;
            fn add(a: i32, b: i32) -> i32 { return a + b; }
            fn main() {
                if x > 10 { print("big"); }
                print(add(x, 3));
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let module = lower_program(&program).unwrap();
        assert_eq!(module.globals.len(), 1);
        assert_eq!(module.globals[0].name, "x");
        assert_eq!(module.functions.len(), 2);
        assert_eq!(module.functions[0].name, "add");
        assert_eq!(module.functions[1].name, "main");
        assert!(module.functions[1].blocks.len() >= 4);
        assert!(module.strings.contains(&"big".to_owned()));
    }
}
