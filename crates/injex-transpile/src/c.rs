//! C L1 子集前端：手写词法 + 递归下降，产出统一 `TransNode`。

use crate::ast::{BinaryOp, Param, Position, TransNode, TransNodeKind};
use crate::{Result, TranspileError};

#[derive(Debug, Clone, PartialEq)]
enum TokKind {
    Ident(String),
    Int(i64, bool),
    Float(String),
    Str(String),
    Char(char),
    Sym(String),
    Comment(String),
    Preproc(String),
    Newline,
    Eof,
}

#[derive(Debug, Clone)]
struct Tok {
    kind: TokKind,
    pos: Position,
}

/// 解析 C 源文件。
pub fn parse(source: &str) -> Result<Vec<TransNode>> {
    let tokens = tokenize(source)?;
    let mut parser = Parser {
        tokens,
        idx: 0,
        lines: source.lines().map(|line| line.to_owned()).collect(),
    };
    parser.parse_program()
}

fn tokenize(source: &str) -> Result<Vec<Tok>> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut at_line_start = true;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            tokens.push(Tok {
                kind: TokKind::Newline,
                pos: Position::new(line, col),
            });
            i += 1;
            line += 1;
            col = 1;
            at_line_start = true;
            continue;
        }
        if ch.is_whitespace() {
            i += 1;
            col += 1;
            continue;
        }
        let pos = Position::new(line, col);

        if ch == '#' && at_line_start {
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
                col += 1;
            }
            let text: String = chars[start..i].iter().collect();
            tokens.push(Tok {
                kind: TokKind::Preproc(text.trim_start_matches('#').trim().to_owned()),
                pos,
            });
            at_line_start = false;
            continue;
        }
        at_line_start = false;

        if ch == '/' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            col += 2;
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
                col += 1;
            }
            let text: String = chars[start..i].iter().collect();
            tokens.push(Tok {
                kind: TokKind::Comment(text.trim().to_owned()),
                pos,
            });
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            col += 2;
            let mut text = String::new();
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                if chars[i] == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                text.push(chars[i]);
                i += 1;
            }
            if i + 1 < chars.len() {
                i += 2;
                col += 2;
            }
            tokens.push(Tok {
                kind: TokKind::Comment(text.trim().to_owned()),
                pos,
            });
            continue;
        }

        if ch == '"' {
            i += 1;
            col += 1;
            let mut text = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    text.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        '0' => '\0',
                        other => other,
                    });
                    i += 2;
                    col += 2;
                } else {
                    if chars[i] == '\n' {
                        line += 1;
                        col = 1;
                    } else {
                        col += 1;
                    }
                    text.push(chars[i]);
                    i += 1;
                }
            }
            if i < chars.len() {
                i += 1;
                col += 1;
            }
            tokens.push(Tok { kind: TokKind::Str(text), pos });
            continue;
        }

        if ch == '\'' {
            i += 1;
            col += 1;
            let mut value = '\0';
            if i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    value = match chars[i + 1] {
                        'n' => '\n',
                        't' => '\t',
                        '0' => '\0',
                        other => other,
                    };
                    i += 2;
                    col += 2;
                } else {
                    value = chars[i];
                    i += 1;
                    col += 1;
                }
            }
            if i < chars.len() && chars[i] == '\'' {
                i += 1;
                col += 1;
            }
            tokens.push(Tok { kind: TokKind::Char(value), pos });
            continue;
        }

        if ch.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
                col += 1;
            }
            let mut long = false;
            if i < chars.len() && matches!(chars[i], 'l' | 'L') {
                long = true;
                i += 1;
                col += 1;
            }
            // 浮点字面量（含小数点或指数）识别为 Float，后续按 TODO 处理，不静默丢弃。
            if i < chars.len() && (chars[i] == '.' || chars[i] == 'e' || chars[i] == 'E') {
                while i < chars.len()
                    && (chars[i].is_ascii_digit()
                        || matches!(chars[i], '.' | 'e' | 'E' | '+' | '-'))
                {
                    i += 1;
                    col += 1;
                }
                let raw: String = chars[start..i].iter().collect();
                tokens.push(Tok { kind: TokKind::Float(raw), pos });
                continue;
            }
            let raw: String = chars[start..i].iter().collect();
            let digits = raw.trim_end_matches(['l', 'L']);
            let value = digits.parse::<i64>().map_err(|_| {
                TranspileError::new(pos, format!("整数字面量 '{}' 超出 i64 范围", raw))
            })?;
            tokens.push(Tok { kind: TokKind::Int(value, long), pos });
            continue;
        }

        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
                col += 1;
            }
            let name: String = chars[start..i].iter().collect();
            tokens.push(Tok { kind: TokKind::Ident(name), pos });
            continue;
        }

        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let sym = match two.as_str() {
            "==" | "!=" | "<=" | ">=" | "&&" | "||" | "++" | "--" | "+=" | "-=" | "*="
            | "/=" => Some(two),
            _ => None,
        };
        if let Some(sym) = sym {
            i += 2;
            col += 2;
            tokens.push(Tok { kind: TokKind::Sym(sym), pos });
        } else {
            i += 1;
            col += 1;
            tokens.push(Tok { kind: TokKind::Sym(ch.to_string()), pos });
        }
    }
    tokens.push(Tok {
        kind: TokKind::Eof,
        pos: Position::new(line, col),
    });
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Tok>,
    idx: usize,
    lines: Vec<String>,
}

impl Parser {
    fn parse_program(&mut self) -> Result<Vec<TransNode>> {
        let mut nodes = Vec::new();
        while !self.check(&TokKind::Eof) {
            match self.peek().kind.clone() {
                TokKind::Newline => {
                    self.bump();
                }
                TokKind::Comment(text) => {
                    let pos = self.peek().pos;
                    self.bump();
                    nodes.push(TransNode::new(TransNodeKind::Comment(text), pos));
                }
                TokKind::Preproc(text) => {
                    let pos = self.peek().pos;
                    self.bump();
                    nodes.extend(self.parse_preproc(&text, pos));
                }
                TokKind::Ident(ref name) if is_type_start(name) => {
                    nodes.extend(self.parse_function()?);
                }
                _ => nodes.extend(self.todo_statement("不支持的顶层语法")),
            }
        }
        Ok(nodes)
    }

    fn parse_preproc(&mut self, text: &str, pos: Position) -> Vec<TransNode> {
        let mut parts = text.split_whitespace();
        if parts.next() == Some("define") {
            if let (Some(name), Some(value)) = (parts.next(), parts.next()) {
                if parts.next().is_none() {
                    let init = if value.starts_with('"') && value.ends_with('"') {
                        Some(Box::new(TransNode::new(
                            TransNodeKind::Str(unquote(value)),
                            pos,
                        )))
                    } else if let Ok(number) = value.trim_end_matches(['l', 'L']).parse::<i64>() {
                        let long = value.ends_with('l') || value.ends_with('L');
                        Some(Box::new(TransNode::new(
                            TransNodeKind::Int { value: number, i64: long },
                            pos,
                        )))
                    } else {
                        None
                    };
                    if let Some(init) = init {
                        let ty = match init.kind {
                            TransNodeKind::Str(_) => "string",
                            TransNodeKind::Int { i64: true, .. } => "i64",
                            _ => "i32",
                        };
                        return vec![TransNode::new(
                            TransNodeKind::Var {
                                name: name.to_owned(),
                                ty: ty.to_owned(),
                                init: Some(init),
                            },
                            pos,
                        )];
                    }
                }
            }
        }
        vec![self.todo_at(pos, text)]
    }

    fn parse_function(&mut self) -> Result<Vec<TransNode>> {
        let pos = self.peek().pos;
        let ret = self.parse_type_info()?;
        let name = self.expect_ident()?;
        self.expect_sym("(")?;
        let mut params = Vec::new();
        let mut prelude = Vec::new();
        if !self.check_sym(")") {
            loop {
                let info = self.parse_type_info()?;
                let pname = self.expect_ident()?;
                if let Some(kind) = info.todo {
                    prelude.push(self.todo_at(pname.pos, &kind));
                }
                params.push(Param {
                    name: ident_of(pname)?,
                    ty: info.ty.unwrap_or_else(|| "i32".to_owned()),
                });
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        self.expect_sym(")")?;
        self.skip_newlines();
        let mut body = self.parse_block()?;
        let TypeInfo { ty: ret_ty, todo: ret_todo } = ret;
        if let Some(kind) = ret_todo {
            prelude.insert(0, self.todo_at(pos, &kind));
        }
        prelude.append(&mut body);
        Ok(vec![TransNode::new(
            TransNodeKind::Function {
                name: ident_of(name)?,
                params,
                ret: ret_ty,
                body: prelude,
            },
            pos,
        )])
    }

    fn parse_block(&mut self) -> Result<Vec<TransNode>> {
        self.expect_sym("{")?;
        let mut body = Vec::new();
        loop {
            self.skip_newlines();
            if self.check_sym("}") || self.check(&TokKind::Eof) {
                break;
            }
            body.extend(self.parse_statement()?);
        }
        self.expect_sym("}")?;
        Ok(body)
    }

    fn parse_statement(&mut self) -> Result<Vec<TransNode>> {
        // 语句中若含浮点字面量（f64 未实现），整句降级为 TODO，不静默丢弃、不硬错误。
        if self.statement_has_float() {
            return Ok(self.todo_statement("浮点字面量暂不支持（f64 未实现）"));
        }
        let tok = self.peek().clone();
        match &tok.kind {
            TokKind::Newline => {
                self.bump();
                Ok(Vec::new())
            }
            TokKind::Comment(text) => {
                self.bump();
                Ok(vec![TransNode::new(TransNodeKind::Comment(text.clone()), tok.pos)])
            }
            TokKind::Ident(name) if name == "if" => {
                self.bump();
                self.expect_sym("(")?;
                let cond = self.parse_expr()?;
                self.expect_sym(")")?;
                self.skip_newlines();
                let then_body = self.parse_block()?;
                self.skip_newlines();
                let else_body = if self.eat_ident("else") {
                    self.skip_newlines();
                    if self.eat_ident("if") {
                        // 将 else if 归约为嵌套 if。
                        self.expect_sym("(")?;
                        let cond2 = self.parse_expr()?;
                        self.expect_sym(")")?;
                        self.skip_newlines();
                        let then2 = self.parse_block()?;
                        vec![TransNode::new(
                            TransNodeKind::If {
                                cond: Box::new(cond2),
                                then_body: then2,
                                else_body: Vec::new(),
                            },
                            tok.pos,
                        )]
                    } else {
                        self.parse_block()?
                    }
                } else {
                    Vec::new()
                };
                Ok(vec![TransNode::new(
                    TransNodeKind::If {
                        cond: Box::new(cond),
                        then_body,
                        else_body,
                    },
                    tok.pos,
                )])
            }
            TokKind::Ident(name) if name == "while" => {
                self.bump();
                self.expect_sym("(")?;
                let cond = self.parse_expr()?;
                self.expect_sym(")")?;
                self.skip_newlines();
                let body = self.parse_block()?;
                Ok(vec![TransNode::new(
                    TransNodeKind::While { cond: Box::new(cond), body },
                    tok.pos,
                )])
            }
            TokKind::Ident(name) if name == "for" => self.parse_for(tok.pos),
            TokKind::Ident(name) if name == "return" => {
                self.bump();
                let value = if self.check_sym(";") {
                    None
                } else {
                    Some(Box::new(self.parse_expr()?))
                };
                self.expect_sym(";")?;
                Ok(vec![TransNode::new(TransNodeKind::Return { value }, tok.pos)])
            }
            TokKind::Ident(name) if name == "printf" => {
                let call = self.parse_call_after_name()?;
                self.expect_sym(";")?;
                self.convert_printf(call, tok.pos)
            }
            TokKind::Ident(name) if is_type_start(name) => self.parse_var_decl(),
            TokKind::Ident(name) => {
                let next_kind = self.tokens.get(self.idx + 1).map(|tok| tok.kind.clone());
                if let Some(next_kind) = next_kind {
                    match &next_kind {
                        TokKind::Sym(sym) if sym == "=" => {
                            self.bump();
                            self.bump();
                            let value = self.parse_expr()?;
                            self.expect_sym(";")?;
                            return Ok(vec![TransNode::new(
                                TransNodeKind::Assign {
                                    target: name.clone(),
                                    value: Box::new(value),
                                },
                                tok.pos,
                            )]);
                        }
                        TokKind::Sym(sym) if sym == "++" || sym == "--" => {
                            self.bump();
                            let op = if sym == "++" { BinaryOp::Add } else { BinaryOp::Sub };
                            self.bump();
                            self.expect_sym(";")?;
                            return Ok(vec![TransNode::new(
                                TransNodeKind::Assign {
                                    target: name.clone(),
                                    value: Box::new(TransNode::new(
                                        TransNodeKind::Binary {
                                            op,
                                            lhs: Box::new(TransNode::new(
                                                TransNodeKind::Ident(name.clone()),
                                                tok.pos,
                                            )),
                                            rhs: Box::new(TransNode::new(
                                                TransNodeKind::Int { value: 1, i64: false },
                                                tok.pos,
                                            )),
                                        },
                                        tok.pos,
                                    )),
                                },
                                tok.pos,
                            )]);
                        }
                        TokKind::Sym(sym) if sym == "(" => {
                            let call = self.parse_call_after_name()?;
                            self.expect_sym(";")?;
                            return Ok(vec![TransNode::new(TransNodeKind::Expr(Box::new(call)), tok.pos)]);
                        }
                        _ => {}
                    }
                }
                Ok(self.todo_statement("不支持的语句"))
            }
            _ => Ok(self.todo_statement("不支持的语句")),
        }
    }

    fn parse_var_decl(&mut self) -> Result<Vec<TransNode>> {
        let pos = self.peek().pos;
        let info = self.parse_type_info()?;
        let name = self.expect_ident()?;
        let init = if self.eat_sym("=") {
            Some(Box::new(self.parse_expr()?))
        } else {
            None
        };
        self.expect_sym(";")?;
        let mut nodes = Vec::new();
        if let Some(kind) = info.todo {
            nodes.push(self.todo_at(pos, &kind));
        }
        nodes.push(TransNode::new(
            TransNodeKind::Var {
                name: ident_of(name)?,
                ty: info.ty.unwrap_or_else(|| "i32".to_owned()),
                init,
            },
            pos,
        ));
        Ok(nodes)
    }

    fn parse_for(&mut self, pos: Position) -> Result<Vec<TransNode>> {
        self.bump();
        self.expect_sym("(")?;
        let init = if self.check_sym(";") {
            self.bump();
            Vec::new()
        } else if self.peek_ident().is_some_and(|name| is_type_start(&name)) {
            self.parse_var_decl()?
        } else {
            let node = self.parse_for_simple(pos)?;
            self.expect_sym(";")?;
            vec![node]
        };
        let cond = if self.check_sym(";") {
            self.bump();
            TransNode::new(TransNodeKind::Bool(true), pos)
        } else {
            let expr = self.parse_expr()?;
            self.expect_sym(";")?;
            expr
        };
        let update = if self.check_sym(")") {
            Vec::new()
        } else {
            vec![self.parse_for_simple(pos)?]
        };
        self.expect_sym(")")?;
        self.skip_newlines();
        let mut body = self.parse_block()?;
        body.extend(update);
        let mut nodes = init;
        nodes.push(TransNode::new(
            TransNodeKind::While { cond: Box::new(cond), body },
            pos,
        ));
        Ok(nodes)
    }

    /// 解析 for 的 init / update 片段，支持 `i++`、`i--`、`i = expr` 与普通表达式。
    fn parse_for_simple(&mut self, pos: Position) -> Result<TransNode> {
        let name = if let Some(next_kind) = self.tokens.get(self.idx + 1).map(|t| t.kind.clone()) {
            match (&self.peek().kind, &next_kind) {
                (TokKind::Ident(n), TokKind::Sym(s)) if s == "++" || s == "--" => {
                    Some((n.clone(), s == "++"))
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some((name, is_inc)) = name {
            self.bump();
            self.bump();
            let op = if is_inc { BinaryOp::Add } else { BinaryOp::Sub };
            return Ok(TransNode::new(
                TransNodeKind::Assign {
                    target: name.clone(),
                    value: Box::new(TransNode::new(
                        TransNodeKind::Binary {
                            op,
                            lhs: Box::new(TransNode::new(TransNodeKind::Ident(name), pos)),
                            rhs: Box::new(TransNode::new(TransNodeKind::Int { value: 1, i64: false }, pos)),
                        },
                        pos,
                    )),
                },
                pos,
            ));
        }
        if self.peek_ident().is_some()
            && matches!(
                self.tokens.get(self.idx + 1).map(|t| &t.kind),
                Some(TokKind::Sym(s)) if s == "="
            )
        {
            let name = self.expect_ident()?;
            self.expect_sym("=")?;
            let value = self.parse_expr()?;
            return Ok(TransNode::new(
                TransNodeKind::Assign {
                    target: ident_of(name)?,
                    value: Box::new(value),
                },
                pos,
            ));
        }
        let expr = self.parse_expr()?;
        Ok(TransNode::new(TransNodeKind::Expr(Box::new(expr)), pos))
    }

    fn parse_call_after_name(&mut self) -> Result<TransNode> {
        let tok = self.peek().clone();
        let name = match self.bump().kind {
            TokKind::Ident(name) => name,
            _ => return Err(TranspileError::new(tok.pos, "期望函数名")),
        };
        self.expect_sym("(")?;
        let mut args = Vec::new();
        if !self.check_sym(")") {
            loop {
                args.push(self.parse_expr()?);
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        self.expect_sym(")")?;
        Ok(TransNode::new(TransNodeKind::Call { name, args }, tok.pos))
    }

    fn convert_printf(&mut self, call: TransNode, pos: Position) -> Result<Vec<TransNode>> {
        let (format, args) = match call.kind {
            TransNodeKind::Call { name, args } if name == "printf" => (args.first().cloned(), args),
            _ => return Ok(vec![TransNode::new(TransNodeKind::Expr(Box::new(call)), pos)]),
        };
        let Some(format) = format else {
            return Ok(vec![self.todo_at(pos, "printf 缺少格式字符串")]);
        };
        let TransNodeKind::Str(text) = format.kind.clone() else {
            return Ok(vec![self.todo_at(pos, "printf 格式字符串必须是字面量")]);
        };
        let text = text.strip_suffix('\n').unwrap_or(&text);
        let mut segments = Vec::new();
        let mut literal = String::new();
        let mut chars = text.chars().peekable();
        let mut arg_index = 1usize;
        while let Some(ch) = chars.next() {
            if ch != '%' {
                literal.push(ch);
                continue;
            }
            let Some(spec) = chars.next() else {
                return Ok(vec![self.todo_at(pos, "printf 格式字符串不完整")]);
            };
            if spec == '%' {
                literal.push('%');
                continue;
            }
            let spec = if spec == 'l' && chars.peek() == Some(&'d') {
                chars.next();
                'd'
            } else {
                spec
            };
            if !matches!(spec, 'd' | 'i' | 's' | 'c') {
                return Ok(vec![self.todo_at(pos, &format!("printf 不支持格式符 %{}", spec))]);
            }
            if !literal.is_empty() {
                segments.push(TransNode::new(
                    TransNodeKind::Str(std::mem::take(&mut literal)),
                    pos,
                ));
            }
            let Some(arg) = args.get(arg_index).cloned() else {
                return Ok(vec![self.todo_at(pos, "printf 参数个数不足")]);
            };
            segments.push(arg);
            arg_index += 1;
        }
        if !literal.is_empty() || segments.is_empty() {
            segments.push(TransNode::new(TransNodeKind::Str(literal), pos));
        }
        if arg_index != args.len() {
            return Ok(vec![self.todo_at(pos, "printf 参数个数过多")]);
        }
        Ok(vec![TransNode::new(
            TransNodeKind::Expr(Box::new(TransNode::new(
                TransNodeKind::Call {
                    name: "print".to_owned(),
                    args: segments,
                },
                pos,
            ))),
            pos,
        )])
    }

    // ---- 表达式 ----

    fn parse_expr(&mut self) -> Result<TransNode> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<TransNode> {
        let mut lhs = self.parse_and()?;
        while self.eat_sym("||") {
            let rhs = self.parse_and()?;
            lhs = binary(BinaryOp::Or, lhs, rhs);
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<TransNode> {
        let mut lhs = self.parse_eq()?;
        while self.eat_sym("&&") {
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
            let op = if self.eat_sym("*") {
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
        if self.eat_sym("!") {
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
            TokKind::Int(value, i64) => Ok(TransNode::new(TransNodeKind::Int { value, i64 }, tok.pos)),
            TokKind::Str(text) => Ok(TransNode::new(TransNodeKind::Str(text), tok.pos)),
            TokKind::Char(ch) => Ok(TransNode::new(
                TransNodeKind::Int { value: ch as i64, i64: false },
                tok.pos,
            )),
            TokKind::Ident(name) => {
                if name == "true" || name == "false" {
                    return Ok(TransNode::new(TransNodeKind::Bool(name == "true"), tok.pos));
                }
                if self.check_sym("(") {
                    self.idx -= 1;
                    self.parse_call_after_name()
                } else {
                    Ok(TransNode::new(TransNodeKind::Ident(name), tok.pos))
                }
            }
            TokKind::Sym(sym) if sym == "(" => {
                let expr = self.parse_expr()?;
                self.expect_sym(")")?;
                Ok(expr)
            }
            _ => Err(TranspileError::new(tok.pos, "无法解析表达式")),
        }
    }

    // ---- 类型 ----

    fn parse_type_info(&mut self) -> Result<TypeInfo> {
        let tok = self.peek().clone();
        let mut is_const = false;
        if self.eat_ident("const") {
            is_const = true;
        }
        let Some(base) = self.peek_ident() else {
            return Err(TranspileError::new(tok.pos, "期望类型名"));
        };
        self.bump();
        let pointer = self.eat_sym("*");
        let _ = is_const;
        let info = match base.as_str() {
            "void" => TypeInfo { ty: None, todo: None },
            "int" => TypeInfo { ty: Some("i32".to_owned()), todo: None },
            "long" => TypeInfo { ty: Some("i64".to_owned()), todo: None },
            "char" if pointer => TypeInfo { ty: Some("string".to_owned()), todo: None },
            "char" => TypeInfo { ty: Some("u8".to_owned()), todo: None },
            "bool" => TypeInfo { ty: Some("bool".to_owned()), todo: None },
            "float" | "double" => TypeInfo {
                ty: Some("i32".to_owned()),
                todo: Some(format!("float/double 暂不支持（f64 未实现）：{}", base)),
            },
            _ => {
                if pointer {
                    TypeInfo {
                        ty: Some("i32".to_owned()),
                        todo: Some(format!("指针类型 '{} *' 暂不支持", base)),
                    }
                } else {
                    return Err(TranspileError::new(tok.pos, format!("未知类型 '{}'", base)));
                }
            }
        };
        Ok(info)
    }

    // ---- 工具 ----

    fn peek(&self) -> &Tok {
        &self.tokens[self.idx]
    }

    fn bump(&mut self) -> Tok {
        let tok = self.tokens[self.idx].clone();
        if !matches!(tok.kind, TokKind::Eof) {
            self.idx += 1;
        }
        tok
    }

    fn check(&self, kind: &TokKind) -> bool {
        &self.peek().kind == kind
    }

    fn check_sym(&self, sym: &str) -> bool {
        matches!(&self.peek().kind, TokKind::Sym(s) if s == sym)
    }

    fn eat_sym(&mut self, sym: &str) -> bool {
        if self.check_sym(sym) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, sym: &str) -> Result<Tok> {
        if self.check_sym(sym) {
            Ok(self.bump())
        } else {
            Err(TranspileError::new(
                self.peek().pos,
                format!("期望 '{}'，发现 {}", sym, describe(&self.peek().kind)),
            ))
        }
    }

    fn peek_ident(&self) -> Option<String> {
        match &self.peek().kind {
            TokKind::Ident(name) => Some(name.clone()),
            _ => None,
        }
    }

    fn eat_ident(&mut self, name: &str) -> bool {
        if self.peek_ident().as_deref() == Some(name) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_ident(&mut self) -> Result<Tok> {
        let tok = self.peek().clone();
        if matches!(tok.kind, TokKind::Ident(_)) {
            self.bump();
            Ok(tok)
        } else {
            Err(TranspileError::new(tok.pos, "期望标识符"))
        }
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek().kind, TokKind::Newline) {
            self.bump();
        }
    }

    fn todo_statement(&mut self, message: &str) -> Vec<TransNode> {
        let tok = self.peek().clone();
        self.bump();
        while !matches!(self.peek().kind, TokKind::Newline | TokKind::Eof)
            && !matches!(&self.peek().kind, TokKind::Sym(s) if s == ";" || s == "}")
        {
            self.bump();
        }
        self.eat_sym(";");
        let original = self.line_text(tok.pos.line);
        let text = if original.is_empty() {
            message.to_owned()
        } else {
            format!("{} — {}", original.trim(), message)
        };
        vec![self.todo_at(tok.pos, &text)]
    }

    fn todo_at(&self, pos: Position, text: &str) -> TransNode {
        let line_text = self.line_text(pos.line);
        let text = if line_text.trim().is_empty() || text.contains(line_text.trim()) {
            text.to_owned()
        } else {
            format!("{} — {}", line_text.trim(), text)
        };
        TransNode::todo(pos.line, text)
    }

    fn line_text(&self, line: usize) -> String {
        self.lines
            .get(line.saturating_sub(1))
            .cloned()
            .unwrap_or_default()
    }

    /// 判断当前语句（到 `;`/`}`/换行为止）是否含浮点字面量。
    fn statement_has_float(&self) -> bool {
        let mut i = self.idx;
        while i < self.tokens.len() {
            match &self.tokens[i].kind {
                TokKind::Float(_) => return true,
                TokKind::Newline | TokKind::Eof => return false,
                TokKind::Sym(s) if s == ";" || s == "}" => return false,
                _ => i += 1,
            }
        }
        false
    }
}

struct TypeInfo {
    ty: Option<String>,
    todo: Option<String>,
}

fn binary(op: BinaryOp, lhs: TransNode, rhs: TransNode) -> TransNode {
    let pos = lhs.pos;
    TransNode::new(
        TransNodeKind::Binary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        },
        pos,
    )
}

fn is_type_start(name: &str) -> bool {
    matches!(
        name,
        "void" | "int" | "long" | "char" | "bool" | "float" | "double" | "const"
    )
}

fn ident_of(tok: Tok) -> Result<String> {
    match tok.kind {
        TokKind::Ident(name) => Ok(name),
        _ => Err(TranspileError::new(tok.pos, "期望标识符")),
    }
}

fn describe(kind: &TokKind) -> String {
    match kind {
        TokKind::Ident(name) => name.clone(),
        TokKind::Int(value, _) => value.to_string(),
        TokKind::Float(text) => format!("浮点数 {}", text),
        TokKind::Str(text) => format!("字符串 {:?}", text),
        TokKind::Char(ch) => format!("字符 '{}'", ch),
        TokKind::Sym(sym) => sym.clone(),
        TokKind::Comment(_) => "注释".to_owned(),
        TokKind::Preproc(text) => format!("#{}", text),
        TokKind::Newline => "换行".to_owned(),
        TokKind::Eof => "文件结束".to_owned(),
    }
}

fn unquote(value: &str) -> String {
    value.trim_matches('"').to_owned()
}

