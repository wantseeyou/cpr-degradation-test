import type { Account, Snapshot } from './api'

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
