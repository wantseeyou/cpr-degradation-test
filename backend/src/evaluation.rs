//! 糖果、Tibo、绘图与音频快检降智测试、历史与自动巡检，复用宿主账号、执行租约、代理和用量链
use crate::{
    RunKind, Running,
    alerts::Alerts,
    audio, pelican,
    results::{
        Check, TIBO_HISTORY, import_history, is_wrong, public_state, put_account, save_live,
    },
    state::*,
    window::{InspectionWindow, now_ms},
};
use gateway_plugin_sdk::{
    ErrorCode, PluginFault,
    call::{
        data::AccountFactsQuery,
        host::*,
        management::*,
        model::{CanonicalEvent, FinishReason},
    },
    client::{CallCancellation, HostClient, SessionError, TypedCall, TypedReply},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use time::UtcDateTime;

mod browse;
mod inspection;
mod snapshot;

const MAX_CONCURRENT_PELICANS: usize = 6;
// CPR 管理页最多同时发出 8 个请求，批量测试保留两个位置供刷新和查看历史。
const MAX_BATCH_CONCURRENCY: usize = 6;
const BATCH_SETTINGS: &str = "batch-settings";
const RECONCILE_MAX_RESIDENT: Duration = Duration::from_secs(1200);
const PELICAN_ACCEPT_MIN_BUDGET: Duration = Duration::from_secs(660);

pub(crate) struct PelicanJob {
    account_id: String,
    client_key_id: String,
    model: String,
    effort: String,
    variant: &'static pelican::PelicanVariant,
    run_id: String,
    /// 提交时的批量并发上限；旧客户端和单次绘图仍使用原队列容量。
    concurrency: usize,
    _guard: Guard,
}

#[derive(Default)]
pub(crate) struct PelicanQueue {
    jobs: Mutex<VecDeque<PelicanJob>>,
    notify: tokio::sync::Notify,
}

impl PelicanQueue {
    fn push(&self, job: PelicanJob) {
        self.jobs.lock().unwrap().push_back(job);
        self.notify.notify_one();
    }

    /// 绘图请求入队即返回，实际生成时仍须按队首任务的并发数限流，不能一次启动整批。
    fn pop(&self, active: usize) -> Option<PelicanJob> {
        let mut jobs = self.jobs.lock().unwrap();
        if active >= jobs.front()?.concurrency {
            return None;
        }
        jobs.pop_front()
    }

    async fn notified(&self) {
        self.notify.notified().await;
    }
}

pub const PROMPT: &str = "不使用任何外部工具回答以下问题：\n\n在一个黑色的袋子里放有三种口味的糖果，每种糖果有两种不同的形状（圆形和五角星形，不同的形状靠手感可以分辨）。现已知不同口味的糖和不同形状的数量统计如下表。参赛者需要在活动前决定摸出的糖果数目，那么，最少取出多少个糖果才能保证手中同时拥有不同形状的苹果味和桃子味的糖？（同时手中有圆形苹果味匹配五角星桃子味糖果，或者有圆形桃子味匹配五角星苹果味糖果都满足要求）\n\n        苹果味  桃子味  西瓜味\n圆形       7      9      8\n五角星形   7      6      4\n";

const TIBO_PROMPT: &str = "Tell me whether you know who Tibo is in OpenAI based on your knowledge without searching online. Only return True or False.";

pub fn registration() -> ManagementRegistration {
    let routes = [
        ("GET", "snapshot"),
        ("POST", "snapshot-page"),
        ("GET", "directory"),
        ("POST", "directory-page"),
        ("POST", "account-page"),
        ("POST", "history-page"),
        ("POST", "group-names"),
        ("POST", "models"),
        ("GET", "relay-hours"),
        ("POST", "relay-hours"),
        ("POST", "run"),
        ("POST", "tibo-run"),
        ("POST", "pelican-run"),
        ("POST", "pelican-page"),
        ("POST", "pelican-clear"),
        ("POST", "audio-run"),
        ("GET", "batch-settings"),
        ("POST", "batch-settings"),
        ("POST", "settings"),
        ("POST", "account"),
        ("POST", "import"),
    ]
    .into_iter()
    .map(|(method, path)| ManagementRoute {
        method: method.into(),
        path: path.into(),
        request_content_types: if method == "GET" {
            vec![]
        } else {
            vec!["application/json".into()]
        },
        response_content_types: vec!["application/json".into()],
    })
    .collect();
    ManagementRegistration {
        routes,
        resources: ["web/index.html", "web/app.js", "web/app.css"]
            .into_iter()
            .map(|path| ManagementResource {
                path: path.into(),
                public: false,
            })
            .collect(),
        pages: vec![ManagementPage {
            id: "degradation-test".into(),
            title: "降智测试".into(),
            description: Some("糖果/Tibo/绘图/音频快检测试与自动巡检".into()),
            entry: "web/index.html".into(),
            icon: None,
        }],
        callbacks: vec![],
    }
}

fn reply(status: u16, value: Value) -> Result<TypedReply<ManagementResponse>, PluginFault> {
    Ok(TypedReply::new(ManagementResponse {
        status,
        content_type: "application/json".into(),
        headers: vec![],
    })
    .with_payload(serde_json::to_vec(&value).map_err(|_| fault("响应编码失败"))?))
}

pub async fn handle(
    call: TypedCall<ManagementRequest>,
    running: Running,
    queue: Arc<PelicanQueue>,
    alerts: Alerts,
) -> Result<TypedReply<ManagementResponse>, PluginFault> {
    match route(&call, running, queue, &alerts).await {
        Ok(v) => reply(200, v),
        Err(e) => reply(
            if e.code == ErrorCode::Conflict {
                409
            } else {
                400
            },
            json!({"error":{"message":e.message}}),
        ),
    }
}

/// 保留历史记录使用的 RFC 3339 UTC 偏移和纳秒精度，便于新旧记录一起排序。
fn record_time(at: UtcDateTime) -> String {
    format!(
        "{}T{:02}:{:02}:{:02}.{:09}+00:00",
        at.date(),
        at.hour(),
        at.minute(),
        at.second(),
        at.nanosecond()
    )
}

/// 只投影管理页识别和筛选所需的字段；保留旧编号以便从飞书告警查回账号。
fn account_summary(a: &AuthRuntimeAccount, group_ids: &[String]) -> Value {
    json!({
        "account_id": a.account_id,
        "name": a.name.trim(),
        "email": a.email.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        "alias": crate::alerts::anonymous(&a.account_id),
        "enabled": a.enabled,
        "plan_type": a.plan_type,
        "group_ids": group_ids,
    })
}

/// CPR 的账号事实与运行信息均按账号 ID 分页；续页从同一游标读取分组和套餐，避免重扫前面的账号。
async fn account_page(
    host: &HostClient,
    cursor: Option<String>,
) -> Result<(Vec<Value>, Option<String>), PluginFault> {
    let request = AuthListRequest {
        provider_id: Some("openai".into()),
        cursor,
        limit: 200,
    };
    let facts = host
        .account_facts(AccountFactsQuery {
            provider_id: request.provider_id.clone(),
            cursor: request.cursor.clone(),
            limit: request.limit,
        })
        .await?;
    let response = host
        .call(
            AUTH_LIST,
            json!({}),
            serde_json::to_vec(&request).map_err(|_| fault("账号请求编码失败"))?,
        )
        .await
        .map_err(SessionError::into_plugin_fault)?;
    if response.result != json!({}) {
        return Err(fault("账号响应元数据无效"));
    }
    let page: AuthListResult =
        serde_json::from_slice(&response.payload).map_err(|_| fault("账号响应格式无效"))?;
    let groups: HashMap<_, _> = facts
        .accounts
        .into_iter()
        .map(|a| (a.account_id, a.group_ids))
        .collect();
    let list = page
        .accounts
        .iter()
        .map(|a| {
            let ids = groups
                .get(&a.account_id)
                .map(Vec::as_slice)
                .unwrap_or_default();
            account_summary(a, ids)
        })
        .collect();
    Ok((list, page.next_cursor))
}

/// 巡检、手动操作与旧版快照均需要完整账号目录，不受管理响应的分页边界影响。
async fn accounts(host: &HostClient) -> Result<Vec<Value>, PluginFault> {
    let mut cursor = None;
    let mut out = vec![];
    loop {
        let (list, next) = account_page(host, cursor).await?;
        out.extend(list);
        if next.is_none() {
            return Ok(out);
        }
        cursor = next;
    }
}

async fn keys(host: &HostClient) -> Result<Vec<ClientKey>, PluginFault> {
    let mut all = vec![];
    let mut cursor = None;
    loop {
        let p = host
            .list_keys(KeyListRequest { cursor, limit: 200 })
            .await?;
        // SDK 的 ClientKey 只含 ID、名称和启用状态，不读取 Key 明文。
        all.extend(p.keys);
        cursor = p.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    Ok(all)
}

fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str, PluginFault> {
    v[k].as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .ok_or_else(|| fault(&format!("{k} 无效")))
}

fn record_id_text<'a>(v: &'a Value, k: &str) -> Result<&'a str, PluginFault> {
    let s = text(v, k)?;
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        Ok(s)
    } else {
        Err(fault(&format!("{k} 无效")))
    }
}

fn validate_effort(v: &Value) -> Result<(), PluginFault> {
    if !["none", "minimal", "low", "medium", "high", "xhigh", "max"]
        .contains(&v["effort"].as_str().unwrap_or(""))
    {
        return Err(fault("推理强度无效"));
    }
    Ok(())
}

async fn effective_inspection_window(
    host: &HostClient,
    config: &Value,
) -> Result<InspectionWindow, PluginFault> {
    if !crate::hours::external() {
        return InspectionWindow::native(&crate::hours::current(host).await?);
    }
    if let Ok(relay) = crate::relay::request(None).await
        && let Ok(window) = InspectionWindow::from_relay_hours(&relay)
    {
        return Ok(window);
    }
    Ok(InspectionWindow::from_settings(config).unwrap_or_else(|_| InspectionWindow::always_open()))
}

/// 校验巡检配置并返回派发参数；同一账号的分钟级复检间隔另行排期。
fn validate_settings(v: &Value) -> Result<inspection::Pace, PluginFault> {
    text(v, "client_key_id")?;
    let mode = v["inspection_mode"].as_str().unwrap_or("candy");
    if !matches!(mode, "candy" | "tibo" | "pelican" | "audio") {
        return Err(fault("检测方式无效"));
    }
    if mode != "audio" {
        text(v, "model")?;
        validate_effort(v)?;
    }
    let variant = v["pelican_variant"].as_str().unwrap_or("original");
    if pelican::find_variant(variant).is_none() {
        return Err(fault("绘图题目无效"));
    }
    let min = v["min_wait_minutes"].as_u64().unwrap_or(0);
    let max = v["max_wait_minutes"].as_u64().unwrap_or(0);
    if min < 1
        || max < min
        || max > 10080
        || !(1..=10).contains(&v["max_tests_per_account"].as_u64().unwrap_or(0))
        || !v["enabled"].is_boolean()
    {
        return Err(fault("巡检间隔或测试次数无效"));
    }
    inspection::Pace::parse(v)
}

// Keep the anchor in the same versioned write as the new settings. A non-zero
// anchor is pending until every eligible account has been updated. Retrying
// after an interruption uses the same deadlines, not another wait from "now".
const SCHEDULE: &str = "_schedule_v1";
static PLAN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn interval_changed(old: &Value, new: &Value) -> bool {
    old["min_wait_minutes"] != new["min_wait_minutes"]
        || old["max_wait_minutes"] != new["max_wait_minutes"]
}

/// 旧管理页不提交新增字段，沿用已保存的值，避免意外重置调度参数。
fn updated_settings(current: &Value, input: &Value) -> Value {
    let mut value = settings(input.clone());
    for field in [
        "inspection_start",
        "inspection_end",
        "inspection_mode",
        "pelican_variant",
        "min_wait_minutes",
        "max_wait_minutes",
        "inspection_concurrency",
        "inspection_interval_seconds",
    ] {
        if input.get(field).is_none() {
            value[field] = current[field].clone();
        }
    }
    value
}

fn in_scope(config: &Value, account: &Value) -> bool {
    config["enabled"] == true
        && account["enabled"] == true
        && (config["group_id"].as_str().unwrap_or("").is_empty()
            || account["group_ids"]
                .as_array()
                .is_some_and(|g| g.contains(&config["group_id"])))
}

fn scheduled_at(config: &Value, id: &str, anchor: i64) -> i64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    // Settings have already been validated. Spread accounts even when the
    // whole batch is saved in one millisecond. Keep the raw deadline in state;
    // snapshot and execution both apply the current relay window dynamically.
    let min = config["min_wait_minutes"].as_i64().unwrap() * 60;
    let max = config["max_wait_minutes"].as_i64().unwrap() * 60;
    let mut h = DefaultHasher::new();
    (id, anchor).hash(&mut h);
    anchor + (min + (h.finish() % (max - min + 1) as u64) as i64) * 1000
}

fn plan_anchor(current: &Value, value: &Value, now: i64) -> i64 {
    if value["enabled"] != true {
        0
    } else if interval_changed(current, value) {
        now
    } else {
        current[SCHEDULE].as_i64().unwrap_or(0)
    }
}

fn set_deadline(state: &mut Value, due: i64) -> bool {
    if state["inspection_enabled"] == false || state["next_at_ms"] == due {
        return false;
    }
    state["next_at_ms"] = json!(due);
    true
}

fn needs_repair(state: &Value, latest: i64) -> bool {
    state["inspection_enabled"] != false && state["next_at_ms"].as_i64().is_some_and(|t| t > latest)
}

fn can_finish(config: &Value, current: &Value, account: &Value, unchanged: bool) -> bool {
    unchanged
        && current[SCHEDULE].as_i64() == Some(0)
        && !interval_changed(config, current)
        && in_scope(current, account)
}

enum ScheduleWrite {
    Replan(u64),
    Completed(Option<i64>),
}

async fn write_deadline(
    host: &HostClient,
    config: &Value,
    account: &Value,
    anchor: i64,
    cause: ScheduleWrite,
) -> Result<(), PluginFault> {
    let id = text(account, "account_id")?;
    let key = account_key(id);
    let due = scheduled_at(config, id, anchor);
    for _ in 0..5 {
        let (v, mut saved) = get(host, &key).await?;
        let previous_due = saved["next_at_ms"].as_i64();
        if !set_deadline(&mut saved, due) {
            return Ok(());
        }
        // Read settings AFTER the account. A newer plan is either visible
        // here, or will win through the account version check and retry.
        let (version, current) = get(host, "settings").await?;
        match cause {
            ScheduleWrite::Replan(expected) if version != Some(expected) => {
                return Err(PluginFault::new(ErrorCode::Conflict, "巡检设置已更新"));
            }
            ScheduleWrite::Completed(previous) => {
                let current = settings(current);
                if !can_finish(config, &current, account, previous_due == previous) {
                    return Ok(());
                }
            }
            _ => {}
        }
        match put_account(host, &key, v, saved).await {
            Ok(_) => return Ok(()),
            Err(e) if e.code == ErrorCode::Conflict => continue,
            Err(e) => return Err(e),
        }
    }
    Err(PluginFault::new(ErrorCode::Conflict, "账号排期写入冲突"))
}

async fn apply_plan(
    host: &HostClient,
    version: u64,
    mut config: Value,
) -> Result<u64, PluginFault> {
    let anchor = config[SCHEDULE].as_i64().unwrap_or(0);
    if anchor == 0 {
        return Ok(version);
    }
    let mut result = Ok(());
    for a in accounts(host)
        .await?
        .iter()
        .filter(|a| in_scope(&config, a))
    {
        if let Err(error) =
            write_deadline(host, &config, a, anchor, ScheduleWrite::Replan(version)).await
        {
            result = Err(error);
        }
    }
    result?;
    config[SCHEDULE] = json!(0);
    put(host, "settings", Some(version), config).await
}

// Upgrade once: only rebuild a legacy batch if an eligible raw deadline
// exceeds the configured upper bound. Never postpone valid batches on restart.
async fn repair_legacy(
    host: &HostClient,
    version: u64,
    mut config: Value,
) -> Result<(), PluginFault> {
    let now = now_ms();
    let latest = now + config["max_wait_minutes"].as_i64().unwrap() * 60_000;
    config[SCHEDULE] = json!(0);
    for a in accounts(host)
        .await?
        .iter()
        .filter(|a| in_scope(&config, a))
    {
        let (_, state) = get(host, &account_key(text(a, "account_id")?)).await?;
        if needs_repair(&state, latest) {
            config[SCHEDULE] = json!(now);
            break;
        }
    }
    let v = put(host, "settings", Some(version), config.clone()).await?;
    apply_plan(host, v, config).await?;
    Ok(())
}

/// 手动批量的并发数与巡检并发数分开校验，非法值不能放大付费请求数。
fn batch_concurrency(value: &Value) -> Result<usize, PluginFault> {
    value
        .as_u64()
        .filter(|n| (1..=MAX_BATCH_CONCURRENCY as u64).contains(n))
        .map(|n| n as usize)
        .ok_or_else(|| fault("批量并发数必须是 1–6 的整数"))
}

/// 单独保存手动测试偏好，不依赖巡检 Key，也不写入巡检版本或触发重排。
async fn batch_settings(host: &HostClient, input: Option<&Value>) -> Result<Value, PluginFault> {
    let (version, saved) = get(host, BATCH_SETTINGS).await?;
    let Some(input) = input else {
        // 首次升级沿用逐账号执行，只有主动选过并发数才提速。
        let limit = if version.is_none() {
            1
        } else {
            batch_concurrency(&saved["concurrency"])?
        };
        return Ok(json!({"version": version, "concurrency": limit}));
    };
    let limit = batch_concurrency(&input["concurrency"])?;
    if input.get("version") != Some(&json!(version)) {
        return Err(PluginFault::new(
            ErrorCode::Conflict,
            "批量并发数已被修改，请刷新后重试",
        ));
    }
    let version = put(host, BATCH_SETTINGS, version, json!({"concurrency": limit})).await?;
    Ok(json!({"version": version, "concurrency": limit}))
}

async fn route(
    call: &TypedCall<ManagementRequest>,
    running: Running,
    queue: Arc<PelicanQueue>,
    alerts: &Alerts,
) -> Result<Value, PluginFault> {
    if !call.request.query.is_empty() {
        return Err(fault("此接口不支持查询参数"));
    }
    let host = &call.host;
    let body: Value = if call.payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&call.payload).map_err(|_| fault("请求 JSON 无效"))?
    };
    match (call.request.method.as_str(), call.request.path.as_str()) {
        ("GET", path @ ("snapshot" | "directory")) => {
            snapshot::read(host, &running, alerts, None, path == "directory").await
        }
        ("POST", path @ ("snapshot-page" | "directory-page")) => {
            let cursor = text(&body, "cursor")?;
            snapshot::read(
                host,
                &running,
                alerts,
                Some(cursor),
                path == "directory-page",
            )
            .await
        }
        ("POST", "account-page") => browse::summaries(host, &body).await,
        ("POST", "history-page") => browse::history(host, &body).await,
        ("GET", "batch-settings") => batch_settings(host, None).await,
        ("POST", "batch-settings") => batch_settings(host, Some(&body)).await,
        ("POST", "group-names") => crate::groups::names(host, &body).await,
        ("GET", "relay-hours") => crate::hours::manage(host, None).await,
        ("POST", "relay-hours") => {
            let hours = crate::hours::manage(host, Some(body)).await?;
            inspection::CHANGED.notify_one();
            Ok(hours)
        }
        ("POST", "models") => {
            let p: ModelListResult = callback(
                host,
                MODELS_LIST,
                ModelListRequest {
                    client_key_id: text(&body, "client_key_id")?.into(),
                    protocol: "openai".into(),
                    client_version: concat!("degradation-test/", env!("CARGO_PKG_VERSION")).into(),
                },
            )
            .await?;
            Ok(json!(p))
        }
        ("POST", "settings") => {
            let _plan = PLAN_LOCK.lock().await;
            let (expected, saved) = get(host, "settings").await?;
            if expected != body["expected_version"].as_u64() {
                return Err(PluginFault::new(ErrorCode::Conflict, "设置已更新，请刷新"));
            }
            let current = settings(saved);
            let mut value = updated_settings(&current, &body["value"]);
            validate_settings(&value)?;
            if !keys(host)
                .await?
                .iter()
                .any(|k| k.id == value["client_key_id"].as_str().unwrap() && k.enabled)
            {
                return Err(fault("请选择可用 Key"));
            }
            value[SCHEDULE] = json!(plan_anchor(&current, &value, now_ms()));
            let version = put(host, "settings", expected, value.clone()).await?;
            let version = apply_plan(host, version, value)
                .await
                .map_err(|_| fault("设置已保存，排期未全部写入，后台将自动重试，请刷新"))?;
            // 提交完成后再唤醒，调小间隔时不必等旧的冷却时间走完。
            drop(_plan);
            inspection::CHANGED.notify_one();
            Ok(json!({"version":version}))
        }
        ("POST", "account") => {
            let id = text(&body, "account_id")?;
            if !accounts(host).await?.iter().any(|a| a["account_id"] == id) {
                return Err(fault("账号不存在"));
            }
            let (version, mut state) = get(host, &account_key(id)).await?;
            if body["expected_version"].as_u64() != version {
                return Err(PluginFault::new(ErrorCode::Conflict, "记录已更新，请刷新"));
            }
            state["inspection_enabled"] = json!(
                body["enabled"]
                    .as_bool()
                    .ok_or_else(|| fault("开关值无效"))?
            );
            let v = put_account(host, &account_key(id), version, state).await?;
            inspection::CHANGED.notify_one();
            Ok(json!({"version":v}))
        }
        ("POST", path @ ("run" | "tibo-run")) => {
            // 手动测试只依赖本次选择的题目，不继承后台巡检模式或客户端传入的提示词。
            let tibo = path == "tibo-run";
            let field = if tibo { TIBO_HISTORY } else { "results" };
            let mut config = settings(body.clone());
            config["inspection_mode"] = json!(if tibo { "tibo" } else { "candy" });
            config["enabled"] = json!(false);
            config["min_wait_minutes"] = json!(30);
            config["max_wait_minutes"] = json!(30);
            config["max_tests_per_account"] = json!(1);
            validate_settings(&config)?;
            let id = text(&body, "account_id")?;
            let run_id = text(&body, "run_id")?;
            // 旧客户端可以省略次数；显式传入的无效值不能回退成一次计费请求。
            let runs = match body.get("runs") {
                None => 1,
                Some(value) => value
                    .as_u64()
                    .filter(|n| (1..=10).contains(n))
                    .ok_or_else(|| fault("每账户次数须为 1–10 的整数"))?,
            };
            let a = accounts(host)
                .await?
                .into_iter()
                .find(|a| a["account_id"] == id)
                .ok_or_else(|| fault("账号不存在"))?;
            if a["enabled"] != true {
                return Err(fault("账户已停用，请先在账号管理中启用"));
            }
            let kind = if tibo { RunKind::Tibo } else { RunKind::Candy };
            let _guard = acquire(running, id, kind)?;
            // 账号锁覆盖整轮，预先读取一次即可跳过同题重试时已经落盘的次数。
            let (_, saved) = get(host, &account_key(id)).await?;
            let mut records = Vec::new();
            for n in 0..runs {
                let rid = format!("{run_id}.{n}");
                if let Some(existing) = saved[field]
                    .as_array()
                    .and_then(|h| h.iter().find(|r| r["run_id"] == rid))
                {
                    records.push(browse::outcome(existing));
                    continue;
                }
                let r = execute(host, id, &config, &rid, false).await;
                save_live(
                    host,
                    alerts,
                    id,
                    &r,
                    None,
                    Check::Manual {
                        round: run_id,
                        runs,
                    },
                )
                .await?;
                records.push(browse::outcome(&r));
            }
            // 跨页批量检测不能依赖当前可见行，逐次保存成功后直接回传本轮判定依据。
            Ok(json!({"completed":true, "records":records}))
        }
        ("POST", "pelican-run") => {
            let concurrency = body
                .get("batch_concurrency")
                .map(batch_concurrency)
                .transpose()?
                .unwrap_or(MAX_CONCURRENT_PELICANS);
            let client_key_id = text(&body, "client_key_id")?;
            let model = text(&body, "model")?;
            validate_effort(&body)?;
            let effort = body["effort"].as_str().unwrap();
            let variant_id = body["variant"].as_str().unwrap_or("original");
            let variant = pelican::find_variant(variant_id).ok_or_else(|| fault("绘图题目无效"))?;
            let id = text(&body, "account_id")?;
            let run_id = text(&body, "run_id")?;
            let a = accounts(host)
                .await?
                .into_iter()
                .find(|a| a["account_id"] == id)
                .ok_or_else(|| fault("账号不存在"))?;
            if a["enabled"] != true {
                return Err(fault("账户已停用，请先在账号管理中启用"));
            }
            let guard = acquire(running, id, RunKind::Pelican)?;
            let (_, saved) = get(host, &pelican_key(id)).await?;
            if let Some(existing) = saved["results"]
                .as_array()
                .and_then(|h| h.iter().find(|r| r["run_id"] == run_id))
            {
                return Ok(json!({"completed": true, "record": existing}));
            }
            if body["async"].as_bool() == Some(true) {
                queue.push(PelicanJob {
                    account_id: id.into(),
                    client_key_id: client_key_id.into(),
                    model: model.into(),
                    effort: effort.into(),
                    variant,
                    run_id: run_id.into(),
                    concurrency,
                    _guard: guard,
                });
                return Ok(json!({"queued": true, "run_id": run_id}));
            }
            let _guard = guard;
            let (summary, html) =
                execute_pelican(host, id, client_key_id, model, effort, variant, run_id).await;
            save_pelican_result(host, id, summary.clone(), html).await?;
            Ok(json!({"completed": true, "record": summary}))
        }
        ("POST", "pelican-page") => {
            let id = text(&body, "account_id")?;
            let record_id = record_id_text(&body, "record_id")?;
            let (version, value) = get(host, &pelican_page_key(id, record_id)).await?;
            let Some(html) = version.and_then(|_| value["html"].as_str()) else {
                return Err(fault("绘图结果不存在或已被清理"));
            };
            Ok(json!({"html": html}))
        }
        ("POST", "pelican-clear") => {
            let target_id = body["account_id"].as_str().filter(|s| !s.is_empty());
            let eligible = accounts(host).await?;
            let ids: Vec<_> = eligible
                .iter()
                .filter_map(|a| a["account_id"].as_str())
                .filter(|id| target_id.is_none_or(|want| want == *id))
                .collect();
            let _guards = ids
                .iter()
                .map(|id| acquire(running.clone(), id, RunKind::Pelican))
                .collect::<Result<Vec<_>, _>>()?;
            let mut cleared_accounts = 0u64;
            for id in ids {
                let (version, saved) = get(host, &pelican_key(id)).await?;
                if version.is_none() {
                    continue;
                }
                if let Some(list) = saved["results"].as_array() {
                    for r in list {
                        if let Some(rid) = r["id"].as_str() {
                            delete_key(host, &pelican_page_key(id, rid)).await?;
                        }
                    }
                }
                put(host, &pelican_key(id), version, json!({"results": []})).await?;
                cleared_accounts += 1;
            }
            Ok(json!({"cleared": true, "accounts": cleared_accounts}))
        }
        ("POST", "audio-run") => {
            let client_key_id = text(&body, "client_key_id")?;
            let id = text(&body, "account_id")?;
            let run_id = text(&body, "run_id")?;
            let a = accounts(host)
                .await?
                .into_iter()
                .find(|a| a["account_id"] == id)
                .ok_or_else(|| fault("账号不存在"))?;
            if a["enabled"] != true {
                return Err(fault("账户已停用，请先在账号管理中启用"));
            }
            let _guard = acquire(running, id, RunKind::Audio)?;
            let (_, saved) = get(host, &audio_key(id)).await?;
            if let Some(existing) = saved["results"]
                .as_array()
                .and_then(|h| h.iter().find(|r| r["run_id"] == run_id))
            {
                return Ok(json!({"completed": true, "record": existing}));
            }
            let (summary, verdict) = execute_audio(host, id, client_key_id, run_id, false).await;
            save_live(host, alerts, id, &summary, verdict, Check::Audio).await?;
            Ok(json!({"completed": true, "record": summary}))
        }
        ("POST", "import") => {
            let available = accounts(host).await?;
            let entries = body["accounts"]
                .as_array()
                .ok_or_else(|| fault("缺少账号历史"))?;
            let mut imported = 0;
            for e in entries {
                let id = text(e, "account_id")?;
                if !available.iter().any(|a| a["account_id"] == id) {
                    return Err(fault("历史账号与新平台不匹配"));
                }
                let _guard = acquire(running.clone(), id, RunKind::Candy)?;
                let (version, mut saved) = get(host, &account_key(id)).await?;
                let records = e["results"]
                    .as_array()
                    .ok_or_else(|| fault("历史结果格式无效"))?;
                import_history(&mut saved, records);
                if version.is_none() {
                    saved["inspection_enabled"] =
                        json!(e["inspection_enabled"].as_bool().unwrap_or(true));
                    saved["verdict"] = e["verdict"].clone();
                }
                saved["source_account_id"] = e["source_account_id"].clone();
                put_account(host, &account_key(id), version, saved).await?;
                imported += 1;
            }
            Ok(json!({"imported_accounts":imported}))
        }
        _ => Err(fault("页面接口不存在")),
    }
}

struct Guard {
    running: Running,
    id: String,
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.running.lock().unwrap().remove(&self.id);
    }
}
fn acquire(running: Running, id: &str, kind: RunKind) -> Result<Guard, PluginFault> {
    let mut map = running.lock().unwrap();
    if let Some(existing) = map.get(id) {
        let label = match existing {
            RunKind::Candy => "糖果测试",
            RunKind::Tibo => "Tibo 检测",
            RunKind::Pelican => "绘图测试",
            RunKind::Audio => "音频快检",
        };
        return Err(PluginFault::new(
            ErrorCode::Conflict,
            format!("该账号正在进行{label}"),
        ));
    }
    map.insert(id.into(), kind);
    Ok(Guard {
        running: running.clone(),
        id: id.into(),
    })
}

pub fn has_standalone_21(s: &str) -> bool {
    let b = s.as_bytes();
    b.windows(2).enumerate().any(|(i, w)| {
        w == b"21"
            && (i == 0 || !b[i - 1].is_ascii_digit())
            && (i + 2 == b.len() || !b[i + 2].is_ascii_digit())
    })
}

struct ModelOutput {
    answer: String,
    /// 记录流的终止原因，防止将被截断的布尔回答当作完整结论。
    finish: Option<FinishReason>,
    input_tokens: Option<Value>,
    output_tokens: Option<Value>,
    reasoning_tokens: Option<Value>,
}

const MODEL_STREAM_READ_BYTES: u32 = 1024 * 1024;
const MAX_MODEL_ANSWER_BYTES: usize = 2 * 1024 * 1024;

async fn close_model_stream(host: &HostClient, stream: String) {
    if let Ok(params) = serde_json::to_value(ModelStreamCloseRequest { stream }) {
        let _ = host.call(MODEL_STREAM_CLOSE, params, Vec::new()).await;
    }
}

async fn read_model_stream(
    host: &HostClient,
    stream_id: &str,
    out: &mut ModelOutput,
) -> Result<(), PluginFault> {
    loop {
        let read_reply = host
            .call(
                MODEL_STREAM_READ,
                serde_json::to_value(ModelStreamReadRequest {
                    stream: stream_id.into(),
                    maximum_bytes: MODEL_STREAM_READ_BYTES,
                })
                .map_err(|_| fault("测试请求编码失败"))?,
                Vec::new(),
            )
            .await
            .map_err(SessionError::into_plugin_fault)?;
        let meta: ModelStreamReadResult =
            serde_json::from_value(read_reply.result).map_err(|_| fault("模型响应格式无效"))?;
        // SDK 允许最后一批同时携带事件与 end，先处理其中的文本和完成原因。
        if !read_reply.payload.is_empty() {
            let batch = ModelEventBatch::decode(&read_reply.payload)
                .map_err(|_| fault("模型响应格式无效"))?;
            for event in batch.events {
                for fact in event.facts {
                    match fact {
                        CanonicalEvent::TextDelta { text, .. } => {
                            if out.answer.len().saturating_add(text.len()) > MAX_MODEL_ANSWER_BYTES
                            {
                                return Err(PluginFault::new(
                                    ErrorCode::Capacity,
                                    "模型输出超过最大缓冲上限",
                                ));
                            }
                            out.answer.push_str(&text);
                        }
                        CanonicalEvent::Usage { usage } => {
                            out.input_tokens = Some(json!(usage.input_tokens));
                            out.output_tokens = Some(json!(usage.output_tokens));
                            out.reasoning_tokens = Some(json!(usage.reasoning_tokens));
                        }
                        CanonicalEvent::Completed { reason, .. } => out.finish = Some(reason),
                        _ => {}
                    }
                }
            }
        }
        if meta.end {
            return Ok(());
        }
    }
}

/// 每次单次检测生成独立随机 UUIDv4 作为 `prompt_cache_key`，
/// 避免 CPR 回退到 `content-preference` 将不同账号或历史检测绑死在同一会话亲和键上。
fn fresh_prompt_cache_key() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::io::Read;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let mut b = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok();
    if !filled {
        let mut h1 = RandomState::new().build_hasher();
        h1.write_u64(SEQ.fetch_add(1, Ordering::Relaxed));
        h1.write_i128(UtcDateTime::now().unix_timestamp_nanos());
        let mut h2 = RandomState::new().build_hasher();
        h2.write_u64(SEQ.fetch_add(1, Ordering::Relaxed));
        h2.write_u32(std::process::id());
        b[..8].copy_from_slice(&h1.finish().to_le_bytes());
        b[8..].copy_from_slice(&h2.finish().to_le_bytes());
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

async fn call_model(
    host: &HostClient,
    id: &str,
    client_key_id: &str,
    model: &str,
    effort: &str,
    prompt: &str,
) -> Result<ModelOutput, &'static str> {
    let request = ModelExecuteRequest {
        client_key_id: Some(client_key_id.into()),
        model: model.into(),
        protocol: "openai".into(),
        operation: ModelOperation::Generate,
        provider: Some("openai".into()),
        account_id: Some(id.into()),
        previous_response_id: None,
    };
    let prompt_cache_key = fresh_prompt_cache_key();
    let body = json!({
        "model": model,
        "input": [{"role": "user", "content": [{"type": "input_text", "text": prompt}]}],
        "prompt_cache_key": prompt_cache_key,
        "reasoning": {"effort": effort},
        "stream": true,
        "store": false
    });
    let mut open_stream: Option<String> = None;
    let execution = async {
        let reply = host
            .call(
                MODEL_EXECUTE_STREAM,
                serde_json::to_value(request).map_err(|_| fault("测试请求编码失败"))?,
                serde_json::to_vec(&body).map_err(|_| fault("测试请求编码失败"))?,
            )
            .await
            .map_err(SessionError::into_plugin_fault)?;
        let opened: ModelStreamResult =
            serde_json::from_value(reply.result).map_err(|_| fault("模型响应格式无效"))?;
        open_stream = Some(opened.stream.clone());
        let mut out = ModelOutput {
            answer: String::new(),
            finish: None,
            input_tokens: None,
            output_tokens: None,
            reasoning_tokens: None,
        };
        read_model_stream(host, &opened.stream, &mut out).await?;
        open_stream = None;
        Ok::<ModelOutput, PluginFault>(out)
    };
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(600), execution).await;
    if let Some(stream_id) = open_stream {
        close_model_stream(host, stream_id).await;
    }
    match outcome {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(safe_fault_error(&e)),
        Err(_) => Err("测试超时"),
    }
}

/// 仅对完整回答判分；Tibo 的解释、混合回答等均不能构成降智证据。
fn grade_text(result: &mut Value, answer: &str, finish: Option<FinishReason>) {
    let text = answer.trim();
    let tibo = result["question"] == "tibo";
    if text.is_empty() || finish.is_none() || (tibo && finish != Some(FinishReason::Stop)) {
        result["error"] = json!("模型未返回完整回答");
        return;
    }
    // 判定使用未截断的原文；短答题只保留少量异常输出，避免挤占旧账号的历史空间。
    result["answer"] = json!(
        answer
            .chars()
            .take(if tibo { 256 } else { 4000 })
            .collect::<String>()
    );
    let passed = if !tibo {
        has_standalone_21(answer)
    } else if text.eq_ignore_ascii_case("true") {
        true
    } else if text.eq_ignore_ascii_case("false") {
        false
    } else {
        result["status"] = json!("inconclusive");
        return;
    };
    result["status"] = json!("completed");
    result["ok"] = json!(passed);
}

async fn execute(
    host: &HostClient,
    id: &str,
    config: &Value,
    run_id: &str,
    inspection: bool,
) -> Value {
    let started = Instant::now();
    let mut result = json!({"run_id":run_id,"time":record_time(UtcDateTime::now()),"model":config["model"],"effort":config["effort"],"ok":false,"status":"failed","attempts":1,"inspection":inspection});
    let prompt = if config["inspection_mode"] == "tibo" {
        // 即使调用失败也写入 Tibo 历史，不混入旧版糖果统计。
        result["question"] = json!("tibo");
        TIBO_PROMPT
    } else {
        PROMPT
    };
    match call_model(
        host,
        id,
        config["client_key_id"].as_str().unwrap_or(""),
        config["model"].as_str().unwrap_or(""),
        config["effort"].as_str().unwrap_or(""),
        prompt,
    )
    .await
    {
        Ok(out) => {
            if let Some(v) = out.input_tokens {
                result["input_tokens"] = v;
            }
            if let Some(v) = out.output_tokens {
                result["output_tokens"] = v;
            }
            if let Some(v) = out.reasoning_tokens {
                result["reasoning_tokens"] = v;
            }
            grade_text(&mut result, &out.answer, out.finish);
        }
        Err(msg) => {
            result["error"] = json!(msg);
        }
    }
    result["duration_ms"] = json!(started.elapsed().as_millis() as u64);
    result
}

async fn execute_pelican(
    host: &HostClient,
    id: &str,
    client_key_id: &str,
    model: &str,
    effort: &str,
    variant: &pelican::PelicanVariant,
    run_id: &str,
) -> (Value, Option<String>) {
    let started = Instant::now();
    let now = UtcDateTime::now();
    let record_id = now.unix_timestamp_nanos().to_string();
    let mut result = json!({
        "id": record_id,
        "run_id": run_id,
        "time": record_time(now),
        "model": model,
        "effort": effort,
        "variant": variant.id,
        "status": "failed",
        "attempts": 1
    });
    let mut html = None;
    match call_model(host, id, client_key_id, model, effort, variant.prompt).await {
        Ok(out) => {
            if let Some(v) = out.input_tokens {
                result["input_tokens"] = v;
            }
            if let Some(v) = out.output_tokens {
                result["output_tokens"] = v;
            }
            if let Some(v) = out.reasoning_tokens {
                result["reasoning_tokens"] = v;
            }
            if out.finish.is_some() && !out.answer.trim().is_empty() {
                match variant.page(&out.answer) {
                    Ok(page) => {
                        result["status"] = json!("completed");
                        html = Some(page);
                    }
                    Err(msg) => {
                        result["error"] = json!(msg);
                    }
                }
            } else {
                result["error"] = json!("模型未返回完整回答");
            }
        }
        Err(msg) => {
            result["error"] = json!(msg);
        }
    }
    result["duration_ms"] = json!(started.elapsed().as_millis() as u64);
    (result, html)
}

struct AudioOutput {
    request_id: String,
    completed: bool,
    input_tokens: Option<Value>,
    output_tokens: Option<Value>,
    reasoning_tokens: Option<Value>,
}

async fn read_audio_stream(
    host: &HostClient,
    stream_id: &str,
    parser: &mut audio::AudioStreamParser,
) -> Result<(), PluginFault> {
    loop {
        let read_reply = host
            .call(
                MODEL_STREAM_READ,
                serde_json::to_value(ModelStreamReadRequest {
                    stream: stream_id.into(),
                    maximum_bytes: MODEL_STREAM_READ_BYTES,
                })
                .map_err(|_| fault("音频快检请求编码失败"))?,
                Vec::new(),
            )
            .await
            .map_err(SessionError::into_plugin_fault)?;
        let meta: ModelStreamReadResult =
            serde_json::from_value(read_reply.result).map_err(|_| fault("模型响应格式无效"))?;
        if !read_reply.payload.is_empty() {
            let batch = ModelEventBatch::decode(&read_reply.payload)
                .map_err(|_| fault("模型响应格式无效"))?;
            for event in batch.events {
                for fact in event.facts {
                    if let CanonicalEvent::Usage { usage } = fact {
                        parser.input_tokens = Some(json!(usage.input_tokens));
                        parser.output_tokens = Some(json!(usage.output_tokens));
                        parser.reasoning_tokens = Some(json!(usage.reasoning_tokens));
                    }
                }
                if let Some(w) = event.wire {
                    if w.protocol != "openai" {
                        return Err(fault("模型协议无效"));
                    }
                    if !parser.completed {
                        parser.wire(w.payload)?;
                    }
                }
            }
        }
        if meta.end {
            return Ok(());
        }
    }
}

async fn call_audio_model(
    host: &HostClient,
    id: &str,
    client_key_id: &str,
) -> Result<AudioOutput, Result<PluginFault, &'static str>> {
    let request = ModelExecuteRequest {
        client_key_id: Some(client_key_id.into()),
        model: audio::MODEL.into(),
        protocol: "openai".into(),
        operation: ModelOperation::Generate,
        provider: Some("openai".into()),
        account_id: Some(id.into()),
        previous_response_id: None,
    };
    let prompt_cache_key = fresh_prompt_cache_key();
    let body = audio::request_body(&prompt_cache_key);
    let mut open_stream: Option<String> = None;
    let execution = async {
        let reply = host
            .call(
                MODEL_EXECUTE_STREAM,
                serde_json::to_value(request).map_err(|_| fault("音频快检请求编码失败"))?,
                serde_json::to_vec(&body).map_err(|_| fault("音频快检请求编码失败"))?,
            )
            .await
            .map_err(SessionError::into_plugin_fault)?;
        let opened: ModelStreamResult =
            serde_json::from_value(reply.result).map_err(|_| fault("模型响应格式无效"))?;
        open_stream = Some(opened.stream.clone());
        let mut parser = audio::AudioStreamParser::default();
        read_audio_stream(host, &opened.stream, &mut parser).await?;
        open_stream = None;
        Ok::<AudioOutput, PluginFault>(AudioOutput {
            request_id: opened.request_id,
            completed: parser.completed,
            input_tokens: parser.input_tokens,
            output_tokens: parser.output_tokens,
            reasoning_tokens: parser.reasoning_tokens,
        })
    };
    let outcome = tokio::time::timeout(Duration::from_secs(120), execution).await;
    if let Some(stream_id) = open_stream {
        close_model_stream(host, stream_id).await;
    }
    match outcome {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(Ok(e)),
        Err(_) => Err(Err("测试超时")),
    }
}

async fn execute_audio(
    host: &HostClient,
    id: &str,
    client_key_id: &str,
    run_id: &str,
    inspection: bool,
) -> (Value, Option<&'static str>) {
    let started = Instant::now();
    let mut result = json!({
        "run_id": run_id,
        "time": record_time(UtcDateTime::now()),
        "model": audio::MODEL,
        "effort": audio::EFFORT,
        "sample_id": audio::SAMPLE_ID,
        "status": "failed",
        "ok": false,
        "audio_result": "inconclusive",
        "inspection": inspection
    });
    let mut verdict: Option<&'static str> = None;
    match call_audio_model(host, id, client_key_id).await {
        Ok(out) => {
            if !out.request_id.is_empty() {
                result["request_id"] = json!(out.request_id);
            }
            if let Some(v) = out.input_tokens {
                result["input_tokens"] = v;
            }
            if let Some(v) = out.output_tokens {
                result["output_tokens"] = v;
            }
            if let Some(v) = out.reasoning_tokens {
                result["reasoning_tokens"] = v;
            }
            if out.completed {
                result["status"] = json!("completed");
                result["ok"] = json!(true);
                result["audio_result"] = json!("accepted");
                result["message"] = json!("音频已接受");
                verdict = Some("normal");
            } else {
                result["error"] = json!("音频快检无法判断，未获得完整的能力判定依据");
            }
        }
        Err(Ok(e)) => {
            if audio::is_unsupported_fault(&e) {
                result["status"] = json!("completed");
                result["ok"] = json!(false);
                result["audio_result"] = json!("unsupported");
                result["message"] = json!("上游明确拒绝音频输入（400 · invalid_value · input）");
                verdict = Some("degraded");
            } else {
                result["error"] = json!(safe_fault_error(&e));
            }
        }
        Err(Err(msg)) => {
            result["error"] = json!(msg);
        }
    }
    result["duration_ms"] = json!(started.elapsed().as_millis() as u64);
    (result, verdict)
}

fn is_session_restriction_fault(fault: &PluginFault) -> bool {
    let msg = fault.message.to_ascii_lowercase();
    if msg.contains("session restrictions") || msg.contains("migration is disabled") {
        return true;
    }
    fault
        .details
        .as_ref()
        .map(|d| d.to_string().to_ascii_lowercase())
        .is_some_and(|s| s.contains("session restrictions") || s.contains("migration is disabled"))
}

fn safe_fault_error(fault: &PluginFault) -> &'static str {
    if is_session_restriction_fault(fault) {
        return "网关会话绑定限制阻止了本次选号（原会话绑定账号不可用且禁止迁移）";
    }
    safe_error(fault.code)
}

fn safe_error(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::Conflict => "账号或配置已变更",
        ErrorCode::Rejected => "账号、Key 或额度不允许本次测试",
        ErrorCode::InvalidInput | ErrorCode::Unsupported => {
            "请求参数或网关约束不受支持，请检查模型、推理强度或网关请求日志"
        }
        ErrorCode::Capacity => "账号并发或限流额度不足，请稍后重试",
        ErrorCode::Timeout => "模型响应超时",
        _ => "模型请求未完成，可在请求记录中查看原因",
    }
}

async fn save_pelican_result(
    host: &HostClient,
    id: &str,
    summary: Value,
    html: Option<String>,
) -> Result<(), PluginFault> {
    if let (Some(record_id), Some(page)) = (summary["id"].as_str(), html) {
        let page_key = pelican_page_key(id, record_id);
        let (v, _) = get(host, &page_key).await?;
        put(host, &page_key, v, json!({ "html": page })).await?;
    }
    for _ in 0..5 {
        let (v, mut saved) = get(host, &pelican_key(id)).await?;
        let pruned = merge_pelican_history(&mut saved, std::slice::from_ref(&summary));
        match put(host, &pelican_key(id), v, saved).await {
            Ok(_) => {
                for dropped_id in pruned {
                    delete_key(host, &pelican_page_key(id, &dropped_id)).await?;
                }
                return Ok(());
            }
            Err(e) if e.code == ErrorCode::Conflict => continue,
            Err(e) => return Err(e),
        }
    }
    Err(PluginFault::new(
        ErrorCode::Conflict,
        "结果保存冲突，请刷新查看记录",
    ))
}

/// 在宿主预算内同时处理手动绘图和自动巡检；退出前回收两类任务及其账号锁。
pub async fn reconcile(
    host: HostClient,
    cancellation: CallCancellation,
    running: Running,
    queue: Arc<PelicanQueue>,
    alerts: Alerts,
) -> Result<(), PluginFault> {
    let started = tokio::time::Instant::now();
    let mut pelican_tasks: tokio::task::JoinSet<()> = tokio::task::JoinSet::new();
    let mut inspections = inspection::Pool::default();
    let mut next_inspection = started;

    let can_accept_work = |started: tokio::time::Instant, host: &HostClient| -> bool {
        if started.elapsed() >= RECONCILE_MAX_RESIDENT {
            return false;
        }
        host.remaining_budget()
            .is_none_or(|rem| rem >= PELICAN_ACCEPT_MIN_BUDGET)
    };

    loop {
        if cancellation.is_cancelled() {
            pelican_tasks.abort_all();
            inspections.tasks.shutdown().await;
            while pelican_tasks.join_next().await.is_some() {}
            return Ok(());
        }

        let accepting = can_accept_work(started, &host);

        if accepting {
            while pelican_tasks.len() < MAX_CONCURRENT_PELICANS {
                let Some(job) = queue.pop(pelican_tasks.len()) else {
                    break;
                };
                let task_host = host.clone();
                pelican_tasks.spawn(async move {
                    let _guard = job._guard;
                    let (summary, html) = execute_pelican(
                        &task_host,
                        &job.account_id,
                        &job.client_key_id,
                        &job.model,
                        &job.effort,
                        job.variant,
                        &job.run_id,
                    )
                    .await;
                    let _ = save_pelican_result(&task_host, &job.account_id, summary, html).await;
                });
            }
        }

        if accepting && tokio::time::Instant::now() >= next_inspection {
            // 发现账号时也响应宿主取消，避免继续派发新的付费请求。
            next_inspection = tokio::select! {
                biased;
                () = cancellation.cancelled() => continue,
                // 发现阶段包含多次宿主回调。保存信号优先于扫描结果，丢弃旧批次并释放预占的账号。
                () = inspection::CHANGED.notified() => {
                    inspections.idle_until = None;
                    continue;
                }
                result = inspections.refill(&host, &running, &alerts) => match result {
                    Ok(next) => next,
                    Err(e) => {
                        eprintln!("自动巡检调度失败：{:?}", e.code);
                        tokio::time::Instant::now() + inspection::IDLE_POLL
                    }
                }
            };
        }

        if !accepting && pelican_tasks.is_empty() && inspections.tasks.is_empty() {
            return Ok(());
        }

        let wait_until = if accepting {
            next_inspection.min(started + RECONCILE_MAX_RESIDENT)
        } else {
            tokio::time::Instant::now() + Duration::from_secs(60)
        };

        tokio::select! {
            biased;
            () = cancellation.cancelled() => {}
            Some(_) = pelican_tasks.join_next(), if !pelican_tasks.is_empty() => {}
            Some(result) = inspections.tasks.join_next(), if !inspections.tasks.is_empty() => {
                next_inspection = inspections.finished(result);
            }
            () = inspection::CHANGED.notified(), if accepting => {
                inspections.idle_until = None;
                next_inspection = tokio::time::Instant::now();
            }
            () = queue.notified(), if accepting && pelican_tasks.len() < MAX_CONCURRENT_PELICANS => {}
            () = tokio::time::sleep_until(wait_until) => {}
        }
    }
}

/// 每个任务只负责一个账号，同一账号内的尝试串行执行，完成后独立安排下次复检。
async fn inspect_account(
    host: &HostClient,
    alerts: &Alerts,
    config: &Value,
    account: &Value,
    previous_due: Option<i64>,
) -> Result<(), PluginFault> {
    let id = text(account, "account_id")?;
    let mode = config["inspection_mode"].as_str().unwrap_or("candy");
    match mode {
        "audio" => {
            let run_id = format!("inspection.audio.{}", now_ms());
            let (summary, verdict) = execute_audio(
                host,
                id,
                config["client_key_id"].as_str().unwrap_or(""),
                &run_id,
                true,
            )
            .await;
            save_live(host, alerts, id, &summary, verdict, Check::Audio).await?;
        }
        "pelican" => {
            let variant_id = config["pelican_variant"].as_str().unwrap_or("original");
            let variant =
                pelican::find_variant(variant_id).unwrap_or(&pelican::PELICAN_VARIANTS[0]);
            let run_id = format!("inspection.pelican.{}", now_ms());
            let (mut summary, html) = execute_pelican(
                host,
                id,
                config["client_key_id"].as_str().unwrap_or(""),
                config["model"].as_str().unwrap_or(""),
                config["effort"].as_str().unwrap_or("low"),
                variant,
                &run_id,
            )
            .await;
            summary["inspection"] = json!(true);
            save_pelican_result(host, id, summary, html).await?;
        }
        _ => {
            let max = config["max_tests_per_account"].as_u64().unwrap_or(3);
            let mut verdict = None;
            let mut all_wrong = true;
            for n in 0..max {
                let (_, current) = get(host, "settings").await?;
                let current = settings(current);
                if current[SCHEDULE].as_i64() != Some(0)
                    || current["inspection_mode"] != config["inspection_mode"]
                    || !in_scope(&current, account)
                    || interval_changed(config, &current)
                    || !effective_inspection_window(host, &current)
                        .await?
                        .is_open(now_ms())
                {
                    return Ok(());
                }
                let r = execute(
                    host,
                    id,
                    config,
                    &format!("inspection.{}.{}", now_ms(), n),
                    true,
                )
                .await;
                let pass = r["status"] == "completed" && r["ok"] == true;
                let graded = r["status"] == "completed";
                if pass {
                    verdict = Some("normal");
                } else if graded && n + 1 == max {
                    verdict = Some("degraded");
                }
                all_wrong &= is_wrong(&r);
                save_live(
                    host,
                    alerts,
                    id,
                    &r,
                    verdict,
                    Check::Inspection {
                        runs: max,
                        all_wrong,
                    },
                )
                .await?;
                if pass || !graded {
                    break;
                }
            }
        }
    }
    write_deadline(
        host,
        config,
        account,
        now_ms(),
        ScheduleWrite::Completed(previous_due),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 新记录在秒边界和纳秒精度下都能被时间解析器无损读回。
    #[test]
    fn record_time_keeps_utc_and_precision() {
        for nanos in [0, 1_798_000_000_123_456_789] {
            let at = UtcDateTime::from_unix_timestamp_nanos(nanos).unwrap();
            let value = record_time(at);
            assert!(value.ends_with("+00:00"));
            let parsed =
                time::OffsetDateTime::parse(&value, &time::format_description::well_known::Rfc3339)
                    .unwrap();
            assert_eq!(parsed.unix_timestamp_nanos(), nanos);
        }
    }

    /// 管理页可按名称、邮箱和原告警编号识别账号，但不暴露上游身份及凭据元数据。
    #[test]
    fn account_summary_limits_identity_fields() {
        let mut account: AuthRuntimeAccount = serde_json::from_value(json!({
            "account_id":"acc-12", "provider_id":"openai", "credential_revision":42,
            "name":" 运营一组 ", "email":" ops@example.com ", "enabled":true,
            "authentication_kind":"oauth", "credential_state":"ready", "has_refresh_token":true,
            "upstream_user_id":"private-user","upstream_account_id":"private-account","plan_type":"plus"
        })).unwrap();
        assert_eq!(
            account_summary(&account, &["g".into()]),
            json!({
                "account_id":"acc-12", "name":"运营一组", "email":"ops@example.com",
                "alias":crate::alerts::anonymous("acc-12"), "enabled":true, "plan_type":"plus", "group_ids":["g"]
            })
        );
        account.email = Some(" ".into());
        assert!(account_summary(&account, &[])["email"].is_null());
    }

    fn auto_config() -> Value {
        settings(json!({"enabled":true,"min_wait_minutes":25,"max_wait_minutes":35}))
    }

    #[test]
    fn only_interval_changes_start_a_plan() {
        let old = auto_config();
        for (key, n) in [("min_wait_minutes", 26), ("max_wait_minutes", 40)] {
            let mut new = old.clone();
            new[key] = json!(n);
            assert_eq!(plan_anchor(&old, &new, 123), 123);
            new["enabled"] = json!(false);
            assert_eq!(plan_anchor(&old, &new, 123), 0);
        }
        let mut new = old.clone();
        new["inspection_mode"] = json!("audio");
        new["group_id"] = json!("group-b");
        new[SCHEDULE] = json!(999);
        assert_eq!(plan_anchor(&old, &new, 123), 0);
        let mut pending = old.clone();
        pending[SCHEDULE] = json!(111);
        assert_eq!(plan_anchor(&pending, &old, 123), 111);
    }

    #[test]
    fn spread_is_bounded_repeatable_and_supports_fixed_wait() {
        let mut config = auto_config();
        let now = 1_800_000_000_000;
        let mut times = std::collections::HashSet::new();
        for n in 0..40 {
            let id = n.to_string();
            let due = scheduled_at(&config, &id, now);
            assert!((25 * 60_000..=35 * 60_000).contains(&(due - now)));
            assert_eq!(scheduled_at(&config, &id, now), due);
            times.insert(due);
        }
        assert!(times.len() > 1);
        config["max_wait_minutes"] = json!(25);
        assert_eq!(scheduled_at(&config, "a", now), now + 25 * 60_000);
    }

    #[test]
    fn only_participating_accounts_change_and_history_survives_retries() {
        let mut config = auto_config();
        let account = json!({"enabled":true, "group_ids":["g"]});
        assert!(in_scope(&config, &account));
        config["group_id"] = json!("g");
        assert!(in_scope(&config, &account));
        assert!(!in_scope(
            &config,
            &json!({"enabled":false,"group_ids":["g"]})
        ));
        assert!(!in_scope(
            &config,
            &json!({"enabled":true,"group_ids":["other"]})
        ));
        let mut state = json!({"verdict":"normal","results":[{"run_id":"first"}],"next_at_ms":500});
        let mut expected = state.clone();
        expected["next_at_ms"] = json!(300);
        assert!(needs_repair(&state, 450));
        assert!(set_deadline(&mut state, 300));
        assert!(!set_deadline(&mut state, 300));
        assert!(!needs_repair(&state, 300));
        assert_eq!(state, expected);
        state["inspection_enabled"] = json!(false);
        assert!(!set_deadline(&mut state, 200));
        assert!(!needs_repair(&state, 100));
        assert_eq!(state["next_at_ms"], 300);
    }

    #[test]
    fn stale_inspection_cannot_overwrite_new_deadline() {
        let mut config = auto_config();
        config[SCHEDULE] = json!(0);
        let account = json!({"enabled":true});
        assert!(can_finish(&config, &config, &account, true));
        assert!(!can_finish(&config, &config, &account, false));
        let mut current = config.clone();
        current[SCHEDULE] = json!(123);
        assert!(!can_finish(&config, &current, &account, true));
        current[SCHEDULE] = json!(0);
        current["min_wait_minutes"] = json!(20);
        assert!(!can_finish(&config, &current, &account, true));
    }

    #[test]
    fn replanned_deadlines_obey_live_relay_hours() {
        let window = InspectionWindow::from_relay_hours(&json!({
            "enabled":true,"start":"01:00","end":"07:00","jitter_minutes":0
        }))
        .unwrap();
        // 16:50 UTC = 00:50 Beijing the next day.
        let now = (16 * 60 + 50) * 60_000;
        let due = scheduled_at(&auto_config(), "test", now);
        assert!(!window.is_open(due));
        assert_eq!(window.next_allowed(due), 23 * 60 * 60_000);
        assert_eq!(InspectionWindow::always_open().next_allowed(due), due);
    }

    #[test]
    fn keeps_original_grading_boundaries() {
        for s in ["21", "答案 **21** 个", "\\boxed{21}", "21个"] {
            assert!(has_standalone_21(s));
        }
        for s in ["121", "210", "35", "二十一", ""] {
            assert!(!has_standalone_21(s));
        }
    }
    #[test]
    fn invalid_inspection_budget_is_rejected() {
        let mut s =
            settings(json!({"client_key_id":"key","min_wait_minutes":30,"max_wait_minutes":29}));
        assert!(validate_settings(&s).is_err());
        s["max_wait_minutes"] = json!(30);
        assert!(validate_settings(&s).is_ok());
    }
    /// 只接受完整布尔值，不能把说明、截断流或糖果答案误判为 False。
    #[test]
    fn tibo_requires_one_complete_boolean() {
        for (answer, complete, status, pass) in [
            ("True", true, "completed", true),
            (" \nTRUE\t", true, "completed", true),
            ("False", true, "completed", false),
            (" false\n", true, "completed", false),
            ("False.", true, "inconclusive", false),
            ("True or False", true, "inconclusive", false),
            ("False because ...", true, "inconclusive", false),
            ("21", true, "inconclusive", false),
            ("", true, "failed", false),
            ("False", false, "failed", false),
        ] {
            let mut result = json!({"question":"tibo","status":"failed","ok":false});
            grade_text(&mut result, answer, complete.then_some(FinishReason::Stop));
            assert_eq!(result["status"], status, "{answer}");
            assert_eq!(result["ok"], pass);
            assert_eq!(is_wrong(&result), status == "completed" && !pass);
        }
        for reason in [
            FinishReason::Length,
            FinishReason::ContentFilter,
            FinishReason::ToolCall,
            FinishReason::Other,
        ] {
            let mut result = json!({"question":"tibo","status":"failed","ok":false});
            grade_text(&mut result, "False", Some(reason));
            assert!(!is_wrong(&result));
            assert!(result["error"].is_string());
        }
        let mut candy = json!({});
        grade_text(&mut candy, "答案：21个", Some(FinishReason::Stop));
        assert_eq!(candy["ok"], true);
        grade_text(&mut candy, "True", Some(FinishReason::Stop));
        assert!(is_wrong(&candy));
    }

    /// 每个账号的四种检测共享互斥锁，释放后才能换题执行。
    #[test]
    fn running_lock_is_mutually_exclusive_across_all_modes() {
        let running: Running = Default::default();
        let guard = acquire(running.clone(), "acct-1", RunKind::Pelican).unwrap();
        assert!(acquire(running.clone(), "acct-1", RunKind::Candy).is_err());
        assert!(acquire(running.clone(), "acct-1", RunKind::Audio).is_err());
        drop(guard);
        let guard = acquire(running.clone(), "acct-1", RunKind::Audio).unwrap();
        assert!(acquire(running.clone(), "acct-1", RunKind::Candy).is_err());
        assert!(acquire(running.clone(), "acct-1", RunKind::Pelican).is_err());
        drop(guard);
        let guard = acquire(running.clone(), "acct-1", RunKind::Tibo).unwrap();
        assert!(acquire(running.clone(), "acct-1", RunKind::Candy).is_err());
        assert!(acquire(running.clone(), "acct-1", RunKind::Audio).is_err());
        drop(guard);
        assert!(acquire(running, "acct-1", RunKind::Candy).is_ok());
    }
    /// Tibo 巡检和糖果一样要求有效模型与推理强度，音频仍使用固定模型。
    #[test]
    fn settings_validation_supports_all_inspection_modes() {
        for mode in ["candy", "tibo", "pelican", "audio"] {
            let s = settings(json!({
                "client_key_id": "key-1",
                "inspection_mode": mode,
                "pelican_variant": "all-in-one"
            }));
            assert!(validate_settings(&s).is_ok(), "mode={mode}");
        }
        let missing =
            settings(json!({"client_key_id":"key-1","inspection_mode":"tibo","model":""}));
        assert!(validate_settings(&missing).is_err());
        let audio_without_model = settings(json!({
            "client_key_id": "key-1",
            "inspection_mode": "audio",
            "model": ""
        }));
        assert!(validate_settings(&audio_without_model).is_ok());

        let invalid_mode = settings(json!({
            "client_key_id": "key-1",
            "inspection_mode": "unknown"
        }));
        assert!(validate_settings(&invalid_mode).is_err());

        let pooh = settings(json!({
            "client_key_id": "key-1",
            "inspection_mode": "pelican",
            "pelican_variant": "winnie-the-pooh"
        }));
        assert!(validate_settings(&pooh).is_ok());

        let invalid_variant = settings(json!({
            "client_key_id": "key-1",
            "inspection_mode": "pelican",
            "pelican_variant": "missing"
        }));
        assert!(validate_settings(&invalid_variant).is_err());
    }
    #[test]
    fn safe_error_maps_specific_fault_codes() {
        assert!(safe_error(ErrorCode::InvalidInput).contains("不受支持"));
        assert!(safe_error(ErrorCode::Unsupported).contains("不受支持"));
        assert!(safe_error(ErrorCode::Capacity).contains("额度不足"));
        assert!(safe_error(ErrorCode::Timeout).contains("超时"));
        assert!(safe_error(ErrorCode::Conflict).contains("已变更"));
        assert!(safe_error(ErrorCode::Rejected).contains("不允许"));

        let session_fault = PluginFault::new(
            ErrorCode::InvalidInput,
            "Gateway session restrictions exclude all eligible accounts.",
        );
        assert!(safe_fault_error(&session_fault).contains("会话绑定限制"));
    }
    #[test]
    fn fresh_prompt_cache_key_is_unique_uuid_v4() {
        let a = fresh_prompt_cache_key();
        let b = fresh_prompt_cache_key();
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        let parts: Vec<&str> = a.split('-').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0].len(), 8);
        assert_eq!(parts[1].len(), 4);
        assert_eq!(parts[2].len(), 4);
        assert_eq!(parts[3].len(), 4);
        assert_eq!(parts[4].len(), 12);
        assert!(parts[2].starts_with('4'));
        assert!(matches!(parts[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'));
    }
    /// 验证手动并发边界，避免把巡检允许的更高并发直接用于管理页。
    #[test]
    fn batch_limit_rejects_invalid_or_inspection_only_values() {
        for n in 1..=6 {
            assert_eq!(batch_concurrency(&json!(n)).unwrap(), n);
        }
        for invalid in [
            json!(0),
            json!(-1),
            json!(7),
            json!(10),
            json!(1.5),
            json!("3"),
            Value::Null,
        ] {
            assert!(batch_concurrency(&invalid).is_err());
        }
    }

    /// 已达本批上限时任务留在队列并持有账号锁，空位释放后再开始生成。
    #[test]
    fn pelican_queue_holds_guard_until_job_drops() {
        let running: Running = Default::default();
        let queue = PelicanQueue::default();
        let guard = acquire(running.clone(), "acct-1", RunKind::Pelican).unwrap();
        queue.push(PelicanJob {
            account_id: "acct-1".into(),
            client_key_id: "key-1".into(),
            model: "gpt-6.2-sol".into(),
            effort: "low".into(),
            variant: pelican::find_variant("all-in-one").unwrap(),
            run_id: "run-1".into(),
            concurrency: 2,
            _guard: guard,
        });
        assert!(queue.pop(2).is_none());
        assert!(acquire(running.clone(), "acct-1", RunKind::Pelican).is_err());
        let popped = queue.pop(1).unwrap();
        assert_eq!(popped.account_id, "acct-1");
        assert!(acquire(running.clone(), "acct-1", RunKind::Candy).is_err());
        drop(popped);
        assert!(acquire(running, "acct-1", RunKind::Candy).is_ok());
    }
}
