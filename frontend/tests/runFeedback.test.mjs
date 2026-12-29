// Run with Node 24: node --test frontend/tests/runFeedback.test.mjs
import test from 'node:test'
import assert from 'node:assert/strict'
import { batchSummary, candyOutcome, historyEntries, historyKey, historyScore, listScore, newRunId, recordOutcome, textRecords, textScore, textVerdict } from '../src/runFeedback.ts'

test('当前配置没有有效回答才标为历史；零分不回退，模型首尾空格不影响匹配', () => {
  const pass = { model: 'm', effort: 'low', status: 'completed', ok: true }
  const records = [pass, { ...pass, effort: 'high', ok: false }, { ...pass, model: 'm2' }]
  assert.deepEqual(listScore(records, ' m ', 'high'), { passed: 0, total: 1, rate: '0%', historical: false })
  assert.deepEqual(listScore(records, 'm3', 'low'), { passed: 2, total: 3, rate: '67%', historical: true })
  assert.deepEqual(historyScore(records), { passed: 2, total: 3, rate: '67%' })
})

test('仅统计同一题目的有效判定，失败、跳过、无法判断和缺失判定不充当零分', () => {
  const pass = { model: 'm', effort: 'low', status: 'completed', ok: true }
  const state = { results: [pass], tibo_results: [
    { ...pass, status: 'failed' }, { ...pass, skipped: true }, { ...pass, error: 'timeout' },
    { ...pass, status: 'inconclusive' }, { ...pass, ok: undefined },
  ] }
  assert.equal(historyScore(textRecords(state, 'candy')).rate, '100%')
  for (const records of [[], textRecords(state, 'tibo')]) {
    assert.deepEqual(listScore(records, 'm', 'low'), { passed: 0, total: 0, rate: '—', historical: false })
  }
  state.tibo_results.push({ ...pass, model: 'other', ok: false })
  assert.deepEqual(listScore(textRecords(state, 'tibo'), 'm', 'low'), { passed: 0, total: 1, rate: '0%', historical: true })
})

test('停用账号可按模式查看历史，弹窗最新优先且不改变列表的记录顺序', () => {
  const old = { run_id: 'one', time: '2026-12-29T02:00:00Z', answer: '21' }
  const recent = { ...old, time: '2026-12-29T03:00:00Z', answer: '12' }
  const tibo = { ...old, answer: 'True' }
  const audio = { ...old, audio_result: 'accepted' }
  const drawing = { id: 'drawing' }
  const account = { enabled: false, state: { results: [old, recent], tibo_results: [tibo] }, audios: [audio], pelicans: [drawing] }
  const rows = historyEntries(account, 'candy')
  assert.deepEqual(rows.map(item => item.record), [recent, old])
  assert.deepEqual(account.state.results, [old, recent])
  assert.equal(rows[1].key, historyKey(old))
  assert.notEqual(rows[0].key, rows[1].key)
  assert.equal(historyKey({ time: 'old' }), '.old')
  for (const [mode, record] of [['tibo', tibo], ['audio', audio], ['pelican', drawing]]) {
    assert.deepEqual(historyEntries(account, mode).map(item => item.record), [record])
  }
  for (const mode of ['candy', 'tibo', 'audio', 'pelican']) {
    assert.deepEqual(historyEntries({ state: {} }, mode), [])
  }
})

test('Tibo 与糖果分开统计，超时、非布尔回答和其他模型不计入正常率', () => {
  const pass = { run_id: 'r.0', model: 'model-a', effort: 'low', status: 'completed', ok: true }
  const fail = { ...pass, run_id: 'r.1', ok: false }
  const unknown = { ...fail, run_id: 'r.2', status: 'inconclusive', answer: 'False or True' }
  const error = { ...fail, status: 'failed', error: 'timeout' }
  const state = { results: [pass] }
  assert.deepEqual(textRecords(state, 'tibo'), [])
  state.tibo_results = [pass, fail, unknown, error, { ...pass, model: 'model-b' }, { ...pass, effort: 'high' }]
  const records = textRecords(state, 'tibo')
  assert.deepEqual(textScore(records, 'model-a', 'low'), { passed: 1, total: 2, rate: '50%' })
  assert.equal(textScore(records, 'model-c', 'low').rate, '—')
  assert.equal(textScore(textRecords(state, 'candy'), 'model-a', 'low').rate, '100%')
  assert.equal(textVerdict('tibo', pass).label, 'True · 正常')
  assert.equal(textVerdict('tibo', fail).label, 'False · 疑似降智')
  assert.equal(textVerdict('tibo', unknown).label, '无法判断')
  assert.equal(textVerdict('tibo', error).label, '无法判断')
  assert.equal(textVerdict('candy', fail).label, '答错')
  assert.equal(candyOutcome(records, 'r', 2).kind, 'done')
  assert.equal(candyOutcome(records, 'r', 3).kind, 'unknown')
  assert.equal(recordOutcome(error).kind, 'failed')
})

test('use the native implementation when possible', () => {
  assert.equal(newRunId({ randomUUID: () => 'native' }), 'native')
})

test('a browser without randomUUID can still create independent run IDs for ten accounts', () => {
  const source = { getRandomValues: bytes => globalThis.crypto.getRandomValues(bytes) }
  const ids = new Set(Array.from({ length: 10 }, () => newRunId(source)))
  assert.equal(ids.size, 10)
  for (const id of ids) assert.match(id, /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/)
  assert.throws(() => newRunId({}), /HTTPS/)
})

test('only this run and all its requested attempts count; a wrong answer is a completed attempt', () => {
  const rows = [
    { run_id: 'old.0', status: 'failed', error: 'old failure' },
    { run_id: 'current.0', status: 'completed', ok: false },
  ]
  assert.equal(candyOutcome(rows, 'current', 1).kind, 'done')
  assert.equal(candyOutcome(rows, 'current', 2).kind, 'unknown')
  assert.equal(candyOutcome(rows, 'other', 1).kind, 'unknown')
  rows.push({ run_id: 'current.1', status: 'failed', error: 'timeout' })
  assert.deepEqual(candyOutcome(rows, 'current', 2), { kind: 'failed', reason: 'timeout' })
})

test('audio results distinguish rejected audio from a failed request', () => {
  assert.equal(recordOutcome({ status: 'completed', ok: false, audio_result: 'unsupported' }).kind, 'done')
  assert.equal(recordOutcome({ status: 'failed', error: 'timeout' }).kind, 'failed')
  assert.equal(recordOutcome(undefined).kind, 'unknown')
})

test('a stopped, empty, failed, unconfirmed or skipped batch cannot produce a success banner', () => {
  const done = { kind: 'done' }
  const failed = { kind: 'failed', reason: 'timeout' }
  const summary = (outcomes, remaining = 0) => batchSummary('测试', outcomes, remaining)
  for (const items of [[], [failed], [{kind:'skipped'}], [done, {kind:'unknown'}]]) {
    assert.equal(summary(items).ok, false)
  }
  assert.equal(summary([done], 2).ok, false)
  assert.equal(summary([done, done]).ok, true)
  assert.match(summary([{kind:'queued'}]).text, /加入后台队列 1/)
  const mixed = summary([done, failed, {kind:'skipped'}])
  assert.equal(mixed.ok, false)
  assert.match(mixed.text, /已取得结果 1，请求失败 1，已跳过 1。timeout/)
})
