//! Thin Streamable HTTP client for `maa-mcp` with runtime stall guarding.
//!
//! Keeps `maa-harness` free of native MaaCore dependencies while allowing it
//! to drive real devices through a shared `maa-mcp` daemon (ADR-013).

use crate::{
    Result,
    activity::MAX_ATTEMPTS,
    callbacks::{parse_stagedrops_events, sum_stagedrops},
    copilot::{Evidence, verify_job_events},
    stall::{StallVerdict, detect_stall},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const DEFAULT_MCP_URL: &str = "http://127.0.0.1:8765/mcp";
const PROTOCOL_VERSION: &str = "2025-03-26";
const DEFAULT_PROGRESS_TASKS: &[&str] = &[
    "EnterFacility",
    "ProductOfFacility",
    "InfrastConfirmButton",
    "RecruitConfirm",
    "MallBuy",
    "ReceiveAward",
    "AwardFinished",
];

/// Minimal Streamable HTTP MCP client backed by `ureq`.
pub struct McpClient {
    url: String,
    token: Option<String>,
    agent: ureq::Agent,
    session_id: Option<String>,
    next_id: u64,
}

impl McpClient {
    pub fn new(url: impl Into<String>, token: Option<String>) -> Result<Self> {
        let url = url.into();
        let is_loopback = url.starts_with("http://127.0.0.1")
            || url.starts_with("http://localhost")
            || url.starts_with("http://[::1]");
        if !url.starts_with("https://") && !is_loopback {
            return Err("非回环地址的 maa-mcp 必须使用 HTTPS".into());
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into();
        Ok(Self {
            url,
            token: token.filter(|t| !t.trim().is_empty()),
            agent,
            session_id: None,
            next_id: 1,
        })
    }

    pub fn initialize(&mut self) -> Result<()> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": self.alloc_id(),
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {
                    "name": "maa-harness",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        });
        let (sid, _val) = self.post_json(&body)?;
        if sid.is_some() {
            self.session_id = sid;
        }
        Ok(())
    }

    pub fn call_tool(&mut self, name: &str, arguments: Value) -> Result<Value> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": self.alloc_id(),
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        });
        let (_, response) = self.post_json(&body)?;
        if let Some(error) = response.get("error") {
            return Err(format!("MCP RPC error in {name}: {error}").into());
        }
        let result = response
            .get("result")
            .ok_or_else(|| format!("MCP response for {name} missing result"))?;
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text = result
            .get("content")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .find_map(|c| c.get("text").and_then(Value::as_str))
            });
        let value = match text {
            Some(t) => serde_json::from_str(t).unwrap_or_else(|_| Value::String(t.to_owned())),
            None => result.clone(),
        };
        if is_error {
            return Err(format!("tool {name} failed: {value}").into());
        }
        Ok(value)
    }

    pub fn start_game(&mut self, device_id: &str) -> Result<Value> {
        self.call_tool("maa_start_game", json!({ "device_id": device_id }))
    }

    pub fn connect(&mut self, device_id: &str) -> Result<Value> {
        self.call_tool("maa_connect", json!({ "device_id": device_id }))
    }

    pub fn submit_job(
        &mut self,
        device_id: &str,
        idempotency_key: &str,
        tasks: Value,
    ) -> Result<Value> {
        self.call_tool(
            "maa_submit_job",
            json!({
                "device_id": device_id,
                "idempotency_key": idempotency_key,
                "tasks": tasks
            }),
        )
    }

    pub fn get_job(&mut self, job_id: &str) -> Result<Value> {
        self.call_tool("maa_get_job", json!({ "job_id": job_id }))
    }

    pub fn get_job_events(&mut self, job_id: &str, cursor: u64, limit: u64) -> Result<Value> {
        self.call_tool(
            "maa_get_job_events",
            json!({
                "job_id": job_id,
                "cursor": cursor,
                "limit": limit
            }),
        )
    }

    pub fn cancel_job(&mut self, job_id: &str) -> Result<Value> {
        self.call_tool("maa_cancel_job", json!({ "job_id": job_id }))
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn post_json(&self, body: &Value) -> Result<(Option<String>, Value)> {
        let mut req = self
            .agent
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if let Some(token) = &self.token {
            req = req.header("Authorization", &format!("Bearer {token}"));
        }
        if let Some(sid) = &self.session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        let mut resp = req.send_json(body)?;
        let sid = resp
            .headers()
            .get("Mcp-Session-Id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let content_type = resp
            .headers()
            .get("Content-Type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let raw = resp.body_mut().read_to_string()?;
        let parsed = parse_mcp_body(&content_type, &raw)?;
        Ok((sid, parsed))
    }
}

fn parse_mcp_body(content_type: &str, raw: &str) -> Result<Value> {
    if content_type.contains("text/event-stream") {
        let last = raw
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .ok_or("SSE 响应中没有 data 事件")?;
        return Ok(serde_json::from_str(last)?);
    }
    Ok(serde_json::from_str(raw)?)
}

/// Configuration for [`run_guarded_daily`].
#[derive(Clone, Debug)]
pub struct DailyOptions {
    pub device_id: String,
    pub start_game: bool,
    pub idempotency_key: Option<String>,
    pub poll_interval: Duration,
    pub max_stall_repeats: usize,
    pub max_polls: usize,
}

impl Default for DailyOptions {
    fn default() -> Self {
        Self {
            device_id: "playcover".into(),
            start_game: true,
            idempotency_key: None,
            poll_interval: Duration::from_secs(5),
            max_stall_repeats: 15,
            max_polls: 360,
        }
    }
}

/// Structured outcome of a guarded daily run via `maa-mcp`.
#[derive(Clone, Debug, Serialize)]
pub struct DailyReport {
    pub outcome: &'static str,
    pub device_id: String,
    pub job_id: String,
    pub job_state: String,
    pub events_count: usize,
    pub cancelled_on_stall: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stall: Option<StallVerdict>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub stagedrops_totals: BTreeMap<String, u32>,
}

/// Default Arknights daily chain validated on real PlayCover hardware (no Copilot, no stone).
pub fn default_daily_tasks() -> Value {
    json!([
        { "type": "StartUp", "params": { "client_type": "Official" } },
        { "type": "Recruit", "params": { "select": [4, 5], "confirm": [3, 4, 5], "times": 4, "refresh": true } },
        {
            "type": "Infrast",
            "params": {
                "facility": ["Mfg", "Trade", "Power", "Control", "Reception", "Office", "Dorm", "Processing", "Training"],
                "drones": "_NotUse",
                "mode": 0
            }
        },
        { "type": "Mall", "params": {} },
        { "type": "Award", "params": {} }
    ])
}

/// Execute the daily task chain against `maa-mcp` with live `stall::detect_stall`
/// monitoring and automatic job cancellation on silent loops.
pub fn run_guarded_daily(client: &mut McpClient, options: &DailyOptions) -> Result<DailyReport> {
    run_guarded_daily_with_tasks(client, options, default_daily_tasks())
}

/// Execute an explicit task chain (typically compiled from a `Playbook`) with
/// live `stall::detect_stall` monitoring and automatic cancellation on stalls.
pub fn run_guarded_daily_with_tasks(
    client: &mut McpClient,
    options: &DailyOptions,
    tasks: Value,
) -> Result<DailyReport> {
    client.initialize()?;
    if options.start_game {
        client.start_game(&options.device_id)?;
    }
    client.connect(&options.device_id)?;

    let key = options.idempotency_key.clone().unwrap_or_else(|| {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("maa-harness-daily-{secs}")
    });
    let submitted = client.submit_job(&options.device_id, &key, tasks)?;
    let job_id = submitted
        .get("job_id")
        .and_then(Value::as_str)
        .ok_or("maa_submit_job 缺少 job_id")?
        .to_owned();

    let mut cursor = 0u64;
    let mut events = Vec::new();
    let mut polls = 0usize;

    loop {
        let job = client.get_job(&job_id)?;
        let state = job
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();

        let page = client.get_job_events(&job_id, cursor, 500)?;
        if let Some(batch) = page.get("events").and_then(Value::as_array) {
            events.extend(batch.iter().cloned());
        }
        if let Some(next) = page.get("next_cursor").and_then(Value::as_u64) {
            cursor = next;
        }

        let stagedrops_totals = parse_stagedrops_events(&events)
            .map(|runs| sum_stagedrops(&runs))
            .unwrap_or_default();

        if matches!(
            state.as_str(),
            "succeeded" | "failed" | "cancelled" | "unknown"
        ) {
            let outcome = if state == "succeeded" {
                "completed"
            } else {
                "failed"
            };
            return Ok(DailyReport {
                outcome,
                device_id: options.device_id.clone(),
                job_id,
                job_state: state,
                events_count: events.len(),
                cancelled_on_stall: false,
                stall: None,
                stagedrops_totals,
            });
        }

        let verdict = detect_stall(&events, DEFAULT_PROGRESS_TASKS, options.max_stall_repeats);
        if verdict.stalled {
            let _ = client.cancel_job(&job_id);
            return Ok(DailyReport {
                outcome: "stalled",
                device_id: options.device_id.clone(),
                job_id,
                job_state: "cancelled".into(),
                events_count: events.len(),
                cancelled_on_stall: true,
                stall: Some(verdict),
                stagedrops_totals,
            });
        }

        polls += 1;
        if polls >= options.max_polls {
            return Ok(DailyReport {
                outcome: "timeout",
                device_id: options.device_id.clone(),
                job_id,
                job_state: state,
                events_count: events.len(),
                cancelled_on_stall: false,
                stall: None,
                stagedrops_totals,
            });
        }
        if !options.poll_interval.is_zero() {
            thread::sleep(options.poll_interval);
        }
    }
}

/// One candidate Copilot file prepared for guarded execution via `maa-mcp`.
#[derive(Clone, Debug)]
pub struct CopilotCandidate {
    pub id: u64,
    pub filename: String,
    pub is_raid: bool,
}

/// Options for [`run_guarded_copilots`].
#[derive(Clone, Debug)]
pub struct CopilotOptions {
    pub device_id: String,
    pub stage_name: String,
    pub start_game: bool,
    pub max_attempts: usize,
    pub poll_interval: Duration,
    pub max_stall_repeats: usize,
    pub max_polls: usize,
}

impl Default for CopilotOptions {
    fn default() -> Self {
        Self {
            device_id: "playcover".into(),
            stage_name: String::new(),
            start_game: false,
            max_attempts: MAX_ATTEMPTS,
            poll_interval: Duration::from_secs(5),
            max_stall_repeats: 15,
            max_polls: 180,
        }
    }
}

/// Outcome of a single Copilot attempt after strict callback verification.
#[derive(Clone, Debug, Serialize)]
pub struct CopilotAttempt {
    pub copilot_id: u64,
    pub filename: String,
    pub job_id: String,
    pub job_state: String,
    pub evidence: Evidence,
    pub cancelled_on_stall: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification: Option<Value>,
}

/// Summary of [`run_guarded_copilots`] across up to `max_attempts` candidates.
#[derive(Clone, Debug, Serialize)]
pub struct CopilotRunReport {
    pub outcome: &'static str,
    pub stage_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted_copilot_id: Option<u64>,
    pub attempts: Vec<CopilotAttempt>,
}

/// Execute candidate Copilots with hardcoded `stone: 0` / `use_sanity_potion: false`,
/// live `stall::detect_stall` auto-cancel, and strict [`verify_job_events`] gating.
///
/// A daemon job's `succeeded` state is never sufficient: only an ordered callback
/// sequence returning `candidate_3star` stops the retry loop as accepted.
pub fn run_guarded_copilots(
    client: &mut McpClient,
    options: &CopilotOptions,
    candidates: &[CopilotCandidate],
) -> Result<CopilotRunReport> {
    if options.stage_name.trim().is_empty() {
        return Err("Copilot 执行必须指定 stage_name".into());
    }
    client.initialize()?;
    if options.start_game {
        client.start_game(&options.device_id)?;
    }
    client.connect(&options.device_id)?;

    let mut attempts = Vec::new();
    let limit = options.max_attempts.min(MAX_ATTEMPTS);

    for candidate in candidates.iter().take(limit) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let key = format!("maa-harness-copilot-{}-{secs}", candidate.id);
        let tasks = json!([{
            "type": "Copilot",
            "params": {
                "copilot_list": [{
                    "id": candidate.id,
                    "filename": candidate.filename,
                    "is_raid": candidate.is_raid,
                }],
                "formation": true,
                "use_sanity_potion": false,
                "stone": 0,
            }
        }]);
        let submitted = client.submit_job(&options.device_id, &key, tasks)?;
        let job_id = submitted
            .get("job_id")
            .and_then(Value::as_str)
            .ok_or("maa_submit_job 缺少 job_id")?
            .to_owned();

        let (state, events, cancelled_on_stall) = poll_job_with_stall_guard(
            client,
            &job_id,
            &["StageDrops-Stars-3", "CopilotListLoadTaskFileSuccess"],
            options.poll_interval,
            options.max_stall_repeats,
            options.max_polls,
        )?;

        let expected_task_id = events
            .iter()
            .find_map(|e| {
                e.pointer("/payload/taskid")
                    .and_then(Value::as_u64)
                    .filter(|&id| id > 0)
            })
            .unwrap_or(0) as u32;

        let (evidence, verification) =
            if cancelled_on_stall || state != "succeeded" || expected_task_id == 0 {
                (Evidence::Unconfirmed, None)
            } else {
                match verify_job_events(
                    &options.device_id,
                    expected_task_id,
                    &options.stage_name,
                    &candidate.filename,
                    &events,
                ) {
                    Ok(report) => (report.evidence, serde_json::to_value(report).ok()),
                    Err(err) => (
                        Evidence::Unconfirmed,
                        Some(json!({"evidence":"unconfirmed","reason":err.to_string()})),
                    ),
                }
            };

        let accepted = evidence == Evidence::Candidate;
        attempts.push(CopilotAttempt {
            copilot_id: candidate.id,
            filename: candidate.filename.clone(),
            job_id,
            job_state: state,
            evidence,
            cancelled_on_stall,
            verification,
        });
        if accepted {
            return Ok(CopilotRunReport {
                outcome: "candidate_3star",
                stage_name: options.stage_name.clone(),
                accepted_copilot_id: Some(candidate.id),
                attempts,
            });
        }
    }

    Ok(CopilotRunReport {
        outcome: "exhausted",
        stage_name: options.stage_name.clone(),
        accepted_copilot_id: None,
        attempts,
    })
}

fn poll_job_with_stall_guard(
    client: &mut McpClient,
    job_id: &str,
    progress_tasks: &[&str],
    poll_interval: Duration,
    max_stall_repeats: usize,
    max_polls: usize,
) -> Result<(String, Vec<Value>, bool)> {
    let mut cursor = 0u64;
    let mut events = Vec::new();
    let mut polls = 0usize;

    loop {
        let job = client.get_job(job_id)?;
        let state = job
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();

        let page = client.get_job_events(job_id, cursor, 500)?;
        if let Some(batch) = page.get("events").and_then(Value::as_array) {
            events.extend(batch.iter().cloned());
        }
        if let Some(next) = page.get("next_cursor").and_then(Value::as_u64) {
            cursor = next;
        }

        if matches!(
            state.as_str(),
            "succeeded" | "failed" | "cancelled" | "unknown"
        ) {
            return Ok((state, events, false));
        }

        let verdict = detect_stall(&events, progress_tasks, max_stall_repeats);
        if verdict.stalled {
            let _ = client.cancel_job(job_id);
            return Ok(("cancelled".into(), events, true));
        }

        polls += 1;
        if polls >= max_polls {
            return Ok((state, events, false));
        }
        if !poll_interval.is_zero() {
            thread::sleep(poll_interval);
        }
    }
}
