//! Lightweight B/S server daemon for `maa-harness` / future `game-harness`.
//!
//! Owns account state (`depot`, `operbox`, `pending_drops`, `notifications`,
//! `runs`), persists atomically to disk under a single-writer lock, exposes a
//! small REST API + embedded HTML console + SSE `/events`, and delegates real
//! device actions to `maa-mcp` via [`McpClient`].

use crate::{
    Result,
    callbacks::{DepotSnapshot, OperBoxSnapshot, parse_depot_events, parse_operbox_events},
    chat::{ChatMessage, LlmConfig, run_chat},
    clock::{Clock, SystemClock},
    mcp_client::{DEFAULT_MCP_URL, DailyOptions, McpClient, run_guarded_daily_with_tasks},
    penguin::{
        DEFAULT_MATRIX_URL, MatrixSnapshot, default_ap_costs, fetch_matrix, rank_stages_for_item,
    },
    playbook::Playbook,
    store::atomic_write,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File},
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

pub const DEFAULT_BIND: &str = "127.0.0.1:8780";
const MAX_RUNS: usize = 50;
const MAX_STATUS_EVENTS: usize = 500;
const SSE_HEARTBEAT: Duration = Duration::from_secs(15);
const UI_HTML: &str = include_str!("harness_ui.html");

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub data_dir: PathBuf,
    pub mcp_url: String,
    pub mcp_token: Option<String>,
    pub device_id: String,
    pub allowed_cidrs: Vec<(Ipv4Addr, u8)>,
    pub token: Option<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("./state/harness"),
            mcp_url: DEFAULT_MCP_URL.into(),
            mcp_token: None,
            device_id: "playcover".into(),
            allowed_cidrs: Vec::new(),
            token: None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NotificationItem {
    pub dedupe_key: String,
    pub category: String,
    pub message: String,
    pub created_at_ms: u64,
    pub acked: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunRecord {
    pub account_id: String,
    pub kind: String,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    pub events_count: usize,
    pub cancelled_on_stall: bool,
    pub finished_at_ms: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stagedrops_totals: BTreeMap<String, u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccountState {
    pub account_id: String,
    pub depot: Option<DepotSnapshot>,
    pub depot_synced_at_ms: Option<u64>,
    #[serde(default)]
    pub pending_drops: BTreeMap<String, u32>,
    pub operbox: Option<OperBoxSnapshot>,
    pub operbox_synced_at_ms: Option<u64>,
    #[serde(default)]
    pub playbook: Option<Playbook>,
    #[serde(default)]
    pub notifications: Vec<NotificationItem>,
}

impl AccountState {
    fn new(account_id: impl Into<String>) -> Self {
        Self {
            account_id: account_id.into(),
            ..Self::default()
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct PersistedStore {
    #[serde(default)]
    accounts: BTreeMap<String, AccountState>,
    #[serde(default)]
    runs: Vec<RunRecord>,
    #[serde(default)]
    llm: LlmConfig,
}

#[derive(Clone, Debug)]
struct StatusEvent {
    seq: u64,
    kind: &'static str,
    ts_ms: u64,
    data: Value,
}

struct EventHub {
    state: Mutex<(u64, VecDeque<StatusEvent>)>,
    notify: Condvar,
}

enum WaitEvents {
    Events(Vec<StatusEvent>),
    Resync { latest_seq: u64 },
    Heartbeat,
}

impl EventHub {
    fn new() -> Self {
        Self {
            state: Mutex::new((1, VecDeque::new())),
            notify: Condvar::new(),
        }
    }

    fn publish(&self, kind: &'static str, data: Value) {
        let mut guard = self.state.lock().unwrap();
        let seq = guard.0;
        guard.0 += 1;
        guard.1.push_back(StatusEvent {
            seq,
            kind,
            ts_ms: SystemClock.now_ms(),
            data,
        });
        while guard.1.len() > MAX_STATUS_EVENTS {
            guard.1.pop_front();
        }
        drop(guard);
        self.notify.notify_all();
    }

    fn latest_seq(&self) -> u64 {
        self.state.lock().unwrap().1.back().map_or(0, |e| e.seq)
    }

    fn wait_after(&self, last_seq: u64, timeout: Duration) -> WaitEvents {
        let guard = self.state.lock().unwrap();
        let (guard, _) = self
            .notify
            .wait_timeout_while(guard, timeout, |s| {
                s.1.back().is_none_or(|e| e.seq <= last_seq)
            })
            .unwrap();
        let Some(latest) = guard.1.back() else {
            return WaitEvents::Heartbeat;
        };
        if latest.seq <= last_seq {
            return WaitEvents::Heartbeat;
        }
        if let Some(earliest) = guard.1.front()
            && last_seq > 0
            && last_seq + 1 < earliest.seq
        {
            return WaitEvents::Resync {
                latest_seq: latest.seq,
            };
        }
        let events = guard
            .1
            .iter()
            .filter(|e| e.seq > last_seq)
            .cloned()
            .collect();
        WaitEvents::Events(events)
    }
}

struct ServerInner {
    config: ServerConfig,
    state_path: PathBuf,
    _lock: File,
    store: Mutex<PersistedStore>,
    events: EventHub,
}

#[derive(Clone)]
pub struct HarnessServer {
    inner: Arc<ServerInner>,
}

impl HarnessServer {
    pub fn open(config: ServerConfig) -> Result<Self> {
        fs::create_dir_all(&config.data_dir)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(config.data_dir.join("harness.lock"))?;
        lock.try_lock()
            .map_err(|_| "无法锁定 harness 数据目录，检查是否有其他 server 实例在运行")?;
        let state_path = config.data_dir.join("harness_state.json");
        let store: PersistedStore = match fs::read(&state_path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => PersistedStore::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            inner: Arc::new(ServerInner {
                config,
                state_path,
                _lock: lock,
                store: Mutex::new(store),
                events: EventHub::new(),
            }),
        })
    }

    pub fn publish_event(&self, kind: &'static str, data: Value) {
        self.inner.events.publish(kind, data);
    }

    fn save_locked(&self, store: &PersistedStore) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(store)?;
        atomic_write(&self.inner.state_path, &bytes)?;
        Ok(())
    }

    fn handle(
        &self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> (u16, &'static str, Vec<u8>) {
        if !origin_allowed(headers) {
            return json_resp(403, json!({"error": "origin is not allowed"}));
        }
        let (route, _query) = path.split_once('?').unwrap_or((path, ""));
        if method == "GET" && route == "/healthz" {
            return json_resp(
                200,
                json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}),
            );
        }
        if !self.authorized(headers) {
            return json_resp(401, json!({"error": "unauthorized"}));
        }
        if method == "GET" && (route == "/" || route == "/ui" || route == "/ui/") {
            return (200, "text/html; charset=utf-8", UI_HTML.as_bytes().to_vec());
        }
        match (method, route) {
            ("GET", "/api/overview") => self.api_overview(),
            ("GET", "/api/accounts") => self.api_accounts(),
            ("GET", "/api/runs") => self.api_runs(),
            ("GET", "/api/config") => {
                let store = self.inner.store.lock().unwrap();
                json_resp(200, json!({ "llm": store.llm.redacted() }))
            }
            ("PUT", "/api/config") => self.save_config(body),
            ("POST", "/api/penguin/sync") => match self.sync_penguin() {
                Ok(val) => json_resp(200, val),
                Err(err) => json_resp(502, json!({"error": err.to_string()})),
            },
            ("GET", "/api/penguin/rank") => {
                let query = path.split_once('?').map_or("", |(_, q)| q);
                let item_id = query_param(query, "item_id").unwrap_or("30012");
                let min_samples = query_param(query, "min_samples")
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(500);
                let (synced_at_ms, ranked) = self.rank_penguin(item_id, min_samples);
                json_resp(
                    200,
                    json!({
                        "item_id": item_id,
                        "min_samples": min_samples,
                        "synced_at_ms": synced_at_ms,
                        "stages": ranked,
                    }),
                )
            }
            _ => {
                if let Some(rest) = route.strip_prefix("/api/accounts/")
                    && let Some((account_id, sub)) = rest.split_once('/')
                {
                    return self.handle_account_route(method, account_id, sub, body);
                }
                json_resp(404, json!({"error": "not found"}))
            }
        }
    }

    fn handle_account_route(
        &self,
        method: &str,
        account_id: &str,
        sub: &str,
        body: &[u8],
    ) -> (u16, &'static str, Vec<u8>) {
        if account_id.trim().is_empty() {
            return json_resp(400, json!({"error": "invalid account_id"}));
        }
        match (method, sub) {
            ("GET", "depot") => {
                let store = self.inner.store.lock().unwrap();
                let acct = store.accounts.get(account_id);
                let material_items = acct
                    .and_then(|a| a.depot.as_ref())
                    .map(|d| d.material_items())
                    .unwrap_or_default();
                let tokens: BTreeMap<String, u32> = acct
                    .and_then(|a| a.depot.as_ref())
                    .map(|d| {
                        d.items
                            .iter()
                            .filter(|(k, _)| !k.bytes().all(|b| b.is_ascii_digit()))
                            .map(|(k, v)| (k.clone(), *v))
                            .collect()
                    })
                    .unwrap_or_default();
                let pending = acct.map(|a| a.pending_drops.clone()).unwrap_or_default();
                json_resp(
                    200,
                    json!({
                        "account_id": account_id,
                        "synced_at_ms": acct.and_then(|a| a.depot_synced_at_ms),
                        "material_count": material_items.len(),
                        "pending_drops": pending,
                        "items": material_items,
                        "tokens": tokens,
                    }),
                )
            }
            ("GET", "operbox") => {
                let store = self.inner.store.lock().unwrap();
                let acct = store.accounts.get(account_id);
                let box_snap = acct.and_then(|a| a.operbox.as_ref());
                let mut by_rarity: BTreeMap<u8, (usize, usize)> = BTreeMap::new();
                let mut elite2_count = 0usize;
                let mut operators: Vec<Value> = Vec::new();
                if let Some(b) = box_snap {
                    for op in &b.all_opers {
                        let entry = by_rarity.entry(op.rarity).or_insert((0, 0));
                        entry.1 += 1;
                        if op.own {
                            entry.0 += 1;
                        }
                    }
                    let mut owned = b.own_opers.clone();
                    owned.sort_by(|a, b| {
                        (b.rarity, b.elite, b.level, &a.id)
                            .cmp(&(a.rarity, a.elite, a.level, &b.id))
                    });
                    elite2_count = owned.iter().filter(|o| o.elite == 2).count();
                    operators = owned
                        .into_iter()
                        .map(|o| {
                            json!({
                                "id": o.id,
                                "name": o.name,
                                "rarity": o.rarity,
                                "elite": o.elite,
                                "level": o.level,
                                "potential": o.potential,
                            })
                        })
                        .collect();
                }
                let rarity_summary: Vec<Value> = by_rarity
                    .into_iter()
                    .rev()
                    .map(|(rarity, (owned, total))| {
                        json!({"rarity": rarity, "owned": owned, "total": total})
                    })
                    .collect();
                json_resp(
                    200,
                    json!({
                        "account_id": account_id,
                        "synced_at_ms": acct.and_then(|a| a.operbox_synced_at_ms),
                        "all_count": box_snap.map_or(0, |b| b.all_opers.len()),
                        "owned_count": box_snap.map_or(0, |b| b.own_opers.len()),
                        "elite2_count": elite2_count,
                        "has_unmaxed_1star": box_snap.map(OperBoxSnapshot::has_unmaxed_1star),
                        "by_rarity": rarity_summary,
                        "operators": operators,
                    }),
                )
            }
            ("POST", "chat") => self.handle_chat(account_id, body),
            ("GET", "notifications") => {
                let store = self.inner.store.lock().unwrap();
                let notes = store
                    .accounts
                    .get(account_id)
                    .map(|a| a.notifications.clone())
                    .unwrap_or_default();
                json_resp(
                    200,
                    json!({"account_id": account_id, "notifications": notes}),
                )
            }
            ("GET", "playbook") => {
                let store = self.inner.store.lock().unwrap();
                let custom = store
                    .accounts
                    .get(account_id)
                    .and_then(|a| a.playbook.clone());
                let is_default = custom.is_none();
                let playbook = custom.unwrap_or_else(Playbook::default_template);
                let preview = playbook.preview_daily_steps(None);
                json_resp(
                    200,
                    json!({
                        "account_id": account_id,
                        "is_default": is_default,
                        "preview_steps": preview,
                        "playbook": playbook,
                    }),
                )
            }
            ("PUT", "playbook") => self.save_playbook(account_id, body),
            ("DELETE", "playbook") => self.reset_playbook(account_id),
            ("GET", "plans/farm") => json_resp(200, self.farm_plan(account_id)),
            ("POST", "sync/depot") => match self.sync_depot(account_id) {
                Ok(val) => json_resp(200, val),
                Err(err) => json_resp(502, json!({"error": err.to_string()})),
            },
            ("POST", "sync/operbox") => match self.sync_operbox(account_id) {
                Ok(val) => json_resp(200, val),
                Err(err) => json_resp(502, json!({"error": err.to_string()})),
            },
            ("POST", "runs/daily") => match self.run_daily(account_id) {
                Ok(val) => json_resp(200, val),
                Err(err) => json_resp(502, json!({"error": err.to_string()})),
            },
            _ => {
                if method == "POST"
                    && let Some(key) = sub
                        .strip_prefix("notifications/")
                        .and_then(|s| s.strip_suffix("/ack"))
                {
                    return self.ack_notification(account_id, key);
                }
                json_resp(404, json!({"error": "not found"}))
            }
        }
    }

    fn api_overview(&self) -> (u16, &'static str, Vec<u8>) {
        let store = self.inner.store.lock().unwrap();
        let pending_notifications: usize = store
            .accounts
            .values()
            .flat_map(|a| a.notifications.iter())
            .filter(|n| !n.acked)
            .count();
        json_resp(
            200,
            json!({
                "version": env!("CARGO_PKG_VERSION"),
                "mcp_url": self.inner.config.mcp_url,
                "device_id": self.inner.config.device_id,
                "account_count": store.accounts.len(),
                "run_count": store.runs.len(),
                "pending_notifications": pending_notifications,
            }),
        )
    }

    fn api_accounts(&self) -> (u16, &'static str, Vec<u8>) {
        let store = self.inner.store.lock().unwrap();
        let list: Vec<Value> = store
            .accounts
            .values()
            .map(|a| {
                json!({
                    "account_id": a.account_id,
                    "depot_synced_at_ms": a.depot_synced_at_ms,
                    "operbox_synced_at_ms": a.operbox_synced_at_ms,
                    "pending_drops_count": a.pending_drops.len(),
                    "pending_notifications": a.notifications.iter().filter(|n| !n.acked).count(),
                })
            })
            .collect();
        json_resp(200, json!({"accounts": list}))
    }

    fn api_runs(&self) -> (u16, &'static str, Vec<u8>) {
        let store = self.inner.store.lock().unwrap();
        let mut runs = store.runs.clone();
        runs.reverse();
        json_resp(200, json!({"runs": runs}))
    }

    fn ack_notification(&self, account_id: &str, key: &str) -> (u16, &'static str, Vec<u8>) {
        let mut store = self.inner.store.lock().unwrap();
        let Some(acct) = store.accounts.get_mut(account_id) else {
            return json_resp(404, json!({"error": "account not found"}));
        };
        let Some(item) = acct.notifications.iter_mut().find(|n| n.dedupe_key == key) else {
            return json_resp(404, json!({"error": "notification not found"}));
        };
        item.acked = true;
        if let Err(err) = self.save_locked(&store) {
            return json_resp(500, json!({"error": err.to_string()}));
        }
        self.publish_event(
            "notification.updated",
            json!({"account_id": account_id, "dedupe_key": key, "acked": true}),
        );
        json_resp(200, json!({"ok": true, "dedupe_key": key, "acked": true}))
    }

    fn sync_penguin(&self) -> Result<Value> {
        let snapshot = fetch_matrix(DEFAULT_MATRIX_URL)?;
        let synced_at_ms = SystemClock.now_ms();
        let entry_count = snapshot.matrix.len();
        let cached = json!({
            "synced_at_ms": synced_at_ms,
            "matrix": snapshot.matrix,
        });
        let path = self.inner.config.data_dir.join("penguin_matrix.json");
        atomic_write(&path, &serde_json::to_vec(&cached)?)?;
        let payload = json!({
            "synced_at_ms": synced_at_ms,
            "entry_count": entry_count,
        });
        self.publish_event("penguin.synced", payload.clone());
        Ok(payload)
    }

    fn load_penguin_cache(&self) -> Option<(u64, MatrixSnapshot)> {
        let path = self.inner.config.data_dir.join("penguin_matrix.json");
        let bytes = fs::read(path).ok()?;
        let val: Value = serde_json::from_slice(&bytes).ok()?;
        let synced_at_ms = val.get("synced_at_ms").and_then(Value::as_u64).unwrap_or(0);
        let matrix = val.get("matrix")?.clone();
        let snapshot: MatrixSnapshot = serde_json::from_value(json!({ "matrix": matrix })).ok()?;
        Some((synced_at_ms, snapshot))
    }

    fn rank_penguin(
        &self,
        item_id: &str,
        min_samples: u64,
    ) -> (Option<u64>, Vec<crate::penguin::StageEfficiency>) {
        let Some((synced_at_ms, snapshot)) = self.load_penguin_cache() else {
            return (None, Vec::new());
        };
        let ranked = rank_stages_for_item(&snapshot, item_id, &default_ap_costs(), min_samples);
        (Some(synced_at_ms), ranked)
    }

    pub(crate) fn farm_plan(&self, account_id: &str) -> Value {
        let (playbook, effective_stock, unbuilt_6star, has_unmaxed_1star) = {
            let store = self.inner.store.lock().unwrap();
            let acct = store.accounts.get(account_id);
            let pb = acct
                .and_then(|a| a.playbook.clone())
                .unwrap_or_else(Playbook::default_template);
            let mut stock = acct
                .and_then(|a| a.depot.as_ref())
                .map(|d| d.material_items())
                .unwrap_or_default();
            if let Some(a) = acct {
                for (k, v) in &a.pending_drops {
                    *stock.entry(k.clone()).or_insert(0) += v;
                }
            }
            let unbuilt_6 = acct
                .and_then(|a| a.operbox.as_ref())
                .map(|b| {
                    b.own_opers
                        .iter()
                        .filter(|o| o.rarity == 6 && (o.elite, o.level) < (2, 20))
                        .count()
                })
                .unwrap_or(0);
            let unmaxed_1 = acct
                .and_then(|a| a.operbox.as_ref())
                .map(OperBoxSnapshot::has_unmaxed_1star);
            (pb, stock, unbuilt_6, unmaxed_1)
        };
        let (penguin_synced_at_ms, top_rock_stages) = self.rank_penguin("30012", 500);
        let (recommended_stage, reason) = if let Some(ev) = playbook
            .farming
            .event_stage
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            (Some(ev.trim().to_owned()), "event_stage")
        } else if unbuilt_6star > 0 && playbook.farming.prefer_chips_off_event {
            (playbook.effective_stage(None), "unbuilt_6star_check_chips")
        } else {
            (playbook.effective_stage(None), "playbook_default")
        };
        json!({
            "account_id": account_id,
            "recommended_stage": recommended_stage,
            "reason": reason,
            "unbuilt_6star_count": unbuilt_6star,
            "has_unmaxed_1star": has_unmaxed_1star,
            "effective_material_count": effective_stock.len(),
            "rock_stock_30012": effective_stock.get("30012").copied().unwrap_or(0),
            "penguin_synced_at_ms": penguin_synced_at_ms,
            "top_rock_stages": top_rock_stages.into_iter().take(5).collect::<Vec<_>>(),
        })
    }

    pub(crate) fn status_summary(&self, account_id: &str) -> Value {
        let store = self.inner.store.lock().unwrap();
        let acct = store.accounts.get(account_id);
        let box_snap = acct.and_then(|a| a.operbox.as_ref());
        let depot_snap = acct.and_then(|a| a.depot.as_ref());
        json!({
            "account_id": account_id,
            "depot_synced_at_ms": acct.and_then(|a| a.depot_synced_at_ms),
            "material_count": depot_snap.map_or(0, |d| d.material_items().len()),
            "pending_drops": acct.map(|a| a.pending_drops.clone()).unwrap_or_default(),
            "operbox_synced_at_ms": acct.and_then(|a| a.operbox_synced_at_ms),
            "all_opers_count": box_snap.map_or(0, |b| b.all_opers.len()),
            "owned_opers_count": box_snap.map_or(0, |b| b.own_opers.len()),
            "has_unmaxed_1star": box_snap.map(OperBoxSnapshot::has_unmaxed_1star),
            "last_run": store.runs.last().cloned(),
        })
    }

    pub(crate) fn playbook_summary(&self, account_id: &str) -> Value {
        let store = self.inner.store.lock().unwrap();
        let custom = store
            .accounts
            .get(account_id)
            .and_then(|a| a.playbook.clone());
        let is_default = custom.is_none();
        let pb = custom.unwrap_or_else(Playbook::default_template);
        json!({
            "is_default": is_default,
            "preview_steps": pb.preview_daily_steps(None),
            "playbook": pb,
        })
    }

    pub(crate) fn apply_playbook(&self, account_id: &str, playbook: Playbook) -> Result<Value> {
        playbook.validate()?;
        let preview = playbook.preview_daily_steps(None);
        let mut store = self.inner.store.lock().unwrap();
        let acct = store
            .accounts
            .entry(account_id.to_owned())
            .or_insert_with(|| AccountState::new(account_id));
        acct.playbook = Some(playbook.clone());
        self.save_locked(&store)?;
        drop(store);
        self.publish_event(
            "playbook.updated",
            json!({"account_id": account_id, "preview_steps": preview}),
        );
        Ok(json!({
            "account_id": account_id,
            "is_default": false,
            "preview_steps": preview,
            "playbook": playbook,
        }))
    }

    fn save_config(&self, body: &[u8]) -> (u16, &'static str, Vec<u8>) {
        let Ok(value) = serde_json::from_slice::<Value>(body) else {
            return json_resp(400, json!({"error": "配置 JSON 无效"}));
        };
        let mut store = self.inner.store.lock().unwrap();
        if let Some(base_url) = value.get("base_url").and_then(Value::as_str) {
            store.llm.base_url = base_url.trim().to_owned();
        }
        if let Some(model) = value.get("model").and_then(Value::as_str) {
            store.llm.model = model.trim().to_owned();
        }
        if let Some(api_key) = value.get("api_key") {
            match api_key {
                Value::Null => store.llm.api_key = None,
                Value::String(s) if s.trim().is_empty() => store.llm.api_key = None,
                Value::String(s) => store.llm.api_key = Some(s.trim().to_owned()),
                _ => return json_resp(400, json!({"error": "api_key 必须为字符串或 null"})),
            }
        }
        if let Err(err) = self.save_locked(&store) {
            return json_resp(500, json!({"error": err.to_string()}));
        }
        json_resp(200, json!({ "llm": store.llm.redacted() }))
    }

    fn handle_chat(&self, account_id: &str, body: &[u8]) -> (u16, &'static str, Vec<u8>) {
        #[derive(Deserialize)]
        struct ChatReq {
            messages: Vec<ChatMessage>,
        }
        let Ok(req) = serde_json::from_slice::<ChatReq>(body) else {
            return json_resp(400, json!({"error": "请求体必须包含 messages 数组"}));
        };
        let llm_cfg = self.inner.store.lock().unwrap().llm.clone();
        match run_chat(self, account_id, &req.messages, &llm_cfg) {
            Ok(reply) => json_resp(200, serde_json::to_value(reply).unwrap()),
            Err(err) => json_resp(502, json!({"error": err.to_string()})),
        }
    }

    pub(crate) fn sync_depot(&self, account_id: &str) -> Result<Value> {
        let events = self.run_readonly_mcp_task("Depot", json!({}))?;
        let depot = parse_depot_events(&events)?;
        let now = SystemClock.now_ms();
        let material_count = depot.material_items().len();
        let mut store = self.inner.store.lock().unwrap();
        let acct = store
            .accounts
            .entry(account_id.to_owned())
            .or_insert_with(|| AccountState::new(account_id));
        acct.depot = Some(depot);
        acct.depot_synced_at_ms = Some(now);
        acct.pending_drops.clear();
        self.save_locked(&store)?;
        drop(store);
        let payload = json!({
            "account_id": account_id,
            "kind": "depot",
            "synced_at_ms": now,
            "material_count": material_count,
        });
        self.publish_event("account.synced", payload.clone());
        Ok(payload)
    }

    pub(crate) fn sync_operbox(&self, account_id: &str) -> Result<Value> {
        let events = self.run_readonly_mcp_task("OperBox", json!({}))?;
        let operbox = parse_operbox_events(&events)?;
        let now = SystemClock.now_ms();
        let all_count = operbox.all_opers.len();
        let owned_count = operbox.own_opers.len();
        let has_unmaxed_1star = operbox.has_unmaxed_1star();
        let mut store = self.inner.store.lock().unwrap();
        let acct = store
            .accounts
            .entry(account_id.to_owned())
            .or_insert_with(|| AccountState::new(account_id));
        acct.operbox = Some(operbox);
        acct.operbox_synced_at_ms = Some(now);
        self.save_locked(&store)?;
        drop(store);
        let payload = json!({
            "account_id": account_id,
            "kind": "operbox",
            "synced_at_ms": now,
            "all_count": all_count,
            "owned_count": owned_count,
            "has_unmaxed_1star": has_unmaxed_1star,
        });
        self.publish_event("account.synced", payload.clone());
        Ok(payload)
    }

    fn save_playbook(&self, account_id: &str, body: &[u8]) -> (u16, &'static str, Vec<u8>) {
        let playbook: Playbook = match serde_json::from_slice(body) {
            Ok(pb) => pb,
            Err(err) => {
                return json_resp(400, json!({"error": format!("Playbook JSON 无效：{err}")}));
            }
        };
        if let Err(err) = playbook.validate() {
            return json_resp(400, json!({"error": err.to_string()}));
        }
        let preview = playbook.preview_daily_steps(None);
        let mut store = self.inner.store.lock().unwrap();
        let acct = store
            .accounts
            .entry(account_id.to_owned())
            .or_insert_with(|| AccountState::new(account_id));
        acct.playbook = Some(playbook.clone());
        if let Err(err) = self.save_locked(&store) {
            return json_resp(500, json!({"error": err.to_string()}));
        }
        drop(store);
        self.publish_event(
            "playbook.updated",
            json!({"account_id": account_id, "preview_steps": preview}),
        );
        json_resp(
            200,
            json!({
                "account_id": account_id,
                "is_default": false,
                "preview_steps": preview,
                "playbook": playbook,
            }),
        )
    }

    fn reset_playbook(&self, account_id: &str) -> (u16, &'static str, Vec<u8>) {
        let mut store = self.inner.store.lock().unwrap();
        if let Some(acct) = store.accounts.get_mut(account_id) {
            acct.playbook = None;
            if let Err(err) = self.save_locked(&store) {
                return json_resp(500, json!({"error": err.to_string()}));
            }
        }
        drop(store);
        let playbook = Playbook::default_template();
        let preview = playbook.preview_daily_steps(None);
        self.publish_event(
            "playbook.updated",
            json!({"account_id": account_id, "preview_steps": preview, "reset": true}),
        );
        json_resp(
            200,
            json!({
                "account_id": account_id,
                "is_default": true,
                "preview_steps": preview,
                "playbook": playbook,
            }),
        )
    }

    pub(crate) fn run_daily(&self, account_id: &str) -> Result<Value> {
        let playbook = self
            .inner
            .store
            .lock()
            .unwrap()
            .accounts
            .get(account_id)
            .and_then(|a| a.playbook.clone())
            .unwrap_or_else(Playbook::default_template);
        let tasks = playbook.build_daily_tasks(None);
        let mut client = McpClient::new(
            self.inner.config.mcp_url.clone(),
            self.inner.config.mcp_token.clone(),
        )?;
        let opts = DailyOptions {
            device_id: self.inner.config.device_id.clone(),
            ..Default::default()
        };
        let report = run_guarded_daily_with_tasks(&mut client, &opts, tasks)?;
        let now = SystemClock.now_ms();
        let record = RunRecord {
            account_id: account_id.to_owned(),
            kind: "daily".into(),
            outcome: report.outcome.into(),
            job_id: Some(report.job_id.clone()),
            events_count: report.events_count,
            cancelled_on_stall: report.cancelled_on_stall,
            finished_at_ms: now,
            stagedrops_totals: report.stagedrops_totals.clone(),
        };
        let mut store = self.inner.store.lock().unwrap();
        let acct = store
            .accounts
            .entry(account_id.to_owned())
            .or_insert_with(|| AccountState::new(account_id));
        for (item_id, qty) in &report.stagedrops_totals {
            *acct.pending_drops.entry(item_id.clone()).or_insert(0) += qty;
        }
        store.runs.push(record.clone());
        while store.runs.len() > MAX_RUNS {
            store.runs.remove(0);
        }
        self.save_locked(&store)?;
        drop(store);
        let payload = serde_json::to_value(record)?;
        self.publish_event("run.updated", payload.clone());
        Ok(payload)
    }

    fn run_readonly_mcp_task(&self, task_type: &str, params: Value) -> Result<Vec<Value>> {
        let mut client = McpClient::new(
            self.inner.config.mcp_url.clone(),
            self.inner.config.mcp_token.clone(),
        )?;
        client.initialize()?;
        client.connect(&self.inner.config.device_id)?;
        let key = format!(
            "harness-sync-{}-{}",
            task_type.to_ascii_lowercase(),
            SystemClock.now_ms()
        );
        let submitted = client.submit_job(
            &self.inner.config.device_id,
            &key,
            json!([{"type": task_type, "params": params}]),
        )?;
        let job_id = submitted
            .get("job_id")
            .and_then(Value::as_str)
            .ok_or("maa_submit_job 缺少 job_id")?;

        let mut cursor = 0u64;
        let mut events = Vec::new();
        for _ in 0..180 {
            let job = client.get_job(job_id)?;
            let state = job
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let page = client.get_job_events(job_id, cursor, 500)?;
            if let Some(batch) = page.get("events").and_then(Value::as_array) {
                events.extend(batch.iter().cloned());
            }
            if let Some(next) = page.get("next_cursor").and_then(Value::as_u64) {
                cursor = next;
            }
            if state == "succeeded" {
                return Ok(events);
            }
            if matches!(state, "failed" | "cancelled" | "unknown") {
                return Err(format!("{task_type} 任务失败：{state}").into());
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Err(format!("{task_type} 任务超时").into())
    }

    fn authorized(&self, headers: &[(String, String)]) -> bool {
        let Some(expected) = self.inner.config.token.as_deref() else {
            return true;
        };
        let got = header(headers, "authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim);
        got == Some(expected)
    }
}

/// Parse an IPv4 CIDR string such as `192.168.193.0/24`.
pub fn parse_ipv4_cidr(raw: &str) -> std::result::Result<(Ipv4Addr, u8), String> {
    let (addr, prefix) = raw
        .split_once('/')
        .ok_or_else(|| format!("无效 CIDR（期望 a.b.c.d/prefix）：{raw}"))?;
    let ip: Ipv4Addr = addr
        .parse()
        .map_err(|_| format!("CIDR 中 IPv4 地址无效：{raw}"))?;
    let bits: u8 = prefix
        .parse()
        .map_err(|_| format!("CIDR 前缀长度无效：{raw}"))?;
    if bits > 32 {
        return Err(format!("CIDR 前缀长度超出 0..=32：{raw}"));
    }
    Ok((ip, bits))
}

fn ip_allowed(peer: IpAddr, cidrs: &[(Ipv4Addr, u8)]) -> bool {
    if cidrs.is_empty() || peer.is_loopback() {
        return true;
    }
    let ip = match peer {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4,
            None => return false,
        },
    };
    let ip_bits = u32::from(ip);
    cidrs.iter().any(|&(net, prefix)| {
        if prefix == 0 {
            return true;
        }
        let mask = !0u32 << (32 - prefix);
        (ip_bits & mask) == (u32::from(net) & mask)
    })
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key && !v.is_empty()).then_some(v)
    })
}

fn origin_allowed(headers: &[(String, String)]) -> bool {
    let Some(origin) = header(headers, "origin") else {
        return true;
    };
    let Some(host) = header(headers, "host") else {
        return false;
    };
    let origin_host = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .unwrap_or(origin);
    origin_host.eq_ignore_ascii_case(host)
}

fn json_resp(status: u16, value: Value) -> (u16, &'static str, Vec<u8>) {
    (status, "application/json", value.to_string().into_bytes())
}

pub fn serve(listener: TcpListener, server: HarnessServer) -> io::Result<()> {
    for stream in listener.incoming() {
        let stream = stream?;
        let server = server.clone();
        std::thread::spawn(move || {
            let _ = handle_conn(stream, &server);
        });
    }
    Ok(())
}

fn handle_conn(mut stream: TcpStream, server: &HarnessServer) -> io::Result<()> {
    if !server.inner.config.allowed_cidrs.is_empty() {
        let allowed = stream
            .peer_addr()
            .is_ok_and(|addr| ip_allowed(addr.ip(), &server.inner.config.allowed_cidrs));
        if !allowed {
            return write_http(
                &mut stream,
                403,
                "application/json",
                br#"{"error":"client IP not in allowed_cidrs"}"#,
            );
        }
    }
    let Some((method, path, headers, body)) = read_request(&mut stream)? else {
        return Ok(());
    };
    let (route, _) = path.split_once('?').unwrap_or((path.as_str(), ""));
    if method == "GET" && route == "/events" {
        return handle_sse(&mut stream, server, &headers);
    }
    let (status, content_type, resp_body) = server.handle(&method, &path, &headers, &body);
    write_http(&mut stream, status, content_type, &resp_body)
}

fn handle_sse(
    stream: &mut TcpStream,
    server: &HarnessServer,
    headers: &[(String, String)],
) -> io::Result<()> {
    if !server.authorized(headers) {
        return write_http(
            stream,
            401,
            "application/json",
            br#"{"error":"unauthorized"}"#,
        );
    }
    let mut last_seq = header(headers, "last-event-id")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or_else(|| server.inner.events.latest_seq());
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
    stream.write_all(head.as_bytes())?;
    write_sse(
        stream,
        Some(last_seq),
        "connected",
        &json!({"latest_seq": server.inner.events.latest_seq()}),
    )?;
    loop {
        match server.inner.events.wait_after(last_seq, SSE_HEARTBEAT) {
            WaitEvents::Events(events) => {
                for ev in events {
                    last_seq = ev.seq;
                    write_sse(
                        stream,
                        Some(ev.seq),
                        ev.kind,
                        &json!({"seq": ev.seq, "ts_ms": ev.ts_ms, "data": ev.data}),
                    )?;
                }
            }
            WaitEvents::Resync { latest_seq } => {
                last_seq = latest_seq;
                write_sse(
                    stream,
                    Some(latest_seq),
                    "resync",
                    &json!({"latest_seq": latest_seq}),
                )?;
            }
            WaitEvents::Heartbeat => {
                stream.write_all(b": ping\n\n")?;
                stream.flush()?;
            }
        }
    }
}

fn write_sse(stream: &mut TcpStream, id: Option<u64>, event: &str, data: &Value) -> io::Result<()> {
    let mut frame = String::new();
    if let Some(seq) = id {
        frame.push_str(&format!("id: {seq}\n"));
    }
    frame.push_str(&format!("event: {event}\ndata: {data}\n\n"));
    stream.write_all(frame.as_bytes())?;
    stream.flush()
}

type ParsedRequest = (String, String, Vec<(String, String)>, Vec<u8>);

fn read_request(stream: &mut TcpStream) -> io::Result<Option<ParsedRequest>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 64 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "headers too large",
            ));
        }
    };
    let text = String::from_utf8_lossy(&buf[..end]).to_string();
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let path = parts.next().unwrap_or("").to_owned();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    let content_length = header(&headers, "content-length")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0)
        .min(1024 * 1024);
    let body_start = end + 4;
    while buf.len() < body_start + content_length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = buf[body_start..(body_start + content_length).min(buf.len())].to_vec();
    Ok(Some((method, path, headers, body)))
}

fn write_http(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}
