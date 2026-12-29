import test from 'node:test'
import assert from 'node:assert/strict'
import { readSnapshot } from '../src/api.ts'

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
