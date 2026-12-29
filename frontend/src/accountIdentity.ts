import type { Account, AccountRef, Settings, Snapshot } from './api'

/** 只决定列表展示哪些账号，不改变宿主启用状态或巡检资格。 */
export type AccountStatus = 'enabled' | 'disabled' | 'all'

// 账号可同时属于多个组；空分组表示全部 OpenAI 账号，包含未绑定分组的账号。
export function inGroup(account: AccountRef, groupId: string) {
  return !groupId || account.group_ids.includes(groupId)
}

// 宿主会保留上次排期；只有仍在已保存巡检范围内的账号才能把它当作下次巡检时间。
export function inspectionExclusion(account: Account, settings: Settings) {
  if (!account.enabled) return '账号已停用'
  if (!settings.enabled) return '巡检未开启'
  if (!inGroup(account, settings.group_id)) return '不在巡检组'
  if (account.state.inspection_enabled === false) return '未参与巡检'
  return ''
}

// 列表、设置草稿和已生效的巡检分组都可能暂时没有成员，仍需能显示原来的名称。
export function accountGroupIds(accounts: AccountRef[], ...scopes: (string | undefined)[]) {
  const ids = new Set(accounts.flatMap(a => a.group_ids))
  for (const id of scopes) if (id) ids.add(id)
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

// 先按状态和原始身份筛选再生成显示文本，截图脱敏时不改变批量检测的目标。
export function accountRows(accounts: AccountRef[], search: string, masked: boolean, status: AccountStatus = 'all'): AccountRef[] {
  const query = search.trim().toLowerCase()
  return accounts.filter(a => {
    if (status !== 'all' && a.enabled !== (status === 'enabled')) return false
    return !query || [a.name, a.email, a.account_id, '账号 ' + a.alias]
      .some(value => value?.toLowerCase().includes(query))
  }).map(a => {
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
