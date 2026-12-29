import type { Account, Snapshot } from './api'

// 保留当前筛选和实际巡检的分组，即使暂时没有成员，也能分别显示两者的名称。
export function accountGroupIds(accounts: Account[], selected: string, saved?: string) {
  const ids = new Set(accounts.flatMap(a => a.group_ids))
  if (selected) ids.add(selected)
  if (saved) ids.add(saved)
  return [...ids]
}

// 仅替换显示名称，筛选和巡检始终提交原 ID；名称缺失时不猜测分组归属。
export function accountGroupOptions(ids: string[], names: Record<string, string>, masked: boolean) {
  return [
    { value: '', label: '全部 OpenAI 分组' },
    ...ids.map((id, index) => ({
      value: id,
      label: masked ? `分组 ${index + 1}` : names[id] || id,
    })),
  ]
}

// 先按原始身份筛选再生成显示文本，截图脱敏时不改变批量检测的目标。
export function accountRows(accounts: Account[], search: string, masked: boolean): Account[] {
  const query = search.trim().toLowerCase()
  return accounts.filter(a => !query || [a.name, a.email, a.account_id, '账号 ' + a.alias]
    .some(value => value?.toLowerCase().includes(query))
  ).map(a => {
    if (masked) return { ...a, name: '账号 ' + a.alias, email: null }
    const email = a.email?.trim()
    const name = a.name.trim() || email || a.account_id
    return { ...a, name, email: email && email.toLowerCase() !== name.toLowerCase() ? email : null }
  })
}

// 选择器只展示启用的 Key；切换脱敏不改变提交给宿主的记录 ID。
export function clientKeyOptions(keys: Snapshot['keys'], masked: boolean) {
  return keys.filter(k => k.enabled).map((k, index) => ({
    value: k.id,
    label: masked ? `Key ${index + 1}` : k.name.trim() || k.id,
  }))
}
