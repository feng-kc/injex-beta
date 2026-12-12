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
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrType {
    /// 无返回值。
    Void,
    /// 32 位整数（对应 Injex `i32` 与 `bool` 的运行时表示）。
    I32,
    /// 64 位整数（wasm i64；地址/句柄/长度用）。
    I64,
    /// 8 位无符号整数（wasm/LLVM 中以 i32 承载，语义范围 0..=255）。
    U8,
    /// 布尔值。
    Bool,
    /// 字符串（指向全局字符串常量的指针）。
    Str,
    /// 结构体值（索引到 [`Module::structs`]，值本身为指向实例内存的指针）。
    Struct(usize),
    /// 动态数组（引用语义；值为指向 `{ptr,len,cap}` 描述符的指针）。
    Vec(Box<IrType>),
}

impl fmt::Display for IrType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrType::Void => write!(f, "void"),
            IrType::I32 => write!(f, "i32"),
            IrType::I64 => write!(f, "i64"),
            IrType::U8 => write!(f, "u8"),
            IrType::Bool => write!(f, "bool"),
            IrType::Str => write!(f, "string"),
            IrType::Struct(id) => write!(f, "struct#{}", id),
            IrType::Vec(inner) => write!(f, "Vec<{}>", inner),
        }
    }
}

/// struct 字段的 IR 描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructFieldInfo {
    /// 字段名。
    pub name: String,
    /// 字段类型。
    pub ty: IrType,
    /// 在实例内存块中的字节偏移（每字段 4 字节）。
    pub offset: u32,
}

/// struct 的 IR 描述（布局信息供 wasm codegen 使用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructInfo {
    /// 类型名（源码中的 struct 名）。
    pub name: String,
    /// 字段（按声明顺序）。
    pub fields: Vec<StructFieldInfo>,
    /// 实例总字节大小。
    pub size: u32,
}

impl StructInfo {
    /// 查找字段，返回 `(字段信息, 序号)`。
    pub fn field(&self, name: &str) -> Option<(&StructFieldInfo, usize)> {
        self.fields
            .iter()
            .enumerate()
            .find(|(_, f)| f.name == name)
            .map(|(idx, f)| (f, idx))
    }
}

/// 操作数：常量或虚拟寄存器引用。
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    /// 整数字面量。
    ConstI32(i64),
    /// u8 字面量。
    ConstU8(u8),
    /// i64 字面量。
    ConstI64(i64),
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
    /// 构造结构体实例：分配实例内存并写入各字段。结果为实例指针。
    StructNew {
        /// 结果指针值编号。
        id: VarId,
        /// struct 在模块注册表里的索引。
        struct_id: usize,
        /// 按字段声明顺序排列的字段值。
        fields: Vec<Operand>,
        /// 与 `fields` 一一对应的字段字节偏移。
        field_offsets: Vec<u32>,
    },
    /// 读取结构体字段（编译为 `i32.load(base + offset)`）。
    FieldLoad {
        /// 结果值编号。
        id: VarId,
        /// 实例指针操作数。
        base: Operand,
        /// 字段字节偏移。
        offset: u32,
        /// 字段类型。
        ty: IrType,
    },
    /// 写入结构体字段（编译为 `i32.store(base + offset)`）。
    FieldStore {
        /// 实例指针操作数。
        base: Operand,
        /// 字段字节偏移。
        offset: u32,
        /// 待写入值。
        val: Operand,
    },
    /// 结构体值拷贝（Copy 语义）：分配新实例并复制全部字节。
    StructCopy {
        /// 结果指针值编号。
        id: VarId,
        /// 源实例指针。
        src: Operand,
        /// 拷贝字节数。
        size: u32,
    },
    /// 构造 Vec：分配描述符 + 数据区并填充元素，结果为描述符指针。
    VecNew {
        /// 结果描述符指针编号。
        id: VarId,
        /// 元素类型。
        elem_ty: IrType,
        /// 元素值。
        items: Vec<Operand>,
    },
    /// `v.len() -> i32`。
    VecLen {
        /// 结果值编号。
        id: VarId,
        /// Vec 描述符指针。
        base: Operand,
    },
    /// `v.get(i) -> T`。
    VecGet {
        /// 结果值编号。
        id: VarId,
        /// Vec 描述符指针。
        base: Operand,
        /// 下标。
        index: Operand,
        /// 元素类型。
        elem_ty: IrType,
    },
    /// `v.push(item)`（可能重新分配数据区并更新描述符）。
    VecPush {
        /// Vec 描述符指针。
        base: Operand,
        /// 待追加元素。
        item: Operand,
        /// 元素类型。
        elem_ty: IrType,
    },
    /// `v.set(i, item)`。
    VecSet {
        /// Vec 描述符指针。
        base: Operand,
        /// 下标。
        index: Operand,
        /// 元素值。
        item: Operand,
        /// 元素类型。
        elem_ty: IrType,
    },
    /// 显式类型转换（不做隐式转换；仅 u8_to_i32 / i32_to_u8）。
    Cast {
        /// 结果值编号。
        id: VarId,
        /// 转换方向。
        op: CastOp,
        /// 源操作数。
        val: Operand,
    },
}

/// 显式类型转换方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CastOp {
    /// `u8 -> i32`（零扩展）。
    U8ToI32,
    /// `i32 -> u8`（截断到低 8 位）。
    I32ToU8,
    /// `i64 -> i32`（截断到低 32 位，仅用于 print）。
    I64ToI32,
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
    /// 参数 IR 类型（顺序与 param_ids 一致，供 codegen 选择 wasm 值类型）。
    pub param_types: Vec<IrType>,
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
    /// struct 类型注册表（索引即 `IrType::Struct` 的值）。
    pub structs: Vec<StructInfo>,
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

fn to_ir_type(ty: &AstType, structs: &[StructInfo]) -> Result<IrType, LowerError> {
    match ty {
        AstType::I32 => Ok(IrType::I32),
        AstType::I64 => Ok(IrType::I64),
        AstType::U8 => Ok(IrType::U8),
        AstType::Bool => Ok(IrType::Bool),
        AstType::Str => Ok(IrType::Str),
        AstType::Vec(inner) => Ok(IrType::Vec(Box::new(to_ir_type(inner, structs)?))),
        AstType::Named(name) => structs
            .iter()
            .position(|s| s.name == *name)
            .map(IrType::Struct)
            .ok_or_else(|| LowerError {
                pos: Position::default(),
                message: format!("未定义的 struct 类型 '{}'", name),
            }),
        // SelfType 在 impl 方法降级时会被替换为所属 struct 的实际类型。
        AstType::SelfType => Err(LowerError {
            pos: Position::default(),
            message: "self 类型只能出现在 impl 方法的第一个参数".to_owned(),
        }),
        AstType::F64 => Err(LowerError {
            pos: Position::default(),
            message: format!("暂不支持类型 {}", ty_name(ty)),
        }),
    }
}

fn ty_name(ty: &AstType) -> String {
    match ty {
        AstType::I32 => "i32".to_owned(),
        AstType::U8 => "u8".to_owned(),
        AstType::I64 => "i64".to_owned(),
        AstType::F64 => "f64".to_owned(),
        AstType::Bool => "bool".to_owned(),
        AstType::Str => "string".to_owned(),
        AstType::Named(n) => n.clone(),
        AstType::SelfType => "self".to_owned(),
        AstType::Vec(inner) => format!("Vec<{}>", ty_name(inner)),
    }
}

/// 将 AST 程序降级为 IxIR 模块。
pub fn lower_program(program: &Program) -> Result<Module, LowerError> {
    // 1. 构建 struct 注册表（i64 占 8 字节且 8 字节对齐；其余 4 字节）。
    let mut structs: Vec<StructInfo> = Vec::new();
    for item in &program.items {
        if let Item::Struct(def) = item {
            let mut fields = Vec::new();
            let mut cursor = 0u32;
            for f in def.fields.iter() {
                let ty = simple_field_type(&f.ty, &structs, f.pos)?;
                let size = if ty == IrType::I64 { 8 } else { 4 };
                if size == 8 && !cursor.is_multiple_of(8) {
                    cursor += 4; // 8 字节对齐
                }
                fields.push(StructFieldInfo {
                    name: f.name.clone(),
                    ty,
                    offset: cursor,
                });
                cursor += size;
            }
            let size = if !cursor.is_multiple_of(8) { cursor + 4 } else { cursor };
            structs.push(StructInfo {
                name: def.name.clone(),
                fields,
                size,
            });
        }
    }

    // 2. 收集函数签名（含 impl 方法，名字已由 parser 修饰）。
    let effective = effective_functions(program);
    let mut sigs: HashMap<String, (Vec<IrType>, IrType)> = HashMap::new();
    for f in &effective {
        let params = f
            .params
            .iter()
            .map(|p| to_ir_type(&p.ty, &structs))
            .collect::<Result<Vec<_>, _>>()?;
        let ret = match &f.ret {
            Some(t) => to_ir_type(t, &structs)?,
            None => IrType::Void,
        };
        sigs.insert(f.name.clone(), (params, ret));
    }

    let mut strings: Vec<String> = Vec::new();
    let mut next_var: VarId = 0;
    let mut globals = Vec::new();
    let mut global_map = HashMap::new();

    for item in &program.items {
        if let Item::Var(v) = item {
            let ty = to_ir_type(&v.ty, &structs)?;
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
    for f in &effective {
        let mut initial_types: HashMap<VarId, IrType> = HashMap::new();
        for g in &globals {
            initial_types.insert(g.id, g.ty.clone());
        }
        let mut lowerer = FnLowerer {
            strings: &mut strings,
            sigs: &sigs,
            globals: &global_map,
            structs: &structs,
            struct_names: structs.iter().map(|s| s.name.clone()).collect(),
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

    Ok(Module {
        functions,
        globals,
        strings,
        structs,
    })
}

/// 收集顶层函数与 impl 方法（方法名已修饰、SelfType 已替换为所属 struct）。
fn effective_functions(program: &Program) -> Vec<FnDecl> {
    let mut out: Vec<FnDecl> = program
        .items
        .iter()
        .filter_map(|it| match it { Item::Fn(f) => Some(f.clone()), _ => None })
        .collect();
    for item in &program.items {
        if let Item::Impl(block) = item {
            for m in &block.methods {
                let mut method = m.clone();
                method.name = injex_parser::mangle_method(&block.type_name, &m.name);
                for p in &mut method.params {
                    if p.ty == injex_parser::Type::SelfType {
                        p.ty = injex_parser::Type::Named(block.type_name.clone());
                    }
                }
                out.push(method);
            }
        }
    }
    out
}

/// struct 字段类型解析：仅允许标量或已定义 struct（递归已在 parser 校验）。
fn simple_field_type(
    ty: &AstType,
    structs: &[StructInfo],
    pos: Position,
) -> Result<IrType, LowerError> {
    match ty {
        AstType::I32 => Ok(IrType::I32),
        AstType::I64 => Ok(IrType::I64),
        AstType::U8 => Ok(IrType::U8),
        AstType::Bool => Ok(IrType::Bool),
        AstType::Str => Ok(IrType::Str),
        AstType::Vec(inner) => Ok(IrType::Vec(Box::new(simple_field_type(inner, structs, pos)?))),
        AstType::Named(name) => structs
            .iter()
            .position(|s| s.name == *name)
            .map(IrType::Struct)
            .ok_or_else(|| LowerError {
                pos,
                message: format!("struct 字段使用了未定义类型 '{}'", name),
            }),
        AstType::SelfType => Err(LowerError {
            pos,
            message: "struct 字段不能使用 self 类型".to_owned(),
        }),
        AstType::F64 => Err(LowerError {
            pos,
            message: format!("struct 字段不支持类型 '{}'", ty_name(ty)),
        }),
    }
}

fn const_operand(expr: &Expr, strings: &mut Vec<String>) -> Result<Operand, LowerError> {
    match &expr.kind {
        ExprKind::IntLit(v) => Ok(Operand::ConstI32(*v)),
        ExprKind::U8Lit(v) => Ok(Operand::ConstU8(*v)),
        ExprKind::I64Lit(v) => Ok(Operand::ConstI64(*v)),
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
    structs: &'a [StructInfo],
    struct_names: Vec<String>,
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
            Operand::ConstU8(_) => IrType::U8,
            Operand::ConstI64(_) => IrType::I64,
            Operand::ConstBool(_) => IrType::Bool,
            Operand::Str(_) => IrType::Str,
            Operand::Var(id) => self.types.get(id).cloned().unwrap_or(IrType::I32),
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
        self.types.insert(id, ty.clone());
        self.emit(Instr::Load { id, ptr, ty });
        Operand::Var(id)
    }

    fn lower_fn(&mut self, f: &FnDecl) -> Result<Function, LowerError> {
        let ret = match &f.ret {
            Some(t) => to_ir_type(t, self.structs)?,
            None => IrType::Void,
        };

        let mut param_ids = Vec::new();
        let mut param_names = Vec::new();
        let mut param_types = Vec::new();
        for p in &f.params {
            let ty = to_ir_type(&p.ty, self.structs)?;
            param_types.push(ty.clone());
            let value_id = self.next_id();
            self.types.insert(value_id, ty.clone());
            let ptr = self.next_id();
            self.types.insert(ptr, ty.clone());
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
            param_types,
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
                let ty = to_ir_type(&decl.ty, self.structs)?;
                let init = self.lower_expr(&decl.init)?;
                let init = self.coerce_operand(init, ty.clone(), decl.pos)?;
                let init = self.copy_if_struct(init);
                let ptr = self.next_id();
                self.types.insert(ptr, ty.clone());
                self.emit(Instr::Alloca { id: ptr, ty });
                self.emit(Instr::Store {
                    ptr,
                    val: init,
                });
                self.locals.insert(decl.name.clone(), ptr);
            }
            Stmt::Return { value, .. } => {
                let val = match value {
                    Some(e) => {
                        let v = self.lower_expr(e)?;
                        Some(self.copy_if_struct(v))
                    }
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
            ExprKind::MethodCall { .. } => Err(LowerError {
                pos: expr.pos,
                message: "方法调用未归一化：请检查 parser 校验".to_owned(),
            }),
            ExprKind::IntLit(v) => Ok(Operand::ConstI32(*v)),
            ExprKind::U8Lit(v) => Ok(Operand::ConstU8(*v)),
            ExprKind::I64Lit(v) => Ok(Operand::ConstI64(*v)),
            ExprKind::BoolLit(v) => Ok(Operand::ConstBool(*v)),
            ExprKind::VecLiteral { items } => {
                let mut vals = Vec::new();
                let mut elem_ty: Option<IrType> = None;
                for it in items {
                    let v = self.lower_expr(it)?;
                    let vt = self.operand_type(&v);
                    match &elem_ty {
                        None => elem_ty = Some(vt),
                        Some(t) if *t == vt => {}
                        Some(t) => {
                            return Err(LowerError {
                                pos: expr.pos,
                                message: format!("Vec 元素类型不一致：{} 与 {}", t, vt),
                            });
                        }
                    }
                    vals.push(v);
                }
                let elem_ty = elem_ty.unwrap_or(IrType::I32); // 空 Vec 默认 I32，由上下文 coerce
                let id = self.next_id();
                self.types.insert(id, IrType::Vec(Box::new(elem_ty.clone())));
                self.emit(Instr::VecNew { id, elem_ty, items: vals });
                Ok(Operand::Var(id))
            }
            ExprKind::StrLit(s) => {
                let idx = intern(s, self.strings);
                Ok(Operand::Str(idx))
            }
            ExprKind::Var(name) => {
                let slot = self.slot_for(name, expr.pos)?;
                let ty = self.slot_type(slot);
                Ok(self.load(slot, ty))
            }
            ExprKind::StructLiteral { name, fields } => {
                let struct_id = self
                    .struct_names
                    .iter()
                    .position(|n| n == name)
                    .ok_or_else(|| LowerError {
                        pos: expr.pos,
                        message: format!("未定义的 struct 类型 '{}'", name),
                    })?;
                let info = self.structs[struct_id].clone();
                // 校验字段完整性与未知字段。
                for (fname, _) in fields {
                    if info.field(fname).is_none() {
                        return Err(LowerError {
                            pos: expr.pos,
                            message: format!("struct '{}' 无字段 '{}'", name, fname),
                        });
                    }
                }
                if fields.len() != info.fields.len() {
                    return Err(LowerError {
                        pos: expr.pos,
                        message: format!(
                            "struct '{}' 需要 {} 个字段，实际提供 {} 个",
                            name,
                            info.fields.len(),
                            fields.len()
                        ),
                    });
                }
                // 按声明顺序排列字段值。
                let mut values: Vec<Option<Operand>> = vec![None; info.fields.len()];
                for (fname, fexpr) in fields {
                    let (_, idx) = info.field(fname).unwrap();
                    let v = self.lower_expr(fexpr)?;
                    let expected = info.fields[idx].ty.clone();
                    let v = self.coerce_operand(v, expected, fexpr.pos)?;
                    values[idx] = Some(v);
                }
                let values: Vec<Operand> = values
                    .into_iter()
                    .map(|v| v.ok_or_else(|| LowerError {
                        pos: expr.pos,
                        message: format!("struct '{}' 缺少字段初始化", name),
                    }))
                    .collect::<Result<_, _>>()?;
                let id = self.next_id();
                self.types.insert(id, IrType::Struct(struct_id));
                self.emit(Instr::StructNew {
                    id,
                    struct_id,
                    fields: values,
                    field_offsets: info.fields.iter().map(|f| f.offset).collect(),
                });
                Ok(Operand::Var(id))
            }
            ExprKind::FieldAccess { object, field } => {
                let base = self.lower_expr(object)?;
                let base_ty = self.operand_type(&base);
                let struct_id = match base_ty {
                    IrType::Struct(id) => id,
                    other => {
                        return Err(LowerError {
                            pos: expr.pos,
                            message: format!("字段访问需要 struct 值，发现 {}", other),
                        });
                    }
                };
                let info = &self.structs[struct_id];
                let (finfo, _) = info.field(field).ok_or_else(|| LowerError {
                    pos: expr.pos,
                    message: format!("struct '{}' 无字段 '{}'", info.name, field),
                })?;
                let (offset, ty) = (finfo.offset, finfo.ty.clone());
                let id = self.next_id();
                self.types.insert(id, ty.clone());
                self.emit(Instr::FieldLoad {
                    id,
                    base,
                    offset,
                    ty,
                });
                Ok(Operand::Var(id))
            }
            ExprKind::Unary { op, operand, .. } => {
                let val = self.lower_expr(operand)?;
                let ty = match op {
                    AstUnOp::Neg => IrType::I32,
                    AstUnOp::Not => IrType::Bool,
                };
                let id = self.next_id();
                self.types.insert(id, ty.clone());
                let op = match op {
                    AstUnOp::Neg => UnOp::Neg,
                    AstUnOp::Not => UnOp::Not,
                };
                self.emit(Instr::Unary { id, op, val, ty });
                Ok(Operand::Var(id))
            }
            ExprKind::Binary { op, lhs, rhs, .. } => {
                if *op == AstBinOp::Assign {
                    match &lhs.kind {
                        ExprKind::Var(n) => {
                            let slot = self.slot_for(n, expr.pos)?;
                            let expected = self.slot_type(slot);
                            let val = self.lower_expr(rhs)?;
                            let val = self.coerce_operand(val, expected, expr.pos)?;
                            self.emit(Instr::Store { ptr: slot, val: val.clone() });
                            return Ok(val);
                        }
                        ExprKind::FieldAccess { object, field } => {
                            let base = self.lower_expr(object)?;
                            let base_ty = self.operand_type(&base);
                            let struct_id = match base_ty {
                                IrType::Struct(id) => id,
                                other => {
                                    return Err(LowerError {
                                        pos: expr.pos,
                                        message: format!("字段赋值需要 struct 值，发现 {}", other),
                                    });
                                }
                            };
                            let info = &self.structs[struct_id];
                            let (finfo, _) = info.field(field).ok_or_else(|| LowerError {
                                pos: expr.pos,
                                message: format!("struct '{}' 无字段 '{}'", info.name, field),
                            })?;
                            let (offset, fty) = (finfo.offset, finfo.ty.clone());
                            let val = self.lower_expr(rhs)?;
                            let val = self.coerce_operand(val, fty, expr.pos)?;
                            self.emit(Instr::FieldStore {
                                base,
                                offset,
                                val: val.clone(),
                            });
                            return Ok(val);
                        }
                        _ => {
                            return Err(LowerError {
                                pos: expr.pos,
                                message: "赋值运算符左侧必须是变量或结构体字段".to_owned(),
                            });
                        }
                    }
                }

                let l = self.lower_expr(lhs)?;
                let r = self.lower_expr(rhs)?;
                let (op, ty) = lower_binop(*op, expr.pos)?;
                let id = self.next_id();
                self.types.insert(id, ty.clone());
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
                // Vec 内置方法（parser 已归一化为 __vec_* 调用）。
                if name.starts_with("__vec_") {
                    return self.lower_vec_call(name, args, expr.pos);
                }
                // 显式转换内置函数（不做隐式转换）。
                if name == "u8_to_i32" || name == "i32_to_u8" {
                    if args.len() != 1 {
                        return Err(LowerError {
                            pos: expr.pos,
                            message: format!("'{}' 需要 1 个参数", name),
                        });
                    }
                    let val = self.lower_expr(&args[0])?;
                    let (op, ty) = if name == "u8_to_i32" {
                        (CastOp::U8ToI32, IrType::I32)
                    } else {
                        (CastOp::I32ToU8, IrType::U8)
                    };
                    let id = self.next_id();
                    self.types.insert(id, ty);
                    self.emit(Instr::Cast { id, op, val });
                    return Ok(Operand::Var(id));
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
                for (arg, expected) in args.iter().zip(param_types.iter()) {
                    let v = self.lower_expr(arg)?;
                    let v = self.coerce_operand(v, expected.clone(), arg.pos)?;
                    vals.push(self.copy_if_struct(v));
                }
                let id = if ret == IrType::Void {
                    None
                } else {
                    let id = self.next_id();
                    self.types.insert(id, ret.clone());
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
            let val = if self.operand_type(&val) == IrType::U8 {
                let id = self.next_id();
                self.types.insert(id, IrType::I32);
                self.emit(Instr::Cast {
                    id,
                    op: CastOp::U8ToI32,
                    val,
                });
                Operand::Var(id)
            } else if self.operand_type(&val) == IrType::I64 {
                // v0.3 限制：i64 打印截断到低 32 位（pid 等场景足够）。
                let id = self.next_id();
                self.types.insert(id, IrType::I32);
                self.emit(Instr::Cast {
                    id,
                    op: CastOp::I64ToI32,
                    val,
                });
                Operand::Var(id)
            } else {
                val
            };
            let callee = match self.operand_type(&val) {
                IrType::I32 => "ix_print_i32",
                IrType::Bool => "ix_print_bool",
                IrType::Str => "ix_print_str",
                other => {
                    return Err(LowerError {
                        pos,
                        message: format!("print 不支持类型 {}（请访问 struct 字段）", other),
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
        self.types.get(&slot).cloned().unwrap_or(IrType::I32)
    }

    /// Vec 内置方法降级：__vec_len / __vec_get / __vec_push / __vec_set。
    fn lower_vec_call(
        &mut self,
        name: &str,
        args: &[Expr],
        pos: Position,
    ) -> Result<Operand, LowerError> {
        let base = self.lower_expr(&args[0])?;
        let elem_ty = match self.operand_type(&base) {
            IrType::Vec(inner) => *inner,
            other => {
                return Err(LowerError {
                    pos,
                    message: format!("Vec 方法需要 Vec 接收者，发现 {}", other),
                });
            }
        };
        match name {
            "__vec_len" => {
                let id = self.next_id();
                self.types.insert(id, IrType::I32);
                self.emit(Instr::VecLen { id, base });
                Ok(Operand::Var(id))
            }
            "__vec_get" => {
                let index = self.lower_expr(&args[1])?;
                let id = self.next_id();
                self.types.insert(id, elem_ty.clone());
                self.emit(Instr::VecGet { id, base, index, elem_ty });
                Ok(Operand::Var(id))
            }
            "__vec_push" => {
                let item = self.lower_expr(&args[1])?;
                let item = self.coerce_operand(item, elem_ty.clone(), pos)?;
                self.emit(Instr::VecPush { base, item, elem_ty });
                Ok(Operand::Void)
            }
            "__vec_set" => {
                let index = self.lower_expr(&args[1])?;
                let item = self.lower_expr(&args[2])?;
                let item = self.coerce_operand(item, elem_ty.clone(), pos)?;
                self.emit(Instr::VecSet { base, index, item, elem_ty });
                Ok(Operand::Void)
            }
            _ => Err(LowerError { pos, message: format!("未知 Vec 方法 {}", name) }),
        }
    }

    /// struct 为 Copy 语义：每次赋值/传参/返回都深拷贝实例，避免别名。
    fn copy_if_struct(&mut self, val: Operand) -> Operand {
        let ty = self.operand_type(&val);
        let IrType::Struct(struct_id) = ty else {
            return val;
        };
        let size = self.structs[struct_id].size;
        let id = self.next_id();
        self.types.insert(id, ty);
        self.emit(Instr::StructCopy {
            id,
            src: val,
            size,
        });
        Operand::Var(id)
    }

    /// 显式转换点由内置函数提供；此处只处理上下文推断（如 `let b: u8 = 5;`）
    /// 与标量类型一致性校验，绝不引入跨语义隐式转换。
    fn coerce_operand(
        &mut self,
        val: Operand,
        expected: IrType,
        pos: Position,
    ) -> Result<Operand, LowerError> {
        let actual = self.operand_type(&val);
        if actual == expected {
            return Ok(val);
        }
        // 整数字面量按上下文推断为 u8（仅在 0..=255 内）。
        if expected == IrType::U8 && actual == IrType::I32 {
            if let Operand::ConstI32(v) = val {
                if (0..=255).contains(&v) {
                    return Ok(Operand::ConstU8(v as u8));
                }
                return Err(LowerError {
                    pos,
                    message: format!("整数字面量 {} 超出 u8 范围 0..=255", v),
                });
            }
        }
        // 整数字面量按上下文推断为 i64（地址/句柄/长度场景）。
        if expected == IrType::I64 && actual == IrType::I32 {
            if let Operand::ConstI32(v) = val {
                return Ok(Operand::ConstI64(v));
            }
        }
        Err(LowerError {
            pos,
            message: format!("类型不匹配：需要 {}，发现 {}", expected, actual),
        })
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
        // v0.3 结构化 symbiosis API。
        "host::list" => (vec![], IrType::Vec(Box::new(IrType::Struct(0)))), // Process = struct#0（预置顺序）
        "host::attach" => (vec![IrType::I64], IrType::Struct(1)),           // Handle = struct#1
        "host::spawn" => (vec![IrType::Str], IrType::Struct(1)),
        "__handle_read" => (
            vec![IrType::Struct(1), IrType::I64, IrType::I64],
            IrType::Vec(Box::new(IrType::U8)),
        ),
        "__handle_write" => (
            vec![IrType::Struct(1), IrType::I64, IrType::Vec(Box::new(IrType::U8))],
            IrType::Void,
        ),
        "__handle_stat" => (vec![IrType::Struct(1)], IrType::Str),
        "inject::library" => (vec![IrType::Struct(1), IrType::Str], IrType::Void),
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
