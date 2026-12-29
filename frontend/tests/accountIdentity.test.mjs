import test from 'node:test'
import assert from 'node:assert/strict'
import { accountGroupIds, accountGroupOptions, accountRows, clientKeyOptions, inGroup, inspectionExclusion } from '../src/accountIdentity.ts'

const a = { account_id: 'acc-a', name: '运营一组', email: 'Alpha@example.com', alias: '#0123abcdef' }
const b = { account_id: 'acc-b', name: '备用', email: null, alias: '#fedcba9876' }

test('仅停用可叠加搜索、分组和脱敏，启用与全部视图仍按原顺序返回', () => {
  const active = { ...a, enabled: true, group_ids: ['a'] }
  const disabled = { ...b, enabled: false, group_ids: ['a', 'b'] }
  const other = { ...b, enabled: false, group_ids: [], account_id: 'acc-c' }
  const rows = [active, disabled, other]
  assert.deepEqual(accountRows(rows, '', false, 'enabled'), [active])
  assert.deepEqual(accountRows(rows, '', false, 'disabled'), [disabled, other])
  assert.deepEqual(accountRows(rows, '', false, 'all'), rows)
  assert.deepEqual(accountRows(rows.filter(row => inGroup(row, 'a')), '备用', true, 'disabled'),
    [{ ...disabled, name: '账号 ' + disabled.alias }])
  assert.deepEqual(accountRows(rows, '运营', false, 'disabled'), [])
})

test('列表、待保存和生效分组独立；保存全部后，其他组、交叉组、未分组均不再排除', () => {
  const saved = { enabled: true, group_id: 'night' }
  const draft = { ...saved, group_id: 'day' }
  assert.deepEqual(accountGroupIds([], 'manual', draft.group_id, saved.group_id), ['manual', 'day', 'night'])
  draft.group_id = ''
  const other = { enabled: true, state: {}, group_ids: ['day'] }
  assert.equal(inspectionExclusion(other, saved), '不在巡检组')
  for (const group_ids of [['day'], ['night', 'day'], []]) {
    assert.equal(inspectionExclusion({ ...other, group_ids }, draft), '')
  }
})

test('交叉绑定不互斥；列表切换分组不改变已保存的巡检范围', () => {
  const shared = { ...a, enabled: true, group_ids: ['a', 'b'], state: {} }
  const single = { ...b, enabled: true, group_ids: ['b'], state: {} }
  const saved = { enabled: true, group_id: 'a' }
  assert.deepEqual([shared, single].filter(row => inGroup(row, 'a')), [shared])
  assert.deepEqual([shared, single].filter(row => inGroup(row, 'b')), [shared, single])
  assert.equal(inspectionExclusion(shared, saved), '')
  assert.equal(inspectionExclusion(single, saved), '不在巡检组')
  assert.equal(inspectionExclusion({ ...single, group_ids: [] }, { ...saved, group_id: '' }), '')
})

test('停用、关闭全局或单账号巡检后不再显示遗留排期', () => {
  const settings = { enabled: true, group_id: '' }
  const row = { enabled: true, group_ids: [], state: {}, next_inspection_at_ms: 1893456000000 }
  assert.equal(inspectionExclusion({ ...row, enabled: false }, settings), '账号已停用')
  assert.equal(inspectionExclusion(row, { ...settings, enabled: false }), '巡检未开启')
  assert.equal(inspectionExclusion({ ...row, state: { inspection_enabled: false } }, settings), '未参与巡检')
  assert.equal(inspectionExclusion(row, settings), '')
})

test('分组按 ID 去重，显示真实名称，已选巡检分组也不写死为 OpenAI', () => {
  const ids = accountGroupIds([{ group_ids: ['grp_a', 'grp_b'] }, { group_ids: ['grp_b'] }], 'grp_b')
  const names = { grp_a: '日常组', grp_b: '巡检组', unrelated: '无关分组' }
  assert.deepEqual(accountGroupOptions(ids, names, false), [
    { value: '', label: '全部 OpenAI 分组' },
    { value: 'grp_a', label: '日常组' },
    { value: 'grp_b', label: '巡检组' },
  ])
  assert.deepEqual(accountGroupOptions(ids, names, true)[2], { value: 'grp_b', label: '分组 2' })
})

test('无成员或缺少名称时保持原 ID，改名后更新显示而不改变提交值', () => {
  const ids = accountGroupIds([], 'grp_old')
  assert.deepEqual(accountGroupOptions(ids, {}, false)[1], { value: 'grp_old', label: 'grp_old' })
  assert.deepEqual(accountGroupOptions(ids, { grp_old: '新名称' }, false)[1], { value: 'grp_old', label: '新名称' })
  assert.deepEqual(accountGroupOptions(accountGroupIds([], ''), {}, false), [{ value: '', label: '全部 OpenAI 分组' }])
})

test('切换手动筛选后仍能显示已保存的巡检分组，空组和脱敏模式也不误报为全部账号', () => {
  const ids = accountGroupIds([{ group_ids: ['grp_manual'] }], 'grp_manual', 'grp_saved')
  const names = { grp_manual: '临时测试', grp_saved: '夜间巡检' }
  assert.equal(accountGroupOptions(ids, names, false).find(g => g.value === 'grp_saved').label, '夜间巡检')
  assert.equal(accountGroupOptions(ids, names, true).find(g => g.value === 'grp_saved').label, '分组 2')
  assert.deepEqual(accountGroupIds([], 'grp_saved', 'grp_saved'), ['grp_saved'])
  assert.deepEqual(accountGroupIds([], '', ''), [])
})

test('管理页显示名称与邮箱，兼容原账号编号和飞书别名搜索', () => {
  for (const query of ['运营', ' alpha@EXAMPLE ', 'ACC-A', '账号 #0123abcdef', '#0123ABCDEF', '0123abcdef']) {
    assert.deepEqual(accountRows([a, b], query, false), [a])
  }
  assert.deepEqual(accountRows([a, b], '不存在', false), [])
})

test('名称为空时回退到邮箱或记录 ID，不重复显示邮箱', () => {
  const [first, second, third] = accountRows([{ ...a, name: ' ' }, { ...b, name: '' }, { ...a, name: 'alpha@example.com' }], '', false)
  assert.equal(first.name, a.email)
  assert.equal(second.name, b.account_id)
  assert.deepEqual([first.email, second.email, third.email], [null, null, null])
})

test('脱敏保留筛选目标及原始快照，不显示姓名、邮箱或 Key 名称', () => {
  assert.deepEqual(accountRows([a, b], 'Alpha', true), [{ ...a, name: '账号 #0123abcdef', email: null }])
  assert.equal(a.name, '运营一组')
  assert.equal(a.email, 'Alpha@example.com')
  const keys = [{ id: 'off', name: '已停用', enabled: false }, { id: 'key-a', name: '日常检测', enabled: true }]
  assert.deepEqual(clientKeyOptions(keys, false), [{ value: 'key-a', label: '日常检测' }])
  assert.deepEqual(clientKeyOptions(keys, true), [{ value: 'key-a', label: 'Key 1' }])
})
