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
export interface Account {
  account_id: string; name: string; email: string | null; alias: string; enabled: boolean; plan_type?: string
  next_inspection_at_ms?: number
  group_ids: string[]; running: boolean; version: number | null
  state: { results?: Result[]; tibo_results?: Result[]; verdict?: string; inspection_enabled?: boolean; next_at_ms?: number }
  pelicans: PelicanResult[]; pelican_running: boolean
  audios: AudioResult[]; audio_running: boolean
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
  accounts: Account[]; keys: { id: string; name: string; enabled: boolean }[]
  settings: Settings; settings_version: number | null; prompt: string; tibo_prompt: string
  pelican_variants: { id: string; label: string; prompt: string }[]
  audio_model?: string; audio_sample_id?: string
}
declare global {
  interface Window {
    codexProxyPlugin: { request(input: {method: string; path: string; contentType?: string; body?: string}): Promise<{status: number; contentType: string; body: ArrayBuffer}> }
  }
}
export async function request<T>(path: string, data?: unknown): Promise<T> {
  const reply = await window.codexProxyPlugin.request({ path, method: data === undefined ? 'GET' : 'POST', ...(data === undefined ? {} : {contentType: 'application/json', body: JSON.stringify(data)}) })
  const value = JSON.parse(new TextDecoder().decode(reply.body))
  if (reply.status < 200 || reply.status >= 300) throw new Error(value?.error?.message || `加载失败（${reply.status}）`)
  return value as T
}

// 只有全部页面读取成功才发布快照，避免续页失败后将部分账号当成「全部」。
export async function readSnapshot(): Promise<Snapshot> {
  type Page = Pick<Snapshot, 'accounts' | 'settings_version'> & { next_cursor?: string }
  const { next_cursor, ...snapshot } = await request<Snapshot & Page>('snapshot')
  if (next_cursor === undefined) return snapshot

  const seen = new Set(snapshot.accounts.map(a => a.account_id))
  let cursor: string | undefined = next_cursor
  while (cursor !== undefined) {
    if (!cursor || cursor !== snapshot.accounts.at(-1)?.account_id) {
      throw new Error('账号分页游标无效，请刷新。')
    }
    const page: Page = await request<Page>('snapshot-page', { cursor })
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
