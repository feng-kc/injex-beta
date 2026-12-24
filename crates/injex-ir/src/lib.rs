//! IxIR：Injex 自定义 SSA 风格中间表示。
//!
//! 每个指令结果拥有唯一的虚拟寄存器编号（VarId），局部变量通过
//! `Alloca`/`Load`/`Store` 建模（与 LLVM 的 O0 风格一致），控制流用
//! 基本块 + 显式分支表示。`injex-codegen` 负责将其降级到 LLVM IR。

use std::collections::{HashMap, HashSet};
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
    /// 16 位无符号整数（WinApi ABI）。
    U16,
    /// 32 位无符号整数（WinApi ABI）。
    U32,
    /// 64 位 IEEE 浮点（与 Injex `f64` / `float` / `double` 对应）。
    F64,
    /// 布尔值。
    Bool,
    /// 字符串（指向全局字符串常量的指针）。
    Str,
    /// 结构体值（索引到 [`Module::structs`]，值本身为指向实例内存的指针）。
    Struct(usize),
    /// 动态数组（引用语义；值为指向 `{ptr,len,cap}` 描述符的指针）。
    Vec(Box<IrType>),
    /// 裸 C 函数指针（仅 extern/repr(C) 位置）。
    Fn(Vec<IrType>, Box<IrType>),
    /// C 指针（仅 extern/repr(C) 位置）。
    Ptr(Box<IrType>, bool),
}

impl fmt::Display for IrType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrType::Void => write!(f, "void"),
            IrType::I32 => write!(f, "i32"),
            IrType::I64 => write!(f, "i64"),
            IrType::U8 => write!(f, "u8"),
            IrType::U16 => write!(f, "u16"),
            IrType::U32 => write!(f, "u32"),
            IrType::F64 => write!(f, "f64"),
            IrType::Bool => write!(f, "bool"),
            IrType::Str => write!(f, "string"),
            IrType::Struct(id) => write!(f, "struct#{}", id),
            IrType::Vec(inner) => write!(f, "Vec<{}>", inner),
            IrType::Fn(params, ret) => {
                let ps = params.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", ");
                write!(f, "fn({}) -> {}", ps, ret)
            }
            IrType::Ptr(inner, mutable) => {
                write!(f, "*{} {}", if *mutable { "mut" } else { "const" }, inner)
            }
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
    /// 字段（按声明顺序；异常子类已平铺 Error 的字段）。
    pub fields: Vec<StructFieldInfo>,
    /// 实例总字节大小。
    pub size: u32,
    /// 父类索引（异常类为 Error 的索引；普通 struct 为 `None`）。
    pub parent: Option<usize>,
    /// 是否属于 Error 异常类层次。
    pub is_error: bool,
    /// 是否声明 `#[repr(C)]`。
    pub repr_c: bool,
    /// C 布局的整体对齐（非 repr(C) 固定为 8）。
    pub c_align: u32,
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

/// 自创标量类型的语义描述：逻辑 bit 宽 + 符号性进类型身份，物理统一 i32/i64。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomScalarInfo {
    pub name: String,
    pub bits: u32,
    pub signed: bool,
    /// 声明的直接隐式转换目标（类型名，parser 已校验）。
    pub implicit_to: Vec<String>,
}

impl CustomScalarInfo {
    /// 字面量后缀：`u12` / `i7`。
    pub fn suffix(&self) -> String {
        format!("{}{}", if self.signed { 'i' } else { 'u' }, self.bits)
    }

    /// `size_of` 返回的逻辑字节数（bit 宽向上取整到字节）。
    pub fn logical_bytes(&self) -> u32 {
        self.bits.div_ceil(8)
    }

    /// 物理承载类型：不超过 32 位用 i32，其余用 i64；三后端共用此口径。
    pub fn physical_type(&self) -> IrType {
        if self.bits <= 32 { IrType::I32 } else { IrType::I64 }
    }

    /// 按逻辑位宽裁剪：无符号取低 N 位；有符号在低 N 位基础上按符号扩展。
    pub fn mask(&self, value: i64) -> i64 {
        if self.bits >= 64 {
            return value;
        }
        let width = self.bits;
        let modulus = 1i128 << width;
        let mut masked = (value as i128) & (modulus - 1);
        if self.signed && masked >= (1i128 << (width - 1)) {
            masked -= modulus;
        }
        masked as i64
    }
}

/// 按字面量后缀查自创标量类型。
pub fn custom_by_suffix<'a>(customs: &'a [CustomScalarInfo], suffix: &str) -> Option<&'a CustomScalarInfo> {
    customs.iter().find(|c| c.suffix() == suffix)
}

/// 按 (bits, signed) 形状查自创标量类型；同形状声明在收集期已拒绝。
pub fn custom_by_shape<'a>(
    customs: &'a [CustomScalarInfo],
    shape: &(u32, bool),
) -> Option<&'a CustomScalarInfo> {
    customs.iter().find(|c| c.bits == shape.0 && c.signed == shape.1)
}

fn scalar_shape(shape: &(u32, bool)) -> String {
    format!("{}{}", if shape.1 { 'i' } else { 'u' }, shape.0)
}

/// 收集自创标量声明；bit 宽限于 1..=64，重名与同后缀声明一并拒绝。
pub fn collect_custom_scalar_infos(program: &Program) -> Result<Vec<CustomScalarInfo>, LowerError> {
    let mut out: Vec<CustomScalarInfo> = Vec::new();
    for item in &program.items {
        let Item::TypeDecl(decl) = item else { continue };
        if !(1..=64).contains(&decl.bits) {
            return Err(LowerError {
                pos: decl.pos,
                message: format!("自创标量 '{}' 的 bit 宽须在 1..=64，发现 {}", decl.name, decl.bits),
            });
        }
        if out.iter().any(|c| c.name == decl.name) {
            return Err(LowerError {
                pos: decl.pos,
                message: format!("自创标量 '{}' 重复定义", decl.name),
            });
        }
        let info = CustomScalarInfo {
            name: decl.name.clone(),
            bits: decl.bits,
            signed: decl.signed,
            implicit_to: decl.implicit_to.clone(),
        };
        if out.iter().any(|c| c.suffix() == info.suffix()) {
            return Err(LowerError {
                pos: decl.pos,
                message: format!("自创标量后缀 '{}' 与已有声明冲突", info.suffix()),
            });
        }
        out.push(info);
    }
    Ok(out)
}

/// 操作数：常量或虚拟寄存器引用。
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    /// 整数字面量。
    ConstI32(i64),
    /// u8 字面量。
    ConstU8(u8),
    /// u16 字面量。
    ConstU16(u16),
    /// u32 字面量。
    ConstU32(u32),
    /// i64 字面量。
    ConstI64(i64),
    /// f64 字面量。
    ConstF64(f64),
    /// 布尔字面量。
    ConstBool(bool),
    /// 空指针字面量。
    NullPtr,
    /// 字符串常量在 [`Module::strings`] 中的索引。
    Str(usize),
    /// 宽字符串常量在 [`Module::wide_strings`] 中的索引。
    WideStr(usize),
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
    /// `&`
    BitAnd,
    /// `|`
    BitOr,
    /// `^`
    BitXor,
    /// `<<`
    Shl,
    /// `>>`（算术右移）
    Shr,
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
        /// 结果类型（比较运算为 Bool；f64 算术为 F64）。
        ty: IrType,
        /// 操作数类型；用于区分“结果是 bool 但操作数是 f64”的比较。
        operand_ty: IrType,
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
    /// 取顶层函数地址：作为裸 C 函数指针传给 extern 或写入 repr(C) 字段。
    FuncAddr {
        id: VarId,
        name: String,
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
    /// 通过函数指针值间接调用（如 GetProcAddress 返回的地址）。
    IndirectCall {
        id: Option<VarId>,
        callee: Operand,
        args: Vec<Operand>,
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
        /// 字段类型（决定后端 store 宽度）。
        ty: IrType,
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
    /// 把异常值写入错误槽（类型 id + 值指针 + name/message 槽指针），并置标志位。
    SetError {
        /// 异常类型索引。
        struct_id: usize,
        /// 异常实例值（struct 指针）。
        value: Operand,
    },
    /// 读取错误槽标志到虚拟寄存器（0 = 无异常）。
    IsError {
        /// 结果寄存器（i32）。
        id: VarId,
    },
    /// 清除错误槽标志（进入 catch 后调用）。
    ClearError,
    /// 判断当前异常是否匹配指定类型（含 Error 兜底）。
    ErrorMatches {
        /// 结果寄存器（i32 布尔）。
        id: VarId,
        /// 目标异常类型索引。
        struct_id: usize,
    },
    /// 把当前异常值复制并绑定到 catch 变量。
    BindCaught {
        /// 结果寄存器（异常实例指针）。
        id: VarId,
        /// 异常类型索引。
        struct_id: usize,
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
    /// 将 struct 句柄重新解释为指针（原生后端二者同为 8 字节 ptr，无运行时操作）。
    /// 用于 `let p: *mut T = field_of_struct_type;` 时避免把句柄当结构体做 StructCopy。
    PtrFromStruct {
        /// 结果值编号。
        id: VarId,
        /// 目标指针类型。
        ty: IrType,
        /// 源 struct 句柄操作数。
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
    /// 自创标量 -> i32（按 bits/signed 掩码或符号扩展）。
    ScalarToI32 { bits: u32, signed: bool },
    /// 自创标量 -> u8（先按标量语义裁剪，再取低 8 位）。
    ScalarToU8 { bits: u32, signed: bool },
    /// 自创标量 -> i64（按 bits/signed 掩码或符号扩展）。
    ScalarToI64 { bits: u32, signed: bool },
    /// i32 -> 自创标量（按目标 bits/signed 截断/扩展）。
    I32ToScalar { bits: u32, signed: bool },
    /// u8 -> 自创标量（零扩展后按目标 bits/signed 裁剪）。
    U8ToScalar { bits: u32, signed: bool },
    /// i64 -> 自创标量（按目标 bits/signed 截断/裁剪）。
    I64ToScalar { bits: u32, signed: bool },
    /// 自创标量 -> 自创标量（声明的直接边，按源/目标 bits/signed 裁剪）。
    ScalarToScalar { from: (u32, bool), to: (u32, bool) },
}

impl CastOp {
    /// cast 结果的物理类型；自创标量 >32 位用 i64 槽，其余用 i32 槽。
    pub fn result_type(&self) -> IrType {
        match self {
            CastOp::ScalarToI64 { .. } => IrType::I64,
            CastOp::I32ToScalar { bits, .. }
            | CastOp::U8ToScalar { bits, .. }
            | CastOp::I64ToScalar { bits, .. } if *bits > 32 => IrType::I64,
            CastOp::ScalarToScalar { to: (bits, _), .. } if *bits > 32 => IrType::I64,
            _ => IrType::I32,
        }
    }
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
    /// 抛出当前块求得的异常值；写入错误槽后从函数返回。
    Throw {
        /// 异常类型索引。
        struct_id: usize,
        /// 异常实例指针。
        value: Operand,
    },
    /// 继续向调用者传播错误槽中已有的异常。
    Rethrow,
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

/// 外部函数声明（仅 native exe 后端承诺实际调用）。
#[derive(Debug, Clone, PartialEq)]
pub struct ExternDecl {
    pub name: String,
    pub params: Vec<IrType>,
    pub ret: IrType,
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
    /// 隐藏的 caller 参数值编号；`main` 无隐藏参数，入口 caller() 恒为空串。
    pub caller_param: Option<VarId>,
    /// 是否为源码库包装函数：caller() 值由调用者的调用者决定。
    pub caller_forwarding: bool,
    /// 是否声明 `#[export] pub fn`（进入 DLL 导出表）。
    pub is_export: bool,
    /// 是否声明 `pub fn`。
    pub is_pub: bool,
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
    /// 是否由 `const` 声明（不可赋值）。
    pub is_const: bool,
}

/// IxIR 模块。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Module {
    /// 函数列表。
    pub functions: Vec<Function>,
    /// 外部函数声明（仅 native exe 使用）。
    pub externs: Vec<ExternDecl>,
    /// 全局变量列表。
    pub globals: Vec<Global>,
    /// 字符串常量池。
    pub strings: Vec<String>,
    /// UTF-16LE 宽字符串常量池（含结尾 0）。
    pub wide_strings: Vec<Vec<u16>>,
    /// struct 类型注册表（索引即 `IrType::Struct` 的值）。
    pub structs: Vec<StructInfo>,
    /// 异常类名字表（按 struct 索引；非异常类为空串），供 runtime 输出未捕获异常。
    pub exception_names: Vec<String>,
    /// 每个异常类类型名在 `strings` 池中的索引（非异常类为 usize::MAX）。
    /// 供 codegen 在 SetError 时写入错误槽的 name_ptr。
    pub exception_name_string_ids: Vec<usize>,
    /// 每个异常类的匹配位图：自身及所有祖先**异常类序号**对应的 bit 置 1。
    /// 位位置用异常类序号（0..异常类数），不是 struct 全局下标，避免高位 struct 触发
    /// `1u64 << idx` 溢出；ERR_MATCH_BITS 表行仍按 struct id 索引，最多 64 项。
    pub exception_match_bits: Vec<u64>,
    /// 每个 struct 对应的异常类序号（非异常类为 usize::MAX）。
    /// ErrorMatches 用它把 catch 目标的 struct id 换算成位图位移（根因修复）。
    pub exception_ordinals: Vec<usize>,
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

fn to_ir_type(
    ty: &AstType,
    structs: &[StructInfo],
    customs: &[CustomScalarInfo],
) -> Result<IrType, LowerError> {
    match ty {
        AstType::I32 => Ok(IrType::I32),
        AstType::I64 => Ok(IrType::I64),
        AstType::U8 => Ok(IrType::U8),
        AstType::U16 => Ok(IrType::U16),
        AstType::U32 => Ok(IrType::U32),
        AstType::F64 => Ok(IrType::F64),
        AstType::Bool => Ok(IrType::Bool),
        AstType::Str => Ok(IrType::Str),
        AstType::Vec(inner) => Ok(IrType::Vec(Box::new(to_ir_type(inner, structs, customs)?))),
        AstType::Fn(params, ret) => Ok(IrType::Fn(
            params
                .iter()
                .map(|p| to_ir_type(p, structs, customs))
                .collect::<Result<Vec<_>, _>>()?,
            Box::new(to_ir_type(ret, structs, customs)?),
        )),
        AstType::Ptr(inner, mutable) => Ok(IrType::Ptr(
            Box::new(to_ir_type(inner, structs, customs)?),
            *mutable,
        )),
        AstType::Named(name) => {
            if let Some(custom) = customs.iter().find(|c| c.name == *name) {
                return Ok(custom.physical_type());
            }
            structs
                .iter()
                .position(|s| s.name == *name)
                .map(IrType::Struct)
                .ok_or_else(|| LowerError {
                    pos: Position::default(),
                    message: format!("未定义的 struct 或自创标量类型 '{}'", name),
                })
        }
        // SelfType 在 impl 方法降级时会被替换为所属 struct 的实际类型。
        AstType::SelfType => Err(LowerError {
            pos: Position::default(),
            message: "self 类型只能出现在 impl 方法的第一个参数".to_owned(),
        }),
    }
}

fn ty_name(ty: &AstType) -> String {
    match ty {
        AstType::I32 => "i32".to_owned(),
        AstType::U8 => "u8".to_owned(),
        AstType::U16 => "u16".to_owned(),
        AstType::U32 => "u32".to_owned(),
        AstType::I64 => "i64".to_owned(),
        AstType::F64 => "f64".to_owned(),
        AstType::Bool => "bool".to_owned(),
        AstType::Str => "string".to_owned(),
        AstType::Named(n) => n.clone(),
        AstType::SelfType => "self".to_owned(),
        AstType::Vec(inner) => format!("Vec<{}>", ty_name(inner)),
        AstType::Fn(params, ret) => {
            let ps = params.iter().map(ty_name).collect::<Vec<_>>().join(", ");
            format!("fn({}) -> {}", ps, ty_name(ret))
        }
        AstType::Ptr(inner, mutable) => format!("*{} {}", if *mutable { "mut" } else { "const" }, ty_name(inner)),
    }
}

/// 将 AST 程序降级为 IxIR 模块。
/// 语言级规范布局：按声明顺序、自然对齐；指针槽（string / Vec / struct）按 wasm32 口径 4 字节，
/// i64 为 8 字节且 8 字节对齐，整体末尾对齐到 8。
///
/// 这是 `size_of()` 的唯一真相来源：wasm 的物理布局、原生的**逻辑返回值**、解释器槽位索引
/// 都从这里取。原生后端保留自身 8 字节指针槽的物理 malloc 布局，二者不必相等（字段偏移不暴露）。
/// FFI/C 互操作出现时必须升格为物理布局（布局规范 v2）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructLayout {
    /// 各字段在规范布局中的字节偏移，顺序与 `StructInfo.fields` 一致。
    pub offsets: Vec<u32>,
    /// 规范逻辑字节数（`size_of()` 返回值）。
    pub size: u32,
}

/// 规范布局下单个类型占用的字节数和对齐要求。
pub fn canonical_field_layout(ty: &IrType) -> (u32, u32) {
    match ty {
        IrType::I64 | IrType::F64 | IrType::Fn(_, _) | IrType::Ptr(_, _) => (8, 8),
        IrType::U16 => (2, 2),
        IrType::U32 => (4, 4),
        // void 不进入实例字段；仍给 4 字节槽以免布局算法出现 0 步进。
        IrType::Void | IrType::I32 | IrType::U8 | IrType::Bool | IrType::Str
        | IrType::Struct(_) | IrType::Vec(_) => (4, 4),
    }
}

fn align_up_u32(value: u32, align: u32) -> u32 {
    (value + align - 1) & !(align - 1)
}

/// 由字段类型表计算规范布局。
pub fn canonical_layout(fields: &[StructFieldInfo]) -> StructLayout {
    let mut cursor = 0u32;
    let mut offsets = Vec::with_capacity(fields.len());
    for f in fields {
        let (size, align) = canonical_field_layout(&f.ty);
        cursor = align_up_u32(cursor, align);
        offsets.push(cursor);
        cursor += size;
    }
    StructLayout {
        offsets,
        size: align_up_u32(cursor, 8),
    }
}

/// repr(C) 字段的自然大小与对齐（MSVC x64 C 规则）。
fn c_field_layout(ty: &IrType, structs: &[StructInfo]) -> Option<(u32, u32)> {
    match ty {
        IrType::U8 => Some((1, 1)),
        IrType::U16 => Some((2, 2)),
        IrType::I32 | IrType::U32 => Some((4, 4)),
        IrType::I64 | IrType::F64 => Some((8, 8)),
        IrType::Str | IrType::Fn(_, _) | IrType::Ptr(_, _) => Some((8, 8)),
        IrType::Struct(id) => structs.get(*id).and_then(|s| {
            if s.repr_c { Some((s.size, s.c_align)) } else { None }
        }),
        _ => None,
    }
}

/// 按 MSVC x64 C 规则计算 repr(C) struct 布局：声明顺序、自然对齐、尾部补齐到最大对齐。
fn c_layout(fields: &[StructFieldInfo], structs: &[StructInfo], pos: Position) -> Result<StructLayout, LowerError> {
    let mut cursor = 0u32;
    let mut max_align = 1u32;
    let mut offsets = Vec::with_capacity(fields.len());
    for f in fields {
        let (size, align) = c_field_layout(&f.ty, structs).ok_or_else(|| LowerError {
            pos,
            message: format!(
                "repr(C) 字段 '{}' 的类型 {} 不进入 C ABI 布局",
                f.name, f.ty
            ),
        })?;
        cursor = align_up_u32(cursor, align);
        offsets.push(cursor);
        cursor = cursor.saturating_add(size);
        max_align = max_align.max(align);
    }
    Ok(StructLayout {
        offsets,
        size: align_up_u32(cursor.max(1), max_align),
    })
}

impl StructInfo {
    /// 该 struct 的语言级布局；repr(C) 使用收集期算出的 C 布局，否则规范槽位布局。
    pub fn layout(&self) -> StructLayout {
        StructLayout {
            offsets: self.fields.iter().map(|f| f.offset).collect(),
            size: self.size,
        }
    }
}

/// 类型在规范布局下的逻辑字节数；`Struct` 递归查表，未知类型返回 `None`。
pub fn logical_type_size(ty: &IrType, structs: &[StructInfo]) -> Option<u32> {
    match ty {
        IrType::Void => None,
        IrType::Struct(id) => structs.get(*id).map(|s| s.layout().size),
        other => Some(canonical_field_layout(other).0),
    }
}

/// 源码类型在规范布局下的逻辑字节数；供解释器求值时复用同一份布局规则。
/// 兼容调用方不感知自创标量时使用；有声明时用 [`ast_logical_size_with_customs`]。
pub fn ast_logical_size(ty: &AstType, structs: &[StructInfo]) -> Option<u32> {
    ast_logical_size_with_customs(ty, structs, &[])
}

/// 自创标量感知版本：`size_of(U12)` 返回逻辑字节数（物理槽 4/8 字节不暴露）。
pub fn ast_logical_size_with_customs(
    ty: &AstType,
    structs: &[StructInfo],
    customs: &[CustomScalarInfo],
) -> Option<u32> {
    if let AstType::Named(name) = ty {
        if let Some(custom) = customs.iter().find(|c| c.name == *name) {
            return Some(custom.logical_bytes());
        }
    }
    to_ir_type(ty, structs, customs)
        .ok()
        .and_then(|ir_ty| logical_type_size(&ir_ty, structs))
}

/// 收集 struct 注册表（含字段偏移与规范大小）。`lower_program` 与解释器共用，
/// 保证 `size_of()` 与字段索引在三后端取自同一份布局。
pub fn collect_struct_infos(program: &Program) -> Result<Vec<StructInfo>, LowerError> {
    collect_struct_infos_with_customs(program, &collect_custom_scalar_infos(program).unwrap_or_default())
}

/// 自创标量感知版本：struct 字段可用自创标量类型，按物理槽（4/8）布局。
pub fn collect_struct_infos_with_customs(
    program: &Program,
    customs: &[CustomScalarInfo],
) -> Result<Vec<StructInfo>, LowerError> {
    let mut structs: Vec<StructInfo> = Vec::new();
    let mut struct_ids: HashMap<String, usize> = HashMap::new();
    let mut parent_names: Vec<Option<String>> = Vec::new();
    // 两遍收集：先登记所有 struct 名字与占位，允许前向/互引用（如 JNI 函数表与句柄槽）。
    for item in &program.items {
        if let Item::Struct(def) = item {
            struct_ids.insert(def.name.clone(), structs.len());
            parent_names.push(def.parent.clone());
            structs.push(StructInfo {
                name: def.name.clone(),
                fields: Vec::new(),
                size: 0,
                parent: None,
                is_error: def.is_error,
                repr_c: def.repr_c,
                c_align: 1,
            });
        }
    }
    let mut resolved: Vec<StructInfo> = Vec::with_capacity(structs.len());
    for item in &program.items {
        if let Item::Struct(def) = item {
            let mut fields = Vec::new();
            for f in def.fields.iter() {
                let ty = simple_field_type(&f.ty, &structs, customs, f.pos)?;
                fields.push(StructFieldInfo {
                    name: f.name.clone(),
                    ty,
                    offset: 0,
                });
            }
            let layout = if def.repr_c {
                c_layout(&fields, &resolved, def.pos)?
            } else {
                canonical_layout(&fields)
            };
            let c_align = if def.repr_c {
                fields
                    .iter()
                    .filter_map(|f| c_field_layout(&f.ty, &resolved).map(|(_, a)| a))
                    .max()
                    .unwrap_or(1)
            } else {
                8
            };
            for (field, offset) in fields.iter_mut().zip(layout.offsets.iter()) {
                field.offset = *offset;
            }
            resolved.push(StructInfo {
                name: def.name.clone(),
                fields,
                size: layout.size,
                parent: None,
                is_error: def.is_error,
                repr_c: def.repr_c,
                c_align,
            });
        }
    }
    for (i, parent) in parent_names.iter().enumerate() {
        resolved[i].parent = parent.as_ref().and_then(|name| struct_ids.get(name).copied());
    }
    Ok(resolved)
}

pub fn lower_program(program: &Program) -> Result<Module, LowerError> {
    // 1a. 自创标量注册表（逻辑 bit 宽 + 物理 i32/i64 口径）。
    let customs = collect_custom_scalar_infos(program)?;
    // 1b. 构建 struct 注册表（规范布局，wasm32 口径）。
    let structs = collect_struct_infos_with_customs(program, &customs)?;
    for custom in &customs {
        if structs.iter().any(|s| s.name == custom.name) {
            return Err(LowerError {
                pos: Position::default(),
                message: format!("自创标量 '{}' 与 struct 重名", custom.name),
            });
        }
    }
    let exception_names: Vec<String> = structs
        .iter()
        .map(|s| if s.is_error { s.name.clone() } else { String::new() })
        .collect();

    // 2. 收集函数签名（含 impl 方法，名字已由 parser 修饰）。
    let mut externs: Vec<ExternDecl> = Vec::new();
    for item in &program.items {
        if let Item::ExternFn(f) = item {
            let params = f
                .params
                .iter()
                .map(|p| to_ir_type(&p.ty, &structs, &customs))
                .collect::<Result<Vec<_>, _>>()?;
            let ret = match &f.ret {
                Some(t) => to_ir_type(t, &structs, &customs)?,
                None => IrType::Void,
            };
            externs.push(ExternDecl { name: f.name.clone(), params, ret });
        }
    }
    let effective = effective_functions(program);
    let mut sigs: HashMap<String, (Vec<IrType>, IrType)> = HashMap::new();
    for ext in &externs {
        sigs.insert(ext.name.clone(), (ext.params.clone(), ext.ret.clone()));
    }
    for f in &effective {
        let params = f
            .params
            .iter()
            .map(|p| to_ir_type(&p.ty, &structs, &customs))
            .collect::<Result<Vec<_>, _>>()?;
        let ret = match &f.ret {
            Some(t) => to_ir_type(t, &structs, &customs)?,
            None => IrType::Void,
        };
        sigs.insert(f.name.clone(), (params, ret));
    }
    // 只为直接使用 caller() 的函数与转发包装函数注入真实调用者名；
    // 其余调用统一注入空串，避免 wasm 静态字符串池被函数名挤爆。
    let caller_users: HashSet<String> = effective
        .iter()
        .filter(|f| f.caller_forwarding || block_contains_caller(&f.body))
        .map(|f| f.name.clone())
        .collect();
    let extern_names: HashSet<String> = externs.iter().map(|e| e.name.clone()).collect();
    let export_names: HashSet<String> = effective
        .iter()
        .filter(|f| f.is_export)
        .map(|f| f.name.clone())
        .collect();

    let mut strings: Vec<String> = Vec::new();
    let mut wide_strings: Vec<Vec<u16>> = Vec::new();
    // 异常类名率先写入字符串池，使 exception_name_string_ids 索引稳定
    // （后续 lowering 只会向 strings 追加，不会重排）。
    let mut exception_name_string_ids: Vec<usize> = Vec::new();
    for name in exception_names.iter() {
        if name.is_empty() {
            exception_name_string_ids.push(usize::MAX);
        } else {
            exception_name_string_ids.push(strings.len());
            strings.push(name.clone());
        }
    }
    // 匹配位图：自身及祖先类型位置 1。异常类数量超过 64 时无法用 u64 位图，
    // lowering 阶段直接报错（规格限定本阶段异常类数量很小）。
    if exception_names.iter().filter(|n| !n.is_empty()).count() > 64 {
        return Err(LowerError {
            pos: Position::default(),
            message: "异常类数量超过 64，超出匹配位图上限".to_owned(),
        });
    }
    // 显式失败：struct 总数超过 64 时，ERR_MATCH_BITS 表（每行 8 字节，最多 64 行 /
    // 512 字节）无法容纳，静默越界写会踩到固定异常槽。按"显式失败"原则在编译期拒绝，
    // 替代静默越界写。保留 64 项地图区块不动。
    if structs.len() > 64 {
        return Err(LowerError {
            pos: Position::default(),
            message: format!(
                "InvalidArgument: struct 数量 {} 超过 64，异常匹配位图上限",
                structs.len()
            ),
        });
    }
    // 异常类序号：按 struct 顺序给每个异常类分配 0..N-1 的紧凑序号；非异常类为 usize::MAX。
    // 位图位移改用该序号而非 struct 全局下标（根因修复）。
    let mut exception_ordinals: Vec<usize> = vec![usize::MAX; structs.len()];
    let mut next_ordinal = 0usize;
    for (idx, s) in structs.iter().enumerate() {
        if s.is_error {
            exception_ordinals[idx] = next_ordinal;
            next_ordinal += 1;
        }
    }
    let mut exception_match_bits: Vec<u64> = vec![0; structs.len()];
    for i in 0..structs.len() {
        if !structs[i].is_error {
            continue;
        }
        let mut cur = Some(i);
        let mut bits = 0u64;
        while let Some(idx) = cur {
            let ordinal = exception_ordinals[idx];
            bits |= 1u64 << ordinal;
            cur = structs[idx].parent;
        }
        exception_match_bits[i] = bits;
    }
    let mut next_var: VarId = 0;
    let mut globals = Vec::new();
    let mut global_map = HashMap::new();
    let mut const_globals: HashSet<String> = HashSet::new();

    for item in &program.items {
        if let Item::Var(v) = item {
            let ty = to_ir_type(&v.ty, &structs, &customs)?;
            let init = const_operand(&v.init, &mut strings, &customs)?;
            let id = next_var;
            next_var += 1;
            globals.push(Global {
                id,
                name: v.name.clone(),
                ty,
                init,
                is_const: v.is_const,
            });
            if v.is_const {
                const_globals.insert(v.name.clone());
            }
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
            wide_strings: &mut wide_strings,
            sigs: &sigs,
            globals: &global_map,
            const_globals: &const_globals,
            structs: &structs,
            customs: &customs,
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
            current_ret: IrType::Void,
            try_stack: Vec::new(),
            current_fn: f.name.clone(),
            current_caller_param: None,
            current_forwarding: f.caller_forwarding,
            caller_users: &caller_users,
            extern_names: &extern_names,
            export_names: &export_names,
        };
        functions.push(lowerer.lower_fn(f)?);
    }

    Ok(Module {
        functions,
        externs,
        globals,
        strings,
        wide_strings,
        structs,
        exception_names,
        exception_name_string_ids,
        exception_match_bits,
        exception_ordinals,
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

/// 函数体是否直接出现 `caller()`。用于只给真正需要 caller 的被调函数注入名字常量，
/// 避免把每个用户函数名都塞进 wasm 静态字符串池（64 槽上限）。
fn block_contains_caller(block: &Block) -> bool {
    block.stmts.iter().any(stmt_contains_caller)
}

fn stmt_contains_caller(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Let(decl) => expr_contains_caller(&decl.init),
        Stmt::Return { value, .. } => value.as_ref().is_some_and(expr_contains_caller),
        Stmt::If { cond, then, otherwise, .. } => {
            expr_contains_caller(cond)
                || block_contains_caller(then)
                || otherwise.as_ref().is_some_and(block_contains_caller)
        }
        Stmt::While { cond, body, .. } => expr_contains_caller(cond) || block_contains_caller(body),
        Stmt::Throw { value, .. } => expr_contains_caller(value),
        Stmt::Try { body, catches, .. } => {
            block_contains_caller(body)
                || catches.iter().any(|c| block_contains_caller(&c.body))
        }
        Stmt::Expr(expr) => expr_contains_caller(expr),
    }
}

fn expr_contains_caller(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Call { name, args } => {
            name == "caller" || args.iter().any(expr_contains_caller)
        }
        ExprKind::MethodCall { object, args, .. } => {
            expr_contains_caller(object) || args.iter().any(expr_contains_caller)
        }
        ExprKind::StructLiteral { fields, .. } => {
            fields.iter().any(|(_, e)| expr_contains_caller(e))
        }
        ExprKind::FieldAccess { object, .. } => expr_contains_caller(object),
        ExprKind::VecLiteral { items } => items.iter().any(expr_contains_caller),
        ExprKind::Binary { lhs, rhs, .. } => {
            expr_contains_caller(lhs) || expr_contains_caller(rhs)
        }
        ExprKind::Unary { operand, .. } => expr_contains_caller(operand),
        ExprKind::Cast { expr: inner, .. } => expr_contains_caller(inner),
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
        | ExprKind::SizeOf(_) => false,
    }
}

/// struct 字段类型解析：仅允许标量或已定义 struct（递归已在 parser 校验）。
fn simple_field_type(
    ty: &AstType,
    structs: &[StructInfo],
    customs: &[CustomScalarInfo],
    pos: Position,
) -> Result<IrType, LowerError> {
    match ty {
        AstType::I32 => Ok(IrType::I32),
        AstType::I64 => Ok(IrType::I64),
        AstType::U8 => Ok(IrType::U8),
        AstType::U16 => Ok(IrType::U16),
        AstType::U32 => Ok(IrType::U32),
        AstType::Bool => Ok(IrType::Bool),
        AstType::Str => Ok(IrType::Str),
        AstType::Vec(inner) => Ok(IrType::Vec(Box::new(simple_field_type(inner, structs, customs, pos)?))),
        AstType::Fn(params, ret) => Ok(IrType::Fn(
            params
                .iter()
                .map(|p| simple_field_type(p, structs, customs, pos))
                .collect::<Result<Vec<_>, _>>()?,
            Box::new(simple_field_type(ret, structs, customs, pos)?),
        )),
        AstType::Ptr(inner, mutable) => Ok(IrType::Ptr(
            Box::new(simple_field_type(inner, structs, customs, pos)?),
            *mutable,
        )),
        AstType::Named(name) => {
            if let Some(custom) = customs.iter().find(|c| c.name == *name) {
                return Ok(custom.physical_type());
            }
            structs
                .iter()
                .position(|s| s.name == *name)
                .map(IrType::Struct)
                .ok_or_else(|| LowerError {
                    pos,
                    message: format!("struct 字段使用了未定义类型 '{}'", name),
                })
        }
        AstType::SelfType => Err(LowerError {
            pos,
            message: "struct 字段不能使用 self 类型".to_owned(),
        }),
        AstType::F64 => Err(LowerError {
            pos,
            message: "struct 字段暂不支持 f64（标量 f64 已支持，字段布局未改造）".to_owned(),
        }),
    }
}

fn custom_const_operand(
    value: i64,
    suffix: &str,
    customs: &[CustomScalarInfo],
    pos: Position,
) -> Result<Operand, LowerError> {
    let Some(custom) = custom_by_suffix(customs, suffix) else {
        return Err(LowerError {
            pos,
            message: format!("未定义的自创标量后缀 '{}'", suffix),
        });
    };
    let masked = custom.mask(value);
    Ok(if custom.bits > 32 {
        Operand::ConstI64(masked)
    } else {
        Operand::ConstI32(masked)
    })
}

fn const_operand(
    expr: &Expr,
    strings: &mut Vec<String>,
    customs: &[CustomScalarInfo],
) -> Result<Operand, LowerError> {
    match &expr.kind {
        ExprKind::IntLit(v) => Ok(Operand::ConstI32(*v)),
        ExprKind::U8Lit(v) => Ok(Operand::ConstU8(*v)),
        ExprKind::I64Lit(v) => Ok(Operand::ConstI64(*v)),
        ExprKind::FloatLit(v) => Ok(Operand::ConstF64(*v)),
        ExprKind::CustomLit { value, suffix } => custom_const_operand(*value, suffix, customs, expr.pos),
        ExprKind::BoolLit(v) => Ok(Operand::ConstBool(*v)),
        ExprKind::NullPtr => Ok(Operand::NullPtr),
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
            ExprKind::I64Lit(v) => Ok(Operand::ConstI64(v.wrapping_neg())),
            ExprKind::FloatLit(v) => Ok(Operand::ConstF64(-v)),
            ExprKind::CustomLit { value, suffix } => {
                custom_const_operand(-value, suffix, customs, expr.pos)
            }
            _ => Err(LowerError {
                pos: expr.pos,
                message: "全局变量初值必须是常量".to_owned(),
            }),
        },
        _ => Err(LowerError {
            pos: expr.pos,
            message: "全局变量初值必须是常量（整数 / 浮点 / 布尔 / 字符串）".to_owned(),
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

/// UTF-8 字符串源码 → UTF-16LE 单元序列；代理对与非法序列在此校验。
fn encode_utf16le_checked(s: &str, pos: Position) -> Result<Vec<u16>, LowerError> {
    let mut units: Vec<u16> = Vec::new();
    for ch in s.chars() {
        let mut buf = [0u16; 2];
        units.extend_from_slice(ch.encode_utf16(&mut buf));
    }
    if String::from_utf16(&units).is_err() {
        return Err(LowerError {
            pos,
            message: format!("宽字符串 L\"{}\" 含非法 UTF-16 序列", s),
        });
    }
    units.push(0);
    Ok(units)
}

fn intern_wide(units: &[u16], pool: &mut Vec<Vec<u16>>) -> usize {
    if let Some(idx) = pool.iter().position(|u| u.as_slice() == units) {
        return idx;
    }
    pool.push(units.to_vec());
    pool.len() - 1
}

struct FnLowerer<'a> {
    strings: &'a mut Vec<String>,
    wide_strings: &'a mut Vec<Vec<u16>>,
    sigs: &'a HashMap<String, (Vec<IrType>, IrType)>,
    globals: &'a HashMap<String, VarId>,
    /// `const` 声明的全局名集合；对其赋值在 lowering 阶段拒绝。
    const_globals: &'a HashSet<String>,
    structs: &'a [StructInfo],
    customs: &'a [CustomScalarInfo],
    struct_names: Vec<String>,
    types: HashMap<VarId, IrType>,
    locals: HashMap<String, VarId>,
    var_counter: &'a mut VarId,
    blocks: Vec<BasicBlock>,
    current: BlockId,
    /// 当前函数的返回类型（用于 `return []` 的空 Vec 元素推断）。
    current_ret: IrType,
    /// 当前 try 上下文栈：(catch 分派块, try 结束块)。
    try_stack: Vec<(BlockId, BlockId)>,
    /// 当前函数名：调用点静态注入的直接调用者名。
    current_fn: String,
    /// 当前函数的隐藏 caller 参数值编号；main 为 None。
    current_caller_param: Option<VarId>,
    /// 当前函数是否转发调用者名（源码库限定名包装函数）。
    current_forwarding: bool,
    /// 真正需要 caller 值的被调函数集合；其余调用注入空串以节省 wasm 字符串槽。
    caller_users: &'a HashSet<String>,
    /// 外部函数名：调用不注入隐藏 caller 参数。
    extern_names: &'a HashSet<String>,
    /// 导出函数名：C ABI 无隐藏 caller 参数，调用点也不注入。
    export_names: &'a HashSet<String>,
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
            Operand::ConstU16(_) => IrType::U16,
            Operand::ConstU32(_) => IrType::U32,
            Operand::ConstI64(_) => IrType::I64,
            Operand::ConstF64(_) => IrType::F64,
            Operand::ConstBool(_) => IrType::Bool,
            Operand::NullPtr => IrType::Ptr(Box::new(IrType::Void), false),
            Operand::Str(_) => IrType::Str,
            Operand::WideStr(_) => IrType::Ptr(Box::new(IrType::U16), false),
            Operand::Var(id) => self.types.get(id).cloned().unwrap_or(IrType::I32),
            Operand::Void => IrType::Void,
        }
    }

    fn custom_name_by_shape(&self, shape: &(u32, bool), pos: Position) -> Result<String, LowerError> {
        custom_by_shape(self.customs, shape)
            .map(|c| c.name.clone())
            .ok_or_else(|| LowerError {
                pos,
                message: format!("未定义的自创标量形状 {}", scalar_shape(shape)),
            })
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

    /// 在一次可能抛出的调用之后插入错误检查：在 try 内跳到 catch 分派链，否则继续上抛。
    fn check_pending_error(&mut self) {
        let flag = self.next_id();
        self.types.insert(flag, IrType::I32);
        self.emit(Instr::IsError { id: flag });
        let error_bb = self.new_block();
        let next_bb = self.new_block();
        self.terminate(Terminator::CondBr {
            cond: Operand::Var(flag),
            then_bb: error_bb,
            else_bb: next_bb,
        });
        self.current = error_bb;
        if let Some((dispatch, _)) = self.try_stack.last().copied() {
            self.terminate(Terminator::Br(dispatch));
        } else {
            self.terminate(Terminator::Rethrow);
        }
        self.current = next_bb;
    }

    fn lower_fn(&mut self, f: &FnDecl) -> Result<Function, LowerError> {
        // DllMain 遵循 Win32 签名 BOOL WINAPI DllMain(HINSTANCE, DWORD, LPVOID)。
        if f.name == "DllMain" {
            let ok = f.params.len() == 3
                && f.params[0].ty == AstType::I64
                && f.params[1].ty == AstType::U32
                && f.params[2].ty == AstType::I64
                && f.ret == Some(AstType::I32);
            if !ok {
                return Err(LowerError {
                    pos: f.pos,
                    message: "DllMain 签名须为 fn(i64, u32, i64) -> i32".to_owned(),
                });
            }
        }
        // 函数入口清空错误槽：正常调用链不应携带未捕获异常进入新函数。
        self.emit(Instr::ClearError);
        let ret = match &f.ret {
            Some(t) => to_ir_type(t, self.structs, self.customs)?,
            None => IrType::Void,
        };
        self.current_ret = ret.clone();
        self.current_fn = f.name.clone();
        self.current_forwarding = f.caller_forwarding;
        self.current_caller_param = None;

        let mut param_ids = Vec::new();
        let mut param_names = Vec::new();
        let mut param_types = Vec::new();
        // caller() 的隐藏参数：除入口 main 外，每个用户函数都接收直接调用者名。
        // 它作为最后一个 IR 形参出现，源码层形参顺序与可见签名保持不变。
        let caller_param = if f.name != "main" && !f.is_export {
            let value_id = self.next_id();
            self.types.insert(value_id, IrType::Str);
            let ptr = self.next_id();
            self.types.insert(ptr, IrType::Str);
            self.emit(Instr::Alloca { id: ptr, ty: IrType::Str });
            self.emit(Instr::Store { ptr, val: Operand::Var(value_id) });
            Some(value_id)
        } else {
            None
        };
        self.current_caller_param = caller_param;
        for p in &f.params {
            let ty = to_ir_type(&p.ty, self.structs, self.customs)?;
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
        if let Some(value_id) = caller_param {
            param_ids.push(value_id);
            param_names.push("__injex_caller".to_owned());
            param_types.push(IrType::Str);
        }

        self.lower_block(&f.body)?;
        if !self.terminated() {
            let fallback = match ret {
                IrType::Void => None,
                IrType::F64 => Some(Operand::ConstF64(0.0)),
                _ => Some(Operand::ConstI32(0)),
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
            caller_param: self.current_caller_param,
            caller_forwarding: self.current_forwarding,
            is_export: f.is_export,
            is_pub: f.is_pub,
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
                let ty = to_ir_type(&decl.ty, self.structs, self.customs)?;
                let init = self.lower_expr_expected(&decl.init, Some(&ty))?;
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
                        let ret_ty = self.current_ret.clone();
                        let expected = if ret_ty == IrType::Void { None } else { Some(&ret_ty) };
                        let v = self.lower_expr_expected(e, expected)?;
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
            Stmt::Throw { value, pos } => {
                let value = self.lower_expr(value)?;
                let struct_id = match self.operand_type(&value) {
                    IrType::Struct(id) if self.structs.get(id).is_some_and(|s| s.is_error) => id,
                    other => {
                        return Err(LowerError {
                            pos: *pos,
                            message: format!("throw 需要 Error 或其子类，发现 {}", other),
                        });
                    }
                };
                let value = self.copy_if_struct(value);
                // 写错误槽后走与"调用抛错"一致的传播路径：
                // 在 try 内跳到最近 catch 分派链，否则直接向调用者上抛。
                self.emit(Instr::SetError { struct_id, value });
                if let Some((dispatch, _)) = self.try_stack.last().copied() {
                    self.terminate(Terminator::Br(dispatch));
                } else {
                    self.terminate(Terminator::Rethrow);
                }
            }
            Stmt::Try { body, catches, .. } => {
                // 保存外层 try 的分派入口：当前 try 的所有 catch 都不匹配时，
                // 异常应回到外层 try 继续匹配（而非直接越级上抛出函数）。
                let outer_dispatch = self.try_stack.last().map(|(d, _)| *d);
                let after_bb = self.new_block();
                let dispatch_bbs: Vec<BlockId> = catches.iter().map(|_| self.new_block()).collect();
                self.try_stack.push((dispatch_bbs[0], after_bb));
                self.lower_block(body)?;
                if !self.terminated() {
                    self.terminate(Terminator::Br(after_bb));
                }
                self.try_stack.pop();

                let mut dispatch = dispatch_bbs[0];
                for (i, clause) in catches.iter().enumerate() {
                    let catch_bb = self.new_block();
                    let next_dispatch = if i + 1 < catches.len() {
                        dispatch_bbs[i + 1]
                    } else {
                        self.new_block()
                    };
                    let clause_ty = to_ir_type(&clause.ty, self.structs, self.customs)?;
                    let struct_id = match clause_ty {
                        IrType::Struct(id) => id,
                        _ => {
                            return Err(LowerError {
                                pos: clause.pos,
                                message: format!("catch 类型 {} 不是异常类", clause_ty),
                            });
                        }
                    };
                    self.current = dispatch;
                    let matched = self.next_id();
                    self.types.insert(matched, IrType::I32);
                    self.emit(Instr::ErrorMatches { id: matched, struct_id });
                    self.terminate(Terminator::CondBr {
                        cond: Operand::Var(matched),
                        then_bb: catch_bb,
                        else_bb: next_dispatch,
                    });

                    self.current = catch_bb;
                    let caught = self.next_id();
                    self.types.insert(caught, clause_ty.clone());
                    self.emit(Instr::BindCaught { id: caught, struct_id });
                    let slot = self.next_id();
                    self.types.insert(slot, clause_ty.clone());
                    self.emit(Instr::Alloca { id: slot, ty: clause_ty.clone() });
                    self.emit(Instr::Store { ptr: slot, val: Operand::Var(caught) });
                    self.locals.insert(clause.var.clone(), slot);
                    self.emit(Instr::ClearError);
                    self.lower_block(&clause.body)?;
                    if !self.terminated() {
                        self.terminate(Terminator::Br(after_bb));
                    }
                    dispatch = next_dispatch;
                }
                self.current = dispatch;
                match outer_dispatch {
                    Some(outer) => self.terminate(Terminator::Br(outer)),
                    None => self.terminate(Terminator::Rethrow),
                }
                self.current = after_bb;
            }
            Stmt::Expr(expr) => {
                self.lower_expr(expr)?;
            }
        }
        Ok(())
    }

    /// 不带上下文类型的表达式降级（保持既有调用点不变）。
    fn lower_expr(&mut self, expr: &Expr) -> Result<Operand, LowerError> {
        self.lower_expr_expected(expr, None)
    }

    /// 带上下文期望类型的表达式降级。空 Vec 字面量据此推断元素类型。
    fn lower_expr_expected(
        &mut self,
        expr: &Expr,
        expected: Option<&IrType>,
    ) -> Result<Operand, LowerError> {
        match &expr.kind {
            ExprKind::MethodCall { .. } => Err(LowerError {
                pos: expr.pos,
                message: "方法调用未归一化：请检查 parser 校验".to_owned(),
            }),
            ExprKind::SizeOf(ty) => {
                // 自创标量返回逻辑字节数；物理槽大小（4/8）不暴露给 size_of。
                if let AstType::Named(name) = &**ty {
                    if let Some(custom) = self.customs.iter().find(|c| c.name == *name) {
                        return Ok(Operand::ConstI32(custom.logical_bytes() as i64));
                    }
                }
                let ir_ty = to_ir_type(ty, self.structs, self.customs).map_err(|mut e| {
                    e.pos = expr.pos;
                    e
                })?;
                let size = logical_type_size(&ir_ty, self.structs).ok_or_else(|| LowerError {
                    pos: expr.pos,
                    message: format!("size_of 不支持类型 {}", ty_name(ty)),
                })?;
                Ok(Operand::ConstI32(size as i64))
            }
            ExprKind::IntLit(v) => Ok(Operand::ConstI32(*v)),
            ExprKind::U8Lit(v) => Ok(Operand::ConstU8(*v)),
            ExprKind::I64Lit(v) => Ok(Operand::ConstI64(*v)),
            ExprKind::FloatLit(v) => Ok(Operand::ConstF64(*v)),
            ExprKind::CustomLit { value, suffix } => {
                custom_const_operand(*value, suffix, self.customs, expr.pos)
            }
            ExprKind::Cast { expr: inner, ty, src_scalar, dst_scalar, .. } => {
                let val = self.lower_expr(inner)?;
                let (op, out_ty) = match (src_scalar, dst_scalar) {
                    (Some((bits, signed)), None) => match **ty {
                        AstType::I32 => (CastOp::ScalarToI32 { bits: *bits, signed: *signed }, IrType::I32),
                        AstType::U8 => (CastOp::ScalarToU8 { bits: *bits, signed: *signed }, IrType::I32),
                        AstType::I64 => (CastOp::ScalarToI64 { bits: *bits, signed: *signed }, IrType::I64),
                        _ => return Err(LowerError {
                            pos: expr.pos,
                            message: "as 仅支持内建整型(i32/u8/i64) ↔ 自创标量".to_owned(),
                        }),
                    },
                    (None, Some((bits, signed))) => match self.operand_type(&val) {
                        IrType::I32 => (CastOp::I32ToScalar { bits: *bits, signed: *signed }, CastOp::I32ToScalar { bits: *bits, signed: *signed }.result_type()),
                        IrType::U8 => (CastOp::U8ToScalar { bits: *bits, signed: *signed }, CastOp::U8ToScalar { bits: *bits, signed: *signed }.result_type()),
                        IrType::I64 => (CastOp::I64ToScalar { bits: *bits, signed: *signed }, CastOp::I64ToScalar { bits: *bits, signed: *signed }.result_type()),
                        _ => return Err(LowerError {
                            pos: expr.pos,
                            message: "as 仅支持内建整型(i32/u8/i64) ↔ 自创标量".to_owned(),
                        }),
                    },
                    (Some(from), Some(to)) => {
                        if from.0 >= to.0 || from.1 != to.1 {
                            return Err(LowerError {
                                pos: expr.pos,
                                message: format!(
                                    "隐式转换须为同符号性窄到宽：{} -> {}",
                                    scalar_shape(from), scalar_shape(to)
                                ),
                            });
                        }
                        let src_name = self.custom_name_by_shape(from, expr.pos)?;
                        let dst_name = self.custom_name_by_shape(to, expr.pos)?;
                        let has_edge = self
                            .customs
                            .iter()
                            .find(|c| c.name == src_name)
                            .is_some_and(|c| c.implicit_to.contains(&dst_name));
                        if !has_edge {
                            return Err(LowerError {
                                pos: expr.pos,
                                message: format!(
                                    "标量 '{}' 未声明到 '{}' 的直接 implicit_to 边",
                                    src_name, dst_name
                                ),
                            });
                        }
                        let op = CastOp::ScalarToScalar { from: *from, to: *to };
                        (op, op.result_type())
                    }
                    _ => return Err(LowerError {
                        pos: expr.pos,
                        message: "as 仅支持内建整型(i32/u8/i64) ↔ 自创标量".to_owned(),
                    }),
                };
                let id = self.next_id();
                self.types.insert(id, out_ty);
                self.emit(Instr::Cast { id, op, val });
                Ok(Operand::Var(id))
            }
            ExprKind::BoolLit(v) => Ok(Operand::ConstBool(*v)),
        ExprKind::NullPtr => Ok(Operand::NullPtr),
            ExprKind::VecLiteral { items } => {
                let elem_expected: Option<IrType> = match expected {
                    Some(IrType::Vec(inner)) => Some((**inner).clone()),
                    _ => None,
                };
                let mut vals = Vec::new();
                let mut elem_ty: Option<IrType> = None;
                for it in items {
                    let v = self.lower_expr_expected(it, elem_expected.as_ref())?;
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
                let elem_ty = if let Some(ty) = elem_ty {
                    ty
                } else {
                    // 空 Vec：从上下文期望类型推断元素类型，不再静默回退为 I32。
                    match expected {
                        Some(IrType::Vec(inner)) => (**inner).clone(),
                        _ => {
                            return Err(LowerError {
                                pos: expr.pos,
                                message: "宏展开产物中无法推断空 Vec 的元素类型："
                                    .to_owned()
                                    + "该 [] 无元素且上下文未提供 Vec<T> 期望类型，请显式标注 let x: Vec<T> = [] 或函数参数/返回类型",
                            });
                        }
                    }
                };
                let id = self.next_id();
                self.types.insert(id, IrType::Vec(Box::new(elem_ty.clone())));
                self.emit(Instr::VecNew { id, elem_ty, items: vals });
                Ok(Operand::Var(id))
            }
            ExprKind::StrLit(s) => {
                let idx = intern(s, self.strings);
                Ok(Operand::Str(idx))
            }
            ExprKind::WideStrLit(s) => {
                let units = encode_utf16le_checked(s, expr.pos)?;
                let idx = intern_wide(&units, self.wide_strings);
                Ok(Operand::WideStr(idx))
            }
            ExprKind::Var(name) => {
                if let Some(IrType::Fn(expected_params, expected_ret)) = expected {
                    if !self.locals.contains_key(name) {
                        if let Some((actual_params, actual_ret)) = self.sigs.get(name) {
                            if actual_params != expected_params || actual_ret != expected_ret.as_ref() {
                                return Err(LowerError {
                                    pos: expr.pos,
                                    message: format!(
                                        "函数值签名不匹配：期望 fn({}) -> {}，实际 {}: fn({}) -> {}",
                                        expected_params.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", "),
                                        expected_ret,
                                        name,
                                        actual_params.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", "),
                                        actual_ret
                                    ),
                                });
                            }
                            let id = self.next_id();
                            let fn_ty = expected.unwrap().clone();
                            self.types.insert(id, fn_ty.clone());
                            self.emit(Instr::FuncAddr {
                                id,
                                name: name.clone(),
                                ty: fn_ty,
                            });
                            return Ok(Operand::Var(id));
                        }
                    }
                }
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
                    let expected = info.fields[idx].ty.clone();
                    let v = self.lower_expr_expected(fexpr, Some(&expected))?;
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
                // 自创标量字面量的负号按逻辑位宽裁剪（与常量/解释器路径一致）。
                if matches!(op, AstUnOp::Neg) {
                    if let ExprKind::CustomLit { value, suffix } = &operand.kind {
                        return custom_const_operand(-value, suffix, self.customs, expr.pos);
                    }
                    if let ExprKind::FloatLit(v) = &operand.kind {
                        return Ok(Operand::ConstF64(-v));
                    }
                }
                let val = self.lower_expr(operand)?;
                let ty = match op {
                    AstUnOp::Neg => self.operand_type(&val),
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
                            // const 全局不可赋值；若被同名局部变量遮蔽，则允许（slot 不是全局槽）。
                            if self.const_globals.contains(n)
                                && self.globals.get(n).copied() == Some(slot)
                            {
                                return Err(LowerError {
                                    pos: expr.pos,
                                    message: format!("常量 '{}' 不可赋值", n),
                                });
                            }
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
                            let val = self.coerce_operand(val, fty.clone(), expr.pos)?;
                            self.emit(Instr::FieldStore {
                                base,
                                offset,
                                val: val.clone(),
                                ty: fty,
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
                let lhs_ty = self.operand_type(&l);
                let mut r = r;
                if matches!(lhs_ty, IrType::U16 | IrType::U32)
                    && self.operand_type(&r) == IrType::I32
                {
                    if let Operand::ConstI32(v) = r {
                        r = if lhs_ty == IrType::U16 {
                            Operand::ConstU16(v as u16)
                        } else {
                            Operand::ConstU32(v as u32)
                        };
                    }
                }
                let rhs_ty = self.operand_type(&r);
                let (op, ty, operand_ty) = lower_binop(*op, &lhs_ty, &rhs_ty, expr.pos)?;
                let id = self.next_id();
                self.types.insert(id, ty.clone());
                self.emit(Instr::Bin {
                    id,
                    op,
                    lhs: l,
                    rhs: r,
                    ty,
                    operand_ty,
                });
                Ok(Operand::Var(id))
            }
            ExprKind::Call { name, args } => {
                // 间接调用：name 是局部函数指针变量（如 GetProcAddress 返回地址）。
                if let Some(&ptr) = self.locals.get(name) {
                    if let Some(IrType::Fn(param_types, ret_box)) = self.types.get(&ptr).cloned() {
                        let ret_ty = *ret_box;
                        if args.len() != param_types.len() {
                            return Err(LowerError {
                                pos: expr.pos,
                                message: format!(
                                    "函数指针 '{}' 需要 {} 个参数，实际传入 {} 个",
                                    name, param_types.len(), args.len()
                                ),
                            });
                        }
                        let callee = self.load(ptr, IrType::Fn(param_types.clone(), Box::new(ret_ty.clone())));
                        let mut vals = Vec::new();
                        for (arg, expected) in args.iter().zip(param_types.iter()) {
                            let v = self.lower_expr_expected(arg, Some(expected))?;
                            vals.push(self.coerce_operand(v, expected.clone(), arg.pos)?);
                        }
                        let id = if ret_ty == IrType::Void {
                            None
                        } else {
                            Some(self.next_id())
                        };
                        if let Some(id) = id {
                            self.types.insert(id, ret_ty.clone());
                        }
                        self.emit(Instr::IndirectCall {
                            id,
                            callee,
                            args: vals,
                            ty: ret_ty,
                        });
                        return Ok(match id {
                            Some(id) => Operand::Var(id),
                            None => Operand::Void,
                        });
                    }
                }
                // caller() 内建：直接返回调用点注入的隐藏参数值，不产生 Instr::Call。
                if name == "caller" {
                    if !args.is_empty() {
                        return Err(LowerError {
                            pos: expr.pos,
                            message: format!("内建函数 'caller' 不接受参数，实际传入 {} 个", args.len()),
                        });
                    }
                    return Ok(match self.current_caller_param {
                        Some(id) => Operand::Var(id),
                        None => Operand::Str(intern("", self.strings)),
                    });
                }
                // math_* 内建：签名在此定型，优先于用户同名函数；纯计算不抛异常。
                if let Some((param_types, ret)) = math_signature(name) {
                    if args.len() != param_types.len() {
                        return Err(LowerError {
                            pos: expr.pos,
                            message: format!(
                                "内建函数 '{}' 需要 {} 个参数，实际传入 {} 个",
                                name,
                                param_types.len(),
                                args.len()
                            ),
                        });
                    }
                    let mut vals = Vec::new();
                    for (arg, expected) in args.iter().zip(param_types.iter()) {
                        let v = self.lower_expr_expected(arg, Some(expected))?;
                        let v = self.coerce_operand(v, expected.clone(), arg.pos).map_err(|mut e| {
                            e.message = format!("内建函数 '{}' 参数类型错误：{}", name, e.message);
                            e
                        })?;
                        vals.push(v);
                    }
                    let id = self.next_id();
                    self.types.insert(id, ret.clone());
                    self.emit(Instr::Call {
                        id: Some(id),
                        callee: name.clone(),
                        args: vals,
                        ty: ret,
                    });
                    return Ok(Operand::Var(id));
                }
                // WinApi 最小 FFI 原语：签名在此定型，三端只执行已选定的后端行为。
                if let Some((param_types, ret)) = winapi_signature(name) {
                    if args.len() != param_types.len() {
                        return Err(LowerError {
                            pos: expr.pos,
                            message: format!(
                                "内建函数 '{}' 需要 {} 个参数，实际传入 {} 个",
                                name,
                                param_types.len(),
                                args.len()
                            ),
                        });
                    }
                    let mut vals = Vec::new();
                    for (arg, expected) in args.iter().zip(param_types.iter()) {
                        let v = self.lower_expr_expected(arg, Some(expected))?;
                        let v = self.coerce_operand(v, expected.clone(), arg.pos).map_err(|mut e| {
                            e.message = format!("内建函数 '{}' 参数类型错误：{}", name, e.message);
                            e
                        })?;
                        vals.push(v);
                    }
                    let id = self.next_id();
                    self.types.insert(id, ret.clone());
                    self.emit(Instr::Call {
                        id: Some(id),
                        callee: name.clone(),
                        args: vals,
                        ty: ret,
                    });
                    return Ok(Operand::Var(id));
                }
                // 字符串内建：纯字节语义，越界/解析失败抛可 catch 异常。
                // 不早返回异常检查——走通用 Call 后由 can_throw 分支插入 check_pending_error。
                if let Some((param_types, ret)) = str_signature(name) {
                    if args.len() != param_types.len() {
                        return Err(LowerError {
                            pos: expr.pos,
                            message: format!(
                                "内建函数 '{}' 需要 {} 个参数，实际传入 {} 个",
                                name,
                                param_types.len(),
                                args.len()
                            ),
                        });
                    }
                    let mut vals = Vec::new();
                    for (arg, expected) in args.iter().zip(param_types.iter()) {
                        let v = self.lower_expr_expected(arg, Some(expected))?;
                        let v = self.coerce_operand(v, expected.clone(), arg.pos).map_err(|mut e| {
                            e.message = format!("内建函数 '{}' 参数类型错误：{}", name, e.message);
                            e
                        })?;
                        vals.push(v);
                    }
                    let id = self.next_id();
                    self.types.insert(id, ret.clone());
                    self.emit(Instr::Call {
                        id: Some(id),
                        callee: name.clone(),
                        args: vals,
                        ty: ret,
                    });
                    // 字符串内建可能抛 InvalidArgument：必须检查错误槽。
                    self.check_pending_error();
                    return Ok(Operand::Var(id));
                }
                // to_string 重载：callee 由实参类型决定，格式化不抛异常（与 math_* 一致不查错误槽）。
                if name == "to_string" {
                    if args.len() != 1 {
                        return Err(LowerError {
                            pos: expr.pos,
                            message: format!("'to_string' 需要 1 个参数，实际传入 {} 个", args.len()),
                        });
                    }
                    let mut v = self.lower_expr(&args[0])?;
                    // 无后缀整数字面量在 IR 中用 ConstI32 的 i64 载荷承载原值，
                    // 但后端发射时会截断到 32 位。超出 i32 范围时提升为 i64，
                    // 使 to_string 与解释器/print 的逐字节输出保持一致。
                    if let Operand::ConstI32(raw) = &v {
                        if *raw < i32::MIN as i64 || *raw > i32::MAX as i64 {
                            v = Operand::ConstI64(*raw);
                        }
                    }
                    let ty = self.operand_type(&v);
                    let callee = to_string_callee(ty.clone()).ok_or_else(|| LowerError {
                        pos: expr.pos,
                        message: format!(
                            "to_string 不支持类型 {}（仅 i32/i64/u8/f64/bool）",
                            ty
                        ),
                    })?;
                    let id = self.next_id();
                    self.types.insert(id, IrType::Str);
                    self.emit(Instr::Call {
                        id: Some(id),
                        callee: callee.to_owned(),
                        args: vec![v],
                        ty: IrType::Str,
                    });
                    return Ok(Operand::Var(id));
                }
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
                let sym_sig = symbiosis_signature(name, self.structs);
                let (param_types, ret) = match sym_sig.clone() {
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
                    let v = self.lower_expr_expected(arg, Some(expected))?;
                    let v = if name.starts_with("__impl_") {
                        self.coerce_method_arg(v, expected.clone(), arg.pos)?
                    } else {
                        self.coerce_operand(v, expected.clone(), arg.pos)?
                    };
                    if self.extern_names.contains(name) {
                        if let IrType::Struct(id) = expected {
                            if !self.structs[*id].repr_c {
                                return Err(LowerError {
                                    pos: arg.pos,
                                    message: format!(
                                        "未标注 repr(C) 的 struct 禁止传 extern：{}",
                                        self.structs[*id].name
                                    ),
                                });
                            }
                        }
                        // ISSUE-32：extern 回调形参只接受顶层无捕获 fn 的静态函数地址
                        // （trampoline 存活期 = 宿主模块存活期）；禁止局部函数指针变量或
                        // 捕获闭包越过 C ABI。上下文通过显式 user_data 形参传递（ISSUE-33）。
                        if matches!(expected, IrType::Fn(_, _)) {
                            let static_fn = match &arg.kind {
                                ExprKind::Var(fn_name) => {
                                    !self.locals.contains_key(fn_name) && self.sigs.contains_key(fn_name)
                                }
                                _ => false,
                            };
                            if !static_fn {
                                return Err(LowerError {
                                    pos: arg.pos,
                                    message: "extern 回调形参要求顶层 fn 的静态函数地址（不含捕获）；捕获状态请走显式 user_data 上下文".to_owned(),
                                });
                            }
                        }
                    }
                    // extern 的 repr(C) struct 形参按指针传给 Win32（避免复制导致写入丢失）。
                    if self.extern_names.contains(name) {
                        vals.push(v);
                    } else {
                        vals.push(self.copy_if_struct(v));
                    }
                }
                // 用户函数（非入口 main）：实参求值完成后、调用指令前静态注入直接调用者名。
                // 源码库包装函数转发其收到的名字，使库内 caller() 看到真正的用户调用者。
                if sym_sig.is_none()
                    && name != "main"
                    && !self.extern_names.contains(name)
                    && !self.export_names.contains(name)
                {
                    let caller = if self.current_forwarding {
                        Operand::Var(
                            self.current_caller_param
                                .expect("转发包装函数必须持有 caller 隐藏参数"),
                        )
                    } else if self.caller_users.contains(name) {
                        Operand::Str(intern(&self.current_fn, self.strings))
                    } else {
                        // 被调函数不使用 caller()：无需新增函数名常量。
                        Operand::Str(intern("", self.strings))
                    };
                    vals.push(caller);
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
                let can_throw = !name.starts_with("ix_print")
                    && !name.starts_with("__vec_")
                    && name != "u8_to_i32"
                    && name != "i32_to_u8"
                    && math_signature(name).is_none();
                if can_throw {
                    self.check_pending_error();
                }
                Ok(match id {
                    Some(id) => Operand::Var(id),
                    None => Operand::Void,
                })
            }
        }
    }

    /// 复用现有字符串打印 helper 输出一段字面量（native/wasm 零新增 helper）。
    fn emit_print_str(&mut self, text: &str) {
        let idx = intern(text, &mut *self.strings);
        self.emit(Instr::Call {
            id: None,
            callee: "ix_print_str".to_owned(),
            args: vec![Operand::Str(idx)],
            ty: IrType::Void,
        });
    }

    /// struct 无显式 `__fmt__` 时的编译器默认格式：`{field: value, ...}`。
    fn default_fmt_struct(
        &mut self,
        base: Operand,
        struct_id: usize,
        depth: usize,
    ) -> Result<(), LowerError> {
        if depth > 8 {
            return Err(LowerError {
                pos: Position::default(),
                message: "默认 __fmt__ 的嵌套 struct 层数超过 8".to_owned(),
            });
        }
        self.emit_print_str("{");
        let info = self.structs[struct_id].clone();
        for (i, field) in info.fields.iter().enumerate() {
            if i > 0 {
                self.emit_print_str(", ");
            }
            self.emit_print_str(&format!("{}: ", field.name));
            let id = self.next_id();
            self.types.insert(id, field.ty.clone());
            self.emit(Instr::FieldLoad {
                id,
                base: base.clone(),
                offset: field.offset,
                ty: field.ty.clone(),
            });
            let value = Operand::Var(id);
            match &field.ty {
                IrType::Struct(nested) => self.default_fmt_struct(value, *nested, depth + 1)?,
                IrType::I32 | IrType::I64 | IrType::F64 | IrType::Bool | IrType::Str => {
                    let callee = match field.ty {
                        IrType::I32 => "ix_print_i32",
                        IrType::I64 => "ix_print_i64",
                        IrType::F64 => "ix_print_f64",
                        IrType::Bool => "ix_print_bool",
                        IrType::Str => "ix_print_str",
                        _ => unreachable!(),
                    };
                    self.emit(Instr::Call {
                        id: None,
                        callee: callee.to_owned(),
                        args: vec![value],
                        ty: IrType::Void,
                    });
                }
                other => {
                    return Err(LowerError {
                        pos: Position::default(),
                        message: format!("默认 __fmt__ 不支持字段类型 {}", other),
                    })
                }
            }
        }
        self.emit_print_str("}");
        Ok(())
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
            // struct 无显式 __fmt__ 时内联默认格式，复用既有 print helper。
            if let IrType::Struct(struct_id) = self.operand_type(&val) {
                self.default_fmt_struct(val, struct_id, 0)?;
                continue;
            }
            let val = if self.operand_type(&val) == IrType::U8 {
                let id = self.next_id();
                self.types.insert(id, IrType::I32);
                self.emit(Instr::Cast {
                    id,
                    op: CastOp::U8ToI32,
                    val,
                });
                Operand::Var(id)
            } else {
                // i64 直接走 ix_print_i64，不再截断到低 32 位。
                val
            };
            let callee = match self.operand_type(&val) {
                IrType::I32 => "ix_print_i32",
                IrType::I64 => "ix_print_i64",
                IrType::F64 => "ix_print_f64",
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

    /// Vec 下标只接受 i32：`run` 的 IR 类型检查与 build 三端代码生成必须同源，
    /// 不在 IR 里插入解释器看不到的 u8→i32 提升；i64/u8 等一律明确拒绝。
    fn coerce_vec_index(&mut self, index: Operand, pos: Position) -> Result<Operand, LowerError> {
        match self.operand_type(&index) {
            IrType::I32 => Ok(index),
            other => Err(LowerError {
                pos,
                message: format!(
                    "Vec 下标必须是 i32，发现 {}；元素类型与下标类型无关",
                    other
                ),
            }),
        }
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
                let index = self.coerce_vec_index(index, pos)?;
                let id = self.next_id();
                self.types.insert(id, elem_ty.clone());
                self.emit(Instr::VecGet { id, base, index, elem_ty });
                // Vec 下标越界按拍板语义抛可 catch 的 InvalidArgument；
                // 后端把错误写入错误槽后，由这里插入的 IsError 分派到 catch。
                self.check_pending_error();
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
                let index = self.coerce_vec_index(index, pos)?;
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

    /// 继承方法分派专用实参校验：子类实例的祖先字段是内存前缀，可作为祖先 struct 传入。
    /// 仅用于 parser 脱糖出的 `__impl_*` 内部方法调用；用户函数/赋值仍走严格 `coerce_operand`。
    fn coerce_method_arg(
        &mut self,
        val: Operand,
        expected: IrType,
        pos: Position,
    ) -> Result<Operand, LowerError> {
        let actual = self.operand_type(&val);
        if let (IrType::Struct(actual_id), IrType::Struct(expected_id)) = (&actual, &expected) {
            let mut cur = self.structs.get(*actual_id).and_then(|s| s.parent);
            while let Some(parent_id) = cur {
                if parent_id == *expected_id {
                    return Ok(val);
                }
                cur = self.structs.get(parent_id).and_then(|s| s.parent);
            }
        }
        self.coerce_operand(val, expected, pos)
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
        // null 可作为 64 位句柄的零值（Win32 HANDLE/HWND）。
        if val == Operand::NullPtr && expected == IrType::I64 {
            return Ok(Operand::ConstI64(0));
        }
        if val == Operand::NullPtr && expected == IrType::Str {
            return Ok(val);
        }
        // null 可用于任意 C 指针；string 可传给 *const u8；struct 值可传给同类型指针。
        if let IrType::Ptr(_, _) = &expected {
            if val == Operand::NullPtr {
                return Ok(val);
            }
            if actual == IrType::Str {
                return Ok(val);
            }
            if let IrType::Struct(_) = actual {
                // struct 句柄（如 JNIEnv_/JavaVM_ 函数表承载结构）被重新解释为指针时，
                // 用 PtrFromStruct 显式重定型，避免后续 copy_if_struct 误做结构体拷贝。
                let id = self.next_id();
                self.types.insert(id, expected.clone());
                self.emit(Instr::PtrFromStruct {
                    id,
                    ty: expected.clone(),
                    val,
                });
                return Ok(Operand::Var(id));
            }
        }
        // 整数字面量按上下文推断为 u16/u32（仅非负值）。
        if expected == IrType::U16 && actual == IrType::I32 {
            if let Operand::ConstI32(v) = val {
                if (0..=u16::MAX as i64).contains(&v) {
                    return Ok(Operand::ConstU16(v as u16));
                }
            }
        }
        if expected == IrType::U32 && actual == IrType::I32 {
            if let Operand::ConstI32(v) = val {
                if v >= 0 {
                    return Ok(Operand::ConstU32(v as u32));
                }
            }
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

/// 内置模块名集合（共享单一真相来源）。
///
/// 内置模块的 API 由编译器 / 运行时直接提供，不对应磁盘上的 `.ixlib`：
/// `symbiosis` 的宿主 API 由 [`symbiosis_signature`] 与 `injex_std` 提供；
/// `std` 为预留内置模块（当前无额外 API：语法接受 `import "std";`，运行时忽略，等价于语言内建能力）。
/// 将来新增内置模块时，**只在此集合登记**，不要在装载侧或构建侧新增分支。
/// 装载侧（`is_builtin_module`）与库构建侧（保留名校验）共用此集合，防止硬编码漂移。
pub const BUILTIN_MODULES: &[&str] = &["symbiosis", "std"];

/// 名字是否为内置模块保留名。
pub fn is_builtin_module(name: &str) -> bool {
    BUILTIN_MODULES.contains(&name)
}

/// symbiosis 宿主 API 的命名空间前缀（`host::` / `inject::` / `net::` / `mem::` 的首段）。
///
/// 这些前缀是语言级保留命名空间，不是模块，故与 [`BUILTIN_MODULES`] 分开登记：
/// - 构建期：不能作为库名造出冲突的 `.ixlib`（与内置模块同为保留名）；
/// - 符号校验期：`host::list()` 等路径调用固定解析为内置 API，绝不能被当作
///   “库未导出符号”误报——即使 `lib_names` 因手工放置的冲突 `.ixlib` 含同名前缀。
///
/// 将来 import 语句落地、内置模块共享装载管道时，此集合是符号校验豁免的单一来源。
pub const BUILTIN_API_NAMESPACES: &[&str] = &["host", "inject", "net", "mem"];

/// 名字是否为内置 API 命名空间前缀。
pub fn is_builtin_api_namespace(name: &str) -> bool {
    BUILTIN_API_NAMESPACES.contains(&name)
}

/// math_* 内建函数签名表（与解释器/三个后端共享同一份名字与参数口径）。
///
/// 返回 `(参数类型列表, 返回类型)`。8 个名字精确匹配，参数与返回值一律 f64，
/// 不做隐式转换；纯计算，不产生异常。
pub fn math_signature(name: &str) -> Option<(Vec<IrType>, IrType)> {
    let params = match name {
        "math_sqrt" | "math_abs" | "math_floor" | "math_ceil" | "math_sin" | "math_cos"
        | "math_tan" => vec![IrType::F64],
        "math_pow" => vec![IrType::F64, IrType::F64],
        _ => return None,
    };
    Some((params, IrType::F64))
}

/// WinApi 最小 FFI 原语签名表。
///
/// 仅暴露纯标量 + i64 句柄调用，绕开 struct/Vec 布局 v2：
/// - `ffi_winapi_available() -> bool`：运行/编译后端是否承诺 WinApi 实际调用；
/// - `ffi_win_get_std_handle(i32) -> i64`：GetStdHandle 的句柄以 i64 承载；
/// - `ffi_win_message_box_a(string, string, i32) -> i32`：MessageBoxA（省略 hwnd，传 NULL）。
///
/// 非 Windows native exe、解释器与 WASM 均返回可用的"撤载"值并给警告，不执行 Win32 调用。
pub fn winapi_signature(name: &str) -> Option<(Vec<IrType>, IrType)> {
    let sig = match name {
        "ffi_winapi_available" => (vec![], IrType::Bool),
        "ffi_win_get_std_handle" => (vec![IrType::I32], IrType::I64),
        "ffi_win_message_box_a" => {
            (vec![IrType::Str, IrType::Str, IrType::I32], IrType::I32)
        }
        _ => return None,
    };
    Some(sig)
}

/// 字符串内建函数签名表（与解释器 / 三个后端共享同一份名字与参数口径）。
///
/// 语义按 `docs/STRING_API_DESIGN.md` 拍板：string 为 UTF-8 **字节序列**，索引与切片
/// 一律按字节；`Vec<u8>` ↔ string 零成本互转；越界 / 解析失败 / 非法转义抛可 catch
/// 的 `InvalidArgument` 异常（因此调用点走通用 Call 路径以插入 `check_pending_error`）；
/// `str_find` 未命中返回 `-1` 而非抛异常。
///
/// `to_string` 是重载函数（实参类型决定格式化方式），参数类型在 lowering 时按实参
/// 推断，**不在此表内**；其余 13 个固定签名函数在此定型。`caller()` 作为静态注入型
/// 字符串 callee 一并登记，lowering 直接返回隐藏参数，不产生 `Instr::Call`、无错误路径。
pub fn str_signature(name: &str) -> Option<(Vec<IrType>, IrType)> {
    let s = || IrType::Str;
    let i = || IrType::I32;
    let sig = match name {
        "caller" => (vec![], s()),
        "strlen" => (vec![s()], i()),
        "str_at" => (vec![s(), i()], IrType::U8),
        "str_slice" => (vec![s(), i(), i()], s()),
        "str_find" => (vec![s(), s()], i()),
        "str_split" => (vec![s(), s()], IrType::Vec(Box::new(IrType::Str))),
        "str_trim" => (vec![s()], s()),
        "parse_i32" => (vec![s()], i()),
        "parse_i64" => (vec![s()], IrType::I64),
        "parse_f64" => (vec![s()], IrType::F64),
        "str_escape" => (vec![s()], s()),
        "str_unescape" => (vec![s()], s()),
        "str_bytes" => (vec![s()], IrType::Vec(Box::new(IrType::U8))),
        "str_from_bytes" => (vec![IrType::Vec(Box::new(IrType::U8))], s()),
        _ => return None,
    };
    Some(sig)
}

/// `to_string` 重载：按实参 IR 类型返回唯一的字符串化 callee 名。
///
/// 源码层统一写 `to_string(x)`；lowering 时据实参类型改写 callee 为该名字，
/// 三后端按具体名字生成格式化（避免后端再做类型分派）。
pub fn to_string_callee(arg: IrType) -> Option<&'static str> {
    match arg {
        IrType::I32 => Some("to_string_i32"),
        IrType::I64 => Some("to_string_i64"),
        IrType::U8 => Some("to_string_u8"),
        IrType::F64 => Some("to_string_f64"),
        IrType::Bool => Some("to_string_bool"),
        _ => None,
    }
}

/// symbiosis 宿主 API 的签名表（与 injex-std 的 API_PERMISSIONS 对应）。
///
/// 返回 `(参数类型列表, 返回类型)`。v0.1 用 i32/string 标量承载宿主数据：
/// - `host::list() -> string`：序列化的进程列表
/// - `host::attach(i32) -> i32`：句柄
/// - `mem::read(i32,i32,i32) -> string`：十六进制字节串
/// - 占位 API：`mem::write` / `inject::library` / `net::request` 无返回值
pub fn symbiosis_signature(
    name: &str,
    structs: &[StructInfo],
) -> Option<(Vec<IrType>, IrType)> {
    let process = structs.iter().position(|s| s.name == "Process")?;
    let handle = structs.iter().position(|s| s.name == "Handle")?;
    let process_ty = IrType::Struct(process);
    let handle_ty = IrType::Struct(handle);
    let sig = match name {
        // v0.3 结构化 symbiosis API；struct id 按类型名解析，避免 prelude 顺序变化。
        "host::list" => (vec![], IrType::Vec(Box::new(process_ty))),
        "host::attach" => (vec![IrType::I64], handle_ty.clone()),
        "host::spawn" => (vec![IrType::Str], handle_ty.clone()),
        "__handle_read" => (
            vec![handle_ty.clone(), IrType::I64, IrType::I64],
            IrType::Vec(Box::new(IrType::U8)),
        ),
        "__handle_write" => (
            vec![handle_ty.clone(), IrType::I64, IrType::Vec(Box::new(IrType::U8))],
            IrType::Void,
        ),
        "__handle_stat" => (vec![handle_ty.clone()], IrType::Str),
        "inject::library" => (vec![handle_ty.clone(), IrType::Str], IrType::Void),
        "net::request" => (vec![IrType::Str], IrType::Str),
        _ => return None,
    };
    Some(sig)
}

/// 返回 `(IR 运算符, 结果类型, 操作数类型)`。
/// `operand_ty` 单独保留，因为 f64 比较的结果是 Bool，但两端操作数仍是 f64。
fn lower_binop(
    op: AstBinOp,
    lhs_ty: &IrType,
    rhs_ty: &IrType,
    pos: Position,
) -> Result<(BinOp, IrType, IrType), LowerError> {
    // 字符串只支持 '+' 拼接；混合类型与解释器 apply_binop 的错误语义保持一致。
    if op == AstBinOp::Add && (*lhs_ty == IrType::Str || *rhs_ty == IrType::Str) {
        if *lhs_ty == IrType::Str && *rhs_ty == IrType::Str {
            return Ok((BinOp::Add, IrType::Str, IrType::Str));
        }
        return Err(LowerError {
            pos,
            message: format!(
                "'+' 不支持 {} 与 {}（字符串拼接要求两侧都是 string）",
                lhs_ty, rhs_ty
            ),
        });
    }
    // f64 不做隐式转换：只要一侧是 f64，两侧必须都是 f64。
    if *lhs_ty == IrType::F64 || *rhs_ty == IrType::F64 {
        if *lhs_ty != *rhs_ty {
            return Err(LowerError {
                pos,
                message: format!(
                    "运算符不支持 {} 与 {}（f64 不做隐式转换）",
                    lhs_ty, rhs_ty
                ),
            });
        }
        let mapped = match op {
            AstBinOp::Add => (BinOp::Add, IrType::F64),
            AstBinOp::Sub => (BinOp::Sub, IrType::F64),
            AstBinOp::Mul => (BinOp::Mul, IrType::F64),
            AstBinOp::Div => (BinOp::Div, IrType::F64),
            AstBinOp::Eq => (BinOp::Eq, IrType::Bool),
            AstBinOp::Ne => (BinOp::Ne, IrType::Bool),
            AstBinOp::Lt => (BinOp::Lt, IrType::Bool),
            AstBinOp::Gt => (BinOp::Gt, IrType::Bool),
            AstBinOp::Le => (BinOp::Le, IrType::Bool),
            AstBinOp::Ge => (BinOp::Ge, IrType::Bool),
            AstBinOp::Mod | AstBinOp::And | AstBinOp::Or | AstBinOp::BitAnd
            | AstBinOp::BitOr | AstBinOp::BitXor | AstBinOp::Shl | AstBinOp::Shr => {
                return Err(LowerError {
                    pos,
                    message: "运算符不支持 f64 操作数".to_owned(),
                });
            }
            AstBinOp::Assign => {
                return Err(LowerError {
                    pos,
                    message: "内部错误：赋值已单独处理".to_owned(),
                });
            }
        };
        let (binop, result_ty) = mapped;
        return Ok((binop, result_ty, IrType::F64));
    }
    // i64 算术三端同源：结果类型与操作数类型都必须是 I64，比较结果为 Bool。
    if *lhs_ty == IrType::I64 || *rhs_ty == IrType::I64 {
        if *lhs_ty != *rhs_ty {
            return Err(LowerError {
                pos,
                message: format!("运算符不支持 {} 与 {}（i64 不做隐式转换）", lhs_ty, rhs_ty),
            });
        }
        let (binop, result_ty) = match op {
            AstBinOp::Add => (BinOp::Add, IrType::I64),
            AstBinOp::Sub => (BinOp::Sub, IrType::I64),
            AstBinOp::Mul => (BinOp::Mul, IrType::I64),
            AstBinOp::Div => (BinOp::Div, IrType::I64),
            AstBinOp::Mod => (BinOp::Mod, IrType::I64),
            AstBinOp::Eq => (BinOp::Eq, IrType::Bool),
            AstBinOp::Ne => (BinOp::Ne, IrType::Bool),
            AstBinOp::Lt => (BinOp::Lt, IrType::Bool),
            AstBinOp::Gt => (BinOp::Gt, IrType::Bool),
            AstBinOp::Le => (BinOp::Le, IrType::Bool),
            AstBinOp::Ge => (BinOp::Ge, IrType::Bool),
            AstBinOp::BitAnd | AstBinOp::BitOr | AstBinOp::BitXor | AstBinOp::Shl
            | AstBinOp::Shr => {
                return Err(LowerError {
                    pos,
                    message: "位运算暂不支持 i64 操作数".to_owned(),
                })
            }
            AstBinOp::And | AstBinOp::Or => {
                return Err(LowerError {
                    pos,
                    message: "内部错误：逻辑运算不应在此处 lower".to_owned(),
                })
            }
            AstBinOp::Assign => {
                return Err(LowerError {
                    pos,
                    message: "内部错误：赋值已单独处理".to_owned(),
                })
            }
        };
        return Ok((binop, result_ty, IrType::I64));
    }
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
        AstBinOp::BitAnd => (BinOp::BitAnd, IrType::I32),
        AstBinOp::BitOr => (BinOp::BitOr, IrType::I32),
        AstBinOp::BitXor => (BinOp::BitXor, IrType::I32),
        AstBinOp::Shl => (BinOp::Shl, IrType::I32),
        AstBinOp::Shr => (BinOp::Shr, IrType::I32),
        AstBinOp::Assign => {
            return Err(LowerError {
                pos,
                message: "内部错误：赋值已单独处理".to_owned(),
            });
        }
    };
    let (binop, result_ty) = mapped;
    Ok((binop, result_ty, lhs_ty.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use injex_lexer::Lexer;
    use injex_parser::Parser;

    #[test]
    fn export_marker_only_on_annotated_pub_fn() {
        let src = r#"
            #[export]
            pub fn add(a: i32, b: i32) -> i32 { return a + b; }
            fn helper() -> i32 { return 0; }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let module = lower_program(&program).unwrap();
        let exported: Vec<_> = module.functions.iter().filter(|f| f.is_export).map(|f| f.name.as_str()).collect();
        assert_eq!(exported, vec!["add"]);
        let add = module.functions.iter().find(|f| f.name == "add").unwrap();
        assert_eq!(add.param_types, vec![IrType::I32, IrType::I32]);
        assert_eq!(add.caller_param, None, "导出函数走 C ABI，无隐藏 caller 参数");
    }

    #[test]
    fn repr_c_tail_padding_layout() {
        let src = r#"
            #[repr(C)]
            struct Tail1 { a: u8, b: i32, c: u8 }
            #[repr(C)]
            struct Tail2 { a: i32, b: i64, c: i32 }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let structs = collect_struct_infos(&program).unwrap();
        let tail1 = structs.iter().find(|s| s.name == "Tail1").unwrap();
        assert_eq!(tail1.fields.iter().map(|f| f.offset).collect::<Vec<_>>(), vec![0, 4, 8]);
        assert_eq!(ast_logical_size_with_customs(&injex_parser::Type::Named("Tail1".to_owned()), &structs, &[]), Some(12));

        let tail2 = structs.iter().find(|s| s.name == "Tail2").unwrap();
        assert_eq!(tail2.fields.iter().map(|f| f.offset).collect::<Vec<_>>(), vec![0, 8, 16]);
        assert_eq!(ast_logical_size_with_customs(&injex_parser::Type::Named("Tail2".to_owned()), &structs, &[]), Some(24));
    }

    #[test]
    fn repr_c_nested_layout() {
        let src = r#"
            #[repr(C)]
            struct Inner1 { a: u8, b: i64 }
            #[repr(C)]
            struct Outer1 { a: u8, inner: Inner1, b: i32 }
            #[repr(C)]
            struct Inner2 { a: i32, b: i32 }
            #[repr(C)]
            struct Outer2 { a: u8, inner: Inner2, b: u8 }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let structs = collect_struct_infos(&program).unwrap();
        let outer1 = structs.iter().find(|s| s.name == "Outer1").unwrap();
        assert_eq!(outer1.fields.iter().map(|f| f.offset).collect::<Vec<_>>(), vec![0, 8, 24]);
        assert_eq!(ast_logical_size_with_customs(&injex_parser::Type::Named("Outer1".to_owned()), &structs, &[]), Some(32));

        let outer2 = structs.iter().find(|s| s.name == "Outer2").unwrap();
        assert_eq!(outer2.fields.iter().map(|f| f.offset).collect::<Vec<_>>(), vec![0, 4, 12]);
        assert_eq!(ast_logical_size_with_customs(&injex_parser::Type::Named("Outer2".to_owned()), &structs, &[]), Some(16));
    }

    #[test]
    fn function_value_lowers_to_func_addr() {
        let src = r#"
            extern fn register(f: fn(i32) -> i32) -> i32;
            fn cb(x: i32) -> i32 { return x; }
            fn main() { let r: i32 = register(cb); }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let module = lower_program(&program).unwrap();
        let addrs: Vec<_> = module
            .functions
            .iter()
            .flat_map(|f| f.blocks.iter())
            .flat_map(|b| b.instrs.iter())
            .filter_map(|i| match i {
                Instr::FuncAddr { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(addrs, vec!["cb".to_owned()]);
    }

    #[test]
    fn function_value_signature_mismatch_is_chinese_diagnostic() {
        let src = r#"
            extern fn register(f: fn(i32) -> i32) -> i32;
            fn cb(x: i64) -> i64 { return x; }
            fn main() { let r: i32 = register(cb); }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let err = lower_program(&program).unwrap_err();
        assert!(err.message.contains("函数值签名不匹配"), "{}", err.message);
        assert!(err.message.contains("fn(i32) -> i32"), "{}", err.message);
        assert!(err.message.contains("cb: fn(i64) -> i64"), "{}", err.message);
    }

    #[test]
    fn extern_callback_rejects_non_top_level_fn() {
        let src = r#"
            extern fn register(f: fn(i32) -> i32) -> i32;
            fn cb(x: i32) -> i32 { return x; }
            fn main() {
                let f: fn(i32) -> i32 = cb;
                let r: i32 = register(f);
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let err = lower_program(&program).unwrap_err();
        assert!(err.message.contains("extern 回调形参要求顶层 fn 的静态函数地址"), "{}", err.message);
        assert!(err.message.contains("user_data"), "{}", err.message);
    }

    #[test]
    fn first_class_fn_value_in_vec_lowers_to_func_addr_and_indirect_call() {
        let src = r#"
            fn add(a: i32, b: i32) -> i32 { return a + b; }
            fn main() {
                let ops: Vec<fn(i32, i32) -> i32> = [add];
                let f: fn(i32, i32) -> i32 = ops.get(0);
                let r: i32 = f(2, 3);
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let module = lower_program(&program).unwrap();
        let all_instrs: Vec<_> = module
            .functions
            .iter()
            .flat_map(|f| f.blocks.iter())
            .flat_map(|b| b.instrs.iter())
            .collect();
        assert!(all_instrs.iter().any(|i| matches!(i, Instr::FuncAddr { name, .. } if name == "add")));
        assert!(all_instrs.iter().any(|i| matches!(i, Instr::IndirectCall { .. })));
    }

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

    #[test]
    fn empty_vec_infers_element_type_from_let() {
        let src = r#"
            fn main() {
                let e: Vec<i64> = [];
                e.push(1i64);
            }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let module = lower_program(&program).unwrap();
        let main = module.functions.iter().find(|f| f.name == "main").unwrap();
        let vec_new = main
            .blocks
            .iter()
            .flat_map(|b| b.instrs.iter())
            .find_map(|i| match i {
                Instr::VecNew { elem_ty, .. } => Some(elem_ty),
                _ => None,
            })
            .expect("应存在 VecNew 指令");
        assert_eq!(*vec_new, IrType::I64);
    }

    #[test]
    fn empty_vec_without_context_reports_error() {
        // 二元比较两侧的空 Vec 无期望类型：必须报错而非静默回退 I32。
        let src = "fn main() { let x: bool = [] == []; print(x); }";
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let err = lower_program(&program).unwrap_err();
        assert!(err.message.contains("无法推断"), "{}", err.message);
        assert!(err.message.contains("宏展开"), "{}", err.message);
    }

    #[test]
    fn implicit_scalar_edge_lowers_cross_boundary_cast() {
        let src = r#"
            type U12 = scalar(bits: 12, signed: false, implicit_to: [U34]);
            type U34 = scalar(bits: 34, signed: false);
            struct P { v: U34 }
            impl P { fn default(v: U34) { self.v = v; } }
            fn main() { let p: P = default(P, 4095u12); }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let module = lower_program(&program).unwrap();
        let casts: Vec<_> = module
            .functions
            .iter()
            .flat_map(|f| f.blocks.iter())
            .flat_map(|b| b.instrs.iter())
            .filter_map(|i| match i {
                Instr::Cast { op, .. } => Some(op),
                _ => None,
            })
            .collect();
        assert_eq!(casts.len(), 1, "应只插入一条标量隐式转换: {:?}", casts);
        match casts[0] {
            CastOp::ScalarToScalar { from, to } => {
                assert_eq!(*from, (12, false));
                assert_eq!(*to, (34, false));
            }
            other => panic!("期望 ScalarToScalar，实际 {:?}", other),
        }
    }

    #[test]
    fn builtin_modules_is_single_source_of_truth() {
        // 装载侧（is_builtin_module）与构建侧保留名校验共用此集合。
        assert!(BUILTIN_MODULES.contains(&"symbiosis"));
        assert!(BUILTIN_MODULES.contains(&"std"));
        assert!(is_builtin_module("symbiosis"));
        assert!(is_builtin_module("std"));
        assert!(!is_builtin_module("mylib"));
        assert!(!is_builtin_module(""));
        assert!(!is_builtin_module("SYMBIOSIS")); // 大小写敏感
    }

    #[test]
    fn builtin_api_namespaces_cover_all_host_paths() {
        for prefix in ["host", "inject", "net", "mem"] {
            assert!(is_builtin_api_namespace(prefix), "{}", prefix);
        }
        assert!(!is_builtin_api_namespace("hostlib"));
        assert!(!is_builtin_api_namespace("symbiosis")); // 模块名与 API 前缀分开登记
        assert!(!is_builtin_api_namespace(""));
    }

    #[test]
    fn math_signature_table_is_exact() {
        for name in [
            "math_sqrt", "math_abs", "math_floor", "math_ceil", "math_sin", "math_cos",
            "math_tan",
        ] {
            assert_eq!(
                math_signature(name),
                Some((vec![IrType::F64], IrType::F64)),
                "{}",
                name
            );
        }
        assert_eq!(
            math_signature("math_pow"),
            Some((vec![IrType::F64, IrType::F64], IrType::F64))
        );
        for name in ["sqrt", "MATH_SQRT", "math_powf", "math_sqrt2", "", "print"] {
            assert_eq!(math_signature(name), None, "{}", name);
        }

        // 用户同名函数不得覆盖内建：Call 保留 math_* callee，且不生成异常检查。
        let src = r#"
            fn math_sqrt(x: f64) -> f64 { return x; }
            fn main() { let y: f64 = math_sqrt(9.0); print(y); }
        "#;
        let tokens = Lexer::new(src).tokenize().unwrap();
        let program = Parser::new(tokens).parse_program().unwrap();
        let module = lower_program(&program).unwrap();
        let main = module.functions.iter().find(|f| f.name == "main").unwrap();
        let instrs: Vec<&Instr> = main.blocks.iter().flat_map(|b| b.instrs.iter()).collect();
        assert!(instrs.iter().any(|i| matches!(
            i,
            Instr::Call { callee, ty: IrType::F64, .. } if callee == "math_sqrt"
        )));
        assert!(!instrs.iter().any(|i| matches!(i, Instr::IsError { .. })));
    }
}
