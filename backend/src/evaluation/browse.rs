//! 管理页先查可见账号的摘要，展开历史后再按记录标识读取正文。
use super::*;
use std::collections::HashSet;
use tokio::{sync::Semaphore, task::JoinSet};

const ACCOUNT_LIMIT: usize = 20;
const HISTORY_LIMIT: usize = 5;
// SDK v9 的私有状态只有单键读取；限制所有页面共享的冷读并发，给巡检留出连接。
static READ_SLOTS: Semaphore = Semaphore::const_new(4);

/// 仅允许读取已注册的检测类型，不能由页面指定任意私有状态键。
fn mode(body: &Value) -> Result<RunKind, PluginFault> {
    match body["mode"].as_str() {
        Some("candy") => Ok(RunKind::Candy),
        Some("tibo") => Ok(RunKind::Tibo),
        Some("audio") => Ok(RunKind::Audio),
        Some("pelican") => Ok(RunKind::Pelican),
        _ => Err(fault("检测方式无效")),
    }
}

/// 拒绝空页、重复项和超限请求，不允许借分页接口恢复全量读取。
fn page_ids(value: &Value, limit: usize) -> Result<Vec<&str>, PluginFault> {
    let items = value
        .as_array()
        .filter(|a| (1..=limit).contains(&a.len()))
        .ok_or_else(|| fault("分页数量无效"))?;
    let mut seen = HashSet::new();
    items
        .iter()
        .map(|item| {
            item.as_str()
                .filter(|id| !id.is_empty() && seen.insert(*id))
                .ok_or_else(|| fault("分页标识无效或重复"))
        })
        .collect()
}

/// 手动检测回执只含判断本轮是否完成所需的字段，不回传模型回答。
pub(super) fn outcome(record: &Value) -> Value {
    json!({
        "run_id":record["run_id"], "status":record["status"],
        "error":record["error"], "skipped":record["skipped"],
    })
}

/// 列表只使用标记、统计口径和最近一次的用量，正文及内部告警字段均不进入摘要缓存。
fn compact(mut state: Value) -> Value {
    if let Some(row) = state.as_object_mut() {
        row.retain(|k, _| {
            matches!(
                k.as_str(),
                "results" | TIBO_HISTORY | "verdict" | "inspection_enabled" | "next_at_ms"
            )
        });
    }
    for field in ["results", TIBO_HISTORY] {
        let Some(records) = state.get_mut(field).and_then(Value::as_array_mut) else {
            continue;
        };
        for (index, item) in records.iter_mut().rev().enumerate() {
            if let Some(record) = item.as_object_mut() {
                record.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "id" | "run_id"
                            | "time"
                            | "model"
                            | "effort"
                            | "ok"
                            | "status"
                            | "skipped"
                            | "error"
                            | "duration_ms"
                            | "variant"
                            | "audio_result"
                            | "sample_id"
                    ) || index == 0 && matches!(k.as_str(), "input_tokens" | "output_tokens")
                });
                if let Some(error) = record.get_mut("error")
                    && let Some(s) = error.as_str()
                    && let Some((end, _)) = s.char_indices().nth(80)
                {
                    *error = json!(format!("{}…", &s[..end]));
                }
            }
        }
    }
    state
}

/// 合并同键冷读，宿主出错时不填充缓存，下一次刷新仍能重试。
async fn summary(
    host: &HostClient,
    key: String,
    fresh: bool,
) -> Result<(Option<u64>, Value), PluginFault> {
    let cell = summary_cell(&key, fresh);
    let data = cell
        .get_or_try_init(|| async {
            let _slot = READ_SLOTS
                .acquire()
                .await
                .map_err(|_| fault("摘要读取已取消"))?;
            let (version, state) = get(host, &key).await?;
            Ok::<_, PluginFault>((version, compact(state)))
        })
        .await?;
    Ok(data.clone())
}

/// 图像、音频另存一键；文本共用账号状态，普通列表不读取另外两种历史。
fn media_key(kind: RunKind, id: &str) -> Option<String> {
    match kind {
        RunKind::Pelican => Some(pelican_key(id)),
        RunKind::Audio => Some(audio_key(id)),
        _ => None,
    }
}

/// 只保留当前题目的标记；巡检开关的版本始终来自账号记录而非媒体历史。
async fn row(
    host: HostClient,
    id: String,
    kind: RunKind,
    fresh: bool,
) -> Result<Value, PluginFault> {
    let (version, mut state) = summary(&host, account_key(&id), fresh).await?;
    let field = match kind {
        RunKind::Candy => "results",
        RunKind::Tibo => TIBO_HISTORY,
        _ => "",
    };
    if let Some(obj) = state.as_object_mut() {
        obj.retain(|k, _| !matches!(k.as_str(), "results" | TIBO_HISTORY) || k == field);
    }
    let mut data =
        json!({"account_id":id, "version":version, "state":state, "pelicans":[], "audios":[]});
    if let Some(key) = media_key(kind, &id) {
        let (_, mut media) = summary(&host, key, fresh).await?;
        if media["results"].is_array() {
            let field = if kind == RunKind::Pelican {
                "pelicans"
            } else {
                "audios"
            };
            data[field] = media["results"].take();
        }
    }
    Ok(data)
}

/// 整页核对账号归属，允许停用账号查看历史，不暴露已删除账号的残留数据。
async fn check_accounts(host: &HostClient, ids: &[&str]) -> Result<(), PluginFault> {
    let available = accounts(host).await?;
    let known: HashSet<_> = available
        .iter()
        .filter_map(|a| a["account_id"].as_str())
        .collect();
    if ids.iter().any(|id| !known.contains(id)) {
        return Err(fault("账号已不存在，请刷新"));
    }
    Ok(())
}

/// 仅为当前页安排有限个短任务；任一读取失败即丢弃本页，不把缺失的状态误显示为未测试。
pub(super) async fn summaries(host: &HostClient, body: &Value) -> Result<Value, PluginFault> {
    let kind = mode(body)?;
    let ids = page_ids(&body["account_ids"], ACCOUNT_LIMIT)?;
    let fresh = body["fresh"] == true;
    check_accounts(host, &ids).await?;
    // 只有旧网关的降级路径依赖巡检设置；内置时段无需为每次翻页重读配置。
    let window = if crate::hours::external() {
        let (_, config) = get(host, "settings").await?;
        effective_inspection_window(host, &settings(config)).await?
    } else {
        InspectionWindow::native(&crate::hours::current(host).await?)?
    };
    let mut tasks = JoinSet::new();
    for id in &ids {
        tasks.spawn(row(host.clone(), id.to_string(), kind, fresh));
    }
    let mut rows = HashMap::new();
    let now = now_ms();
    while let Some(done) = tasks.join_next().await {
        let mut item = done.map_err(|_| fault("账号摘要读取中断"))??;
        if let Some(due) = item["state"]["next_at_ms"].as_i64() {
            item["next_inspection_at_ms"] = json!(window.next_allowed(due.max(now)));
        }
        rows.insert(text(&item, "account_id")?.to_owned(), item);
    }
    summary_page(&ids, rows)
}

/// 旧导入记录的模型名没有长度约束；按目录顺序复用快照字节预算，超限时只补读本页余项。
fn summary_page(ids: &[&str], mut rows: HashMap<String, Value>) -> Result<Value, PluginFault> {
    let mut page = snapshot::Page::new(json!({}))?;
    for (index, id) in ids.iter().enumerate() {
        let row = rows.remove(*id).ok_or_else(|| fault("账号摘要不完整"))?;
        if !page.push(row, index + 1 < ids.len())? {
            return page.finish(true);
        }
    }
    page.finish(false)
}

/// 与前端 historyKey 使用同一个稳定标识；旧导入记录可能只有时间而没有轮次编号。
fn record_key(record: &Value) -> Option<String> {
    if let Some(id) = record["id"].as_str() {
        return Some(id.to_owned());
    }
    Some(format!(
        "{}.{}",
        record["run_id"].as_str().unwrap_or(""),
        record["time"].as_str()?
    ))
}

/// 只返回用户实际点开的记录；若最旧记录已被淘汰则要求刷新，不能拿相同下标的新记录顶替。
fn details(state: Value, kind: RunKind, keys: &[&str]) -> Result<Value, PluginFault> {
    let field = if kind == RunKind::Tibo {
        TIBO_HISTORY
    } else {
        "results"
    };
    let mut state = public_state(state);
    let stale = || fault("记录已更新，请关闭弹窗并刷新账号列表。");
    let records = state[field].as_array_mut().ok_or_else(stale)?;
    let mut selected = Vec::with_capacity(keys.len());
    for key in keys {
        let item = records
            .iter_mut()
            .find(|r| record_key(r).as_deref() == Some(*key))
            .ok_or_else(stale)?;
        selected.push(item.take());
    }
    Ok(json!({"records":selected}))
}

/// 每页直读一个账号的一种历史，绘图 HTML 仍由独立预览接口按需读取。
pub(super) async fn history(host: &HostClient, body: &Value) -> Result<Value, PluginFault> {
    let kind = mode(body)?;
    let id = text(body, "account_id")?;
    let keys = page_ids(&body["keys"], HISTORY_LIMIT)?;
    check_accounts(host, &[id]).await?;
    let key = media_key(kind, id).unwrap_or_else(|| account_key(id));
    let (_, state) = get(host, &key).await?;
    details(state, kind, &keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 上限按实际请求的账号和记录分别限制，重复标识不能额外占用读取名额。
    #[test]
    fn validates_page_size_identity_and_mode() {
        for limit in [ACCOUNT_LIMIT, HISTORY_LIMIT] {
            let mut ids: Vec<_> = (0..limit).map(|i| i.to_string()).collect();
            assert_eq!(page_ids(&json!(ids), limit).unwrap(), ids);
            ids.push("extra".into());
            for invalid in [
                json!(ids),
                json!([]),
                json!(["a", "a"]),
                json!([""]),
                json!([1]),
                Value::Null,
            ] {
                assert!(page_ids(&invalid, limit).is_err());
            }
        }
        assert!(mode(&json!({"mode":"settings"})).is_err());
        assert_eq!(
            media_key(mode(&json!({"mode":"audio"})).unwrap(), "a"),
            Some("audio.a".into())
        );
        assert_eq!(media_key(RunKind::Pelican, "a"), Some("pelican.a".into()));
        assert!(media_key(RunKind::Tibo, "a").is_none());
        assert!(media_key(RunKind::Candy, "a").is_none());
    }

    /// 使用接近单账号存储上限的长回答，确认列表只返回判定、统计及最新用量。
    #[test]
    fn compact_rows_do_not_scale_with_answer_length() {
        let record = json!({"run_id":"run", "time":"ts","model":"m","effort":"low","status":"completed",
            "ok":false,"answer":"糖果".repeat(1900),"input_tokens":3,"output_tokens":12,"_round_size":1});
        let state = json!({"results":vec![record.clone();20],"tibo_results":[{"status":"failed","error":"错误".repeat(100)}],
            "inspection_enabled":false,"next_at_ms":5,"verdict":"normal","_alert_ids":["hidden"]});
        let row = compact(state);
        let marks = row["results"].as_array().unwrap();
        assert_eq!(marks.len(), 20);
        assert_eq!(row["inspection_enabled"], false);
        assert_eq!(row["next_at_ms"], 5);
        assert_eq!(row["verdict"], "normal");
        assert!(row.get("_alert_ids").is_none());
        assert_eq!(
            marks[0],
            json!({"run_id":"run","time":"ts","model":"m","effort":"low","status":"completed","ok":false})
        );
        assert_eq!(marks[19]["output_tokens"], 12);
        assert_eq!(
            row[TIBO_HISTORY][0]["error"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            81
        );
        assert!(row.to_string().len() * ACCOUNT_LIMIT < 1024 * 1024);
        assert!(outcome(&record).get("answer").is_none());
    }

    /// 十个合法账号各有二十条超长模型名时，一屏仍不能突破 CPR 管理响应上限。
    #[test]
    fn oversized_summary_page_resumes_at_last_emitted_id() {
        let ids = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
        let records = vec![json!({"model":"m".repeat(5300)}); 20];
        let rows = ids
            .iter()
            .rev()
            .map(|id| {
                (
                    id.to_string(),
                    json!({"account_id":id,"state":{"results":records}}),
                )
            })
            .collect();
        let page = summary_page(&ids, rows).unwrap();
        assert_eq!(page["accounts"].as_array().unwrap().len(), 9);
        assert_eq!(page["next_cursor"], "i");
        assert!(page.to_string().len() <= 1024 * 1024);
    }

    /// 同一轮新增记录后仍按指定顺序取出原回答，已淘汰的记录不得以其他回答替换。
    #[test]
    fn history_uses_stable_keys_and_public_fields() {
        let a = json!({"run_id":"run.1","time":"first","answer":"first","_round_size":1});
        let b = json!({"run_id":"run.1","time":"second","answer":"second"});
        let tibo = json!({"run_id":"run.1","time":"first","answer":"True"});
        let state = json!({"results":[a,b,{"run_id":"new","time":"third"}],"tibo_results":[tibo],"_alert_ids":["hidden"]});
        let page = details(
            state.clone(),
            RunKind::Candy,
            &["run.1.second", "run.1.first"],
        )
        .unwrap();
        assert_eq!(
            page,
            json!({"records":[b,{"run_id":"run.1","time":"first","answer":"first"}]})
        );
        assert_eq!(
            details(state.clone(), RunKind::Tibo, &["run.1.first"]).unwrap(),
            json!({"records":[tibo]})
        );
        assert!(details(state, RunKind::Candy, &["run.1.first", "expired"]).is_err());
        assert!(details(json!({}), RunKind::Audio, &["missing"]).is_err());
        let legacy = json!({"time":"old","answer":"21"});
        assert_eq!(
            details(json!({"results":[legacy]}), RunKind::Candy, &[".old"]).unwrap()["records"][0],
            legacy
        );
    }

    /// 音频详情保留判定说明，绘图按归档 ID 打开，不依赖不存在的文本轮次。
    #[test]
    fn media_pages_preserve_detail_fields() {
        let audio = json!({"run_id":"a","time":"t","message":"已接收","audio_result":"accepted"});
        let picture = json!({"id":"picture","variant":"original","time":"t","status":"completed"});
        for (kind, key, record) in [
            (RunKind::Audio, "a.t", audio),
            (RunKind::Pelican, "picture", picture),
        ] {
            let state = json!({"results":[record]});
            assert_eq!(
                record_key(&compact(state.clone())["results"][0]).as_deref(),
                Some(key)
            );
            assert_eq!(
                details(state, kind, &[key]).unwrap(),
                json!({"records":[record]})
            );
        }
    }
}
