//! 账号目录和旧版完整快照共享宿主游标与管理响应的字节限制。
use super::*;

// CPR 3.70 的管理响应上限为 1 MiB，按最终编码的正文计费，不按账号数或字符数计算。
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// 增量计算页面大小，避免每加入一个账号就重新序列化整页。
pub(super) struct Page {
    /// 首页含全局配置；续页只附带用于核对一致性的设置版本。
    data: Value,
    /// 不含续页游标的已编码字节数，包含空数组括号和记录间的逗号。
    bytes: usize,
}

/// 与管理响应使用相同的紧凑 JSON 编码，计入中文、换行及引号转义。
fn encoded_len(value: &Value) -> Result<usize, PluginFault> {
    serde_json::to_vec(value)
        .map(|b| b.len())
        .map_err(|_| fault("快照编码失败"))
}

impl Page {
    /// 先扣除固定内容；过大的全局配置无法通过拆分账号解决。
    pub(super) fn new(mut data: Value) -> Result<Self, PluginFault> {
        data["accounts"] = json!([]);
        let bytes = encoded_len(&data)?;
        if bytes > MAX_BODY_BYTES {
            return Err(fault("客户端 Key 和巡检配置超过管理响应上限"));
        }
        Ok(Self { data, bytes })
    }

    /// 为可能的续页预留最后一个账号 ID；装不下的账号在下一页完整读取。
    pub(super) fn push(&mut self, row: Value, more: bool) -> Result<bool, PluginFault> {
        let rows = self.data["accounts"].as_array_mut().unwrap();
        let bytes = self.bytes + usize::from(!rows.is_empty()) + encoded_len(&row)?;
        let reserve = if more {
            br#","next_cursor":"#.len() + encoded_len(&row["account_id"])?
        } else {
            0
        };
        if bytes + reserve > MAX_BODY_BYTES {
            if rows.is_empty() {
                return Err(fault("单个账号历史与快照配置超过管理响应上限"));
            }
            return Ok(false);
        }
        rows.push(row);
        self.bytes = bytes;
        Ok(true)
    }

    /// 游标取实际返回的末项，不用被截断的宿主页尾，否则会跳过整段账号。
    pub(super) fn finish(mut self, more: bool) -> Result<Value, PluginFault> {
        if more {
            let last = self.data["accounts"]
                .as_array()
                .unwrap()
                .last()
                .ok_or_else(|| fault("账号分页未返回有效游标，请刷新"))?;
            self.data["next_cursor"] = json!(text(last, "account_id")?);
        }
        Ok(self.data)
    }
}

/// 目录只返回筛选、批量勾选所需的身份和运行状态，旧版快照仍按账号完整返回历史。
pub(super) async fn read(
    host: &HostClient,
    running: &Running,
    alerts: &Alerts,
    cursor: Option<&str>,
    directory: bool,
) -> Result<Value, PluginFault> {
    let (version, s) = get(host, "settings").await?;
    let mut settings = settings(s);
    settings.as_object_mut().unwrap().remove(SCHEDULE);
    let window = if directory {
        None
    } else {
        Some(effective_inspection_window(host, &settings).await?)
    };
    let now = now_ms();
    let (mut page, list, next) = if let Some(after) = cursor {
        let (list, next) = account_page(host, Some(after.to_owned())).await?;
        (Page::new(json!({"settings_version": version}))?, list, next)
    } else {
        let data = json!({
            "keys": keys(host).await?,
            "settings": settings,
            "settings_version": version,
            "prompt": PROMPT,
            "tibo_prompt": TIBO_PROMPT,
            "pelican_variants": pelican::variants_json(),
            "feishu_alerts": alerts.status(),
            "audio_model": audio::MODEL,
            "audio_sample_id": audio::SAMPLE_ID,
        });
        let (list, next) = if directory {
            account_page(host, None).await?
        } else {
            (accounts(host).await?, None)
        };
        (Page::new(data)?, list, next)
    };
    let count = list.len();
    for (i, mut a) in list.into_iter().enumerate() {
        let id = a["account_id"].as_str().unwrap().to_owned();
        if let Some(window) = &window {
            let (v, state) = get(host, &account_key(&id)).await?;
            let (_, pl_state) = get(host, &pelican_key(&id)).await?;
            let (_, audio_state) = get(host, &audio_key(&id)).await?;
            if let Some(due) = state["next_at_ms"].as_i64() {
                a["next_inspection_at_ms"] = json!(window.next_allowed(due.max(now)));
            }
            a["state"] = public_state(state);
            a["version"] = json!(v);
            a["pelicans"] = json!(pl_state["results"].as_array().cloned().unwrap_or_default());
            a["audios"] = json!(
                audio_state["results"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            );
        }
        let active = running.lock().unwrap().get(&id).copied();
        a["running"] = json!(matches!(active, Some(RunKind::Candy | RunKind::Tibo)));
        a["pelican_running"] = json!(active == Some(RunKind::Pelican));
        a["audio_running"] = json!(active == Some(RunKind::Audio));
        if !page.push(a, i + 1 < count || next.is_some())? {
            return page.finish(true);
        }
    }
    page.finish(next.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 确保旧客户端在小快照和空目录上仍收到原格式，无多余游标。
    #[test]
    fn small_pages_keep_the_snapshot_contract() {
        let data = json!({"settings_version": null, "keys": [], "settings": {"group_id": ""}});
        let mut page = Page::new(data.clone()).unwrap();
        let mut expected = data;
        expected["accounts"] = json!([]);
        assert_eq!(
            Page::new(expected.clone()).unwrap().finish(false).unwrap(),
            expected
        );
        let a = json!({"account_id":"一", "state":{"results":[{"answer":"21"}]}});
        assert!(page.push(a.clone(), false).unwrap());
        expected["accounts"] = json!([a]);
        assert_eq!(page.finish(false).unwrap(), expected);
    }

    /// 在恰好 1 MiB 的边界验证多字节正文、JSON 转义、数组逗号与游标的开销。
    #[test]
    fn full_page_ends_at_last_returned_account() {
        let first = json!({"account_id":"a", "answer":"糖果\n\"21\"".repeat(1000)});
        let mut last = json!({"account_id":"乙\\\"", "answer":""});
        let expected = json!({"settings_version": 4, "accounts": [first, last], "next_cursor": last["account_id"]});
        last["answer"] = json!("x".repeat(MAX_BODY_BYTES - encoded_len(&expected).unwrap()));
        let mut page = Page::new(json!({"settings_version": 4})).unwrap();
        assert!(page.push(first, true).unwrap());
        assert!(page.push(last.clone(), true).unwrap());
        // 末页不需要游标，使用比游标本身更大的真实账号行验证越界。
        let third = json!({"account_id":"c", "state":{"results":[]}});
        assert!(!page.push(third, false).unwrap());
        let out = page.finish(true).unwrap();
        assert_eq!(out["accounts"][1], last);
        assert_eq!(out["next_cursor"], last["account_id"]);
        assert_eq!(encoded_len(&out).unwrap(), MAX_BODY_BYTES);
    }

    /// 元数据或单行无法放下时明确报错，不返回无法推进的空页。
    #[test]
    fn rejects_impossible_pages() {
        let huge = "x".repeat(MAX_BODY_BYTES);
        assert!(Page::new(json!({"keys":[huge]})).is_err());
        let mut page = Page::new(json!({})).unwrap();
        assert!(
            page.push(json!({"account_id":"a","answer":huge}), false)
                .is_err()
        );
        assert!(page.finish(true).is_err());
    }
}
