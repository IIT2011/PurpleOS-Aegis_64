/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */
//! Pure-Rust ECMAScript / SpiderMonkey-compatible JS engine for Purple Gecko (`x86_64-aegis64`).
//! Provides lexing, AST parsing, scoped execution with step-budget sandboxing, and live DOM bindings.

use std::collections::HashMap;

const MAX_EXEC_STEPS: usize = 100_000;
const MAX_CALL_DEPTH: usize = 64;

#[derive(Clone, Debug)]
pub enum JsValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    Array(Vec<JsValue>),
    Object(HashMap<String, JsValue>),
    DomRef(usize),
    Builtin(&'static str),
}

impl JsValue {
    pub fn to_bool(&self) -> bool {
        match self {
            JsValue::Undefined | JsValue::Null => false,
            JsValue::Bool(b) => *b,
            JsValue::Number(n) => *n != 0.0 && !n.is_nan(),
            JsValue::Str(s) => !s.is_empty(),
            _ => true,
        }
    }

    pub fn to_num(&self) -> f64 {
        match self {
            JsValue::Undefined => f64::NAN,
            JsValue::Null | JsValue::Bool(false) => 0.0,
            JsValue::Bool(true) => 1.0,
            JsValue::Number(n) => *n,
            JsValue::Str(s) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
            _ => f64::NAN,
        }
    }

    pub fn to_js_string(&self) -> String {
        match self {
            JsValue::Undefined => String::from("undefined"),
            JsValue::Null => String::from("null"),
            JsValue::Bool(b) => String::from(if *b { "true" } else { "false" }),
            JsValue::Number(n) => {
                if n.is_nan() {
                    String::from("NaN")
                } else if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{}", *n as i64)
                } else {
                    format!("{}", n)
                }
            }
            JsValue::Str(s) => s.clone(),
            JsValue::Array(arr) => {
                let parts: Vec<String> = arr.iter().map(|v| v.to_js_string()).collect();
                parts.join(",")
            }
            JsValue::Object(_) => String::from("[object Object]"),
            JsValue::DomRef(_) => String::from("[object HTMLElement]"),
            JsValue::Builtin(name) => format!("function {}() {{ [native code] }}", name),
        }
    }
}

pub trait DomBridge {
    fn get_title(&self) -> String;
    fn set_title(&mut self, title: &str);
    fn find_by_id(&self, id: &str) -> Option<usize>;
    fn query_selector(&self, sel: &str) -> Option<usize>;
    fn get_text(&self, idx: usize) -> String;
    fn set_text(&mut self, idx: usize, text: &str);
    fn set_fg_color(&mut self, idx: usize, color: u32);
    fn set_bg_color(&mut self, idx: usize, color: u32);
    fn create_paragraph(&mut self, text: &str) -> usize;
    fn log(&mut self, msg: &str);
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Num(f64),
    Str(String),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Semi,
    Comma,
    Dot,
    Colon,
    Assign,
    PlusAssign,
    MinusAssign,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    EqEqEq,
    NotEq,
    NotEqEq,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Bang,
    PlusPlus,
    MinusMinus,
    Eof,
}

fn tokenize(src: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if i + 1 < b.len() && c == b'/' && b[i + 1] == b'/' {
            i += 2;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < b.len() && c == b'/' && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            continue;
        }
        if c == b'"' || c == b'\'' || c == b'`' {
            let q = c;
            i += 1;
            let mut s = String::new();
            while i < b.len() && b[i] != q {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 1;
                    match b[i] {
                        b'n' => s.push('\n'),
                        b't' => s.push('\t'),
                        b'r' => s.push('\r'),
                        other => s.push(other as char),
                    }
                } else {
                    let ch = src[i..].chars().next().unwrap_or(' ');
                    s.push(ch);
                    i += ch.len_utf8();
                    continue;
                }
                i += 1;
            }
            if i < b.len() {
                i += 1;
            }
            out.push(Tok::Str(s));
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                i += 1;
            }
            let num = src[start..i].parse::<f64>().unwrap_or(0.0);
            out.push(Tok::Num(num));
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') {
                i += 1;
            }
            out.push(Tok::Ident(src[start..i].to_string()));
            continue;
        }
        let two = if i + 1 < b.len() { &b[i..i + 2] } else { b"" };
        let three = if i + 2 < b.len() { &b[i..i + 3] } else { b"" };
        if three == b"===" {
            out.push(Tok::EqEqEq);
            i += 3;
        } else if three == b"!==" {
            out.push(Tok::NotEqEq);
            i += 3;
        } else if two == b"==" {
            out.push(Tok::EqEq);
            i += 2;
        } else if two == b"!=" {
            out.push(Tok::NotEq);
            i += 2;
        } else if two == b"<=" {
            out.push(Tok::Le);
            i += 2;
        } else if two == b">=" {
            out.push(Tok::Ge);
            i += 2;
        } else if two == b"&&" {
            out.push(Tok::AndAnd);
            i += 2;
        } else if two == b"||" {
            out.push(Tok::OrOr);
            i += 2;
        } else if two == b"+=" {
            out.push(Tok::PlusAssign);
            i += 2;
        } else if two == b"-=" {
            out.push(Tok::MinusAssign);
            i += 2;
        } else if two == b"++" {
            out.push(Tok::PlusPlus);
            i += 2;
        } else if two == b"--" {
            out.push(Tok::MinusMinus);
            i += 2;
        } else {
            let tok = match c {
                b'(' => Tok::LParen,
                b')' => Tok::RParen,
                b'{' => Tok::LBrace,
                b'}' => Tok::RBrace,
                b'[' => Tok::LBracket,
                b']' => Tok::RBracket,
                b';' => Tok::Semi,
                b',' => Tok::Comma,
                b'.' => Tok::Dot,
                b':' => Tok::Colon,
                b'=' => Tok::Assign,
                b'+' => Tok::Plus,
                b'-' => Tok::Minus,
                b'*' => Tok::Star,
                b'/' => Tok::Slash,
                b'%' => Tok::Percent,
                b'<' => Tok::Lt,
                b'>' => Tok::Gt,
                b'!' => Tok::Bang,
                _ => {
                    i += 1;
                    continue;
                }
            };
            out.push(tok);
            i += 1;
        }
    }
    out.push(Tok::Eof);
    out
}

#[derive(Clone, Debug)]
enum Expr {
    Lit(JsValue),
    Ident(String),
    Array(Vec<Expr>),
    Object(Vec<(String, Expr)>),
    Member(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Assign(Box<Expr>, Box<Expr>),
    Unary(Tok, Box<Expr>),
    Binary(Tok, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug)]
enum Stmt {
    Block(Vec<Stmt>),
    Var(String, Expr),
    Expr(Expr),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    While(Expr, Box<Stmt>),
    For(Option<Box<Stmt>>, Option<Expr>, Option<Expr>, Box<Stmt>),
    Func(String, Vec<String>, Vec<Stmt>),
    Return(Option<Expr>),
    Break,
    Continue,
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn new(toks: Vec<Tok>) -> Self {
        Self { toks, pos: 0 }
    }

    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn next(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, expected: &Tok) -> bool {
        if self.peek() == expected {
            self.next();
            true
        } else {
            false
        }
    }

    fn parse_program(&mut self) -> Vec<Stmt> {
        let mut stmts = Vec::new();
        while *self.peek() != Tok::Eof {
            if self.eat(&Tok::Semi) {
                continue;
            }
            if let Some(s) = self.parse_stmt() {
                stmts.push(s);
            } else {
                self.next();
            }
        }
        stmts
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        match self.peek().clone() {
            Tok::LBrace => {
                self.next();
                let mut body = Vec::new();
                while *self.peek() != Tok::RBrace && *self.peek() != Tok::Eof {
                    if self.eat(&Tok::Semi) {
                        continue;
                    }
                    if let Some(s) = self.parse_stmt() {
                        body.push(s);
                    } else {
                        self.next();
                    }
                }
                self.eat(&Tok::RBrace);
                Some(Stmt::Block(body))
            }
            Tok::Ident(ref k) if k == "let" || k == "const" || k == "var" => {
                self.next();
                let name = match self.next() {
                    Tok::Ident(n) => n,
                    _ => return None,
                };
                let init = if self.eat(&Tok::Assign) {
                    self.parse_expr()
                } else {
                    Expr::Lit(JsValue::Undefined)
                };
                self.eat(&Tok::Semi);
                Some(Stmt::Var(name, init))
            }
            Tok::Ident(ref k) if k == "function" => {
                self.next();
                let name = match self.next() {
                    Tok::Ident(n) => n,
                    _ => return None,
                };
                self.eat(&Tok::LParen);
                let mut params = Vec::new();
                while *self.peek() != Tok::RParen && *self.peek() != Tok::Eof {
                    if let Tok::Ident(p) = self.next() {
                        params.push(p);
                    }
                    self.eat(&Tok::Comma);
                }
                self.eat(&Tok::RParen);
                let body = match self.parse_stmt()? {
                    Stmt::Block(b) => b,
                    s => vec![s],
                };
                Some(Stmt::Func(name, params, body))
            }
            Tok::Ident(ref k) if k == "if" => {
                self.next();
                self.eat(&Tok::LParen);
                let cond = self.parse_expr();
                self.eat(&Tok::RParen);
                let then_b = Box::new(self.parse_stmt()?);
                let else_b = if matches!(self.peek(), Tok::Ident(e) if e == "else") {
                    self.next();
                    self.parse_stmt().map(Box::new)
                } else {
                    None
                };
                Some(Stmt::If(cond, then_b, else_b))
            }
            Tok::Ident(ref k) if k == "while" => {
                self.next();
                self.eat(&Tok::LParen);
                let cond = self.parse_expr();
                self.eat(&Tok::RParen);
                let body = Box::new(self.parse_stmt()?);
                Some(Stmt::While(cond, body))
            }
            Tok::Ident(ref k) if k == "for" => {
                self.next();
                self.eat(&Tok::LParen);
                let init = if self.eat(&Tok::Semi) {
                    None
                } else {
                    let s = self.parse_stmt();
                    s.map(Box::new)
                };
                let cond = if self.eat(&Tok::Semi) {
                    None
                } else {
                    let e = self.parse_expr();
                    self.eat(&Tok::Semi);
                    Some(e)
                };
                let step = if *self.peek() == Tok::RParen {
                    None
                } else {
                    Some(self.parse_expr())
                };
                self.eat(&Tok::RParen);
                let body = Box::new(self.parse_stmt()?);
                Some(Stmt::For(init, cond, step, body))
            }
            Tok::Ident(ref k) if k == "return" => {
                self.next();
                let val = if *self.peek() == Tok::Semi || *self.peek() == Tok::RBrace {
                    None
                } else {
                    Some(self.parse_expr())
                };
                self.eat(&Tok::Semi);
                Some(Stmt::Return(val))
            }
            Tok::Ident(ref k) if k == "break" => {
                self.next();
                self.eat(&Tok::Semi);
                Some(Stmt::Break)
            }
            Tok::Ident(ref k) if k == "continue" => {
                self.next();
                self.eat(&Tok::Semi);
                Some(Stmt::Continue)
            }
            _ => {
                let expr = self.parse_expr();
                self.eat(&Tok::Semi);
                Some(Stmt::Expr(expr))
            }
        }
    }

    fn parse_expr(&mut self) -> Expr {
        self.parse_assign()
    }

    fn parse_assign(&mut self) -> Expr {
        let lhs = self.parse_or();
        match self.peek().clone() {
            Tok::Assign => {
                self.next();
                let rhs = self.parse_assign();
                Expr::Assign(Box::new(lhs), Box::new(rhs))
            }
            Tok::PlusAssign => {
                self.next();
                let rhs = self.parse_assign();
                let combined = Expr::Binary(Tok::Plus, Box::new(lhs.clone()), Box::new(rhs));
                Expr::Assign(Box::new(lhs), Box::new(combined))
            }
            Tok::MinusAssign => {
                self.next();
                let rhs = self.parse_assign();
                let combined = Expr::Binary(Tok::Minus, Box::new(lhs.clone()), Box::new(rhs));
                Expr::Assign(Box::new(lhs), Box::new(combined))
            }
            _ => lhs,
        }
    }

    fn parse_or(&mut self) -> Expr {
        let mut e = self.parse_and();
        while self.eat(&Tok::OrOr) {
            let r = self.parse_and();
            e = Expr::Binary(Tok::OrOr, Box::new(e), Box::new(r));
        }
        e
    }

    fn parse_and(&mut self) -> Expr {
        let mut e = self.parse_eq();
        while self.eat(&Tok::AndAnd) {
            let r = self.parse_eq();
            e = Expr::Binary(Tok::AndAnd, Box::new(e), Box::new(r));
        }
        e
    }

    fn parse_eq(&mut self) -> Expr {
        let mut e = self.parse_rel();
        loop {
            match self.peek().clone() {
                t @ (Tok::EqEq | Tok::EqEqEq | Tok::NotEq | Tok::NotEqEq) => {
                    self.next();
                    let r = self.parse_rel();
                    e = Expr::Binary(t, Box::new(e), Box::new(r));
                }
                _ => break,
            }
        }
        e
    }

    fn parse_rel(&mut self) -> Expr {
        let mut e = self.parse_add();
        loop {
            match self.peek().clone() {
                t @ (Tok::Lt | Tok::Le | Tok::Gt | Tok::Ge) => {
                    self.next();
                    let r = self.parse_add();
                    e = Expr::Binary(t, Box::new(e), Box::new(r));
                }
                _ => break,
            }
        }
        e
    }

    fn parse_add(&mut self) -> Expr {
        let mut e = self.parse_mul();
        loop {
            match self.peek().clone() {
                t @ (Tok::Plus | Tok::Minus) => {
                    self.next();
                    let r = self.parse_mul();
                    e = Expr::Binary(t, Box::new(e), Box::new(r));
                }
                _ => break,
            }
        }
        e
    }

    fn parse_mul(&mut self) -> Expr {
        let mut e = self.parse_unary();
        loop {
            match self.peek().clone() {
                t @ (Tok::Star | Tok::Slash | Tok::Percent) => {
                    self.next();
                    let r = self.parse_unary();
                    e = Expr::Binary(t, Box::new(e), Box::new(r));
                }
                _ => break,
            }
        }
        e
    }

    fn parse_unary(&mut self) -> Expr {
        match self.peek().clone() {
            t @ (Tok::Bang | Tok::Minus | Tok::Plus) => {
                self.next();
                Expr::Unary(t, Box::new(self.parse_unary()))
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Expr {
        let mut e = self.parse_primary();
        loop {
            if self.eat(&Tok::Dot) {
                if let Tok::Ident(m) = self.next() {
                    e = Expr::Member(Box::new(e), m);
                }
            } else if self.eat(&Tok::LBracket) {
                let idx = self.parse_expr();
                self.eat(&Tok::RBracket);
                e = Expr::Index(Box::new(e), Box::new(idx));
            } else if self.eat(&Tok::LParen) {
                let mut args = Vec::new();
                while *self.peek() != Tok::RParen && *self.peek() != Tok::Eof {
                    args.push(self.parse_expr());
                    self.eat(&Tok::Comma);
                }
                self.eat(&Tok::RParen);
                e = Expr::Call(Box::new(e), args);
            } else if self.eat(&Tok::PlusPlus) {
                let inc = Expr::Binary(Tok::Plus, Box::new(e.clone()), Box::new(Expr::Lit(JsValue::Number(1.0))));
                e = Expr::Assign(Box::new(e), Box::new(inc));
            } else if self.eat(&Tok::MinusMinus) {
                let dec = Expr::Binary(Tok::Minus, Box::new(e.clone()), Box::new(Expr::Lit(JsValue::Number(1.0))));
                e = Expr::Assign(Box::new(e), Box::new(dec));
            } else {
                break;
            }
        }
        e
    }

    fn parse_primary(&mut self) -> Expr {
        match self.next() {
            Tok::Num(n) => Expr::Lit(JsValue::Number(n)),
            Tok::Str(s) => Expr::Lit(JsValue::Str(s)),
            Tok::Ident(id) => match id.as_str() {
                "true" => Expr::Lit(JsValue::Bool(true)),
                "false" => Expr::Lit(JsValue::Bool(false)),
                "null" => Expr::Lit(JsValue::Null),
                "undefined" => Expr::Lit(JsValue::Undefined),
                _ => Expr::Ident(id),
            },
            Tok::LParen => {
                let e = self.parse_expr();
                self.eat(&Tok::RParen);
                e
            }
            Tok::LBracket => {
                let mut items = Vec::new();
                while *self.peek() != Tok::RBracket && *self.peek() != Tok::Eof {
                    items.push(self.parse_expr());
                    self.eat(&Tok::Comma);
                }
                self.eat(&Tok::RBracket);
                Expr::Array(items)
            }
            Tok::LBrace => {
                let mut fields = Vec::new();
                while *self.peek() != Tok::RBrace && *self.peek() != Tok::Eof {
                    let key = match self.next() {
                        Tok::Ident(k) | Tok::Str(k) => k,
                        _ => break,
                    };
                    self.eat(&Tok::Colon);
                    let val = self.parse_expr();
                    fields.push((key, val));
                    self.eat(&Tok::Comma);
                }
                self.eat(&Tok::RBrace);
                Expr::Object(fields)
            }
            _ => Expr::Lit(JsValue::Undefined),
        }
    }
}

enum Control {
    None,
    Return(JsValue),
    Break,
    Continue,
}

#[derive(Clone)]
struct JsFunc {
    params: Vec<String>,
    body: Vec<Stmt>,
}

pub struct JsRuntime {
    scopes: Vec<HashMap<String, JsValue>>,
    funcs: HashMap<String, JsFunc>,
    steps: usize,
}

impl JsRuntime {
    pub fn new() -> Self {
        let mut global = HashMap::new();
        global.insert(String::from("document"), JsValue::Builtin("document"));
        global.insert(String::from("console"), JsValue::Builtin("console"));
        global.insert(String::from("Math"), JsValue::Builtin("Math"));
        global.insert(String::from("parseInt"), JsValue::Builtin("parseInt"));
        global.insert(String::from("parseFloat"), JsValue::Builtin("parseFloat"));
        Self {
            scopes: vec![global],
            funcs: HashMap::new(),
            steps: 0,
        }
    }

    pub fn eval_script(&mut self, src: &str, dom: &mut dyn DomBridge) {
        self.steps = 0;
        let toks = tokenize(src);
        let stmts = Parser::new(toks).parse_program();
        let _ = self.exec_block(&stmts, dom, 0);
    }

    fn get_var(&self, name: &str) -> JsValue {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return v.clone();
            }
        }
        JsValue::Undefined
    }

    fn set_var(&mut self, name: &str, val: JsValue) {
        for scope in self.scopes.iter_mut().rev() {
            if scope.contains_key(name) {
                scope.insert(name.to_string(), val);
                return;
            }
        }
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_string(), val);
        }
    }

    fn exec_block(&mut self, stmts: &[Stmt], dom: &mut dyn DomBridge, depth: usize) -> Control {
        if depth >= MAX_CALL_DEPTH {
            return Control::None;
        }
        for stmt in stmts {
            if self.steps >= MAX_EXEC_STEPS {
                return Control::Return(JsValue::Undefined);
            }
            self.steps += 1;
            match self.exec_stmt(stmt, dom, depth) {
                Control::None => {}
                ctrl => return ctrl,
            }
        }
        Control::None
    }

    fn exec_stmt(&mut self, stmt: &Stmt, dom: &mut dyn DomBridge, depth: usize) -> Control {
        if self.steps >= MAX_EXEC_STEPS || depth >= MAX_CALL_DEPTH {
            return Control::None;
        }
        self.steps += 1;
        match stmt {
            Stmt::Block(b) => {
                self.scopes.push(HashMap::new());
                let c = self.exec_block(b, dom, depth + 1);
                self.scopes.pop();
                c
            }
            Stmt::Var(name, init) => {
                let v = self.eval_expr(init, dom, depth);
                if let Some(top) = self.scopes.last_mut() {
                    top.insert(name.clone(), v);
                }
                Control::None
            }
            Stmt::Expr(e) => {
                let _ = self.eval_expr(e, dom, depth);
                Control::None
            }
            Stmt::If(cond, then_b, else_b) => {
                if self.eval_expr(cond, dom, depth).to_bool() {
                    self.exec_stmt(then_b, dom, depth + 1)
                } else if let Some(eb) = else_b {
                    self.exec_stmt(eb, dom, depth + 1)
                } else {
                    Control::None
                }
            }
            Stmt::While(cond, body) => {
                while self.steps < MAX_EXEC_STEPS && self.eval_expr(cond, dom, depth).to_bool() {
                    match self.exec_stmt(body, dom, depth + 1) {
                        Control::Break => break,
                        Control::Return(v) => return Control::Return(v),
                        _ => {}
                    }
                }
                Control::None
            }
            Stmt::For(init, cond, step, body) => {
                self.scopes.push(HashMap::new());
                if let Some(i_stmt) = init {
                    let _ = self.exec_stmt(i_stmt, dom, depth + 1);
                }
                while self.steps < MAX_EXEC_STEPS {
                    if let Some(c_expr) = cond {
                        if !self.eval_expr(c_expr, dom, depth + 1).to_bool() {
                            break;
                        }
                    }
                    match self.exec_stmt(body, dom, depth + 1) {
                        Control::Break => break,
                        Control::Return(v) => {
                            self.scopes.pop();
                            return Control::Return(v);
                        }
                        _ => {}
                    }
                    if let Some(s_expr) = step {
                        let _ = self.eval_expr(s_expr, dom, depth + 1);
                    }
                }
                self.scopes.pop();
                Control::None
            }
            Stmt::Func(name, params, body) => {
                self.funcs.insert(
                    name.clone(),
                    JsFunc {
                        params: params.clone(),
                        body: body.clone(),
                    },
                );
                Control::None
            }
            Stmt::Return(val) => {
                let v = val
                    .as_ref()
                    .map(|e| self.eval_expr(e, dom, depth))
                    .unwrap_or(JsValue::Undefined);
                Control::Return(v)
            }
            Stmt::Break => Control::Break,
            Stmt::Continue => Control::Continue,
        }
    }

    fn eval_expr(&mut self, expr: &Expr, dom: &mut dyn DomBridge, depth: usize) -> JsValue {
        if self.steps >= MAX_EXEC_STEPS || depth >= MAX_CALL_DEPTH {
            return JsValue::Undefined;
        }
        self.steps += 1;
        match expr {
            Expr::Lit(v) => v.clone(),
            Expr::Ident(n) => self.get_var(n),
            Expr::Array(items) => {
                JsValue::Array(items.iter().map(|e| self.eval_expr(e, dom, depth)).collect())
            }
            Expr::Object(fields) => {
                let mut map = HashMap::new();
                for (k, v) in fields {
                    map.insert(k.clone(), self.eval_expr(v, dom, depth));
                }
                JsValue::Object(map)
            }
            Expr::Member(obj, prop) => {
                let base = self.eval_expr(obj, dom, depth);
                match base {
                    JsValue::Builtin("document") => match prop.as_str() {
                        "title" => JsValue::Str(dom.get_title()),
                        "getElementById" => JsValue::Builtin("document.getElementById"),
                        "querySelector" => JsValue::Builtin("document.querySelector"),
                        "createElement" => JsValue::Builtin("document.createElement"),
                        _ => JsValue::Undefined,
                    },
                    JsValue::Builtin("console") => match prop.as_str() {
                        "log" => JsValue::Builtin("console.log"),
                        _ => JsValue::Undefined,
                    },
                    JsValue::Builtin("Math") => match prop.as_str() {
                        "floor" => JsValue::Builtin("Math.floor"),
                        "ceil" => JsValue::Builtin("Math.ceil"),
                        "round" => JsValue::Builtin("Math.round"),
                        "abs" => JsValue::Builtin("Math.abs"),
                        "min" => JsValue::Builtin("Math.min"),
                        "max" => JsValue::Builtin("Math.max"),
                        "sqrt" => JsValue::Builtin("Math.sqrt"),
                        _ => JsValue::Undefined,
                    },
                    JsValue::DomRef(idx) => match prop.as_str() {
                        "textContent" | "innerText" | "innerHTML" => JsValue::Str(dom.get_text(idx)),
                        "style" => JsValue::Builtin(leak_dom_style_tag(idx)),
                        _ => JsValue::Undefined,
                    },
                    JsValue::Str(s) => match prop.as_str() {
                        "length" => JsValue::Number(s.len() as f64),
                        _ => JsValue::Undefined,
                    },
                    JsValue::Array(arr) => match prop.as_str() {
                        "length" => JsValue::Number(arr.len() as f64),
                        _ => JsValue::Undefined,
                    },
                    JsValue::Object(map) => map.get(prop).cloned().unwrap_or(JsValue::Undefined),
                    _ => JsValue::Undefined,
                }
            }
            Expr::Index(obj, idx_expr) => {
                let base = self.eval_expr(obj, dom, depth);
                let idx = self.eval_expr(idx_expr, dom, depth);
                match base {
                    JsValue::Array(arr) => {
                        let i = idx.to_num() as usize;
                        arr.get(i).cloned().unwrap_or(JsValue::Undefined)
                    }
                    JsValue::Object(map) => {
                        map.get(&idx.to_js_string()).cloned().unwrap_or(JsValue::Undefined)
                    }
                    _ => JsValue::Undefined,
                }
            }
            Expr::Assign(lhs, rhs_expr) => {
                let rhs = self.eval_expr(rhs_expr, dom, depth);
                match lhs.as_ref() {
                    Expr::Ident(n) => self.set_var(n, rhs.clone()),
                    Expr::Member(obj, prop) => {
                        if let Expr::Ident(base_name) = obj.as_ref() {
                            if base_name == "document" && prop == "title" {
                                dom.set_title(&rhs.to_js_string());
                                return rhs;
                            }
                        }
                        if let Expr::Member(inner_obj, inner_prop) = obj.as_ref() {
                            if inner_prop == "style" {
                                if let JsValue::DomRef(idx) = self.eval_expr(inner_obj, dom, depth) {
                                    if let Some(col) = parse_js_color(&rhs.to_js_string()) {
                                        if prop == "color" {
                                            dom.set_fg_color(idx, col);
                                        } else if prop == "backgroundColor" || prop == "background" {
                                            dom.set_bg_color(idx, col);
                                        }
                                    }
                                    return rhs;
                                }
                            }
                        }
                        if let JsValue::DomRef(idx) = self.eval_expr(obj, dom, depth) {
                            if prop == "textContent" || prop == "innerText" || prop == "innerHTML" {
                                dom.set_text(idx, &rhs.to_js_string());
                            }
                        } else if let Expr::Ident(obj_name) = obj.as_ref() {
                            if let JsValue::Object(mut map) = self.get_var(obj_name) {
                                map.insert(prop.clone(), rhs.clone());
                                self.set_var(obj_name, JsValue::Object(map));
                            }
                        }
                    }
                    _ => {}
                }
                rhs
            }
            Expr::Unary(op, inner) => {
                let v = self.eval_expr(inner, dom, depth);
                match op {
                    Tok::Bang => JsValue::Bool(!v.to_bool()),
                    Tok::Minus => JsValue::Number(-v.to_num()),
                    Tok::Plus => JsValue::Number(v.to_num()),
                    _ => JsValue::Undefined,
                }
            }
            Expr::Binary(op, l_expr, r_expr) => {
                if *op == Tok::AndAnd {
                    let l = self.eval_expr(l_expr, dom, depth);
                    return if !l.to_bool() { l } else { self.eval_expr(r_expr, dom, depth) };
                }
                if *op == Tok::OrOr {
                    let l = self.eval_expr(l_expr, dom, depth);
                    return if l.to_bool() { l } else { self.eval_expr(r_expr, dom, depth) };
                }
                let l = self.eval_expr(l_expr, dom, depth);
                let r = self.eval_expr(r_expr, dom, depth);
                match op {
                    Tok::Plus => match (&l, &r) {
                        (JsValue::Str(_), _) | (_, JsValue::Str(_)) => {
                            JsValue::Str(format!("{}{}", l.to_js_string(), r.to_js_string()))
                        }
                        _ => JsValue::Number(l.to_num() + r.to_num()),
                    },
                    Tok::Minus => JsValue::Number(l.to_num() - r.to_num()),
                    Tok::Star => JsValue::Number(l.to_num() * r.to_num()),
                    Tok::Slash => JsValue::Number(l.to_num() / r.to_num()),
                    Tok::Percent => JsValue::Number(l.to_num() % r.to_num()),
                    Tok::Lt => JsValue::Bool(l.to_num() < r.to_num()),
                    Tok::Le => JsValue::Bool(l.to_num() <= r.to_num()),
                    Tok::Gt => JsValue::Bool(l.to_num() > r.to_num()),
                    Tok::Ge => JsValue::Bool(l.to_num() >= r.to_num()),
                    Tok::EqEq | Tok::EqEqEq => JsValue::Bool(js_eq(&l, &r)),
                    Tok::NotEq | Tok::NotEqEq => JsValue::Bool(!js_eq(&l, &r)),
                    _ => JsValue::Undefined,
                }
            }
            Expr::Call(callee_expr, arg_exprs) => {
                let args: Vec<JsValue> = arg_exprs
                    .iter()
                    .map(|a| self.eval_expr(a, dom, depth))
                    .collect();
                if let Expr::Ident(fn_name) = callee_expr.as_ref() {
                    if let Some(f) = self.funcs.get(fn_name).cloned() {
                        let mut frame = HashMap::new();
                        for (i, p) in f.params.iter().enumerate() {
                            frame.insert(p.clone(), args.get(i).cloned().unwrap_or(JsValue::Undefined));
                        }
                        self.scopes.push(frame);
                        let res = match self.exec_block(&f.body, dom, depth + 1) {
                            Control::Return(v) => v,
                            _ => JsValue::Undefined,
                        };
                        self.scopes.pop();
                        return res;
                    }
                }
                let callee = self.eval_expr(callee_expr, dom, depth);
                match callee {
                    JsValue::Builtin("document.getElementById") => {
                        let id = args.first().map(JsValue::to_js_string).unwrap_or_default();
                        dom.find_by_id(&id).map(JsValue::DomRef).unwrap_or(JsValue::Null)
                    }
                    JsValue::Builtin("document.querySelector") => {
                        let sel = args.first().map(JsValue::to_js_string).unwrap_or_default();
                        dom.query_selector(&sel).map(JsValue::DomRef).unwrap_or(JsValue::Null)
                    }
                    JsValue::Builtin("document.createElement") => {
                        let idx = dom.create_paragraph("");
                        JsValue::DomRef(idx)
                    }
                    JsValue::Builtin("console.log") => {
                        let msg: Vec<String> = args.iter().map(JsValue::to_js_string).collect();
                        dom.log(&msg.join(" "));
                        JsValue::Undefined
                    }
                    JsValue::Builtin("Math.floor") => JsValue::Number(args.first().map_or(f64::NAN, JsValue::to_num).floor()),
                    JsValue::Builtin("Math.ceil") => JsValue::Number(args.first().map_or(f64::NAN, JsValue::to_num).ceil()),
                    JsValue::Builtin("Math.round") => JsValue::Number(args.first().map_or(f64::NAN, JsValue::to_num).round()),
                    JsValue::Builtin("Math.abs") => JsValue::Number(args.first().map_or(f64::NAN, JsValue::to_num).abs()),
                    JsValue::Builtin("Math.sqrt") => JsValue::Number(args.first().map_or(f64::NAN, JsValue::to_num).sqrt()),
                    JsValue::Builtin("Math.min") => JsValue::Number(
                        args.iter().map(JsValue::to_num).fold(f64::INFINITY, f64::min),
                    ),
                    JsValue::Builtin("Math.max") => JsValue::Number(
                        args.iter().map(JsValue::to_num).fold(f64::NEG_INFINITY, f64::max),
                    ),
                    JsValue::Builtin("parseInt") => {
                        let s = args.first().map(JsValue::to_js_string).unwrap_or_default();
                        JsValue::Number(s.trim().parse::<i64>().map_or(f64::NAN, |n| n as f64))
                    }
                    JsValue::Builtin("parseFloat") => {
                        let s = args.first().map(JsValue::to_js_string).unwrap_or_default();
                        JsValue::Number(s.trim().parse::<f64>().unwrap_or(f64::NAN))
                    }
                    _ => JsValue::Undefined,
                }
            }
        }
    }
}

fn leak_dom_style_tag(_idx: usize) -> &'static str {
    "dom.style"
}

fn js_eq(a: &JsValue, b: &JsValue) -> bool {
    match (a, b) {
        (JsValue::Undefined, JsValue::Undefined) | (JsValue::Null, JsValue::Null) => true,
        (JsValue::Bool(x), JsValue::Bool(y)) => x == y,
        (JsValue::Number(x), JsValue::Number(y)) => x == y,
        (JsValue::Str(x), JsValue::Str(y)) => x == y,
        (JsValue::DomRef(x), JsValue::DomRef(y)) => x == y,
        _ => false,
    }
}

fn parse_js_color(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix('#') {
        if hex.len() == 6 {
            return u32::from_str_radix(hex, 16).ok().map(|v| 0xFF00_0000 | v);
        }
        if hex.len() == 3 {
            let r = u32::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u32::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u32::from_str_radix(&hex[2..3], 16).ok()? * 17;
            return Some(0xFF00_0000 | (r << 16) | (g << 8) | b);
        }
    }
    match t.to_ascii_lowercase().as_str() {
        "white" => Some(0xFFFF_FFFF),
        "black" => Some(0xFF00_0000),
        "red" => Some(0xFFDC_2626),
        "blue" => Some(0xFF25_63EB),
        "green" => Some(0xFF16_A34A),
        "purple" => Some(0xFF7C_3AED),
        _ => None,
    }
}
