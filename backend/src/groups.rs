//! 账号事实只包含分组 ID；管理页通过宿主的只读选项目录批量补齐名称。
use crate::state::fault;
use gateway_plugin_sdk::{
    PluginFault,
    call::middleware::http::Version,
    client::{HostClient, HttpBody, HttpFrame, HttpRequest},
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{collections::HashSet, time::Duration};

const PAGE_SIZE: usize = 200;
const MAX_PAGE_BYTES: usize = 256 * 1024;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);

/// 通过宿主自身的管理路由读取轻量选项，不拼接外部地址或转发管理员凭据。
async fn read_page(host: &HostClient, page: u64) -> Result<Value, PluginFault> {
    let mut reply = host
        .dispatch_http(HttpRequest {
            method: "GET".into(),
            uri: format!("/api/admin/account-groups/options?page={page}&pageSize={PAGE_SIZE}"),
            version: Version::Http11,
            headers: vec![],
            body: HttpBody::empty(),
            settings: Value::Null,
            timeout_ms: Some(LOOKUP_TIMEOUT.as_millis() as u64),
        })
        .await?;
    if reply.status != 200 {
        reply.body.close().await?;
        return Err(fault("宿主分组选项不可用"));
    }
    let mut bytes = Vec::new();
    // 同一页的正文可能分帧到达，超出轻量选项的大小上限就释放句柄。
    while let Some(frame) = reply.body.read().await? {
        if let HttpFrame::Data(chunk) = frame {
            if bytes.len() + chunk.len() > MAX_PAGE_BYTES {
                reply.body.close().await?;
                return Err(fault("宿主分组选项响应过大"));
            }
            bytes.extend(chunk);
        }
    }
    serde_json::from_slice(&bytes).map_err(|_| fault("宿主分组选项响应无效"))
}

/// 只返回请求范围内的 ID 和名称；停用分组也可能仍被历史巡检配置引用。
fn collect_page(
    reply: &Value,
    page: u64,
    ids: &HashSet<&str>,
    names: &mut Map<String, Value>,
) -> Result<bool, PluginFault> {
    let data = &reply["data"];
    let invalid = || fault("宿主分组选项格式无效");
    if reply["code"] != 200 || data["page"]["page"] != page {
        return Err(invalid());
    }
    let total = data["page"]["totalPages"].as_u64().ok_or_else(invalid)?;
    for item in data["items"].as_array().ok_or_else(invalid)? {
        let id = item["id"].as_str().ok_or_else(invalid)?;
        if ids.contains(id)
            && let Some(name) = item["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            names.insert(id.into(), Value::String(name.into()));
        }
    }
    Ok(page < total && names.len() < ids.len())
}

/// 按宿主分页上限批量解析当前选择器的分组，所有页共享超时预算，不按账号逐个查询。
pub async fn names(host: &HostClient, body: &Value) -> Result<Value, PluginFault> {
    let ids =
        HashSet::<&str>::deserialize(&body["group_ids"]).map_err(|_| fault("分组 ID 列表无效"))?;
    let mut names = Map::new();
    if !ids.is_empty() {
        tokio::time::timeout(LOOKUP_TIMEOUT, async {
            let mut page = 1;
            while collect_page(&read_page(host, page).await?, page, &ids, &mut names)? {
                page += 1;
            }
            Ok::<_, PluginFault>(())
        })
        .await
        .map_err(|_| fault("读取宿主分组名称超时"))??;
    }
    Ok(Value::Object(names))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 只投影关联分组，跨页读到已停用的目标后不再请求无关页面。
    #[test]
    fn resolves_names_across_pages_without_leaking_other_fields() {
        let ids = HashSet::from(["grp_a", "grp_b"]);
        let mut names = Map::new();
        let first = json!({"code":200,"data":{"items":[
            {"id":"grp_a","name":"日常组","color":"#123456FF","enabled":true},
            {"id":"other","name":"其他提供商"}
        ],"page":{"page":1,"totalPages":3}}});
        let second = json!({"code":200,"data":{"items":[
            {"id":"grp_b","name":"备用组","enabled":false}
        ],"page":{"page":2,"totalPages":3}}});
        assert!(collect_page(&first, 1, &ids, &mut names).unwrap());
        assert!(!collect_page(&second, 2, &ids, &mut names).unwrap());
        assert_eq!(
            Value::Object(names),
            json!({"grp_a":"日常组","grp_b":"备用组"})
        );
    }

    /// 已删除分组不伪造名称，异常响应和错误页码不能污染已有映射。
    #[test]
    fn distinguishes_missing_groups_from_failed_lookups() {
        let ids = HashSet::from(["grp_a"]);
        let mut names = Map::new();
        let last = json!({"code":200,"data":{"items":[],"page":{"page":1,"totalPages":0}}});
        assert!(!collect_page(&last, 1, &ids, &mut names).unwrap());
        assert!(collect_page(&last, 2, &ids, &mut names).is_err());
        assert!(collect_page(&json!({"code":403}), 1, &ids, &mut names).is_err());
        assert!(names.is_empty());
    }
}
