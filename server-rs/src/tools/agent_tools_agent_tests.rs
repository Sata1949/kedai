// agent_tools_agent 单测：外置以保持主文件不超过千行阈值。
// 首行 #![cfg(test)] 是 check-arch productionLineCount 的生产区切分标记，勿移。
#![cfg(test)]

use super::{resolve_subagent_max_rounds, resolve_subagent_tools};
use crate::models::types::ToolDefinition;
use serde_json::json;

/// TMR-5:任务子 agent 继承「不限轮次」(Some(0) 哨兵),聊天子 agent 仍用设置值。
/// 两个方向都钉住,防止只改一侧导致聊天侧失去 32 轮兜底。
#[test]
fn subagent_rounds_follow_task_path() {
    assert_eq!(resolve_subagent_max_rounds(true, 32), Some(0));
    assert_eq!(resolve_subagent_max_rounds(true, 5), Some(0));
    assert_eq!(resolve_subagent_max_rounds(false, 32), Some(32));
    assert_eq!(resolve_subagent_max_rounds(false, 5), Some(5));
}

/// RTSPLIT-R3-L2:任务侧子 agent 工具定义必须按任务模式改写描述（去角色扮演词），
/// 聊天侧子 agent 必须逐字节保留注册点原文，非 SUBAGENT 工具保持过滤。
#[test]
fn subagent_tools_fork_descriptions_for_task_path_and_stay_verbatim_in_chat() {
    let defs = vec![
        ToolDefinition {
            name: "read".into(),
            description: "读取上下文资料:角色提示词(character_prompt)、角色文件区文件(file)".into(),
            parameters: json!({}),
        },
        ToolDefinition {
            name: "memory_read".into(),
            description: "读取本角色的跨会话长期记忆".into(),
            parameters: json!({}),
        },
        ToolDefinition {
            name: "search".into(),
            description: "联网搜索外部信息".into(),
            parameters: json!({}),
        },
        ToolDefinition {
            name: "role".into(),
            description: "创建随机数/掷骰子(1d20)".into(),
            parameters: json!({}),
        },
    ];

    let task_tools = resolve_subagent_tools(defs.clone(), true, false, None);
    assert_eq!(task_tools.len(), 3, "role 不在 SUBAGENT 白名单，应被过滤");
    for tool in &task_tools {
        for word in ["角色提示词", "本角色", "角色文件区"] {
            assert!(
                !tool.description.contains(word),
                "任务侧子 agent 工具 {} 不得含角色扮演词「{}」: {}",
                tool.name,
                word,
                tool.description
            );
        }
    }
    let read_desc = &task_tools
        .iter()
        .find(|t| t.name == "read")
        .unwrap()
        .description;
    assert!(
        read_desc.contains("fs_read"),
        "任务侧 read 应指路 fs_read: {read_desc}"
    );
    let search_desc = &task_tools
        .iter()
        .find(|t| t.name == "search")
        .unwrap()
        .description;
    assert_eq!(search_desc, "联网搜索外部信息", "不分叉工具应保留原文");

    let chat_tools = resolve_subagent_tools(defs.clone(), false, false, None);
    assert_eq!(chat_tools.len(), 3);
    for (got, orig) in chat_tools.iter().zip(defs.iter().take(3)) {
        assert_eq!(
            got.description, orig.description,
            "聊天侧子 agent 工具 {} 描述必须逐字节不变",
            orig.name
        );
    }
}
