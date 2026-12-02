// exec_ext.rs — EJS 执行扩展辅助(try/catch/finally、正则 String.replace、JSON.stringify 缩进)
// 独立成兄弟模块,保持 exec.rs 不超基线行数。
use serde::Serialize;

use super::ast::Stmt;
use super::env::{Env, Flow};
use super::exec::exec;
use super::value::{js_to_json, js_to_string, JsValue};

/// 资源预算耗尽错误不得被用户脚本的 try/catch 吞掉,防止死循环逃逸预算守卫
fn is_budget_error(msg: &str) -> bool {
    msg.contains("超出步数预算") || msg.contains("超出时间预算")
}

fn exec_scoped_stmts(env: &mut Env, stmts: &[Stmt]) -> Result<Flow, String> {
    let saved = env.scopes.len();
    env.push_scope();
    let mut res = Ok(Flow::Normal);
    for s in stmts {
        match exec(env, s) {
            Ok(Flow::Normal) => {}
            other => {
                res = other;
                break;
            }
        }
    }
    env.scopes.truncate(saved);
    res
}

/// 执行 try { ... } catch (e)? { ... } finally { ... }
pub(super) fn exec_try(
    env: &mut Env,
    body: &[Stmt],
    catch_param: Option<&str>,
    catch_body: Option<&[Stmt]>,
    finally_body: Option<&[Stmt]>,
) -> Result<Flow, String> {
    let mut outcome = exec_scoped_stmts(env, body);
    if let Err(ref msg) = outcome {
        if !is_budget_error(msg) {
            if let Some(cb) = catch_body {
                let err_msg = msg.clone();
                let saved = env.scopes.len();
                env.push_scope();
                if let Some(param) = catch_param {
                    env.declare(
                        param,
                        JsValue::Obj(vec![("message".into(), JsValue::Str(err_msg))]),
                    );
                }
                let mut catch_res = Ok(Flow::Normal);
                for s in cb {
                    match exec(env, s) {
                        Ok(Flow::Normal) => {}
                        other => {
                            catch_res = other;
                            break;
                        }
                    }
                }
                env.scopes.truncate(saved);
                outcome = catch_res;
            }
        }
    }
    if let Some(fb) = finally_body {
        match exec_scoped_stmts(env, fb) {
            Ok(Flow::Normal) => {}
            other => return other,
        }
    }
    outcome
}

/// 展开 JS String.replace 替换串中的 `$$` / `$&` / `$1..$99`
fn expand_js_replacement(caps: &regex::Captures<'_>, repl: &str) -> String {
    let mut out = String::with_capacity(repl.len());
    let bytes = repl.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'$' => {
                    out.push('$');
                    i += 2;
                    continue;
                }
                b'&' => {
                    if let Some(m) = caps.get(0) {
                        out.push_str(m.as_str());
                    }
                    i += 2;
                    continue;
                }
                b'0'..=b'9' => {
                    let mut j = i + 1;
                    while j < bytes.len() && bytes[j].is_ascii_digit() && j - (i + 1) < 2 {
                        j += 1;
                    }
                    if let Ok(idx) = repl[i + 1..j].parse::<usize>() {
                        if idx > 0 {
                            if let Some(m) = caps.get(idx) {
                                out.push_str(m.as_str());
                            }
                            i = j;
                            continue;
                        }
                    }
                }
                _ => {}
            }
        }
        let ch = repl[i..].chars().next().expect("i 在界内");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// String.prototype.replace:首参为 Regex 时按 flags(g/i/m/s)编译替换,否则按字面量替换首次命中
pub(super) fn str_replace(
    recv: &str,
    needle: &JsValue,
    replacement: &str,
) -> Result<String, String> {
    if let JsValue::Regex(pattern, flags) = needle {
        let mut b = regex::RegexBuilder::new(pattern);
        for ch in flags.chars() {
            match ch {
                'i' => {
                    b.case_insensitive(true);
                }
                'm' => {
                    b.multi_line(true);
                }
                's' => {
                    b.dot_matches_new_line(true);
                }
                _ => {}
            }
        }
        let re = b.build().map_err(|e| format!("正则编译失败: {e}"))?;
        let global = flags.contains('g');
        let has_dollar = replacement.contains('$');
        let out = if global {
            if has_dollar {
                re.replace_all(recv, |caps: &regex::Captures<'_>| {
                    expand_js_replacement(caps, replacement)
                })
                .into_owned()
            } else {
                re.replace_all(recv, regex::NoExpand(replacement))
                    .into_owned()
            }
        } else if has_dollar {
            re.replace(recv, |caps: &regex::Captures<'_>| {
                expand_js_replacement(caps, replacement)
            })
            .into_owned()
        } else {
            re.replace(recv, regex::NoExpand(replacement)).into_owned()
        };
        return Ok(out);
    }
    let from = js_to_string(needle);
    Ok(recv.replacen(&from, replacement, 1))
}

/// JSON.stringify(val, replacer?, space?):支持第 3 参数缩进(数字或字符串,对齐 JS 语义)
pub(super) fn json_stringify(val: &JsValue, space: Option<&JsValue>) -> String {
    let json = js_to_json(val);
    let indent = match space {
        Some(JsValue::Num(n)) if n.is_finite() && *n >= 1.0 => {
            Some(" ".repeat((*n as usize).min(10)))
        }
        Some(JsValue::Str(s)) if !s.is_empty() => Some(s.chars().take(10).collect::<String>()),
        _ => None,
    };
    if let Some(ind) = indent {
        let mut buf = Vec::new();
        let fmt = serde_json::ser::PrettyFormatter::with_indent(ind.as_bytes());
        let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
        if json.serialize(&mut ser).is_ok() {
            if let Ok(s) = String::from_utf8(buf) {
                return s;
            }
        }
    }
    serde_json::to_string(&json).unwrap_or_default()
}

/// getChatMessage(idx[, role]):按索引读取历史消息。
/// 先按全历史索引(负数从尾数)并校验可选 role;若指定 role 且该位角色不符
/// (如发送阶段末尾为当前 user 消息时调用 `getChatMessage(-1, 'assistant')`),
/// 回退为在匹配 role 的消息切片内按相同索引定位,兼容 ST-Prompt-Template 语义与既有负索引测试。
pub(super) fn get_chat_message(
    history: &[crate::models::types::MessageRecord],
    idx: isize,
    role: &str,
) -> String {
    if history.is_empty() {
        return String::new();
    }
    let resolve = |len: usize| -> Option<usize> {
        let index = if idx < 0 { len as isize + idx } else { idx };
        if index >= 0 && (index as usize) < len {
            Some(index as usize)
        } else {
            None
        }
    };
    if let Some(i) = resolve(history.len()) {
        let m = &history[i];
        if role.is_empty() || m.role.eq_ignore_ascii_case(role) {
            return m.content.clone();
        }
    }
    if !role.is_empty() {
        let filtered: Vec<&crate::models::types::MessageRecord> = history
            .iter()
            .filter(|m| m.role.eq_ignore_ascii_case(role))
            .collect();
        if let Some(i) = resolve(filtered.len()) {
            return filtered[i].content.clone();
        }
    }
    String::new()
}
