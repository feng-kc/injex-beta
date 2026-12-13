//! Python L1 子集前端：缩进块 + 表达式解析器，产出统一 `TransNode`。

use std::collections::HashMap;

use crate::ast::{BinaryOp, Param, Position, TransNode, TransNodeKind};
use crate::{Result, TranspileError};

#[derive(Debug, Clone)]
struct Line {
    indent: usize,
    text: String,
    line: usize,
}

/// 解析 Python 源文件。
pub fn parse(source: &str) -> Result<Vec<TransNode>> {
    let lines = scan_lines(source);
    let mut parser = Parser {
        lines,
        idx: 0,
        vars: HashMap::new(),
        funcs: HashMap::new(),
        source: source.lines().map(|line| line.to_owned()).collect(),
    };
    let nodes = parser.parse_block(0)?;
    Ok(nodes)
}

fn scan_lines(source: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        let mut indent = 0usize;
        for ch in raw.chars() {
            match ch {
                ' ' => indent += 1,
                '\t' => indent += 4,
                _ => break,
            }
        }
        let text = raw.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        out.push(Line {
            indent,
            text,
            line: index + 1,
        });
    }
    out
}

struct Parser {
    lines: Vec<Line>,
    idx: usize,
    vars: HashMap<String, String>,
    funcs: HashMap<String, String>,
    source: Vec<String>,
}

impl Parser {
    fn parse_block(&mut self, indent: usize) -> Result<Vec<TransNode>> {
        let mut nodes = Vec::new();
        while self.idx < self.lines.len() {
            let current = self.lines[self.idx].clone();
            if current.indent < indent {
                break;
            }
            if current.indent > indent {
                nodes.push(self.todo(&current, "缩进不一致"));
                self.idx += 1;
                continue;
            }
            self.idx += 1;
            nodes.extend(self.parse_statement(&current)?);
        }
        Ok(nodes)
    }

    fn parse_statement(&mut self, line: &Line) -> Result<Vec<TransNode>> {
        let pos = Position::new(line.line, line.indent + 1);
        let text = line.text.as_str();

        if text.starts_with('#') || text.starts_with("//") {
            return Ok(vec![TransNode::new(
                TransNodeKind::Comment(text.trim_start_matches(['#', '/']).trim().to_owned()),
                pos,
            )]);
        }
        if is_unsupported(text) {
            return Ok(vec![self.todo(line, "暂不支持的 Python 语法")]);
        }
        if let Some(rest) = text.strip_prefix("def ") {
            return self.parse_function(line, rest);
        }
        if let Some(rest) = text.strip_prefix("if ") {
            return self.parse_if_chain(line, rest);
        }
        if let Some(rest) = text.strip_prefix("while ") {
            let cond = self.parse_expr_text(line, rest.trim_end_matches(':'))?;
            let body = self.parse_child_block(line.indent)?;
            return Ok(vec![TransNode::new(
                TransNodeKind::While { cond: Box::new(cond), body },
                pos,
            )]);
        }
        if let Some(rest) = text.strip_prefix("for ") {
            return self.parse_for(line, rest);
        }
        if let Some(rest) = text.strip_prefix("return") {
            let rest = rest.trim();
            let value = if rest.is_empty() {
                None
            } else {
                Some(Box::new(self.parse_expr_text(line, rest)?))
            };
            return Ok(vec![TransNode::new(TransNodeKind::Return { value }, pos)]);
        }
        if let Some(rest) = text.strip_prefix("print(") {
            let expr_text = format!("print({}", rest);
            let call = self.parse_expr_text(line, &expr_text)?;
            return Ok(self.split_print(call, line));
        }
        if let Some((name, expr_text)) = split_assignment(text) {
            let value = self.parse_expr_text(line, expr_text)?;
            // 已声明变量用赋值；首次出现才生成 let 声明。
            if self.vars.contains_key(name) {
                return Ok(vec![TransNode::new(
                    TransNodeKind::Assign {
                        target: name.to_owned(),
                        value: Box::new(value),
                    },
                    pos,
                )]);
            }
            let (ty, needs_todo) = self.infer(&value);
            self.vars.insert(name.to_owned(), ty.clone());
            let mut nodes = vec![TransNode::new(
                TransNodeKind::Var {
                    name: name.to_owned(),
                    ty,
                    init: Some(Box::new(value)),
                },
                pos,
            )];
            if needs_todo {
                nodes.push(self.todo(line, "verify type"));
            }
            return Ok(nodes);
        }

        match self.parse_expr_text(line, text) {
            Ok(expr) => Ok(vec![TransNode::new(TransNodeKind::Expr(Box::new(expr)), pos)]),
            Err(_) => Ok(vec![self.todo(line, "无法转译的语句")]),
        }
    }

    fn parse_function(&mut self, line: &Line, rest: &str) -> Result<Vec<TransNode>> {
        let pos = Position::new(line.line, line.indent + 1);
        let (signature, _) = split_until_colon(rest);
        let (name_part, ret_part) = match signature.split_once("->") {
            Some((left, right)) => (left.trim(), Some(right.trim())),
            None => (signature.trim(), None),
        };
        let (name, params_text) = match name_part.split_once('(') {
            Some((name, rest)) => (name.trim(), rest.trim_end_matches(')').trim()),
            None => return Ok(vec![self.todo(line, "函数定义缺少参数列表")]),
        };

        let old_vars = self.vars.clone();
        let mut params = Vec::new();
        let mut prelude = Vec::new();
        for item in split_top_level(params_text, ',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            let (pname, pty) = match item.split_once(':') {
                Some((n, t)) => (n.trim(), py_type(t.trim())),
                None => (item, "i32".to_owned()),
            };
            if !item.contains(':') {
                prelude.push(self.todo(line, "参数缺少类型标注，按 i32 处理并需验证"));
            }
            self.vars.insert(pname.to_owned(), pty.clone());
            params.push(Param { name: pname.to_owned(), ty: pty });
        }

        let mut body = self.parse_child_block(line.indent)?;
        let ret = match ret_part {
            Some(ty) => {
                let ty = py_type(ty);
                self.funcs.insert(name.to_owned(), ty.clone());
                Some(ty)
            }
            None => {
                let inferred = infer_return(&body);
                if let Some(ty) = &inferred {
                    self.funcs.insert(name.to_owned(), ty.clone());
                }
                inferred
            }
        };
        self.vars = old_vars;

        let mut all = prelude;
        all.append(&mut body);
        Ok(vec![TransNode::new(
            TransNodeKind::Function { name: name.to_owned(), params, ret, body: all },
            pos,
        )])
    }

    fn parse_if_chain(&mut self, line: &Line, rest: &str) -> Result<Vec<TransNode>> {
        let pos = Position::new(line.line, line.indent + 1);
        let (cond_text, _) = split_until_colon(rest);
        let cond = self.parse_expr_text(line, cond_text)?;
        let then_body = self.parse_child_block(line.indent)?;
        let mut else_body = Vec::new();

        while self.idx < self.lines.len() {
            let next = self.lines[self.idx].clone();
            if next.indent != line.indent {
                break;
            }
            if let Some(branch) = next.text.strip_prefix("elif ") {
                self.idx += 1;
                let (branch_cond, _) = split_until_colon(branch);
                let branch_cond = self.parse_expr_text(&next, branch_cond)?;
                let branch_body = self.parse_child_block(next.indent)?;
                else_body.push(TransNode::new(
                    TransNodeKind::If {
                        cond: Box::new(branch_cond),
                        then_body: branch_body,
                        else_body: Vec::new(),
                    },
                    pos,
                ));
            } else if next.text == "else:" {
                self.idx += 1;
                else_body = self.parse_child_block(next.indent)?;
                break;
            } else {
                break;
            }
        }

        Ok(vec![TransNode::new(
            TransNodeKind::If {
                cond: Box::new(cond),
                then_body,
                else_body,
            },
            pos,
        )])
    }

    fn parse_for(&mut self, line: &Line, rest: &str) -> Result<Vec<TransNode>> {
        let pos = Position::new(line.line, line.indent + 1);
        let (header, _) = split_until_colon(rest);
        let Some((name, range_expr)) = header.split_once(" in ") else {
            return Ok(vec![self.todo(line, "for 仅支持 range()")]);
        };
        let name = name.trim();
        let range_expr = range_expr.trim();
        let Some(inner) = range_expr.strip_prefix("range(").and_then(|v| v.strip_suffix(')')) else {
            return Ok(vec![self.todo(line, "for 仅支持 range()")]);
        };
        let args: Vec<&str> = inner.split(',').map(str::trim).filter(|v| !v.is_empty()).collect();
        if args.is_empty() || args.len() > 2 {
            return Ok(vec![self.todo(line, "range() 参数数量不支持")]);
        }
        let start = if args.len() == 2 {
            self.parse_expr_text(line, args[0])?
        } else {
            int_node(0, pos)
        };
        let end = self.parse_expr_text(line, args[args.len() - 1])?;
        self.vars.insert(name.to_owned(), "i32".to_owned());
        let mut body = self.parse_child_block(line.indent)?;
        body.push(TransNode::new(
            TransNodeKind::Assign {
                target: name.to_owned(),
                value: Box::new(TransNode::new(
                    TransNodeKind::Binary {
                        op: BinaryOp::Add,
                        lhs: Box::new(TransNode::new(TransNodeKind::Ident(name.to_owned()), pos)),
                        rhs: Box::new(int_node(1, pos)),
                    },
                    pos,
                )),
            },
            pos,
        ));
        Ok(vec![
            TransNode::new(
                TransNodeKind::Var {
                    name: name.to_owned(),
                    ty: "i32".to_owned(),
                    init: Some(Box::new(start)),
                },
                pos,
            ),
            TransNode::new(
                TransNodeKind::While {
                    cond: Box::new(TransNode::new(
                        TransNodeKind::Binary {
                            op: BinaryOp::Lt,
                            lhs: Box::new(TransNode::new(TransNodeKind::Ident(name.to_owned()), pos)),
                            rhs: Box::new(end),
                        },
                        pos,
                    )),
                    body,
                },
                pos,
            ),
        ])
    }

    fn parse_child_block(&mut self, parent_indent: usize) -> Result<Vec<TransNode>> {
        let Some(next) = self.lines.get(self.idx) else {
            return Ok(Vec::new());
        };
        if next.indent <= parent_indent {
            return Ok(Vec::new());
        }
        self.parse_block(next.indent)
    }

    fn split_print(&self, call: TransNode, line: &Line) -> Vec<TransNode> {
        let pos = Position::new(line.line, line.indent + 1);
        let args = match &call.kind {
            TransNodeKind::Call { name, args } if name == "print" => args.clone(),
            _ => return vec![TransNode::new(TransNodeKind::Expr(Box::new(call)), pos)],
        };
        let mut segments = Vec::new();
        for arg in args {
            match &arg.kind {
                TransNodeKind::Str(text) => segments.extend(split_fstring(text, &arg.pos)),
                _ => segments.push(arg),
            }
        }
        // Injex 的 print(...) 以空格连接多参数输出一行；与 Python print 语义一致。
        vec![TransNode::new(
            TransNodeKind::Expr(Box::new(TransNode::new(
                TransNodeKind::Call {
                    name: "print".to_owned(),
                    args: segments,
                },
                pos,
            ))),
            pos,
        )]
    }

    fn infer(&self, expr: &TransNode) -> (String, bool) {
        match &expr.kind {
            TransNodeKind::Int { value, i64 } => {
                if *i64 || *value > i32::MAX as i64 || *value < i32::MIN as i64 {
                    ("i64".to_owned(), false)
                } else {
                    ("i32".to_owned(), false)
                }
            }
            TransNodeKind::Str(_) | TransNodeKind::Expr(_) => ("string".to_owned(), false),
            TransNodeKind::Bool(_) => ("bool".to_owned(), false),
            TransNodeKind::Ident(name) => self
                .vars
                .get(name)
                .cloned()
                .map(|ty| (ty, false))
                .unwrap_or_else(|| ("i32".to_owned(), true)),
            TransNodeKind::Call { name, .. } => self
                .funcs
                .get(name)
                .cloned()
                .map(|ty| (ty, false))
                .unwrap_or_else(|| ("i32".to_owned(), true)),
            TransNodeKind::Binary { lhs, .. } => self.infer(lhs),
            TransNodeKind::Unary { expr, .. } => self.infer(expr),
            TransNodeKind::VecLiteral { elem_ty, .. } => (format!("Vec<{}>", elem_ty), false),
            _ => ("i32".to_owned(), true),
        }
    }

    fn parse_expr_text(&self, line: &Line, text: &str) -> Result<TransNode> {
        let tokens = tokenize_expr(line, text)?;
        let mut parser = ExprParser { tokens, idx: 0 };
        let expr = parser.parse_or()?;
        if !parser.done() {
            return Err(TranspileError::new(
                Position::new(line.line, line.indent + 1),
                "表达式尾部有无法解析的 token",
            ));
        }
        Ok(expr)
    }

    fn todo(&self, line: &Line, message: &str) -> TransNode {
        let raw = self
            .source
            .get(line.line.saturating_sub(1))
            .cloned()
            .unwrap_or_else(|| line.text.clone());
        TransNode::todo(line.line, format!("{} — {}", raw.trim(), message))
    }
}

// ---- 表达式 token / 解析 ----

#[derive(Debug, Clone, PartialEq)]
enum ExprTokKind {
    Ident(String),
    Int(i64),
    Str(String),
    Bool(bool),
    Sym(String),
    Eof,
}

#[derive(Debug, Clone)]
struct ExprTok {
    kind: ExprTokKind,
    pos: Position,
}

fn tokenize_expr(line: &Line, text: &str) -> Result<Vec<ExprTok>> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    let base_col = line.indent + 1;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        let pos = Position::new(line.line, base_col + i);
        if ch == '"' || ch == '\'' {
            let quote = ch;
            i += 1;
            let mut value = String::new();
            while i < chars.len() && chars[i] != quote {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    value.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        other => other,
                    });
                    i += 2;
                } else {
                    value.push(chars[i]);
                    i += 1;
                }
            }
            if i < chars.len() {
                i += 1;
            }
            out.push(ExprTok { kind: ExprTokKind::Str(value), pos });
            continue;
        }
        if ch.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            let value = raw.parse::<i64>().map_err(|_| {
                TranspileError::new(pos, format!("整数字面量 '{}' 超出 i64 范围", raw))
            })?;
            out.push(ExprTok { kind: ExprTokKind::Int(value), pos });
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect();
            let kind = match name.as_str() {
                "True" => ExprTokKind::Bool(true),
                "False" => ExprTokKind::Bool(false),
                _ => ExprTokKind::Ident(name),
            };
            out.push(ExprTok { kind, pos });
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let sym = match two.as_str() {
            "==" | "!=" | "<=" | ">=" | "//" => Some(two),
            _ => None,
        };
        if let Some(sym) = sym {
            i += 2;
            out.push(ExprTok { kind: ExprTokKind::Sym(sym), pos });
        } else {
            i += 1;
            out.push(ExprTok {
                kind: ExprTokKind::Sym(ch.to_string()),
                pos,
            });
        }
    }
    out.push(ExprTok {
        kind: ExprTokKind::Eof,
        pos: Position::new(line.line, base_col + chars.len()),
    });
    Ok(out)
}

struct ExprParser {
    tokens: Vec<ExprTok>,
    idx: usize,
}

impl ExprParser {
    fn parse_or(&mut self) -> Result<TransNode> {
        let mut lhs = self.parse_and()?;
        while self.eat_ident("or") {
            let rhs = self.parse_and()?;
            lhs = binary(BinaryOp::Or, lhs, rhs);
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<TransNode> {
        let mut lhs = self.parse_eq()?;
        while self.eat_ident("and") {
            let rhs = self.parse_eq()?;
            lhs = binary(BinaryOp::And, lhs, rhs);
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> Result<TransNode> {
        let mut lhs = self.parse_rel()?;
        loop {
            let op = if self.eat_sym("==") {
                BinaryOp::Eq
            } else if self.eat_sym("!=") {
                BinaryOp::Ne
            } else {
                break;
            };
            let rhs = self.parse_rel()?;
            lhs = binary(op, lhs, rhs);
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self) -> Result<TransNode> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = if self.eat_sym("<=") {
                BinaryOp::Le
            } else if self.eat_sym(">=") {
                BinaryOp::Ge
            } else if self.eat_sym("<") {
                BinaryOp::Lt
            } else if self.eat_sym(">") {
                BinaryOp::Gt
            } else {
                break;
            };
            let rhs = self.parse_add()?;
            lhs = binary(op, lhs, rhs);
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<TransNode> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = if self.eat_sym("+") {
                BinaryOp::Add
            } else if self.eat_sym("-") {
                BinaryOp::Sub
            } else {
                break;
            };
            let rhs = self.parse_mul()?;
            lhs = binary(op, lhs, rhs);
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<TransNode> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = if self.eat_sym("//") {
                BinaryOp::Div
            } else if self.eat_sym("*") {
                BinaryOp::Mul
            } else if self.eat_sym("/") {
                BinaryOp::Div
            } else if self.eat_sym("%") {
                BinaryOp::Mod
            } else {
                break;
            };
            let rhs = self.parse_unary()?;
            lhs = binary(op, lhs, rhs);
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<TransNode> {
        let tok = self.peek().clone();
        if self.eat_ident("not") {
            let expr = self.parse_unary()?;
            return Ok(TransNode::new(
                TransNodeKind::Unary { op: "!", expr: Box::new(expr) },
                tok.pos,
            ));
        }
        if self.eat_sym("-") {
            let expr = self.parse_unary()?;
            return Ok(TransNode::new(
                TransNodeKind::Unary { op: "-", expr: Box::new(expr) },
                tok.pos,
            ));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<TransNode> {
        let tok = self.peek().clone();
        match self.bump().kind {
            ExprTokKind::Int(value) => Ok(TransNode::new(
                TransNodeKind::Int { value, i64: value > i32::MAX as i64 },
                tok.pos,
            )),
            ExprTokKind::Str(text) => Ok(TransNode::new(TransNodeKind::Str(text), tok.pos)),
            ExprTokKind::Bool(value) => Ok(TransNode::new(TransNodeKind::Bool(value), tok.pos)),
            ExprTokKind::Ident(name) => {
                if self.eat_sym("(") {
                    let mut args = Vec::new();
                    if !self.eat_sym(")") {
                        loop {
                            args.push(self.parse_or()?);
                            if !self.eat_sym(",") {
                                break;
                            }
                        }
                        self.expect_sym(")")?;
                    }
                    Ok(TransNode::new(TransNodeKind::Call { name, args }, tok.pos))
                } else {
                    Ok(TransNode::new(TransNodeKind::Ident(name), tok.pos))
                }
            }
            ExprTokKind::Sym(sym) if sym == "(" => {
                let expr = self.parse_or()?;
                self.expect_sym(")")?;
                Ok(expr)
            }
            ExprTokKind::Sym(sym) if sym == "[" => {
                let mut items = Vec::new();
                if !self.eat_sym("]") {
                    loop {
                        items.push(self.parse_or()?);
                        if !self.eat_sym(",") {
                            break;
                        }
                    }
                    self.expect_sym("]")?;
                }
                let elem_ty = items
                    .first()
                    .map(|item| match item.kind {
                        TransNodeKind::Int { i64, .. } if i64 => "i64",
                        TransNodeKind::Int { .. } => "i32",
                        TransNodeKind::Str(_) => "string",
                        TransNodeKind::Bool(_) => "bool",
                        _ => "i32",
                    })
                    .unwrap_or("i32")
                    .to_owned();
                Ok(TransNode::new(
                    TransNodeKind::VecLiteral { elem_ty, items },
                    tok.pos,
                ))
            }
            _ => Err(TranspileError::new(tok.pos, "无法解析的表达式")),
        }
    }

    fn peek(&self) -> &ExprTok {
        &self.tokens[self.idx]
    }

    fn bump(&mut self) -> ExprTok {
        let tok = self.tokens[self.idx].clone();
        if !matches!(tok.kind, ExprTokKind::Eof) {
            self.idx += 1;
        }
        tok
    }

    fn eat_sym(&mut self, sym: &str) -> bool {
        if matches!(&self.peek().kind, ExprTokKind::Sym(s) if s == sym) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat_ident(&mut self, name: &str) -> bool {
        if matches!(&self.peek().kind, ExprTokKind::Ident(s) if s == name) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, sym: &str) -> Result<()> {
        if self.eat_sym(sym) {
            Ok(())
        } else {
            Err(TranspileError::new(self.peek().pos, format!("期望 '{}'", sym)))
        }
    }

    fn done(&self) -> bool {
        matches!(self.peek().kind, ExprTokKind::Eof)
    }
}

// ---- 辅助 ----

fn binary(op: BinaryOp, lhs: TransNode, rhs: TransNode) -> TransNode {
    let pos = lhs.pos;
    TransNode::new(
        TransNodeKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) },
        pos,
    )
}

fn int_node(value: i64, pos: Position) -> TransNode {
    TransNode::new(TransNodeKind::Int { value, i64: false }, pos)
}

fn split_assignment(text: &str) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for (i, ch) in text.char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            '=' if depth == 0 => {
                let before = &text[..i];
                if before.ends_with(['=', '!', '<', '>']) {
                    return None;
                }
                return Some((before.trim(), text[i + 1..].trim()));
            }
            _ => {}
        }
    }
    None
}

fn split_until_colon(text: &str) -> (&str, &str) {
    let mut depth = 0usize;
    for (i, ch) in text.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ':' if depth == 0 => return (&text[..i], &text[i + 1..]),
            _ => {}
        }
    }
    (text, "")
}

fn split_top_level(text: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut current = String::new();
    for ch in text.chars() {
        match ch {
            '(' | '[' => {
                depth += 1;
                current.push(ch);
            }
            ')' | ']' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            c if c == sep && depth == 0 => {
                out.push(std::mem::take(&mut current));
            }
            c => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

fn py_type(name: &str) -> String {
    match name.trim() {
        "int" => "i32".to_owned(),
        "bool" => "bool".to_owned(),
        "str" | "string" => "string".to_owned(),
        "list" => "Vec<i32>".to_owned(),
        other => other.to_owned(),
    }
}

fn infer_return(body: &[TransNode]) -> Option<String> {
    for node in body {
        match &node.kind {
            TransNodeKind::Return { value: Some(expr) } => {
                return Some(match expr.kind {
                    TransNodeKind::Int { i64: true, .. } => "i64".to_owned(),
                    TransNodeKind::Int { .. } => "i32".to_owned(),
                    TransNodeKind::Str(_) => "string".to_owned(),
                    TransNodeKind::Bool(_) => "bool".to_owned(),
                    TransNodeKind::VecLiteral { ref elem_ty, .. } => format!("Vec<{}>", elem_ty),
                    _ => "i32".to_owned(),
                });
            }
            TransNodeKind::Function { body, .. } => {
                if let Some(ty) = infer_return(body) {
                    return Some(ty);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_fstring(text: &str, pos: &Position) -> Vec<TransNode> {
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '{' {
            let mut name = String::new();
            while let Some(&next) = chars.peek() {
                if next == '}' {
                    chars.next();
                    break;
                }
                name.push(next);
                chars.next();
            }
            if !literal.is_empty() {
                pieces.push(TransNode::new(TransNodeKind::Str(std::mem::take(&mut literal)), *pos));
            }
            pieces.push(TransNode::new(TransNodeKind::Ident(name), *pos));
        } else if ch == '}' {
            continue;
        } else {
            literal.push(ch);
        }
    }
    if !literal.is_empty() || pieces.is_empty() {
        pieces.push(TransNode::new(TransNodeKind::Str(literal), *pos));
    }
    pieces
}

fn is_unsupported(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("class ")
        || trimmed.starts_with('@')
        || trimmed.starts_with("try:")
        || trimmed.starts_with("except")
        || trimmed.starts_with("finally:")
        || trimmed.starts_with("with ")
        || trimmed.starts_with("yield ")
        || trimmed.starts_with("import ")
        || trimmed.starts_with("from ")
        || trimmed.starts_with("lambda ")
        || trimmed.starts_with("eval(")
        || trimmed.starts_with("exec(")
        || trimmed.starts_with('{')
}
