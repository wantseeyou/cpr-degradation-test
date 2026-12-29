import test from 'node:test'
import assert from 'node:assert/strict'
import { historySize, readAccountPage, readHistoryPage, readSnapshot } from '../src/api.ts'

// 按真实管理桥的 JSON 和 ArrayBuffer 传输格式回放宿主响应，记录实际翻页顺序。
function bridge(t, pages) {
  const calls = []
  t.mock.method(globalThis.window.codexProxyPlugin, 'request', async ({ path, method, body }) => {
    calls.push([method, path, body ? JSON.parse(body) : null])
    const page = pages.shift()
    assert.ok(page, '不应继续请求下一页')
    return { status: page.error ? 400 : 200, body: new TextEncoder().encode(JSON.stringify(page)).buffer }
  })
  return calls
}

globalThis.window = { codexProxyPlugin: { request: async () => assert.fail('未提供宿主响应') } }
const first = {
  accounts: [{ account_id: 'a', enabled: false, state: { results: [{ answer: '21' }] } }],
  settings_version: 5, keys: [{ id: 'key' }], settings: { group_id: '' },
}
const second = { settings_version: 5, accounts: [{ account_id: 'b', state: { tibo_results: [{ answer: 'False' }] } }] }

test('原有单页和空列表只读一次，兼容未保存过设置的快照', async t => {
  const empty = { ...first, accounts: [], settings_version: null }
  const calls = bridge(t, [first, empty])
  assert.deepEqual(await readSnapshot(), first)
  assert.deepEqual(await readSnapshot(), empty)
  assert.deepEqual(calls, [['GET', 'snapshot', null], ['GET', 'snapshot', null]])
})

test('多页按游标合并，保留停用账号、各模式历史、顺序和首页配置', async t => {
  const third = { settings_version: 5, accounts: [{ account_id: 'c', audios: [{ status: 'completed' }], pelicans: [{ id: 'picture' }] }] }
  const calls = bridge(t, [{ ...first, next_cursor: 'a' }, { ...second, next_cursor: 'b' }, third])
  assert.deepEqual(await readSnapshot(), { ...first, accounts: [...first.accounts, ...second.accounts, ...third.accounts] })
  assert.deepEqual(calls, [
    ['GET', 'snapshot', null], ['POST', 'snapshot-page', { cursor: 'a' }], ['POST', 'snapshot-page', { cursor: 'b' }],
  ])
})

test('续页失败或版本变化时拒绝整次读取；刷新重新从首页开始', async t => {
  const initial = { ...first, next_cursor: 'a' }
  bridge(t, [initial, { error: { message: '宿主读取失败' } }, initial, { ...second, settings_version: 6 }, first])
  await assert.rejects(readSnapshot(), /宿主读取失败/)
  await assert.rejects(readSnapshot(), /设置已更新/)
  assert.deepEqual(await readSnapshot(), first)
})

test('拒绝错误游标、重复账号和无法前进的空页，末页账号已移除时允许正常结束', async t => {
  const initial = { ...first, next_cursor: 'a' }
  const empty = { settings_version: 5, accounts: [] }
  bridge(t, [
    { ...initial, next_cursor: 'wrong' }, initial, first,
    initial, { ...empty, next_cursor: 'a' }, initial, empty,
  ])
  await assert.rejects(readSnapshot(), /游标无效/)
  await assert.rejects(readSnapshot(), /分页重复/)
  await assert.rejects(readSnapshot(), /没有进展/)
  assert.deepEqual(await readSnapshot(), first)
})

test('目录和当前页分开加载，跨目录页筛选不触发其他账号或检测模式的历史请求', async t => {
  const entries = Array.from({ length: 201 }, (_, i) => ({ account_id: 'acc' + i, enabled: i !== 199 }))
  const a = { account_id: 'acc199', state: { tibo_results: [{ ok: false }] } }
  const b = { account_id: 'acc200', state: {} }
  const calls = bridge(t, [
    { ...first, accounts: entries.slice(0, 200), next_cursor: 'acc199' },
    { ...second, accounts: entries.slice(200) },
    { accounts: [a, b] },
  ])
  assert.deepEqual((await readSnapshot('directory')).accounts, entries)
  assert.deepEqual(await readAccountPage(['acc199', 'acc200'], 'tibo'), [a, b])
  assert.deepEqual(calls, [
    ['GET', 'directory', null],
    ['POST', 'directory-page', { cursor: 'acc199' }],
    ['POST', 'account-page', { account_ids: ['acc199', 'acc200'], mode: 'tibo', fresh: false }],
  ])
})

test('摘要缺失、账号错配或宿主失败时拒绝整页；手动重试绕过摘要缓存', async t => {
  const a = { account_id: 'a', state: {} }
  const calls = bridge(t, [{ accounts: [] }, { accounts: [{ ...a, account_id: 'b' }] },
    { error: { message: '读取超时' } }, { accounts: [a] }])
  await assert.rejects(readAccountPage(['a'], 'candy'), /不完整/)
  await assert.rejects(readAccountPage(['a'], 'candy'), /不完整/)
  await assert.rejects(readAccountPage(['a'], 'candy'), /读取超时/)
  assert.deepEqual(await readAccountPage(['a'], 'candy', true), [a])
  assert.equal(calls.at(-1)[2].fresh, true)
})

test('当前页被字节上限拆分时只补读本页后缀，游标异常或续读失败不发布半页', async t => {
  const a = { account_id: 'a', state: {} }, b = { account_id: 'b', state: {} }
  const part = { accounts: [a], next_cursor: 'a' }
  const calls = bridge(t, [part, { accounts: [b] }, { ...part, next_cursor: 'b' }, part, { error: { message: '读取失败' } }])
  assert.deepEqual(await readAccountPage(['a','b'], 'candy', true), [a,b])
  assert.deepEqual(calls[1], ['POST', 'account-page', { account_ids: ['b'], mode: 'candy', fresh: false }])
  await assert.rejects(readAccountPage(['a','b'], 'candy'), /游标无效/)
  await assert.rejects(readAccountPage(['a','b'], 'candy'), /读取失败/)
})

test('只按弹窗当前页的稳定标识获取正文，保留停用账号和末页，缺记录时可重试', async t => {
  const keys = ['r.9', 'r.8', 'r.7', 'r.6', 'r.5']
  assert.equal(keys.length, historySize)
  const records = keys.map(time => ({ run_id: 'r', time, answer: '长回答'.repeat(500) }))
  const calls = bridge(t, [{ records }, { records: [] }, { records: records.slice(-1) }])
  assert.deepEqual(await readHistoryPage('off', 'candy', keys), records)
  await assert.rejects(readHistoryPage('off', 'candy', keys.slice(-1)), /不完整/)
  assert.deepEqual(await readHistoryPage('off', 'candy', keys.slice(-1)), records.slice(-1))
  assert.deepEqual(calls[0], ['POST', 'history-page', { account_id: 'off', mode: 'candy', keys }])
})
