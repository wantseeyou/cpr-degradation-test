import test from 'node:test'
import assert from 'node:assert/strict'
import { setImmediate } from 'node:timers/promises'
import { request } from '../src/api.ts'
import { runAccountBatch } from '../src/batch.ts'
import { batchSummary } from '../src/runFeedback.ts'

// 用可控回执模拟不同账号的响应时间，精确检查补位顺序，不依赖网络或计时器延迟。
function start(ids, limit) {
  const calls = new Map()
  const progress = []
  const controller = new AbortController()
  const result = runAccountBatch(ids, limit, controller.signal, id => {
    const call = Promise.withResolvers()
    calls.set(id, call)
    return call.promise
  }, count => progress.push(count))
  return { calls, progress, controller, result }
}

test('不同账号按空位跨页补位，失败和跳过不重试、不阻塞后续账号', async () => {
  const ids = ['a', 'b', 'c', 'd', 'e']
  const { calls, progress, result } = start(ids, 3)
  assert.deepEqual([...calls.keys()], ids.slice(0, 3))
  calls.get('b').reject(new Error('超时'))
  await setImmediate()
  assert.deepEqual([...calls.keys()], ids.slice(0, 4))
  calls.get('d').resolve({ kind: 'skipped' })
  await setImmediate()
  assert.deepEqual([...calls.keys()], ids)
  for (const id of ['c', 'e', 'a']) calls.get(id).resolve({ kind: 'done' })
  const outcomes = await result
  assert.deepEqual(progress, [1, 2, 3, 4, 5])
  assert.deepEqual(outcomes.map(o => o.kind), ['failed', 'skipped', 'done', 'done', 'done'])
  assert.match(batchSummary('测试', outcomes, 0).text, /已取得结果 3，请求失败 1，已跳过 1。超时/)
})

test('停止后不再领取账号，收齐在途回执，未提交项单独计数', async () => {
  const { calls, progress, controller, result } = start(['a', 'b', 'c', 'd'], 2)
  controller.abort()
  calls.get('a').resolve({ kind: 'queued' })
  await setImmediate()
  assert.deepEqual(progress, [1])
  calls.get('b').reject(new Error('服务忙'))
  const outcomes = await result
  assert.deepEqual([...calls.keys()], ['a', 'b'])
  assert.match(batchSummary('绘图', outcomes, 4 - outcomes.length).text, /已停止.*已加入后台队列 1，请求失败 1，未执行 2/)
})

test('1 保持串行，6 仍受账号数量限制，空列表不发送请求', async () => {
  const serial = start(['a', 'b'], 1)
  assert.equal(serial.calls.size, 1)
  serial.calls.get('a').resolve({ kind: 'done' })
  await setImmediate()
  serial.calls.get('b').resolve({ kind: 'done' })
  assert.equal((await serial.result).length, 2)
  const small = start(['a', 'b'], 6)
  assert.equal(small.calls.size, 2)
  for (const call of small.calls.values()) call.resolve({ kind: 'done' })
  assert.equal((await small.result).length, 2)
  assert.deepEqual(await start([], 6).result, [])
})

test('重复账号或非法并发数必须在第一笔计费前拒绝', async () => {
  for (const limit of [0, -1, 1.5, 7, 10, null, '2', NaN]) {
    const task = start(['a'], limit)
    await assert.rejects(task.result, /批量并发数/)
    assert.equal(task.calls.size, 0)
  }
  const duplicate = start(['a', 'a'], 2)
  await assert.rejects(duplicate.result, /重复/)
  assert.equal(duplicate.calls.size, 0)
})

test('管理桥占满 8 个名额时按序等待，已停止的计费请求不发送，失败释放名额', async t => {
  const calls = new Map()
  globalThis.window = { codexProxyPlugin: {
    // 将每笔真正交给宿主的请求挂起，区分前端排队与宿主已受理。
    request({ path }) {
      const call = Promise.withResolvers()
      calls.set(path, call)
      return call.promise
    },
  } }
  t.after(() => { delete globalThis.window })
  const reply = { status: 200, body: new TextEncoder().encode('{}').buffer }
  const held = Array.from({ length: 8 }, (_, i) => request('preview-' + i))
  const controller = new AbortController()
  const batch = runAccountBatch(['a', 'b'], 1, controller.signal,
    id => request('run', { account_id: id }, controller.signal), () => assert.fail('未派发的账号不能计为已处理'))
  const directory = request('directory')
  const history = request('history-page', {})
  assert.equal(calls.size, 8)
  controller.abort()
  calls.get('preview-0').reject(new Error('连接断开'))
  await assert.rejects(held[0], /连接断开/)
  assert.deepEqual(await batch, [])
  assert.deepEqual([...calls.keys()].slice(8), ['directory'])
  calls.get('directory').resolve(reply)
  await directory
  assert.deepEqual([...calls.keys()].slice(8), ['directory', 'history-page'])
  for (const call of calls.values()) call.resolve(reply)
  await Promise.all([...held.slice(1), history])
})
