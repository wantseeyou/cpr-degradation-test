import type { Outcome } from './runFeedback'

/** CPR 管理桥有 8 个请求位置，手动批量最多用 6 个，给目录与历史读取留出空间。 */
export const maxBatchConcurrency = 6

// 每个名额独立补位，较慢的账号不会让其他名额空等；同一账号的多次检测仍在后端串行。
export async function runAccountBatch(
  ids: string[],
  concurrency: number,
  signal: AbortSignal,
  execute: (id: string) => Promise<Outcome>,
  progress: (finished: number) => void,
) {
  if (!Number.isInteger(concurrency) || concurrency < 1 || concurrency > maxBatchConcurrency) {
    throw new Error('批量并发数必须是 1–6 的整数')
  }
  if (new Set(ids).size !== ids.length) throw new Error('账号列表重复，请刷新后重试。')
  const results: Outcome[] = []
  let next = 0

  // 领取下标前不让出执行权，停止后只收齐已发出的请求，不取消或重试可能已计费的调用。
  async function worker() {
    while (!signal.aborted && next < ids.length) {
      const id = ids[next++]
      try {
        results.push(await execute(id))
      } catch (e) {
        if (signal.aborted && e === signal.reason) return
        results.push({ kind: 'failed', reason: e instanceof Error ? e.message : '测试请求失败' })
      }
      progress(results.length)
    }
  }

  await Promise.all(Array.from({ length: Math.min(ids.length, concurrency) }, worker))
  return results
}
