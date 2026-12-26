//! Bounded, zero-IO sandboxed JavaScript-subset async evaluator for CodeMode.

use crate::codemode_ast::{parse_program_src, Expr, ObjItem, Stmt};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

pub const MAX_SCRIPT_BYTES: usize = 64 * 1024;
pub const MAX_STEPS: usize = 1_000;
pub const MAX_DEPTH: usize = 24;
pub const MAX_SDK_CALLS: usize = 40;
pub const MAX_LOOP_ITERS: usize = 500;
pub const MAX_OUTPUT_BYTES: usize = 512 * 1024;

#[async_trait::async_trait]
pub trait SdkCaller: Send + Sync {
    async fn call(&self, method: &str, args: Value) -> Result<Value, String>;
}

#[derive(Debug, Clone)]
enum Val {
    Json(Value),
    Fn(Vec<String>, Vec<Stmt>, Vec<BTreeMap<String, Val>>),
}

impl Val {
    fn as_json(&self) -> Value {
        match self {
            Val::Json(v) => v.clone(),
            Val::Fn(..) => Value::Null,
        }
    }
}

enum Flow {
    None(Value),
    Return(Value),
    Break,
    Continue,
}

struct EvalCtx<'a> {
    sdk: &'a dyn SdkCaller,
    steps: usize,
    sdk_calls: usize,
}

impl<'a> EvalCtx<'a> {
    fn tick(&mut self) -> Result<(), String> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            Err("codemode step budget exceeded".into())
        } else {
            Ok(())
        }
    }
}

pub async fn execute_script(
    script: &str,
    params: Value,
    sdk: &dyn SdkCaller,
) -> Result<(Value, usize, usize), String> {
    if script.len() > MAX_SCRIPT_BYTES {
        return Err("script exceeds 64KiB limit".into());
    }
    let stmts = parse_program_src(script, MAX_DEPTH)?;
    let mut scope = BTreeMap::new();
    scope.insert("params".into(), Val::Json(params));
    let mut env = vec![scope];
    let mut ctx = EvalCtx { sdk, steps: 0, sdk_calls: 0 };

    let out = match eval_stmts(&stmts, &mut env, &mut ctx).await? {
        Flow::Return(v) | Flow::None(v) => v,
        Flow::Break | Flow::Continue => Value::Null,
    };
    let serialized = serde_json::to_vec(&out).map_err(|e| e.to_string())?;
    if serialized.len() > MAX_OUTPUT_BYTES {
        return Err("codemode output exceeds 512KiB limit".into());
    }
    Ok((out, ctx.steps, ctx.sdk_calls))
}

fn eval_stmts<'a, 's>(
    stmts: &'a [Stmt],
    env: &'a mut Vec<BTreeMap<String, Val>>,
    ctx: &'a mut EvalCtx<'s>,
) -> Pin<Box<dyn Future<Output = Result<Flow, String>> + Send + 'a>>
where
    's: 'a,
{
    Box::pin(async move {
        let mut last = Value::Null;
        for s in stmts {
            ctx.tick()?;
            match s {
                Stmt::Decl(k, e) => {
                    let v = eval_expr(e, env, ctx).await?;
                    if let Some(top) = env.last_mut() {
                        top.insert(k.clone(), v);
                    }
                    last = Value::Null;
                }
                Stmt::Assign(k, e) => {
                    let v = eval_expr(e, env, ctx).await?;
                    assign_var(env, k, v);
                }
                Stmt::Return(opt) => {
                    let v = match opt {
                        Some(e) => eval_expr(e, env, ctx).await?.as_json(),
                        None => Value::Null,
                    };
                    return Ok(Flow::Return(v));
                }
                Stmt::Break => return Ok(Flow::Break),
                Stmt::Continue => return Ok(Flow::Continue),
                Stmt::Expr(e) => {
                    last = eval_expr(e, env, ctx).await?.as_json();
                }
                Stmt::If(cond, tb, eb) => {
                    let cv = eval_expr(cond, env, ctx).await?.as_json();
                    let branch = if truthy(&cv) { tb } else { eb };
                    env.push(BTreeMap::new());
                    let flow = eval_stmts(branch, env, ctx).await;
                    env.pop();
                    match flow? {
                        Flow::None(v) => last = v,
                        other => return Ok(other),
                    }
                }
                Stmt::ForOf(var, iter, body) => {
                    let arr = match eval_expr(iter, env, ctx).await?.as_json() {
                        Value::Array(a) => a,
                        _ => vec![],
                    };
                    if arr.len() > MAX_LOOP_ITERS {
                        return Err("loop exceeds maximum iteration cap (500)".into());
                    }
                    for item in arr {
                        env.push(BTreeMap::new());
                        if let Some(top) = env.last_mut() {
                            top.insert(var.clone(), Val::Json(item));
                        }
                        let flow = eval_stmts(body, env, ctx).await;
                        env.pop();
                        match flow? {
                            Flow::Return(v) => return Ok(Flow::Return(v)),
                            Flow::Break => break,
                            Flow::Continue | Flow::None(_) => {}
                        }
                    }
                }
            }
        }
        Ok(Flow::None(last))
    })
}

fn eval_expr<'a, 's>(
    expr: &'a Expr,
    env: &'a mut Vec<BTreeMap<String, Val>>,
    ctx: &'a mut EvalCtx<'s>,
) -> Pin<Box<dyn Future<Output = Result<Val, String>> + Send + 'a>>
where
    's: 'a,
{
    Box::pin(async move {
        ctx.tick()?;
        match expr {
            Expr::Lit(v) => Ok(Val::Json(v.clone())),
            Expr::Tpl(parts) => {
                let mut s = String::new();
                for (_, e) in parts {
                    s.push_str(&val_to_str(&eval_expr(e, env, ctx).await?.as_json()));
                }
                Ok(Val::Json(Value::String(s)))
            }
            Expr::Var(name) => Ok(lookup_var(env, name).unwrap_or(Val::Json(Value::Null))),
            Expr::Arrow(p, b) => Ok(Val::Fn(p.clone(), b.clone(), env.clone())),
            Expr::Await(inner) => eval_expr(inner, env, ctx).await,
            Expr::Arr(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(eval_expr(it, env, ctx).await?.as_json());
                }
                Ok(Val::Json(Value::Array(out)))
            }
            Expr::Obj(items) => {
                let mut map = serde_json::Map::new();
                for it in items {
                    match it {
                        ObjItem::Kv(k, e) => {
                            map.insert(k.clone(), eval_expr(e, env, ctx).await?.as_json());
                        }
                        ObjItem::Spread(e) => {
                            if let Value::Object(m) = eval_expr(e, env, ctx).await?.as_json() {
                                map.extend(m);
                            }
                        }
                    }
                }
                Ok(Val::Json(Value::Object(map)))
            }
            Expr::Unary(op, e) => {
                let v = eval_expr(e, env, ctx).await?.as_json();
                Ok(Val::Json(match *op {
                    "!" => Value::Bool(!truthy(&v)),
                    "-" => json!(-as_num(&v)),
                    "typeof" => Value::String(match v {
                        Value::Null => "undefined",
                        Value::Bool(_) => "boolean",
                        Value::Number(_) => "number",
                        Value::String(_) => "string",
                        _ => "object",
                    }.into()),
                    _ => Value::Null,
                }))
            }
            Expr::Ternary(c, t, f) => {
                let cv = eval_expr(c, env, ctx).await?.as_json();
                eval_expr(if truthy(&cv) { t } else { f }, env, ctx).await
            }
            Expr::Bin(op, l, r) => {
                let lv = eval_expr(l, env, ctx).await?.as_json();
                if *op == "&&" {
                    return if !truthy(&lv) { Ok(Val::Json(lv)) } else { eval_expr(r, env, ctx).await };
                }
                if *op == "||" {
                    return if truthy(&lv) { Ok(Val::Json(lv)) } else { eval_expr(r, env, ctx).await };
                }
                if *op == "??" {
                    return if !lv.is_null() { Ok(Val::Json(lv)) } else { eval_expr(r, env, ctx).await };
                }
                let rv = eval_expr(r, env, ctx).await?.as_json();
                Ok(Val::Json(eval_bin(op, &lv, &rv)?))
            }
            Expr::Member(obj, prop, opt) => {
                let ov = eval_expr(obj, env, ctx).await?.as_json();
                if *opt && ov.is_null() {
                    return Ok(Val::Json(Value::Null));
                }
                Ok(Val::Json(match ov {
                    Value::Object(map) => map.get(prop).cloned().unwrap_or(Value::Null),
                    Value::Array(arr) if prop == "length" => json!(arr.len()),
                    Value::String(s) if prop == "length" => json!(s.chars().count()),
                    _ => Value::Null,
                }))
            }
            Expr::Index(obj, idx, opt) => {
                let ov = eval_expr(obj, env, ctx).await?.as_json();
                if *opt && ov.is_null() {
                    return Ok(Val::Json(Value::Null));
                }
                let iv = eval_expr(idx, env, ctx).await?.as_json();
                Ok(Val::Json(match (&ov, &iv) {
                    (Value::Array(a), Value::Number(n)) => n
                        .as_u64()
                        .and_then(|u| a.get(u as usize))
                        .cloned()
                        .unwrap_or(Value::Null),
                    (Value::Object(m), Value::String(k)) => m.get(k).cloned().unwrap_or(Value::Null),
                    _ => Value::Null,
                }))
            }
            Expr::Call(recv, method_opt, arg_exprs, opt) => {
                let mut args = Vec::with_capacity(arg_exprs.len());
                for a in arg_exprs {
                    args.push(eval_expr(a, env, ctx).await?);
                }
                if let (Expr::Var(ns), Some(m)) = (&**recv, method_opt.as_deref()) {
                    if ns == "t3pt" {
                        ctx.sdk_calls += 1;
                        if ctx.sdk_calls > MAX_SDK_CALLS {
                            return Err("max SDK calls (40) exceeded".into());
                        }
                        let payload = args.first().map(Val::as_json).unwrap_or_else(|| json!({}));
                        let res = ctx.sdk.call(m, payload).await?;
                        return Ok(Val::Json(res));
                    }
                    if let Some(res) = call_namespace(ns, m, &args)? {
                        return Ok(Val::Json(res));
                    }
                }
                match method_opt.as_deref() {
                    Some(m) => {
                        let rv = eval_expr(recv, env, ctx).await?.as_json();
                        if *opt && rv.is_null() {
                            return Ok(Val::Json(Value::Null));
                        }
                        Ok(Val::Json(call_method(rv, m, &args, ctx).await?))
                    }
                    None => match eval_expr(recv, env, ctx).await? {
                        Val::Fn(params, body, closure) => {
                            let jargs: Vec<Value> = args.iter().map(Val::as_json).collect();
                            Ok(Val::Json(call_fn(&params, &body, &closure, &jargs, ctx).await?))
                        }
                        _ => Err("value is not callable".into()),
                    },
                }
            }
        }
    })
}

fn call_fn<'a, 's>(
    params: &'a [String],
    body: &'a [Stmt],
    closure: &'a [BTreeMap<String, Val>],
    args: &'a [Value],
    ctx: &'a mut EvalCtx<'s>,
) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send + 'a>>
where
    's: 'a,
{
    Box::pin(async move {
        let mut fn_env = closure.to_vec();
        let mut local = BTreeMap::new();
        for (idx, p) in params.iter().enumerate() {
            local.insert(p.clone(), Val::Json(args.get(idx).cloned().unwrap_or(Value::Null)));
        }
        fn_env.push(local);
        match eval_stmts(body, &mut fn_env, ctx).await? {
            Flow::Return(v) | Flow::None(v) => Ok(v),
            _ => Ok(Value::Null),
        }
    })
}

async fn call_method(
    recv: Value,
    method: &str,
    args: &[Val],
    ctx: &mut EvalCtx<'_>,
) -> Result<Value, String> {
    match (recv, method) {
        (Value::Array(arr), "map") => {
            let Some(Val::Fn(p, b, c)) = args.first() else {
                return Err("array.map requires callback".into());
            };
            let mut out = Vec::with_capacity(arr.len());
            for (idx, item) in arr.into_iter().enumerate() {
                out.push(call_fn(p, b, c, &[item, json!(idx)], ctx).await?);
            }
            Ok(Value::Array(out))
        }
        (Value::Array(arr), "filter") => {
            let Some(Val::Fn(p, b, c)) = args.first() else {
                return Err("array.filter requires callback".into());
            };
            let mut out = Vec::new();
            for (idx, item) in arr.into_iter().enumerate() {
                let keep = call_fn(p, b, c, &[item.clone(), json!(idx)], ctx).await?;
                if truthy(&keep) {
                    out.push(item);
                }
            }
            Ok(Value::Array(out))
        }
        (Value::Array(arr), "find") => {
            let Some(Val::Fn(p, b, c)) = args.first() else {
                return Err("array.find requires callback".into());
            };
            for (idx, item) in arr.into_iter().enumerate() {
                let hit = call_fn(p, b, c, &[item.clone(), json!(idx)], ctx).await?;
                if truthy(&hit) {
                    return Ok(item);
                }
            }
            Ok(Value::Null)
        }
        (Value::Array(arr), "some") => {
            let Some(Val::Fn(p, b, c)) = args.first() else {
                return Err("array.some requires callback".into());
            };
            for (idx, item) in arr.into_iter().enumerate() {
                if truthy(&call_fn(p, b, c, &[item, json!(idx)], ctx).await?) {
                    return Ok(Value::Bool(true));
                }
            }
            Ok(Value::Bool(false))
        }
        (Value::Array(arr), "every") => {
            let Some(Val::Fn(p, b, c)) = args.first() else {
                return Err("array.every requires callback".into());
            };
            for (idx, item) in arr.into_iter().enumerate() {
                if !truthy(&call_fn(p, b, c, &[item, json!(idx)], ctx).await?) {
                    return Ok(Value::Bool(false));
                }
            }
            Ok(Value::Bool(true))
        }
        (Value::Array(arr), "slice") => {
            let start = args.first().map(|v| as_num(&v.as_json()) as usize).unwrap_or(0);
            let end = args.get(1).map(|v| as_num(&v.as_json()) as usize).unwrap_or(arr.len());
            let s = start.min(arr.len());
            let e = end.min(arr.len()).max(s);
            Ok(Value::Array(arr[s..e].to_vec()))
        }
        (Value::Array(arr), "join") => {
            let sep = args.first().map(|v| val_to_str(&v.as_json())).unwrap_or_else(|| ",".into());
            Ok(Value::String(arr.iter().map(val_to_str).collect::<Vec<_>>().join(&sep)))
        }
        (Value::Array(arr), "includes") => {
            let target = args.first().map(Val::as_json).unwrap_or(Value::Null);
            Ok(Value::Bool(arr.contains(&target)))
        }
        (Value::Array(arr), "flat") => {
            let mut out = Vec::new();
            for item in arr {
                match item {
                    Value::Array(sub) => out.extend(sub),
                    other => out.push(other),
                }
            }
            Ok(Value::Array(out))
        }
        (Value::String(s), "toLowerCase") => Ok(Value::String(s.to_ascii_lowercase())),
        (Value::String(s), "toUpperCase") => Ok(Value::String(s.to_ascii_uppercase())),
        (Value::String(s), "trim") => Ok(Value::String(s.trim().to_string())),
        (Value::String(s), "includes") => Ok(Value::Bool(
            s.contains(&args.first().map(|v| val_to_str(&v.as_json())).unwrap_or_default()),
        )),
        (Value::String(s), "startsWith") => Ok(Value::Bool(
            s.starts_with(&args.first().map(|v| val_to_str(&v.as_json())).unwrap_or_default()),
        )),
        (Value::String(s), "split") => {
            let sep = args.first().map(|v| val_to_str(&v.as_json())).unwrap_or_default();
            Ok(Value::Array(s.split(&sep).map(|p| Value::String(p.into())).collect()))
        }
        (Value::String(s), "slice") => {
            let chars: Vec<char> = s.chars().collect();
            let start = args.first().map(|v| as_num(&v.as_json()) as usize).unwrap_or(0).min(chars.len());
            let end = args.get(1).map(|v| as_num(&v.as_json()) as usize).unwrap_or(chars.len()).min(chars.len()).max(start);
            Ok(Value::String(chars[start..end].iter().collect()))
        }
        (_, m) => Err(format!("unsupported method '{m}'")),
    }
}

fn call_namespace(ns: &str, m: &str, args: &[Val]) -> Result<Option<Value>, String> {
    let a0 = args.first().map(Val::as_json).unwrap_or(Value::Null);
    match (ns, m) {
        ("Object", "keys") => Ok(Some(match a0 {
            Value::Object(map) => Value::Array(map.keys().cloned().map(Value::String).collect()),
            _ => Value::Array(vec![]),
        })),
        ("Object", "values") => Ok(Some(match a0 {
            Value::Object(map) => Value::Array(map.values().cloned().collect()),
            _ => Value::Array(vec![]),
        })),
        ("Array", "isArray") => Ok(Some(Value::Bool(a0.is_array()))),
        ("JSON", "stringify") => Ok(Some(Value::String(serde_json::to_string(&a0).unwrap_or_default()))),
        ("JSON", "parse") => {
            let s = val_to_str(&a0);
            let v: Value = serde_json::from_str(&s).map_err(|e| format!("JSON.parse: {e}"))?;
            Ok(Some(v))
        }
        _ => Ok(None),
    }
}

fn eval_bin(op: &str, l: &Value, r: &Value) -> Result<Value, String> {
    Ok(match op {
        "===" | "==" => Value::Bool(l == r),
        "!==" | "!=" => Value::Bool(l != r),
        "<" => Value::Bool(as_num(l) < as_num(r)),
        "<=" => Value::Bool(as_num(l) <= as_num(r)),
        ">" => Value::Bool(as_num(l) > as_num(r)),
        ">=" => Value::Bool(as_num(l) >= as_num(r)),
        "+" => match (l, r) {
            (Value::String(a), b) => Value::String(format!("{a}{}", val_to_str(b))),
            (a, Value::String(b)) => Value::String(format!("{}{b}", val_to_str(a))),
            _ => num_json(as_num(l) + as_num(r)),
        },
        "-" => num_json(as_num(l) - as_num(r)),
        "*" => num_json(as_num(l) * as_num(r)),
        "/" => {
            let d = as_num(r);
            if d == 0.0 { Value::Null } else { num_json(as_num(l) / d) }
        }
        "%" => {
            let d = as_num(r);
            if d == 0.0 { Value::Null } else { num_json(as_num(l) % d) }
        }
        _ => Value::Null,
    })
}

fn num_json(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < (i64::MAX as f64) { json!(n as i64) } else { json!(n) }
}
fn lookup_var(env: &[BTreeMap<String, Val>], k: &str) -> Option<Val> {
    env.iter().rev().find_map(|s| s.get(k).cloned())
}
fn assign_var(env: &mut [BTreeMap<String, Val>], k: &str, v: Val) {
    for scope in env.iter_mut().rev() {
        if scope.contains_key(k) {
            scope.insert(k.into(), v);
            return;
        }
    }
    if let Some(top) = env.last_mut() {
        top.insert(k.into(), v);
    }
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn as_num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::Bool(b) => if *b { 1.0 } else { 0.0 },
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}
fn val_to_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}
