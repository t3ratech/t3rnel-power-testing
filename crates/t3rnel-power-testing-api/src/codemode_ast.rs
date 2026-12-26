//! Lexer, AST, and bounded parser for the CodeMode JavaScript-subset evaluator.

use serde_json::{json, Value};

#[derive(Debug, Clone)]
enum Tok {
    Ident(String),
    Str(String),
    Num(f64),
    Tpl(Vec<(bool, String)>),
    Bool(bool),
    Null,
    Sym(&'static str),
}

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        if c == '\'' || c == '"' {
            let (s, next) = read_str(&chars, i + 1, c)?;
            i = next;
            out.push(Tok::Str(s));
            continue;
        }
        if c == '`' {
            let (parts, next) = read_tpl(&chars, i + 1)?;
            i = next;
            out.push(Tok::Tpl(parts));
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            let n: f64 = raw.parse().map_err(|_| format!("invalid number '{raw}'"))?;
            out.push(Tok::Num(n));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            let w: String = chars[start..i].iter().collect();
            match w.as_str() {
                "true" => out.push(Tok::Bool(true)),
                "false" => out.push(Tok::Bool(false)),
                "null" | "undefined" => out.push(Tok::Null),
                _ => out.push(Tok::Ident(w)),
            }
            continue;
        }
        let rem: String = chars[i..(i + 3).min(chars.len())].iter().collect();
        let sym3 = ["===", "!==", "..."];
        if let Some(m) = sym3.iter().find(|s| rem.starts_with(*s)) {
            out.push(Tok::Sym(m));
            i += m.len();
            continue;
        }
        let rem2: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let sym2 = ["=>", "?.", "==", "!=", "<=", ">=", "&&", "||", "??"];
        if let Some(m) = sym2.iter().find(|s| rem2.starts_with(*s)) {
            out.push(Tok::Sym(m));
            i += m.len();
            continue;
        }
        let sym1: &'static str = match c {
            '(' => "(", ')' => ")", '{' => "{", '}' => "}", '[' => "[", ']' => "]",
            ',' => ",", ';' => ";", ':' => ":", '.' => ".", '=' => "=", '<' => "<",
            '>' => ">", '+' => "+", '-' => "-", '*' => "*", '/' => "/", '%' => "%",
            '!' => "!", '?' => "?",
            _ => return Err(format!("unexpected character '{c}'")),
        };
        out.push(Tok::Sym(sym1));
        i += 1;
    }
    Ok(out)
}

fn read_str(chars: &[char], mut i: usize, quote: char) -> Result<(String, usize), String> {
    let mut s = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c == quote {
            return Ok((s, i + 1));
        }
        if c == '\\' && i + 1 < chars.len() {
            i += 1;
            match chars[i] {
                'n' => s.push('\n'),
                't' => s.push('\t'),
                'r' => s.push('\r'),
                other => s.push(other),
            }
        } else {
            s.push(c);
        }
        i += 1;
    }
    Err("unterminated string literal".into())
}

fn read_tpl(chars: &[char], mut i: usize) -> Result<(Vec<(bool, String)>, usize), String> {
    let mut parts = Vec::new();
    let mut lit = String::new();
    while i < chars.len() {
        if chars[i] == '`' {
            if !lit.is_empty() || parts.is_empty() {
                parts.push((false, lit));
            }
            return Ok((parts, i + 1));
        }
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
            if !lit.is_empty() {
                parts.push((false, std::mem::take(&mut lit)));
            }
            i += 2;
            let start = i;
            let mut depth = 1usize;
            while i < chars.len() && depth > 0 {
                if chars[i] == '{' {
                    depth += 1;
                } else if chars[i] == '}' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                i += 1;
            }
            if depth != 0 {
                return Err("unterminated template interpolation".into());
            }
            parts.push((true, chars[start..i].iter().collect()));
            i += 1;
            continue;
        }
        lit.push(chars[i]);
        i += 1;
    }
    Err("unterminated template literal".into())
}

#[derive(Debug, Clone)]
pub(crate) enum Stmt {
    Decl(String, Expr),
    Assign(String, Expr),
    Return(Option<Expr>),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    ForOf(String, Expr, Vec<Stmt>),
    Break,
    Continue,
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub(crate) enum ObjItem {
    Kv(String, Expr),
    Spread(Expr),
}

#[derive(Debug, Clone)]
pub(crate) enum Expr {
    Lit(Value),
    Tpl(Vec<(bool, Expr)>),
    Var(String),
    Arr(Vec<Expr>),
    Obj(Vec<ObjItem>),
    Arrow(Vec<String>, Vec<Stmt>),
    Await(Box<Expr>),
    Unary(&'static str, Box<Expr>),
    Bin(&'static str, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Member(Box<Expr>, String, bool),
    Index(Box<Expr>, Box<Expr>, bool),
    Call(Box<Expr>, Option<String>, Vec<Expr>, bool),
}

pub(crate) fn parse_program_src(src: &str, max_depth: usize) -> Result<Vec<Stmt>, String> {
    let toks = tokenize(src)?;
    let mut parser = Parser { toks, pos: 0, depth: 0, max_depth };
    parser.parse_program()
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
    max_depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn at_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Sym(x)) if *x == s)
    }
    fn at_ident(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(x)) if x == s)
    }
    fn eat_sym(&mut self, s: &str) -> bool {
        if self.at_sym(s) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect_sym(&mut self, s: &str) -> Result<(), String> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            Err(format!("expected '{s}'"))
        }
    }
    fn next_ident(&mut self) -> Result<String, String> {
        match self.toks.get(self.pos).cloned() {
            Some(Tok::Ident(s)) => {
                self.pos += 1;
                Ok(s)
            }
            _ => Err("expected identifier".into()),
        }
    }

    fn parse_program(&mut self) -> Result<Vec<Stmt>, String> {
        let mut out = Vec::new();
        while self.peek().is_some() {
            while self.eat_sym(";") {}
            if self.peek().is_none() {
                break;
            }
            out.push(self.parse_stmt()?);
        }
        Ok(out)
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect_sym("{")?;
        let mut out = Vec::new();
        while !self.eat_sym("}") {
            while self.eat_sym(";") {}
            if self.eat_sym("}") {
                break;
            }
            if self.peek().is_none() {
                return Err("unclosed '{'".into());
            }
            out.push(self.parse_stmt()?);
        }
        Ok(out)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        self.depth += 1;
        if self.depth > self.max_depth {
            return Err("max AST nesting depth exceeded".into());
        }
        let res = self.parse_stmt_inner();
        self.depth -= 1;
        res
    }

    fn parse_stmt_inner(&mut self) -> Result<Stmt, String> {
        if self.at_ident("const") || self.at_ident("let") || self.at_ident("var") {
            self.pos += 1;
            let name = self.next_ident()?;
            let e = if self.eat_sym("=") {
                self.parse_expr()?
            } else {
                Expr::Lit(Value::Null)
            };
            self.eat_sym(";");
            return Ok(Stmt::Decl(name, e));
        }
        if self.at_ident("return") {
            self.pos += 1;
            if self.eat_sym(";") || self.at_sym("}") || self.peek().is_none() {
                return Ok(Stmt::Return(None));
            }
            let e = self.parse_expr()?;
            self.eat_sym(";");
            return Ok(Stmt::Return(Some(e)));
        }
        if self.at_ident("break") {
            self.pos += 1;
            self.eat_sym(";");
            return Ok(Stmt::Break);
        }
        if self.at_ident("continue") {
            self.pos += 1;
            self.eat_sym(";");
            return Ok(Stmt::Continue);
        }
        if self.at_ident("if") {
            self.pos += 1;
            self.expect_sym("(")?;
            let cond = self.parse_expr()?;
            self.expect_sym(")")?;
            let then_b = if self.at_sym("{") {
                self.parse_block()?
            } else {
                vec![self.parse_stmt()?]
            };
            let else_b = if self.at_ident("else") {
                self.pos += 1;
                if self.at_sym("{") {
                    self.parse_block()?
                } else {
                    vec![self.parse_stmt()?]
                }
            } else {
                vec![]
            };
            return Ok(Stmt::If(cond, then_b, else_b));
        }
        if self.at_ident("for") {
            self.pos += 1;
            self.expect_sym("(")?;
            if self.at_ident("const") || self.at_ident("let") || self.at_ident("var") {
                self.pos += 1;
            }
            let var = self.next_ident()?;
            if !self.at_ident("of") {
                return Err("only 'for (const x of arr)' loops are supported".into());
            }
            self.pos += 1;
            let iter = self.parse_expr()?;
            self.expect_sym(")")?;
            let body = if self.at_sym("{") {
                self.parse_block()?
            } else {
                vec![self.parse_stmt()?]
            };
            return Ok(Stmt::ForOf(var, iter, body));
        }
        for kw in ["while", "do", "switch", "try", "function", "class", "for await"] {
            if self.at_ident(kw) {
                return Err(format!("unsupported statement '{kw}' in codemode subset"));
            }
        }
        if matches!(self.toks.get(self.pos), Some(Tok::Ident(_)))
            && matches!(self.toks.get(self.pos + 1), Some(Tok::Sym("=")))
        {
            let name = self.next_ident()?;
            self.pos += 1;
            let e = self.parse_expr()?;
            self.eat_sym(";");
            return Ok(Stmt::Assign(name, e));
        }
        let e = self.parse_expr()?;
        self.eat_sym(";");
        Ok(Stmt::Expr(e))
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > self.max_depth {
            return Err("max expression depth exceeded".into());
        }
        let res = self.parse_ternary();
        self.depth -= 1;
        res
    }

    fn parse_ternary(&mut self) -> Result<Expr, String> {
        let cond = self.parse_nullish()?;
        if self.eat_sym("?") {
            let t = self.parse_expr()?;
            self.expect_sym(":")?;
            let f = self.parse_expr()?;
            return Ok(Expr::Ternary(Box::new(cond), Box::new(t), Box::new(f)));
        }
        Ok(cond)
    }

    fn parse_nullish(&mut self) -> Result<Expr, String> {
        let mut l = self.parse_or()?;
        while self.eat_sym("??") {
            let r = self.parse_or()?;
            l = Expr::Bin("??", Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut l = self.parse_and()?;
        while self.eat_sym("||") {
            let r = self.parse_and()?;
            l = Expr::Bin("||", Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut l = self.parse_eq()?;
        while self.eat_sym("&&") {
            let r = self.parse_eq()?;
            l = Expr::Bin("&&", Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn parse_eq(&mut self) -> Result<Expr, String> {
        let mut l = self.parse_cmp()?;
        loop {
            let op = ["===", "!==", "==", "!="]
                .into_iter()
                .find(|s| self.eat_sym(s));
            let Some(op) = op else { break };
            let r = self.parse_cmp()?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn parse_cmp(&mut self) -> Result<Expr, String> {
        let mut l = self.parse_add()?;
        loop {
            let op = ["<=", ">=", "<", ">"].into_iter().find(|s| self.eat_sym(s));
            let Some(op) = op else { break };
            let r = self.parse_add()?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut l = self.parse_mul()?;
        loop {
            let op = ["+", "-"].into_iter().find(|s| self.eat_sym(s));
            let Some(op) = op else { break };
            let r = self.parse_mul()?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut l = self.parse_unary()?;
        loop {
            let op = ["*", "/", "%"].into_iter().find(|s| self.eat_sym(s));
            let Some(op) = op else { break };
            let r = self.parse_unary()?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.at_ident("await") {
            self.pos += 1;
            return Ok(Expr::Await(Box::new(self.parse_unary()?)));
        }
        if self.at_ident("typeof") {
            self.pos += 1;
            return Ok(Expr::Unary("typeof", Box::new(self.parse_unary()?)));
        }
        if self.eat_sym("!") {
            return Ok(Expr::Unary("!", Box::new(self.parse_unary()?)));
        }
        if self.eat_sym("-") {
            return Ok(Expr::Unary("-", Box::new(self.parse_unary()?)));
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_primary()?;
        loop {
            let opt = self.eat_sym("?.");
            if opt || self.eat_sym(".") {
                let prop = self.next_ident()?;
                if self.at_sym("(") {
                    let args = self.parse_args()?;
                    e = Expr::Call(Box::new(e), Some(prop), args, opt);
                } else {
                    e = Expr::Member(Box::new(e), prop, opt);
                }
                continue;
            }
            if self.eat_sym("[") {
                let idx = self.parse_expr()?;
                self.expect_sym("]")?;
                e = Expr::Index(Box::new(e), Box::new(idx), false);
                continue;
            }
            if self.at_sym("(") {
                let args = self.parse_args()?;
                e = Expr::Call(Box::new(e), None, args, false);
                continue;
            }
            break;
        }
        Ok(e)
    }

    fn parse_args(&mut self) -> Result<Vec<Expr>, String> {
        self.expect_sym("(")?;
        let mut args = Vec::new();
        while !self.eat_sym(")") {
            args.push(self.parse_expr()?);
            if !self.eat_sym(",") {
                self.expect_sym(")")?;
                break;
            }
        }
        Ok(args)
    }

    fn try_arrow_params(&mut self) -> Option<Vec<String>> {
        let save = self.pos;
        if self.at_ident("async") {
            self.pos += 1;
        }
        if let Some(Tok::Ident(p)) = self.toks.get(self.pos).cloned() {
            if matches!(self.toks.get(self.pos + 1), Some(Tok::Sym("=>"))) {
                self.pos += 2;
                return Some(vec![p]);
            }
        }
        if self.eat_sym("(") {
            let mut params = Vec::new();
            let mut ok = true;
            while !self.eat_sym(")") {
                if let Some(Tok::Ident(p)) = self.toks.get(self.pos).cloned() {
                    self.pos += 1;
                    params.push(p);
                    if self.eat_sym(",") {
                        continue;
                    }
                    if self.eat_sym(")") {
                        break;
                    }
                }
                ok = false;
                break;
            }
            if ok && self.eat_sym("=>") {
                return Some(params);
            }
        }
        self.pos = save;
        None
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        if let Some(params) = self.try_arrow_params() {
            let body = if self.at_sym("{") {
                self.parse_block()?
            } else {
                vec![Stmt::Return(Some(self.parse_expr()?))]
            };
            return Ok(Expr::Arrow(params, body));
        }
        match self.toks.get(self.pos).cloned() {
            Some(Tok::Null) => {
                self.pos += 1;
                Ok(Expr::Lit(Value::Null))
            }
            Some(Tok::Bool(b)) => {
                self.pos += 1;
                Ok(Expr::Lit(Value::Bool(b)))
            }
            Some(Tok::Num(n)) => {
                self.pos += 1;
                let v = if n.fract() == 0.0 && n.abs() < (i64::MAX as f64) {
                    json!(n as i64)
                } else {
                    json!(n)
                };
                Ok(Expr::Lit(v))
            }
            Some(Tok::Str(s)) => {
                self.pos += 1;
                Ok(Expr::Lit(Value::String(s)))
            }
            Some(Tok::Tpl(parts)) => {
                self.pos += 1;
                let mut parsed_parts = Vec::new();
                for (is_expr, raw) in parts {
                    if is_expr {
                        let sub = tokenize(&raw)?;
                        let mut p = Parser {
                            toks: sub,
                            pos: 0,
                            depth: self.depth,
                            max_depth: self.max_depth,
                        };
                        parsed_parts.push((true, p.parse_expr()?));
                    } else {
                        parsed_parts.push((false, Expr::Lit(Value::String(raw))));
                    }
                }
                Ok(Expr::Tpl(parsed_parts))
            }
            Some(Tok::Ident(name)) => {
                self.pos += 1;
                Ok(Expr::Var(name))
            }
            Some(Tok::Sym("(")) => {
                self.pos += 1;
                let e = self.parse_expr()?;
                self.expect_sym(")")?;
                Ok(e)
            }
            Some(Tok::Sym("[")) => {
                self.pos += 1;
                let mut items = Vec::new();
                while !self.eat_sym("]") {
                    items.push(self.parse_expr()?);
                    if !self.eat_sym(",") {
                        self.expect_sym("]")?;
                        break;
                    }
                }
                Ok(Expr::Arr(items))
            }
            Some(Tok::Sym("{")) => {
                self.pos += 1;
                let mut items = Vec::new();
                while !self.eat_sym("}") {
                    if self.eat_sym("...") {
                        items.push(ObjItem::Spread(self.parse_expr()?));
                    } else {
                        let key = match self.toks.get(self.pos).cloned() {
                            Some(Tok::Ident(k)) | Some(Tok::Str(k)) => {
                                self.pos += 1;
                                k
                            }
                            _ => return Err("expected object property key".into()),
                        };
                        let val = if self.eat_sym(":") {
                            self.parse_expr()?
                        } else {
                            Expr::Var(key.clone())
                        };
                        items.push(ObjItem::Kv(key, val));
                    }
                    if !self.eat_sym(",") {
                        self.expect_sym("}")?;
                        break;
                    }
                }
                Ok(Expr::Obj(items))
            }
            _ => Err("unexpected token in script".into()),
        }
    }
}
