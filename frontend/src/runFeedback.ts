import type { Account, AudioResult, InspectionMode, PelicanResult, Result, TextMode } from './api'

// 糖果与 Tibo 分开取历史，旧账号首次进入 Tibo 时没有对应记录。
export function textRecords(state: Account['state'], mode: TextMode): Result[] {
  return (mode === 'tibo' ? state.tibo_results : state.results) ?? []
}

// 与后端 record_key 一致，旧导入记录没有轮次编号时仍能按时间定位。
export function historyKey(record: Result | AudioResult | PelicanResult) {
  return 'id' in record ? record.id : (record.run_id ?? '') + '.' + record.time
}

// 查看记录不要求账号仍在启用；倒序只作用于弹窗，列表仍按时间正序展示。
export function historyEntries(account: Account, mode: InspectionMode) {
  const records = mode === 'pelican' ? account.pelicans
    : mode === 'audio' ? account.audios : textRecords(account.state, mode)
  return (records ?? []).map(record => ({ key: historyKey(record), record })).reverse()
}

// 历史弹窗按本题保留的全部有效判定统计，缺少判定的旧记录不算作答错。
export function historyScore(records: Result[]) {
  const graded = records.filter(r => r.status === 'completed' && typeof r.ok === 'boolean' && !r.error && !r.skipped)
  const passed = graded.filter(r => r.ok).length
  return { passed, total: graded.length, rate: graded.length ? Math.round(passed / graded.length * 100) + '%' : '—' }
}

// 模型名称的首尾空格不应使同一次测试在结果标记和正确率中分属两种配置。
export function matchesTextScope(record: Result, model: string, effort: string) {
  return record.model?.trim() === model.trim() && record.effort === effort
}

// 只统计当前模型和推理强度下有明确结论的回答。
export function textScore(records: Result[], model: string, effort: string) {
  return historyScore(records.filter(r => matchesTextScope(r, model, effort)))
}

// 当前配置没有有效样本时，单独标明历史口径，不能用历史覆盖有效的 0%。
export function listScore(records: Result[], model: string, effort: string) {
  const current = textScore(records, model, effort)
  if (current.total) return { ...current, historical: false }
  const history = historyScore(records)
  return { ...history, historical: history.total > 0 }
}

// 列表、提示和历史共用后端判定，不从模型的原始文本二次猜测结论。
export function textVerdict(mode: TextMode, r?: Result) {
  if (!r) return { kind: 'idle', icon: 'clock', label: '尚未测试' }
  if (r.skipped) return { kind: 'skip', icon: 'ban', label: '已跳过' }
  if (mode === 'tibo' && (r.error || r.status !== 'completed')) return { kind: 'err', icon: 'alert', label: '无法判断' }
  if (r.error) return { kind: 'err', icon: 'alert', label: '请求出错' }
  return r.ok
    ? { kind: 'ok', icon: 'check-circle', label: mode === 'tibo' ? 'True · 正常' : '答对' }
    : { kind: 'bad', icon: 'x-circle', label: mode === 'tibo' ? 'False · 疑似降智' : '答错' }
}

// A remote HTTP dashboard or an older WebView may lack randomUUID even when
// getRandomValues is available. Never reuse an ID: the host deduplicates runs.
export function newRunId(source = globalThis.crypto): string {
  if (typeof source?.randomUUID === 'function') return source.randomUUID()
  if (typeof source?.getRandomValues !== 'function') {
    throw new Error('无法生成测试编号，请使用 HTTPS 或更新浏览器。')
  }
  const bytes = source.getRandomValues(new Uint8Array(16))
  bytes[6] = (bytes[6] & 0x0f) | 0x40
  bytes[8] = (bytes[8] & 0x3f) | 0x80
  const hex = Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('')
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join('-')
}

export type Outcome = {
  kind: 'done' | 'queued' | 'failed' | 'skipped' | 'unknown'
  reason?: string
}
type RecordStatus = { status: string; error?: string; skipped?: boolean }

export function recordOutcome(record?: RecordStatus): Outcome {
  if (!record) return { kind: 'unknown', reason: '尚未读到本次结果，请刷新历史确认。' }
  if (record.skipped) return { kind: 'skipped', reason: '本次测试已跳过。' }
  if (record.status === 'inconclusive') return { kind: 'unknown', reason: '回答不是单独的 True 或 False，无法判断。' }
  if (record.error || record.status !== 'completed') {
    return { kind: 'failed', reason: record.error || '模型未返回完整结果。' }
  }
  // A wrong answer is still a completed test, not a transport failure.
  return { kind: 'done' }
}

// 糖果和 Tibo 的接口完成不代表模型成功，需要逐次核对本轮编号下的历史。
export function candyOutcome(history: (RecordStatus & { run_id: string })[] | undefined, id: string, runs: number): Outcome {
  const results = Array.from({ length: runs }, (_, i) =>
    recordOutcome(history?.find(r => r.run_id === id + '.' + i)))
  return results.find(r => r.kind === 'failed')
    ?? results.find(r => r.kind !== 'done')
    ?? { kind: 'done' }
}

export function batchSummary(label: string, results: Outcome[], remaining: number) {
  const count = (kind: Outcome['kind']) => results.filter(r => r.kind === kind).length
  const done = count('done'), queued = count('queued'), failed = count('failed')
  const skipped = count('skipped'), unknown = count('unknown')
  const detail = [
    done && '已取得结果 ' + done,
    queued && '已加入后台队列 ' + queued,
    failed && '请求失败 ' + failed,
    skipped && '已跳过 ' + skipped,
    unknown && '待确认 ' + unknown,
    remaining && '未执行 ' + remaining,
  ].filter(Boolean).join('，')
  const reason = results.find(r => r.kind === 'failed')?.reason ?? results.find(r => r.kind === 'unknown')?.reason
  const ok = results.length > 0 && done + queued === results.length && remaining === 0
  const title = label + (remaining ? '已停止' : '') + '（按账号）：'
  return { ok, text: title + (detail || '没有可测试的账号') + (reason ? '。' + reason : '') }
}
