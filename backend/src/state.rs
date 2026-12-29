//! 插件私有状态通过宿主版本校验读写，历史按账号保存
use gateway_plugin_sdk::{
    ErrorCode, PluginFault,
    call::host::*,
    client::{HostClient, SessionError},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::OnceCell;

// 每个插件进程只服务一个实例。仅缓存管理列表摘要，写入、巡检和历史详情始终直读宿主。
type Summary = Arc<OnceCell<(Option<u64>, Value)>>;
static SUMMARIES: LazyLock<Mutex<HashMap<String, (Instant, Summary)>>> =
    LazyLock::new(Mutex::default);
const SUMMARY_TTL: Duration = Duration::from_secs(60);
const MAX_SUMMARIES: usize = 128;

/// 同一状态键的并发缺页合并为一次读取；过期后重新核对宿主，避免跨进程变更长期不可见。
pub(crate) fn summary_cell(key: &str, fresh: bool) -> Summary {
    let mut entries = SUMMARIES.lock().unwrap();
    let now = Instant::now();
    if !fresh
        && let Some((saved, cell)) = entries.get(key)
        && now.duration_since(*saved) < SUMMARY_TTL
    {
        return cell.clone();
    }
    if entries.len() >= MAX_SUMMARIES {
        entries.retain(|_, (saved, _)| now.duration_since(*saved) < SUMMARY_TTL);
        if entries.len() >= MAX_SUMMARIES {
            entries.clear();
        }
    }
    let cell = Summary::default();
    entries.insert(key.to_owned(), (now, cell.clone()));
    cell
}

/// 移除整格，使写入前未完成的读取只能填回旧格，不能覆盖新版本。
fn invalidate_summary(key: &str) {
    SUMMARIES.lock().unwrap().remove(key);
}

pub fn fault(message: &str) -> PluginFault {
    PluginFault::new(ErrorCode::InvalidInput, message)
}

pub async fn callback<I: Serialize, O: DeserializeOwned>(
    host: &HostClient,
    method: &str,
    input: I,
) -> Result<O, PluginFault> {
    let reply = host
        .call(
            method,
            serde_json::to_value(input).map_err(|_| fault("请求编码失败"))?,
            Vec::new(),
        )
        .await
        .map_err(SessionError::into_plugin_fault)?;
    serde_json::from_value(reply.result).map_err(|_| fault("宿主响应格式无效"))
}

pub async fn get(host: &HostClient, key: &str) -> Result<(Option<u64>, Value), PluginFault> {
    let result: StateGetResult = callback(
        host,
        STATE_GET,
        StateGetRequest {
            namespace: "evaluation".into(),
            key: key.into(),
        },
    )
    .await?;
    Ok(result
        .record
        .map(|r| (Some(r.version), r.value))
        .unwrap_or((None, json!({}))))
}

pub async fn put(
    host: &HostClient,
    key: &str,
    version: Option<u64>,
    value: Value,
) -> Result<u64, PluginFault> {
    let result = callback::<_, StatePutResult>(
        host,
        STATE_PUT,
        StatePutRequest {
            namespace: "evaluation".into(),
            key: key.into(),
            value,
            expected_version: version,
        },
    )
    .await;
    // 冲突或回执丢失也可能意味着宿主已变更；不使用旧摘要判断下一次写入。
    invalidate_summary(key);
    Ok(result?.version)
}

pub async fn delete_key(host: &HostClient, key: &str) -> Result<(), PluginFault> {
    if let (Some(version), _) = get(host, key).await? {
        callback::<_, StateDeleteResult>(
            host,
            STATE_DELETE,
            StateDeleteRequest {
                namespace: "evaluation".into(),
                key: key.into(),
                expected_version: version,
            },
        )
        .await?;
    }
    Ok(())
}

pub fn account_key(id: &str) -> String {
    format!("account.{id}")
}

pub fn pelican_key(id: &str) -> String {
    format!("pelican.{id}")
}

pub fn pelican_page_key(account_id: &str, record_id: &str) -> String {
    format!("pelican_page.{account_id}.{record_id}")
}

pub fn audio_key(id: &str) -> String {
    format!("audio.{id}")
}

/// 用旧版的单路、间隔 30 秒补齐历史配置，升级时不增加实际请求量。
pub fn settings(value: Value) -> Value {
    let mut defaults = json!({
        "enabled": false,
        "inspection_mode": "candy",
        "pelican_variant": "original",
        "client_key_id": "",
        "group_id": "",
        "model": "gpt-6.1-sol",
        "effort": "low",
        "min_wait_minutes": 30,
        "max_wait_minutes": 30,
        "inspection_concurrency": 1,
        "inspection_interval_seconds": 30,
        "max_tests_per_account": 3,
        "inspection_start": "07:00",
        "inspection_end": "01:00"
    });
    if let Some(object) = value.as_object() {
        for (k, v) in object {
            defaults[k] = v.clone();
        }
    }
    defaults
}

/// 只合并指定题目的历史；旧版糖果记录继续使用 results，不与 Tibo 争用 20 条名额。
pub fn merge_history(saved: &mut Value, field: &str, incoming: &[Value]) {
    let mut history = saved[field].as_array().cloned().unwrap_or_default();
    for entry in incoming {
        if !history
            .iter()
            .any(|r| r["run_id"] == entry["run_id"] && r["time"] == entry["time"])
        {
            history.push(entry.clone());
        }
    }
    // 导入记录可能带 +08:00 等偏移；按字符串裁剪会误删更晚的 UTC 实测记录，令重试无法去重。
    // 无法解析的旧记录保留原相对顺序，不让它们挤掉有确定时间的结果。
    history.sort_by_cached_key(|r| {
        time::OffsetDateTime::parse(
            r["time"].as_str()?,
            &time::format_description::well_known::Rfc3339,
        )
        .ok()
    });
    if history.len() > 20 {
        history.drain(..history.len() - 20);
    }
    saved[field] = json!(history);
}

pub fn merge_pelican_history(saved: &mut Value, incoming: &[Value]) -> Vec<String> {
    let mut history = saved["results"].as_array().cloned().unwrap_or_default();
    for entry in incoming {
        if !history
            .iter()
            .any(|r| r["run_id"] == entry["run_id"] && r["time"] == entry["time"])
        {
            history.push(entry.clone());
        }
    }
    history.sort_by_key(|r| r["time"].as_str().unwrap_or("").to_owned());
    let mut pruned = Vec::new();
    if history.len() > 20 {
        for dropped in history.drain(..history.len() - 20) {
            if let Some(id) = dropped["id"].as_str() {
                pruned.push(id.to_owned());
            }
        }
    }
    saved["results"] = json!(history);
    pruned
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 写入或手动刷新切换摘要版本，较早发出的慢读取不能把已失效的状态写回。
    #[test]
    fn invalidation_detaches_inflight_reads_and_preserves_other_keys() {
        let key = "account.cache-test";
        let initial = summary_cell(key, false);
        let other = summary_cell("audio.cache-test", false);
        assert!(Arc::ptr_eq(&initial, &summary_cell(key, false)));
        invalidate_summary(key);
        let new = summary_cell(key, false);
        initial.set((Some(1), json!({"results":[]}))).unwrap();
        assert!(new.get().is_none());
        assert!(Arc::ptr_eq(&new, &summary_cell(key, false)));
        assert!(!Arc::ptr_eq(&new, &summary_cell(key, true)));
        assert!(Arc::ptr_eq(
            &other,
            &summary_cell("audio.cache-test", false)
        ));
    }

    /// 模拟跨进程更新的过期边界，不等待真实时间。
    #[test]
    fn expired_summary_reloads_from_host() {
        let key = "account.expired";
        let old = summary_cell(key, false);
        SUMMARIES.lock().unwrap().get_mut(key).unwrap().0 -= SUMMARY_TTL;
        assert!(!Arc::ptr_eq(&old, &summary_cell(key, false)));
    }

    #[test]
    fn import_preserves_new_results_and_deduplicates_retries() {
        let old = json!({"run_id":"old","time":"2026-01-01T00:00:00Z","ok":true});
        let new = json!({"run_id":"new","time":"2026-01-02T00:00:00Z","ok":false});
        let mut state = json!({"results":[new.clone()]});
        merge_history(&mut state, "results", &[old.clone(), old]);
        assert_eq!(state["results"].as_array().unwrap().len(), 2);
        assert_eq!(state["results"][1], new);
    }

    #[test]
    fn pelican_history_prunes_oldest_ids_past_twenty() {
        let mut state = json!({});
        let items: Vec<Value> = (0..22)
            .map(|i| {
                json!({
                    "id": format!("rec-{i:02}"),
                    "run_id": format!("run-{i:02}"),
                    "time": format!("2026-01-{:02}T00:00:00Z", i + 1),
                    "variant": "original",
                    "status": "completed"
                })
            })
            .collect();
        let pruned = merge_pelican_history(&mut state, &items);
        assert_eq!(state["results"].as_array().unwrap().len(), 20);
        assert_eq!(pruned, vec!["rec-00".to_string(), "rec-01".to_string()]);
    }
}
