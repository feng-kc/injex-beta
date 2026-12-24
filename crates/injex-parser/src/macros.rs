//! 声明宏（`macro_rules!`）展开器。
//!
//! 宏调用在 parser 阶段先保留为携带原始 token 流的 AST 节点；
//! `expand_program` 在 AST 生成后、继承/校验/归一化之前完成展开。
//! 展开产物重新进入 AST，并保留宏调用位置链用于错误诊断。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use super::{Block, Expr, ExprKind, Item, ParseError, Parser, Position, Program, Stmt};
use injex_lexer::{Token, TokenKind};

const MAX_MACRO_DEPTH: usize = 64;

type Trace = Vec<(usize, usize)>;
type Bindings = HashMap<String, Vec<Vec<TokenKind>>>;

/// 带文件维度的源位置（库系统节 4 双定位）。
///
/// `file_id == 0` 表示当前消费者主文件；`> 0` 索引由 [`register_source_files`] 注册的
/// 库文件表（已含库名前缀，如 `mylib/src/lib.ix`）。结构化 `file_id` 对应 `.ixlib`
/// 的 `SrcPos.file_id`，展示时映射为可读路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourcePos {
    pub file_id: u32,
    pub line: usize,
    pub column: usize,
}

impl SourcePos {
    /// 消费者主文件位置（file_id=0）。
    pub fn local(pos: Position) -> Self {
        Self { file_id: 0, line: pos.line, column: pos.column }
    }
}

#[derive(Debug, Clone)]
struct MacroCallData {
    name: String,
    args: Vec<Token>,
    pos: Position,
}

const MACRO_MARKER: &str = "\0injex-macro#";

thread_local! {
    static TRACES: RefCell<HashMap<(usize, usize), Trace>> = RefCell::new(HashMap::new());
    static CALLS: RefCell<HashMap<usize, MacroCallData>> = RefCell::new(HashMap::new());
    static NEXT_CALL_ID: Cell<usize> = const { Cell::new(0) };
    /// file_id -> 可读来源（库名/路径）；索引即 `file_id - 1`。
    static SOURCE_FILES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// 调用点 (line,col) -> 命中的库规则位置，供 IR 层错误追加双定位。
    static RULE_SRC: RefCell<HashMap<(usize, usize), SourcePos>> = RefCell::new(HashMap::new());
}

/// 注册库文件表（由 CLI 在装载库后调用）；索引 i 对应 `file_id = i + 1`。
pub fn register_source_files(files: &[String]) {
    SOURCE_FILES.with(|f| *f.borrow_mut() = files.to_vec());
}

fn display_src(src: &SourcePos) -> String {
    if src.file_id == 0 {
        format!("{}:{}", src.line, src.column)
    } else {
        let label = SOURCE_FILES.with(|f| {
            f.borrow()
                .get((src.file_id - 1) as usize)
                .cloned()
                .unwrap_or_else(|| format!("<file_id {}>", src.file_id))
        });
        format!("{}:{}:{}", label, src.line, src.column)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroRule {
    pub pattern: Vec<Token>,
    pub template: Vec<Token>,
    pub pos: Position,
    /// 库中规则定义位置（双定位）；本地宏为 file_id=0。
    pub src: SourcePos,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroDef {
    pub name: String,
    pub rules: Vec<MacroRule>,
    pub pos: Position,
    /// 库中宏定义位置（双定位）；本地宏为 file_id=0。
    pub src: SourcePos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FragmentKind {
    Expr,
    Ident,
    Literal,
    Ty,
    Stmt,
}

impl FragmentKind {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "expr" => Self::Expr,
            "ident" => Self::Ident,
            "literal" => Self::Literal,
            "ty" => Self::Ty,
            "stmt" => Self::Stmt,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
enum PatternPart {
    Lit(TokenKind),
    Capture {
        name: String,
        kind: FragmentKind,
    },
    Repeat {
        parts: Vec<PatternPart>,
        sep: Option<TokenKind>,
        one_or_more: bool,
    },
}

#[derive(Debug, Clone)]
enum TemplatePart {
    Lit(TokenKind),
    Sub(String),
    Repeat {
        parts: Vec<TemplatePart>,
        sep: Option<TokenKind>,
    },
}

pub fn reset_traces() {
    TRACES.with(|traces| traces.borrow_mut().clear());
    CALLS.with(|calls| calls.borrow_mut().clear());
    NEXT_CALL_ID.with(|id| id.set(0));
    RULE_SRC.with(|m| m.borrow_mut().clear());
    // SOURCE_FILES 由 CLI 在装载库后注册，跨 parse 生命周期保留，不在此清空。
}

/// parser 遇到 `name!(...)` 时登记原始 token，返回普通变量形式的内部标记。
pub(crate) fn record_call(name: String, args: Vec<Token>, pos: Position) -> String {
    let id = NEXT_CALL_ID.with(|cell| {
        let id = cell.get();
        cell.set(id + 1);
        id
    });
    CALLS.with(|calls| {
        calls.borrow_mut().insert(id, MacroCallData { name, args, pos });
    });
    format!("{}{}", MACRO_MARKER, id)
}

fn take_call(name: &str) -> Option<MacroCallData> {
    let id = name.strip_prefix(MACRO_MARKER)?.parse::<usize>().ok()?;
    CALLS.with(|calls| calls.borrow().get(&id).cloned())
}

fn record_trace(pos: Position, chain: &Trace) {
    TRACES.with(|traces| {
        traces
            .borrow_mut()
            .insert((pos.line, pos.column), chain.clone());
    });
}

fn format_chain(chain: &Trace) -> String {
    chain
        .iter()
        .map(|(line, col)| format!("{}:{}", line, col))
        .collect::<Vec<_>>()
        .join(" -> ")
}

/// 为带位置的编译错误追加宏调用链与库内规则位置（若该位置来自宏展开）。
///
/// 双定位（节 1 方案 a 核心承诺）：消费者调用点由 `AppError::Located` 的文件前缀给出，
/// 这里再追加“库内规则位置”，两者共同定位一个跨库宏展开错误。用 `message.contains`
/// 幂等保护，避免同一错误被多次追加。
pub fn append_macro_trace(pos: Position, message: &str) -> String {
    if message.contains("宏调用链") || message.contains("库内规则位置") {
        return message.to_owned();
    }
    let key = (pos.line, pos.column);
    let chain = TRACES.with(|traces| traces.borrow().get(&key).cloned());
    let rule_src = RULE_SRC.with(|m| m.borrow().get(&key).copied());
    let mut out = message.to_owned();
    if let Some(chain) = chain.filter(|c| !c.is_empty()) {
        out = format!("{}\n宏调用链: {}", out, format_chain(&chain));
    }
    if let Some(src) = rule_src {
        if src.file_id != 0 {
            out = format!("{}\n库内规则位置: {}", out, display_src(&src));
        }
    }
    out
}

fn macro_error(pos: Position, message: impl Into<String>, chain: &Trace) -> ParseError {
    let message = message.into();
    let message = if chain.is_empty() {
        message
    } else {
        format!("{}\n宏调用链: {}", message, format_chain(chain))
    };
    ParseError { pos, message }
}

/// 库规则错误：在调用链之外追加“库内规则位置”（双定位）。
fn macro_error_with_src(
    pos: Position,
    src: &SourcePos,
    message: impl Into<String>,
    chain: &Trace,
) -> ParseError {
    let mut message = message.into();
    if !chain.is_empty() {
        message = format!("{}\n宏调用链: {}", message, format_chain(chain));
    }
    if src.file_id != 0 {
        message = format!("{}\n库内规则位置: {}", message, display_src(src));
    }
    ParseError { pos, message }
}

fn push_chain(chain: &[Position], call_pos: Position) -> Trace {
    let mut next: Trace = chain.iter().map(|p| (p.line, p.column)).collect();
    let item = (call_pos.line, call_pos.column);
    if next.last() != Some(&item) {
        next.push(item);
    }
    next
}

pub fn expand_program(
    program: &mut Program,
    defs: &HashMap<String, MacroDef>,
) -> Result<(), ParseError> {
    for item in &mut program.items {
        match item {
            Item::Fn(func) => expand_block(&mut func.body, defs, &[], 0)?,
            Item::Impl(block) => {
                for method in &mut block.methods {
                    expand_block(&mut method.body, defs, &[], 0)?;
                }
            }
            Item::Var(var) => expand_expr(&mut var.init, defs, &[], 0)?,
            _ => {}
        }
    }
    Ok(())
}

fn call_from_expr(expr: &Expr) -> Option<MacroCallData> {
    match &expr.kind {
        ExprKind::Var(name) => take_call(name),
        _ => None,
    }
}

fn expand_block(
    block: &mut Block,
    defs: &HashMap<String, MacroDef>,
    chain: &[Position],
    depth: usize,
) -> Result<(), ParseError> {
    let mut idx = 0;
    while idx < block.stmts.len() {
        let call = match &block.stmts[idx] {
            Stmt::Expr(expr) => call_from_expr(expr),
            _ => None,
        };
        if let Some(call) = call {
            let expanded = expand_stmt_call(&call, defs, chain, depth)?;
            block.stmts.splice(idx..idx + 1, expanded);
            continue;
        }
        expand_stmt(&mut block.stmts[idx], defs, chain, depth)?;
        idx += 1;
    }
    Ok(())
}

fn expand_stmt(
    stmt: &mut Stmt,
    defs: &HashMap<String, MacroDef>,
    chain: &[Position],
    depth: usize,
) -> Result<(), ParseError> {
    match stmt {
        Stmt::Let(decl) => expand_expr(&mut decl.init, defs, chain, depth),
        Stmt::Return { value: Some(expr), .. } | Stmt::Throw { value: expr, .. } => {
            expand_expr(expr, defs, chain, depth)
        }
        Stmt::If { cond, then, otherwise, .. } => {
            expand_expr(cond, defs, chain, depth)?;
            expand_block(then, defs, chain, depth)?;
            if let Some(other) = otherwise {
                expand_block(other, defs, chain, depth)?;
            }
            Ok(())
        }
        Stmt::While { cond, body, .. } => {
            expand_expr(cond, defs, chain, depth)?;
            expand_block(body, defs, chain, depth)
        }
        Stmt::Try { body, catches, .. } => {
            expand_block(body, defs, chain, depth)?;
            for clause in catches {
                expand_block(&mut clause.body, defs, chain, depth)?;
            }
            Ok(())
        }
        Stmt::Expr(expr) => expand_expr(expr, defs, chain, depth),
        _ => Ok(()),
    }
}

fn expand_expr(
    expr: &mut Expr,
    defs: &HashMap<String, MacroDef>,
    chain: &[Position],
    depth: usize,
) -> Result<(), ParseError> {
    if let Some(call) = call_from_expr(expr) {
        let expanded = expand_expr_call(&call, defs, chain, depth)?;
        *expr = expanded;
        return Ok(());
    }
    match &mut expr.kind {
        ExprKind::StructLiteral { fields, .. } => {
            for (_, value) in fields {
                expand_expr(value, defs, chain, depth)?;
            }
        }
        ExprKind::FieldAccess { object, .. }
        | ExprKind::MethodCall { object, .. }
        | ExprKind::Unary { operand: object, .. } => {
            expand_expr(object, defs, chain, depth)?;
        }
        ExprKind::VecLiteral { items } => {
            for item in items {
                expand_expr(item, defs, chain, depth)?;
            }
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            expand_expr(lhs, defs, chain, depth)?;
            expand_expr(rhs, defs, chain, depth)?;
        }
        ExprKind::Call { args, .. } => {
            for arg in args {
                expand_expr(arg, defs, chain, depth)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn trace_positions(chain: &[(usize, usize)]) -> Vec<Position> {
    chain
        .iter()
        .map(|(line, col)| Position::new(*line, *col))
        .collect()
}

fn expand_expr_call(
    call: &MacroCallData,
    defs: &HashMap<String, MacroDef>,
    chain: &[Position],
    depth: usize,
) -> Result<Expr, ParseError> {
    let call_pos = call.pos;
    let expanded = expand_token_call(&call.name, &call.args, call_pos, defs, chain, depth)?;
    let tokens = with_eof(expanded, call_pos);
    let mut parser = Parser::new(tokens);
    let mut expr = parser.parse_expr()?;
    if !matches!(parser.peek(), TokenKind::Eof) {
        return Err(macro_error(
            call_pos,
            format!("宏 '{}' 展开结果不是单个表达式", call.name),
            &push_chain(chain, call_pos),
        ));
    }
    let next_chain = push_chain(chain, call_pos);
    let trace_chain = trace_positions(&next_chain);
    expand_expr(&mut expr, defs, &trace_chain, depth + 1)?;
    Ok(expr)
}

fn expand_stmt_call(
    call: &MacroCallData,
    defs: &HashMap<String, MacroDef>,
    chain: &[Position],
    depth: usize,
) -> Result<Vec<Stmt>, ParseError> {
    let call_pos = call.pos;
    let expanded = expand_token_call(&call.name, &call.args, call_pos, defs, chain, depth)?;
    let next_chain = push_chain(chain, call_pos);
    let trace_chain = trace_positions(&next_chain);
    let stmts = parse_expanded_stmts(expanded, call_pos, &call.name, &next_chain)?;
    let mut block = Block { stmts };
    expand_block(&mut block, defs, &trace_chain, depth + 1)?;
    Ok(block.stmts)
}

fn parse_expanded_stmts(
    expanded: Vec<TokenKind>,
    call_pos: Position,
    macro_name: &str,
    chain: &Trace,
) -> Result<Vec<Stmt>, ParseError> {
    let mut wrapped = vec![Token { kind: TokenKind::LBrace, pos: call_pos }];
    wrapped.extend(expanded.iter().cloned().map(|kind| Token { kind, pos: call_pos }));
    wrapped.push(Token { kind: TokenKind::RBrace, pos: call_pos });
    wrapped.push(Token { kind: TokenKind::Eof, pos: call_pos });
    let mut parser = Parser::new(wrapped);
    if let Ok(block) = parser.parse_block() {
        if matches!(parser.peek(), TokenKind::Eof) {
            return Ok(block.stmts);
        }
    }
    let tokens = with_eof(expanded, call_pos);
    let mut parser = Parser::new(tokens);
    let expr = parser.parse_expr().map_err(|e| {
        macro_error(
            call_pos,
            format!("宏 '{}' 展开结果既不是语句序列也不是表达式: {}", macro_name, e.message),
            chain,
        )
    })?;
    if !matches!(parser.peek(), TokenKind::Eof) {
        return Err(macro_error(
            call_pos,
            format!("宏 '{}' 展开结果不是单个语句或表达式", macro_name),
            chain,
        ));
    }
    Ok(vec![Stmt::Expr(expr)])
}

fn expand_token_call(
    name: &str,
    args: &[Token],
    call_pos: Position,
    defs: &HashMap<String, MacroDef>,
    chain: &[Position],
    depth: usize,
) -> Result<Vec<TokenKind>, ParseError> {
    let next_chain = push_chain(chain, call_pos);
    if depth >= MAX_MACRO_DEPTH {
        return Err(macro_error(
            call_pos,
            format!("宏展开递归层数超过 {}", MAX_MACRO_DEPTH),
            &next_chain,
        ));
    }
    let def = defs.get(name).ok_or_else(|| {
        macro_error(
            call_pos,
            format!("未定义宏 '{}'", name),
            &next_chain,
        )
    })?;
    record_trace(call_pos, &next_chain);

    for rule in &def.rules {
        let pattern = parse_pattern_tokens(&rule.pattern).map_err(|e| {
            macro_error_with_src(
                rule.pos,
                &rule.src,
                format!("宏 '{}' 规则模式无效: {}", name, e.message),
                &next_chain,
            )
        })?;
        let template = parse_template_tokens(&rule.template).map_err(|e| {
            macro_error_with_src(
                rule.pos,
                &rule.src,
                format!("宏 '{}' 规则模板无效: {}", name, e.message),
                &next_chain,
            )
        })?;
        let mut bindings = Bindings::new();
        if let Some((end, found)) = match_seq(&pattern, 0, args, 0, &bindings) {
            if end == args.len() {
                // 记录调用点命中的库规则位置，供 IR 层错误（如空 Vec 类型推断失败）
                // 通过 append_macro_trace 追加“库内规则位置”，实现双定位。
                RULE_SRC.with(|m| {
                    m.borrow_mut().insert((call_pos.line, call_pos.column), rule.src);
                });
                for (key, value) in found {
                    bindings.insert(key, value);
                }
                return expand_template(&template, &bindings, call_pos, &next_chain);
            }
        }
    }
    Err(macro_error(
        call_pos,
        format!("宏 '{}' 没有匹配的规则", name),
        &next_chain,
    ))
}

fn with_eof(tokens: Vec<TokenKind>, pos: Position) -> Vec<Token> {
    let mut out: Vec<Token> = tokens
        .into_iter()
        .map(|kind| Token { kind, pos })
        .collect();
    out.push(Token { kind: TokenKind::Eof, pos });
    out
}

fn pattern_error(pos: Position, message: impl Into<String>) -> ParseError {
    ParseError { pos, message: message.into() }
}

fn find_group(
    tokens: &[Token],
    start: usize,
    open: &TokenKind,
    close: &TokenKind,
) -> Result<(Vec<Token>, usize), ParseError> {
    let pos = tokens.get(start).map(|t| t.pos).unwrap_or_default();
    if tokens.get(start).map(|t| &t.kind) != Some(open) {
        return Err(pattern_error(pos, "宏模式中括号不配对"));
    }
    let mut depth = 1usize;
    let mut idx = start + 1;
    let mut inner = Vec::new();
    while idx < tokens.len() {
        let token = tokens[idx].clone();
        if token.kind == *open {
            depth += 1;
        } else if token.kind == *close {
            depth -= 1;
            if depth == 0 {
                return Ok((inner, idx + 1));
            }
        }
        inner.push(token);
        idx += 1;
    }
    Err(pattern_error(pos, "宏模式中括号未闭合"))
}

fn parse_pattern_tokens(tokens: &[Token]) -> Result<Vec<PatternPart>, ParseError> {
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < tokens.len() {
        let token = tokens[idx].clone();
        if token.kind != TokenKind::Dollar {
            out.push(PatternPart::Lit(token.kind));
            idx += 1;
            continue;
        }
        idx += 1;
        let Some(next) = tokens.get(idx) else {
            return Err(pattern_error(token.pos, "'$' 后缺少片段名"));
        };
        if next.kind == TokenKind::LParen {
            let (inner, after) = find_group(tokens, idx, &TokenKind::LParen, &TokenKind::RParen)?;
            let parts = parse_pattern_tokens(&inner)?;
            idx = after;
            let sep = if matches!(
                tokens.get(idx).map(|t| &t.kind),
                Some(TokenKind::Comma) | Some(TokenKind::Semicolon)
            ) {
                let sep = tokens[idx].kind.clone();
                idx += 1;
                Some(sep)
            } else {
                None
            };
            let op = tokens.get(idx).map(|t| &t.kind);
            let one_or_more = match op {
                Some(TokenKind::Star) => false,
                Some(TokenKind::Plus) => true,
                _ => return Err(pattern_error(token.pos, "重复片段需要 '*' 或 '+'")),
            };
            idx += 1;
            out.push(PatternPart::Repeat { parts, sep, one_or_more });
        } else {
            let TokenKind::Ident(name) = &next.kind else {
                return Err(pattern_error(next.pos, "'$' 后需要片段名"));
            };
            let name = name.clone();
            idx += 1;
            let kind = if matches!(tokens.get(idx).map(|t| &t.kind), Some(TokenKind::Colon)) {
                idx += 1;
                let Some(Token { kind: TokenKind::Ident(spec), pos }) = tokens.get(idx) else {
                    return Err(pattern_error(token.pos, "片段说明符需要 expr/ident/literal/ty/stmt"));
                };
                let kind = FragmentKind::parse(spec).ok_or_else(|| {
                    pattern_error(*pos, format!("不支持的片段说明符 '{}'", spec))
                })?;
                idx += 1;
                kind
            } else {
                FragmentKind::Expr
            };
            out.push(PatternPart::Capture { name, kind });
        }
    }
    Ok(out)
}

fn parse_template_tokens(tokens: &[Token]) -> Result<Vec<TemplatePart>, ParseError> {
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < tokens.len() {
        let token = tokens[idx].clone();
        if token.kind != TokenKind::Dollar {
            out.push(TemplatePart::Lit(token.kind));
            idx += 1;
            continue;
        }
        idx += 1;
        let Some(next) = tokens.get(idx) else {
            return Err(pattern_error(token.pos, "'$' 后缺少片段名"));
        };
        if next.kind == TokenKind::LParen {
            let (inner, after) = find_group(tokens, idx, &TokenKind::LParen, &TokenKind::RParen)?;
            let parts = parse_template_tokens(&inner)?;
            idx = after;
            let sep = if matches!(
                tokens.get(idx).map(|t| &t.kind),
                Some(TokenKind::Comma) | Some(TokenKind::Semicolon)
            ) {
                let sep = tokens[idx].kind.clone();
                idx += 1;
                Some(sep)
            } else {
                None
            };
            if !matches!(tokens.get(idx).map(|t| &t.kind), Some(TokenKind::Star)) {
                return Err(pattern_error(token.pos, "模板重复需要 '*'"));
            }
            idx += 1;
            out.push(TemplatePart::Repeat { parts, sep });
        } else {
            let TokenKind::Ident(name) = &next.kind else {
                return Err(pattern_error(next.pos, "'$' 后需要片段名"));
            };
            out.push(TemplatePart::Sub(name.clone()));
            idx += 1;
        }
    }
    Ok(out)
}

fn match_seq(
    parts: &[PatternPart],
    part_idx: usize,
    tokens: &[Token],
    pos: usize,
    acc: &Bindings,
) -> Option<(usize, Bindings)> {
    if part_idx == parts.len() {
        return Some((pos, acc.clone()));
    }
    match &parts[part_idx] {
        PatternPart::Lit(kind) => {
            if tokens.get(pos).map(|t| &t.kind) != Some(kind) {
                return None;
            }
            match_seq(parts, part_idx + 1, tokens, pos + 1, acc)
        }
        PatternPart::Capture { name, kind } => {
            let (end, values) = parse_fragment(tokens, pos, *kind)?;
            let mut next = acc.clone();
            insert_binding(&mut next, name.clone(), values);
            match_seq(parts, part_idx + 1, tokens, end, &next)
        }
        PatternPart::Repeat { parts: inner, sep, one_or_more } => {
            let candidates = repeat_candidates(inner, sep.as_ref(), tokens, pos);
            let min = usize::from(*one_or_more);
            for (end, found) in candidates.into_iter().rev() {
                let repeats = found.values().map(Vec::len).max().unwrap_or(0);
                if repeats < min || end <= pos {
                    continue;
                }
                let mut next = acc.clone();
                for (key, values) in found {
                    insert_binding_values(&mut next, key, values);
                }
                if let Some(result) = match_seq(parts, part_idx + 1, tokens, end, &next) {
                    return Some(result);
                }
            }
            if !*one_or_more {
                match_seq(parts, part_idx + 1, tokens, pos, acc)
            } else {
                None
            }
        }
    }
}

/// 返回每个重复次数的结束位置，以及每次重复产生的绑定（已按片段名聚合）。
fn repeat_candidates(
    inner: &[PatternPart],
    sep: Option<&TokenKind>,
    tokens: &[Token],
    start: usize,
) -> Vec<(usize, Bindings)> {
    let mut out = Vec::new();
    let mut current = start;
    let mut acc: Bindings = Bindings::new();
    while let Some((end, found)) = match_seq(inner, 0, tokens, current, &Bindings::new()) {
        if end <= current {
            break;
        }
        for (key, values) in found {
            insert_binding_values(&mut acc, key, values);
        }
        let after_inner = end;
        out.push((after_inner, acc.clone()));
        match sep {
            Some(sep) if tokens.get(after_inner).map(|t| &t.kind) == Some(sep) => {
                current = after_inner + 1;
            }
            None => {
                current = after_inner;
            }
            _ => break,
        }
        if current >= tokens.len() {
            break;
        }
    }
    out
}

fn insert_binding(bindings: &mut Bindings, name: String, value: Vec<TokenKind>) {
    bindings.entry(name).or_default().push(value);
}

fn insert_binding_values(bindings: &mut Bindings, name: String, values: Vec<Vec<TokenKind>>) {
    let entry = bindings.entry(name).or_default();
    for value in values {
        entry.push(value);
    }
}

fn parse_fragment(tokens: &[Token], pos: usize, kind: FragmentKind) -> Option<(usize, Vec<TokenKind>)> {
    match kind {
        FragmentKind::Ident => match tokens.get(pos).map(|t| &t.kind) {
            Some(TokenKind::Ident(_)) => Some((pos + 1, vec![tokens[pos].kind.clone()])),
            _ => None,
        },
        FragmentKind::Literal => match tokens.get(pos).map(|t| &t.kind) {
            Some(
                TokenKind::Int(_)
                | TokenKind::IntU8(_)
                | TokenKind::IntI64(_)
                | TokenKind::Str(_)
                | TokenKind::True
                | TokenKind::False,
            ) => Some((pos + 1, vec![tokens[pos].kind.clone()])),
            _ => None,
        },
        FragmentKind::Expr => {
            let end = parse_expr_prefix(tokens, pos)?;
            Some((end, kind_slice(tokens, pos, end)))
        }
        FragmentKind::Ty => {
            let end = parse_type_prefix(tokens, pos)?;
            Some((end, kind_slice(tokens, pos, end)))
        }
        FragmentKind::Stmt => {
            let mut depth = 0usize;
            let mut end = pos;
            while end < tokens.len() {
                match &tokens[end].kind {
                    TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                    TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                        depth = depth.saturating_sub(1);
                    }
                    TokenKind::Semicolon if depth == 0 => {
                        end += 1;
                        break;
                    }
                    _ => {}
                }
                end += 1;
            }
            if end == pos {
                return None;
            }
            Some((end, kind_slice(tokens, pos, end)))
        }
    }
}

fn kind_slice(tokens: &[Token], start: usize, end: usize) -> Vec<TokenKind> {
    tokens[start..end].iter().map(|t| t.kind.clone()).collect()
}

fn parse_expr_prefix(tokens: &[Token], start: usize) -> Option<usize> {
    if start >= tokens.len() {
        return None;
    }
    let mut all = tokens.to_vec();
    all.push(Token { kind: TokenKind::Eof, pos: tokens[start].pos });
    let mut parser = Parser { tokens: all, idx: start, type_aliases: std::collections::HashMap::new() };
    parser.parse_expr().ok()?;
    Some(parser.idx)
}

fn parse_type_prefix(tokens: &[Token], start: usize) -> Option<usize> {
    if start >= tokens.len() {
        return None;
    }
    let mut all = tokens.to_vec();
    all.push(Token { kind: TokenKind::Eof, pos: tokens[start].pos });
    let mut parser = Parser { tokens: all, idx: start, type_aliases: std::collections::HashMap::new() };
    parser.parse_type().ok()?;
    Some(parser.idx)
}

fn expand_template(
    parts: &[TemplatePart],
    bindings: &Bindings,
    call_pos: Position,
    chain: &Trace,
) -> Result<Vec<TokenKind>, ParseError> {
    let mut out = Vec::new();
    for part in parts {
        match part {
            TemplatePart::Lit(kind) => out.push(kind.clone()),
            TemplatePart::Sub(name) => {
                let values = bindings.get(name).and_then(|v| v.first()).ok_or_else(|| {
                    macro_error(
                        call_pos,
                        format!("宏展开时未绑定片段 '{}'", name),
                        chain,
                    )
                })?;
                out.extend(values.iter().cloned());
            }
            TemplatePart::Repeat { parts: inner, sep } => {
                let count = template_repeat_count(inner, bindings);
                for i in 0..count {
                    if i > 0 {
                        if let Some(sep) = sep {
                            out.push(sep.clone());
                        }
                    }
                    out.extend(expand_template_at(inner, bindings, call_pos, chain, i)?);
                }
            }
        }
    }
    Ok(out)
}

fn expand_template_at(
    parts: &[TemplatePart],
    bindings: &Bindings,
    call_pos: Position,
    chain: &Trace,
    index: usize,
) -> Result<Vec<TokenKind>, ParseError> {
    let mut out = Vec::new();
    for part in parts {
        match part {
            TemplatePart::Lit(kind) => out.push(kind.clone()),
            TemplatePart::Sub(name) => {
                let values = bindings.get(name).ok_or_else(|| {
                    macro_error(
                        call_pos,
                        format!("宏展开时未绑定片段 '{}'", name),
                        chain,
                    )
                })?;
                let value = values.get(index).or_else(|| values.first()).ok_or_else(|| {
                    macro_error(
                        call_pos,
                        format!("宏展开时片段 '{}' 的重复次数不足", name),
                        chain,
                    )
                })?;
                out.extend(value.iter().cloned());
            }
            TemplatePart::Repeat { .. } => {
                return Err(macro_error(
                    call_pos,
                    "暂不支持嵌套重复模板",
                    chain,
                ));
            }
        }
    }
    Ok(out)
}

fn template_repeat_count(parts: &[TemplatePart], bindings: &Bindings) -> usize {
    let mut names = Vec::new();
    collect_template_names(parts, &mut names);
    names
        .iter()
        .filter_map(|name| bindings.get(name).map(Vec::len))
        .min()
        .unwrap_or(0)
}

fn collect_template_names(parts: &[TemplatePart], out: &mut Vec<String>) {
    for part in parts {
        match part {
            TemplatePart::Sub(name) => out.push(name.clone()),
            TemplatePart::Repeat { parts, .. } => collect_template_names(parts, out),
            TemplatePart::Lit(_) => {}
        }
    }
}
