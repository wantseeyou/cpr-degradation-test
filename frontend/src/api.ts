export interface Result {
  run_id: string; time: string; model: string; effort: string; status: string; ok: boolean
  answer?: string; error?: string; skipped?: boolean; duration_ms?: number; input_tokens?: number
  output_tokens?: number; reasoning_tokens?: number; inspection?: boolean
}
export type TextMode = 'candy' | 'tibo'
export type InspectionMode = TextMode | 'pelican' | 'audio'
export interface AudioResult {
  run_id: string; time: string; model: string; effort: string; sample_id?: string
  status: string; ok: boolean; audio_result: 'accepted' | 'unsupported' | 'inconclusive'
  message?: string; error?: string; duration_ms?: number
  input_tokens?: number; output_tokens?: number; reasoning_tokens?: number
  inspection?: boolean; request_id?: string
}
/** 跨页搜索、筛选和批量选择使用的账号目录，不含任何检测记录。 */
export interface AccountRef {
  account_id: string; name: string; email: string | null; alias: string; enabled: boolean; plan_type?: string
  group_ids: string[]; running: boolean; pelican_running: boolean; audio_running: boolean
}
/** 当前页的账号，只有所选检测方式具有结果摘要。 */
export interface Account extends AccountRef {
  next_inspection_at_ms?: number
  version: number | null
  state: { results?: Result[]; tibo_results?: Result[]; verdict?: string; inspection_enabled?: boolean; next_at_ms?: number }
  pelicans: PelicanResult[]
  audios: AudioResult[]
}
export interface PelicanResult {
  id: string; time: string; model: string; effort: string; variant: string; status: string
  error?: string; duration_ms?: number; input_tokens?: number; output_tokens?: number; reasoning_tokens?: number
  inspection?: boolean
}
export interface Settings {
  enabled: boolean; inspection_mode: InspectionMode; pelican_variant: string
  client_key_id: string; group_id: string; model: string; effort: string
  inspection_start: string; inspection_end: string
  /** 自动巡检可同时检测的不同账号数。 */
  inspection_concurrency: number
  /** 每路完成一个账号后，到接取下一账号的等待秒数。 */
  inspection_interval_seconds: number
  min_wait_minutes: number; max_wait_minutes: number; max_tests_per_account: number
}
export interface Snapshot {
  accounts: AccountRef[]; keys: { id: string; name: string; enabled: boolean }[]
  settings: Settings; settings_version: number | null; prompt: string; tibo_prompt: string
  pelican_variants: { id: string; label: string; prompt: string }[]
  audio_model?: string; audio_sample_id?: string
}
declare global {
  interface Window {
    codexProxyPlugin: { request(input: {method: string; path: string; contentType?: string; body?: string}): Promise<{status: number; contentType: string; body: ArrayBuffer}> }
  }
}
// 与 CPR 的 MAXIMUM_MANAGEMENT_IN_FLIGHT 一致；高并发测试期间刷新、翻页和预览也共用这条通道。
const managementSlots = 8
const waiting: Array<() => void> = []
let inFlight = 0

// 超过宿主上限时排队而不是丢弃请求。停止批量仅阻止还没交给宿主的请求。
export async function request<T>(path: string, data?: unknown, signal?: AbortSignal): Promise<T> {
  if (inFlight < managementSlots) inFlight++
  else await new Promise<void>(resolve => waiting.push(resolve))
  try {
    if (signal?.aborted) throw signal.reason
    const reply = await window.codexProxyPlugin.request({ path, method: data === undefined ? 'GET' : 'POST', ...(data === undefined ? {} : {contentType: 'application/json', body: JSON.stringify(data)}) })
    const value = JSON.parse(new TextDecoder().decode(reply.body))
    if (reply.status < 200 || reply.status >= 300) throw new Error(value?.error?.message || `加载失败（${reply.status}）`)
    return value as T
  } finally {
    // 有等待者时直接把名额移交给队首，避免新请求插队或超额。
    const next = waiting.shift()
    if (next) next()
    else inFlight--
  }
}

// 目录沿用旧快照的游标协议；只有全部目录页成功才能把筛选结果用作批量目标。
export async function readSnapshot(path: 'snapshot' | 'directory' = 'snapshot'): Promise<Snapshot> {
  type Page = Pick<Snapshot, 'accounts' | 'settings_version'> & { next_cursor?: string }
  const { next_cursor, ...snapshot } = await request<Snapshot & Page>(path)
  if (next_cursor === undefined) return snapshot

  const seen = new Set(snapshot.accounts.map(a => a.account_id))
  let cursor: string | undefined = next_cursor
  while (cursor !== undefined) {
    if (!cursor || cursor !== snapshot.accounts.at(-1)?.account_id) {
      throw new Error('账号分页游标无效，请刷新。')
    }
    const page: Page = await request<Page>(path + '-page', { cursor })
    if (page.settings_version !== snapshot.settings_version) {
      throw new Error('读取期间巡检设置已更新，请刷新。')
    }
    if (!page.accounts.length && page.next_cursor !== undefined) {
      throw new Error('账号分页没有进展，请刷新。')
    }
    for (const account of page.accounts) {
      if (seen.has(account.account_id)) throw new Error('账号分页重复，请刷新。')
      seen.add(account.account_id)
      snapshot.accounts.push(account)
    }
    cursor = page.next_cursor
  }
  return snapshot
}

/** 弹窗每次最多请求五条完整日志，不改变每种检测最近 20 条的保留上限。 */
export const historySize = 5

// 只补读被 1 MiB 上限截断的本页余项，不自动读取用户尚未翻到的账号。
export async function readAccountPage(ids: string[], mode: InspectionMode, fresh = false) {
  type Summary = Pick<Account, 'account_id' | 'state' | 'version' | 'audios' | 'pelicans' | 'next_inspection_at_ms'>
  const rows: Summary[] = []
  while (rows.length < ids.length) {
    const { accounts, next_cursor } = await request<{ accounts: Summary[]; next_cursor?: string }>('account-page', {
      account_ids: ids.slice(rows.length), mode, fresh: fresh && !rows.length,
    })
    if (!accounts.length || accounts.some((row, i) => row.account_id !== ids[rows.length + i] || !row.state)) {
      throw new Error('账号摘要不完整，请刷新。')
    }
    rows.push(...accounts)
    if (next_cursor !== (rows.length < ids.length ? rows.at(-1)?.account_id : undefined)) {
      throw new Error('账号摘要分页游标无效，请刷新。')
    }
  }
  return rows
}

// 使用打开弹窗时的稳定记录标识翻页，巡检插入新记录不会改变旧页内容。
export async function readHistoryPage(account_id: string, mode: InspectionMode, keys: string[]) {
  const { records } = await request<{ records: (Result | AudioResult | PelicanResult)[] }>('history-page', {
    account_id, mode, keys,
  })
  if (records.length !== keys.length) throw new Error('历史记录不完整，请重试。')
  return records
}
