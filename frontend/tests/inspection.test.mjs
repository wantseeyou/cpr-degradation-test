import test from 'node:test'
import assert from 'node:assert/strict'
import { inspectionPace, snapshotPolicy } from '../src/inspection.ts'

test('切换到全部巡检组：编辑中保留草稿，保存后拒绝旧轮询并接收新快照', () => {
  const current = { settings: { enabled: true, group_id: 'night' }, settings_version: 3 }
  const draft = { group_id: '', enabled: true }
  assert.equal(snapshotPolicy(undefined, undefined, draft), 'sync')
  assert.equal(snapshotPolicy(current, 3, draft), 'keep-draft')
  current.settings.group_id = ''
  current.settings_version = 4
  assert.equal(snapshotPolicy(current, 3, draft), 'discard')
  assert.equal(snapshotPolicy(current, 4, draft), 'sync')
  assert.equal(snapshotPolicy(current, null, draft), 'discard')
})

test('调度说明只使用换号秒数与并发数，不混用单账号复检分钟数', () => {
  const settings = { inspection_concurrency: 3, inspection_interval_seconds: 5, min_wait_minutes: 30 }
  const summary = inspectionPace(settings)
  assert.equal(summary.valid, true)
  assert.match(summary.text, /同时检测 3 个账号.*等待 5 秒/)
  const immediate = inspectionPace({ ...settings, inspection_interval_seconds: 0 })
  assert.equal(immediate.valid, true)
  assert.match(immediate.text, /立即/)
})

test('允许调度边界值，清空、非整数及越界时阻止保存', () => {
  for (const [count, seconds, valid] of [
    [1, 30, true], [10, 3600, true], [0, 30, false], [11, 30, false],
    [1.5, 30, false], ['', 30, false], [2, '', false], [2, -1, false],
    [2, 3601, false], [2, 0.5, false],
  ]) {
    const result = inspectionPace({ inspection_concurrency: count, inspection_interval_seconds: seconds })
    assert.equal(result.valid, valid, `并发 ${count}，换号 ${seconds} 秒`)
  }
})
