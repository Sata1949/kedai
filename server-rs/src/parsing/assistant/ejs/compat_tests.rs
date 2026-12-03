// compat_tests.rs — C5 社区卡 EJS 兼容回归测试(typeof / try-catch-finally / 正则字面量 / WuWa valueText)
use serde_json::json;

use super::super::AssistantVars;
use super::render_template;

#[test]
fn typeof_all_types_and_undeclared_identifier() {
    let mut vars = AssistantVars::new();
    let tpl = concat!(
        "<% const fn1 = () => 1; const obj = { a: 1 }; const arr = [1]; const re = /ab/g; %>",
        "<%= typeof neverDeclared %>|",
        "<%= typeof undefined %>|",
        "<%= typeof null %>|",
        "<%= typeof true %>|",
        "<%= typeof 42 %>|",
        "<%= typeof 'hi' %>|",
        "<%= typeof obj %>|",
        "<%= typeof arr %>|",
        "<%= typeof re %>|",
        "<%= typeof fn1 %>|",
        "<%= typeof getMessageVar %>"
    );
    let (out, errs) = render_template(tpl, &mut vars, &[]);
    assert!(errs.is_empty(), "意外错误: {errs:?}");
    assert_eq!(
        out,
        "undefined|undefined|object|boolean|number|string|object|object|object|function|function"
    );
}

#[test]
fn try_catch_and_finally_handle_runtime_errors() {
    let mut vars = AssistantVars::new();
    let tpl = concat!(
        "<% let log = '';",
        "try { log += 'A'; throw 'boom'; log += 'X'; }",
        "catch (e) { log += 'B:' + e.message; }",
        "finally { log += ':C'; }",
        "try { unknownFn(); } catch { log += ':D'; }",
        "try { log += ':E'; } finally { log += ':F'; }",
        "%><%= log %>"
    );
    let (out, errs) = render_template(tpl, &mut vars, &[]);
    assert!(errs.is_empty(), "意外错误: {errs:?}");
    assert_eq!(out, "A:B:boom:C:D:E:F".replace("A:B", "AB"));
}

#[test]
fn try_catch_does_not_swallow_infinite_loop_budget() {
    let mut vars = AssistantVars::new();
    let tpl = "<% try { while (true) {} } catch (e) { print('caught'); } %>";
    let (out, errs) = render_template(tpl, &mut vars, &[]);
    assert!(!out.contains("caught"), "预算耗尽不得被 catch 吞掉");
    assert!(!errs.is_empty(), "应上报预算耗尽错误");
}

#[test]
fn regex_literal_disambiguation_and_str_replace_flags() {
    let mut vars = AssistantVars::new();
    let tpl = concat!(
        "<% const ratio = 10 / 2;",
        "const a = 'a\\nb\\nc'.replace(/\\n/g, '|');",
        "const b = 'Hello hello'.replace(/hello/i, 'Hi');",
        "const c = 'Hello hello'.replace(/hello/gi, 'Hi');",
        "const d = 'x/y/z'.replace(/\\//g, '-');",
        "const e = 'a/b'.replace(/[a/]/g, '_');",
        "%><%= ratio %>|<%= a %>|<%= b %>|<%= c %>|<%= d %>|<%= e %>"
    );
    let (out, errs) = render_template(tpl, &mut vars, &[]);
    assert!(errs.is_empty(), "意外错误: {errs:?}");
    assert_eq!(out, "5|a|b|c|Hi hello|Hi Hi|x-y-z|__b");
}

#[test]
fn wuwa_value_text_mvu_state_injection_renders_indented_nested_object() {
    let mut vars = AssistantVars::from_value(json!({
        "角色": {
            "守岸人": {
                "好感度": 85,
                "状态": "平静"
            }
        },
        "时间": "14:30",
        "空值": null
    }));
    let tpl = r#"<% const valueText = (key, indent = 0) => {
  const value = getMessageVar(key);
  if (value == null) return value === null ? 'null' : '';
  let text;
  if (typeof value === 'object') {
    try {
      text = (typeof applyVarYamlAnnotate === 'function')
        ? applyVarYamlAnnotate(key).trimEnd()
        : JSON.stringify(value, null, 2).trimEnd();
    } catch (e) {
      text = JSON.stringify(value, null, 2).trimEnd();
    }
  } else {
    text = String(value);
  }
  return indent > 0 ? text.replace(/\n/g, '\n' + ' '.repeat(indent)) : text;
}; %>角色:
  <%= valueText('角色', 2) %>
时间: <%= valueText('时间') %>
空: <%= valueText('空值') %>
缺: <%= valueText('不存在') %>"#;
    let (out, errs) = render_template(tpl, &mut vars, &[]);
    assert!(
        errs.is_empty(),
        "WuWa valueText 模板不应报任何错误: {errs:?}"
    );
    assert!(out.contains("时间: 14:30"), "标量应正常渲染: {out}");
    assert!(out.contains("空: null"), "null 应渲染为 'null': {out}");
    assert!(out.contains("缺: "), "undefined 应渲染为空串: {out}");
    // 嵌套对象经 JSON.stringify(value, null, 2) 格式化后再经 /\n/g 每行加 2 空格缩进
    assert!(
        out.contains("\n    \"守岸人\": {\n      \"好感度\": 85"),
        "嵌套对象应带完整缩进:\n{out}"
    );
}
