//! MCP and JSON-RPC 2.0 framing shared by the HTTP adapter and its tests.

use serde_json::{Value, json};

/// MCP protocol revision this server speaks.
pub const PROTOCOL_VERSION: &str = "2025-03-26";
pub const SERVER_NAME: &str = "maa-mcp";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
pub const FORBIDDEN: i64 = -32001;

pub fn result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

pub fn initialize_result() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": {"name": SERVER_NAME, "version": SERVER_VERSION},
        "instructions": "MaaCore 的有状态任务能力。先 maa_get_capabilities / maa_list_devices，再 maa_connect → maa_submit_job → maa_wait_job。succeeded 不是三星证据。"
    })
}

/// Tools advertised by `tools/list`, in the stable order from the P-08 spec.
pub fn tools() -> Vec<Value> {
    let device_only = json!({
        "type": "object",
        "properties": {"device_id": {"type": "string"}},
        "required": ["device_id"],
        "additionalProperties": false
    });
    let job_only = json!({
        "type": "object",
        "properties": {"job_id": {"type": "string"}},
        "required": ["job_id"],
        "additionalProperties": false
    });
    vec![
        json!({
            "name": "maa_get_capabilities",
            "description": "返回 daemon 版本、MaaCore / 资源版本、可用任务类型和加载状态。",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "maa_list_devices",
            "description": "列出 device_id、状态、租约/job 与 last_heartbeat。",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "maa_get_device_status",
            "description": "查询一个设备的状态、当前 job 与心跳。",
            "inputSchema": device_only
        }),
        json!({
            "name": "maa_connect",
            "description": "连接 device_id 对应的设备。",
            "inputSchema": device_only
        }),
        json!({
            "name": "maa_start_game",
            "description": "按服务端 PlayCover profile 启动游戏并等待 PlayTools 地址可连（不经过 MaaCore）。",
            "inputSchema": device_only
        }),
        json!({
            "name": "maa_submit_job",
            "description": "在设备上提交一个任务链 job，立即返回 job_id。必须带 idempotency_key。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "device_id": {"type": "string"},
                    "tasks": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "type": {"type": "string"},
                                "params": {"type": "object"}
                            },
                            "required": ["type"],
                            "additionalProperties": false
                        }
                    },
                    "idempotency_key": {"type": "string"}
                },
                "required": ["device_id", "tasks", "idempotency_key"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "maa_get_job",
            "description": "查询 job 的当前状态快照。",
            "inputSchema": job_only
        }),
        json!({
            "name": "maa_wait_job",
            "description": "有界等待 job 到终态或超时；超时返回 running + timed_out: true。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": {"type": "string"},
                    "timeout_ms": {"type": "integer", "minimum": 0}
                },
                "required": ["job_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "maa_get_job_events",
            "description": "按游标分页拉取 job 的事件。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": {"type": "string"},
                    "cursor": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1}
                },
                "required": ["job_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "maa_cancel_job",
            "description": "显式取消一个 job。MCP 请求取消不等于取消 job。",
            "inputSchema": job_only
        }),
        json!({
            "name": "maa_screenshot",
            "description": "获取设备当前截图（MCP image content，PNG）。",
            "inputSchema": device_only
        }),
    ]
}

/// Tools a read-only token may call.
pub fn is_read_only_tool(name: &str) -> bool {
    matches!(
        name,
        "maa_get_capabilities"
            | "maa_list_devices"
            | "maa_get_device_status"
            | "maa_get_job"
            | "maa_wait_job"
            | "maa_get_job_events"
            | "maa_screenshot"
    )
}
