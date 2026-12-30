<script setup lang="ts">
import { computed, onMounted, onUnmounted, onUpdated, reactive, ref, shallowRef, watch } from 'vue'
import { batchSummary, candyOutcome, historyKey, historyScore, listScore, matchesTextScope, newRunId, recordOutcome, textRecords, textVerdict, type Outcome } from './runFeedback'
import { accountGroupIds, accountGroupOptions, accountRows, clientKeyOptions, inGroup, inspectionExclusion, type AccountStatus } from './accountIdentity'
import { inspectionPace, snapshotPolicy } from './inspection'
import { maxBatchConcurrency, runAccountBatch } from './batch'
import AccountInfo from './AccountInfo.vue'
import AccountListHeader from './AccountListHeader.vue'
import BatchControls from './BatchControls.vue'
import HistoryDialog from './HistoryDialog.vue'
import ModelPicker from './ModelPicker.vue'
import RelayHours from './RelayHours.vue'
import { ZButton, ZConfigProvider, ZMarkdown, ZPagination, ZPopover } from '@codex-proxy/ui'
import UiIcon from './UiIcon.vue'
import PelicanPreview from './PelicanPreview.vue'
import { zhHans } from '@codex-proxy/ui/locale'
import { readAccountPage, readSnapshot, request, type Account, type AccountRef, type AudioResult, type InspectionMode, type PelicanResult, type Result, type Settings, type Snapshot, type TextMode } from './api'

const snapshot = ref<Snapshot>()
const tab = ref('')
let tabTouched = false
function selectTab(name: string) {
  tabTouched = true
  tab.value = name
}
const loading = ref(false)
const saving = ref(false)
const error = ref('')
const refreshError = ref('')
const notice = ref('')
const model = ref('gpt-6.1-sol')
const effort = ref('low')
const key = ref('')
const runs = ref('1')
const search = ref('')
const masked = ref(false)
const relay = ref<InstanceType<typeof RelayHours>>()
const relayMounted = ref(false)
const modelLists = reactive<Record<string, string[]>>({})
const pending = reactive(new Set<string>())
const modelErrors = reactive<Record<string, string>>({})
const textMode = computed<TextMode>(() => tab.value === 'tibo' ? 'tibo' : 'candy')
// 两页共享模型和筛选条件，但不能把另一道题的勾选范围带入批量测试。
const textPages = reactive({
  candy: { selected: [] as string[] },
  tibo: { selected: [] as string[] },
})
const textPage = computed(() => textPages[textMode.value])
const busy = ref<string[]>([])
const batchPreference = ref<{ concurrency: number; version: number | null }>({ concurrency: 1, version: null })
const batchSaving = ref(false)
const batchError = ref('')
// 四个检测页共用一次手动批次，切换标签不能重复占用管理桥的请求名额。
const activeBatch = ref<{ label: string; total: number; finished: number; stopping: boolean; controller: AbortController }>()
const batch = computed(() => !!activeBatch.value)
const accountsById = computed(() => new Map(snapshot.value?.accounts.map(a => [a.account_id, a])))

// 手动并发单独自动保存；冲突或回执丢失时先刷新，不能按用户未确认的并发数继续测试。
async function syncBatchPreference(concurrency?: number) {
  if (batchSaving.value || batch.value) return
  batchSaving.value = true
  batchError.value = ''
  try {
    const body = concurrency === undefined ? undefined : { concurrency, version: batchPreference.value.version }
    const saved = await request<typeof batchPreference.value>('batch-settings', body)
    if (!Number.isInteger(saved.concurrency) || saved.concurrency < 1 || saved.concurrency > maxBatchConcurrency ||
        (body && body.concurrency !== saved.concurrency)) {
      throw new Error('宿主返回的并发数无效')
    }
    batchPreference.value = saved
  } catch (e) {
    batchError.value = '批量并发数未同步：' + (e as Error).message
  } finally {
    batchSaving.value = false
  }
}

// 已提交的请求可能已经计费，只停止领取和发送尚未提交的账号。
function stopBatch() {
  if (!activeBatch.value) return
  activeBatch.value.stopping = true
  activeBatch.value.controller.abort()
}
const draft = reactive<Settings>({ enabled:false, inspection_mode:'candy', pelican_variant:'original', client_key_id:'', group_id:'', model:'gpt-6.1-sol',effort:'low',min_wait_minutes:30,max_wait_minutes:30,inspection_concurrency:1,inspection_interval_seconds:30,max_tests_per_account:3,inspection_start:'07:00',inspection_end:'01:00' })
const pace = computed(() => inspectionPace(draft))
const draftRevision = ref<number|null>(null)
const inspectionModeOptions: { value: InspectionMode; label: string }[] = [
  { value: 'candy', label: '糖果题' },
  { value: 'tibo', label: 'Tibo' },
  { value: 'pelican', label: '绘图' },
  { value: 'audio', label: '音频快检' },
]
const inspectionModeLabel = (mode?: string) => inspectionModeOptions.find(o => o.value === mode)?.label || '糖果题'
const keyOptions = computed(() => clientKeyOptions(snapshot.value?.keys || [], masked.value))
const effortOptions = ['none','minimal','low','medium','high','xhigh','max'].map(value => ({value,label:value}))
const accountStatus = ref<AccountStatus>('enabled')
// 未操作列表时沿用已保存的分组；显式选择的空字符串表示全部，不是未选择。
const listFilter = ref<string>()
const listGroupId = computed({
  get: () => listFilter.value ?? snapshot.value?.settings.group_id ?? '',
  set: (id: string) => { listFilter.value = id },
})
const visibleAccounts = computed(() => {
  const group = (snapshot.value?.accounts || []).filter(a => inGroup(a, listGroupId.value))
  return accountRows(group, search.value, masked.value, accountStatus.value)
})
// 分组、搜索和批量选择作用于整个目录；只有详情查询和渲染限制在当前页。
const pageSizes = [10, 20]
const page = ref(1)
const pageSize = ref(pageSizes[0])
const historyMode = computed<InspectionMode>(() => tab.value === 'audio' || tab.value === 'pelican' ? tab.value : textMode.value)
watch([search, accountStatus, listGroupId, pageSize], () => { page.value = 1 })
watch(visibleAccounts, accounts => {
  page.value = Math.min(page.value, Math.max(1, Math.ceil(accounts.length / pageSize.value)))
})
const pageAccounts = computed(() => visibleAccounts.value.slice((page.value - 1) * pageSize.value, page.value * pageSize.value))
const pageKey = computed(() => tab.value === 'settings' || !pageAccounts.value.length
  ? '' : JSON.stringify([historyMode.value, ...pageAccounts.value.map(a => a.account_id)]))
const summaries = shallowRef<{ key: string; rows: Awaited<ReturnType<typeof readAccountPage>> }>()
const pageError = ref('')
const pageLoading = ref(false)
const displayed = computed<Account[]>(() => {
  const data = summaries.value
  if (!data || data.key !== pageKey.value) return []
  return pageAccounts.value.map((account, i) => ({ ...account, ...data.rows[i] }))
})
let freshPage = false
// 请求无法取消时丢弃过期响应。原页刷新失败保留旧行，换页失败绝不借用其他页的记录。
watch([pageKey, snapshot], ([key, directory], [, previous], onCleanup) => {
  pageError.value = ''
  pageLoading.value = !!key
  if (!key) return
  let expired = false
  const ids = pageAccounts.value.map(a => a.account_id)
  const mode = historyMode.value
  const fresh = freshPage
  freshPage = false
  // 搜索结果连续变化时合并请求；初次加载和后台刷新不额外等待。
  const delay = search.value && directory === previous ? 160 : 0
  const timer = setTimeout(async () => {
    try {
      const rows = await readAccountPage(ids, mode, fresh)
      if (!expired) summaries.value = { key, rows }
    } catch (e) {
      if (!expired) pageError.value = (e as Error).message
    } finally {
      if (!expired) pageLoading.value = false
    }
  }, delay)
  onCleanup(() => { expired = true; clearTimeout(timer) })
})

// CPR 在外层滚动，底部分页切换后让新页从账号标题开始显示。
function showListStart() {
  document.querySelector('.accounts')?.scrollIntoView({ block: 'start' })
}
const groupIds = computed(() => accountGroupIds(snapshot.value?.accounts || [], listGroupId.value, draft.group_id, snapshot.value?.settings.group_id))
const groupNames = shallowRef<Record<string, string>>({})
const groupError = ref('')
const groupOptions = computed(() => accountGroupOptions(groupIds.value, groupNames.value, masked.value))
// 筛选分组可先于保存发生变化，顶部状态只反映后台已生效的巡检范围。
const inspectionGroup = computed(() => groupOptions.value.find(g => g.value === snapshot.value?.settings.group_id)?.label)
const outsideInspectionGroup = computed(() => {
  const saved = snapshot.value?.settings
  return saved?.enabled && saved.group_id && visibleAccounts.value.some(a => a.enabled && !inGroup(a, saved.group_id))
})
let groupRequest = 0

// 分组目录与账号快照独立读取；刷新失败保留上次名称，不阻塞检测或重置选择。
async function loadGroupNames() {
  const current = ++groupRequest
  groupError.value = ''
  if (!groupIds.value.length) {
    groupNames.value = {}
    return
  }
  try {
    const names = await request<Record<string, string>>('group-names', { group_ids: groupIds.value })
    // 分组变动或手动刷新可能先于旧请求完成，只采纳最后一次请求。
    if (current === groupRequest) groupNames.value = names
  } catch {
    if (current === groupRequest) groupError.value = '分组名称读取失败，暂用上次名称或 ID。请点击右上角刷新。'
  }
}
// 分组 ID 未变时不重复查询分组名称。
watch(() => groupIds.value.join('\n'), loadGroupNames)
const busyAccount = (a:AccountRef) => a.running || a.pelican_running || a.audio_running || busy.value.includes(a.account_id)
const outcome = (r?:Result) => !r ? '尚未测试' : r.error ? '请求失败' : r.skipped ? '已跳过' : r.ok ? '通过' : '未通过'
const beijingTime = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai', year: 'numeric', month: '2-digit', day: '2-digit',
  hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false,
})
function time(value?:string|number) {
  const ms = value == null ? NaN : new Date(value).getTime()
  return Number.isFinite(ms) ? beijingTime.format(ms) : '—'
}
// 页面筛选不会改变已生效的巡检范围；已退出范围的账号只显示原因，不展示旧时间。
function nextInspectionTime(account: Account) {
  if (!snapshot.value) return '—'
  const reason = inspectionExclusion(account, snapshot.value.settings)
  const due = account.next_inspection_at_ms
  return reason || (due != null && due > 0 ? time(due) : '—')
}
const toggle = (ids:string[],id:string) => ids.includes(id)?ids.filter(v=>v!==id):[...ids,id]

let pendingRefresh: Promise<Snapshot | undefined> | undefined
let lastRefresh = 0
// 合并同时到达的刷新请求，保存后的同步不能复用旧轮询。
async function refresh(initial = false, afterWrite = false) {
  if (afterWrite && pendingRefresh) await pendingRefresh
  return pendingRefresh ??= fetchSnapshot(initial).finally(() => { pendingRefresh = undefined })
}
// 目录成功后就可以筛选或操作设置，当前页摘要单独加载。
async function fetchSnapshot(initial: boolean) {
  loading.value=true
  lastRefresh = Date.now()
  try {
    const startedVersion = snapshot.value?.settings_version
    const next = await readSnapshot('directory')
    const previous = snapshot.value
    const policy = snapshotPolicy(previous, startedVersion, draft)
    if (policy === 'discard') return previous
    if (policy === 'sync') {
      Object.assign(draft, next.settings)
      draftRevision.value = next.settings_version
    }
    snapshot.value=next
    if(initial || !previous){
      if (!tabTouched) {
        const mode = next.settings.inspection_mode
        tab.value = inspectionModeOptions.some(opt => opt.value === mode) ? mode : 'candy'
      }
      key.value=keyOptions.value.find(k => k.value === next.settings.client_key_id)?.value || keyOptions.value[0]?.value || ''
      model.value=next.settings.model
      effort.value=next.settings.effort
      if (next.settings.pelican_variant) variant.value = next.settings.pelican_variant
    }
    refreshError.value = ''
    return next
  } catch (e) { refreshError.value = (e as Error).message }
  finally { loading.value = false }
}
async function loadModels(id: string) {
  if (!id || pending.has(id)) return
  pending.add(id)
  delete modelErrors[id]
  try {
    const { models } = await request<{models:string[]}>('models', {client_key_id:id})
    modelLists[id] = models
    if (!models.length) modelErrors[id] = '当前 Key 未返回模型，可在搜索框输入自定义模型。'
  } catch (e) {
    modelErrors[id] = '模型列表读取失败，请点击刷新。' + (e as Error).message
  } finally { pending.delete(id) }
}
const activeKey = computed(() => tab.value === 'settings' ? draft.client_key_id : key.value)
watch(activeKey, id => void loadModels(id))
watch(tab, value => {
  if (value !== 'settings') return
  relayMounted.value = true
  relay.value?.refresh()
})
// 用户主动刷新时绕过摘要缓存，同时更新模型和分组目录。
function reload() {
  error.value = notice.value = ''
  freshPage = true
  void refresh()
  void syncBatchPreference()
  void loadGroupNames()
  void loadModels(activeKey.value)
  if (tab.value === 'settings') relay.value?.refresh()
}
async function save() {
  if (!snapshot.value || !pace.value.valid) return
  saving.value = true
  error.value = notice.value = ''
  try {
    const value = { ...draft }
    const result = await request<{version:number}>('settings',{expected_version:draftRevision.value,value})
    draftRevision.value = result.version
    snapshot.value.settings = value
    snapshot.value.settings_version = result.version
    notice.value = '巡检设置已保存'
    await refresh(false, true)
  } catch (e) { error.value = (e as Error).message }
  finally { saving.value = false }
}
// 切换开关后读取最新版本，避免下一次操作仍携带旧的 CAS 版本。
async function inspect(a:Account){error.value = notice.value = '';try{await request('account',{account_id:a.account_id,expected_version:a.version,enabled:a.state.inspection_enabled===false});await refresh(false,true)}catch(e){error.value=(e as Error).message}}
const activePoll = 5000
const idlePoll = 30000
let timer:ReturnType<typeof setInterval>
onMounted(() => {
  void refresh(true)
  void syncBatchPreference()
  timer = setInterval(() => {
    // 阅读历史或后台挂起时不抢占管理通道；有测试在途时才需要快速刷新。
    if (document.hidden || historyRequest.value || detail.value?.open || pageLoading.value || loading.value) return
    if (Date.now() - lastRefresh >= idlePoll || snapshot.value?.accounts.some(busyAccount)) void refresh()
  }, activePoll)
})
onUnmounted(() => {
  clearInterval(timer)
  stopBatch()
})

// Account list and history display state.
const answerExpanded = ref<string[]>([])
const rateLabel = computed(() => textMode.value === 'tibo' ? '正常率' : '正确率')
const textRows = computed(() => displayed.value.map(account => {
  const records = textRecords(account.state, textMode.value)
  return { account, records, latest: records.at(-1), score: listScore(records, model.value, effort.value) }
}))
const selectableAccounts = computed(() => visibleAccounts.value.filter(a => a.enabled))
const textTargets = computed(() => selectableAccounts.value.filter(a => !textPage.value.selected.length || textPage.value.selected.includes(a.account_id)))
const allSelected = computed(() => selectableAccounts.value.length > 0 && selectableAccounts.value.every(a => textPage.value.selected.includes(a.account_id)))
const someSelected = computed(() => !allSelected.value && selectableAccounts.value.some(a => textPage.value.selected.includes(a.account_id)))
function selectAll(checked:boolean) {
  const ids = selectableAccounts.value.map(a => a.account_id)
  const page = textPage.value
  page.selected = checked ? [...new Set([...page.selected,...ids])] : page.selected.filter(id => !ids.includes(id))
}
const scopedResult = (r:Result) => matchesTextScope(r, model.value, effort.value)
const answerId = (a:Account,r:Result) => textMode.value + '.' + a.account_id + '.' + r.run_id + '.' + r.time
const tip = shallowRef<{ anchor: HTMLElement; kind: string; icon: string; label: string; time: string; meta: string; duration_ms?: number; text?: string; id: string } | null>(null)
function showTip(event: Event, account: Account, result: Result) {
  const anchor = event.currentTarget
  if (anchor instanceof HTMLElement) {
    tip.value = {
      anchor,
      ...textVerdict(textMode.value, result),
      time: result.time,
      meta: `${result.model} / ${result.effort}`,
      duration_ms: result.duration_ms,
      text: result.error || result.answer,
      id: answerId(account, result),
    }
  }
}
function showAudioTip(event: Event, account: Account, result: AudioResult) {
  const anchor = event.currentTarget
  if (anchor instanceof HTMLElement) {
    tip.value = {
      anchor,
      kind: audioKind(result),
      icon: audioIcon(result),
      label: audioLabel(result),
      time: result.time,
      meta: `${result.model} / ${result.sample_id || 'audio-A1'}`,
      duration_ms: result.duration_ms,
      text: result.error || result.message,
      id: audioId(account, result),
    }
  }
}
function hideTip(event: Event) {
  if (tip.value?.anchor === event.currentTarget) tip.value = null
}

// 弹窗绑定打开时的顺序和统计口径，异步到达的列表更新不改变正在阅读的页码。
const historyRequest = shallowRef<{ account: Account; selected?: string }>()
const historyAccount = computed(() => historyRequest.value?.account)
const historyRate = computed(() => {
  const mode = historyMode.value
  if (!historyAccount.value || mode === 'audio' || mode === 'pelican') return
  return historyScore(textRecords(historyAccount.value.state, mode))
})
watch([pageKey, masked], () => { historyRequest.value = undefined; tip.value = null })

// 账号入口默认看最新记录；从最近二十次的标记进入时，直接展开所点的那一次。
function openHistory(account: Account, record?: Result | AudioResult) {
  tip.value = null
  const selected = record && historyKey(record)
  answerExpanded.value = selected ? [selected] : []
  historyRequest.value = { account, selected }
}

const auSelected = ref<string[]>([])
const audioModel = computed(() => snapshot.value?.audio_model || 'gpt-6.3-astra')
const lastAudio = (a: Account) => a.audios?.at(-1)
const audioId = (a: Account, r: AudioResult) => `audio.${a.account_id}.${r.run_id}.${r.time}`
const audioKind = (r?: AudioResult) => !r ? 'idle' : r.audio_result === 'accepted' ? 'ok' : r.audio_result === 'unsupported' ? 'bad' : 'err'
const audioLabel = (r?: AudioResult) => !r ? '尚未测试' : r.audio_result === 'accepted' ? '音频已接受' : r.audio_result === 'unsupported' ? '确认降智' : '无法判断'
const audioIcon = (r?: AudioResult) => !r ? 'clock' : r.audio_result === 'accepted' ? 'check-circle' : r.audio_result === 'unsupported' ? 'x-circle' : 'alert'
const auTargets = computed(() => selectableAccounts.value.filter(a => !auSelected.value.length || auSelected.value.includes(a.account_id)))
const auAllSelected = computed(() => selectableAccounts.value.length > 0 && selectableAccounts.value.every(a => auSelected.value.includes(a.account_id)))
const auSomeSelected = computed(() => !auAllSelected.value && selectableAccounts.value.some(a => auSelected.value.includes(a.account_id)))
function selectAllAudio(checked: boolean) {
  const ids = selectableAccounts.value.map(a => a.account_id)
  auSelected.value = checked ? [...new Set([...auSelected.value, ...ids])] : auSelected.value.filter(id => !ids.includes(id))
}

const variant = ref('original')
const plSelected = ref<string[]>([])
const clearing = ref(false)
const pages = new Map<string, Promise<string>>()
const detail = ref<HTMLDialogElement>()
const clearDialog = ref<HTMLDialogElement>()
const activePage = shallowRef<{ account: Account; result: PelicanResult }>()
const lastPelican = (a: Account) => a.pelicans?.at(-1)
const variantLabel = (id: string) => snapshot.value?.pelican_variants.find(v => v.id === id)?.label || id
const plTargets = computed(() => selectableAccounts.value.filter(a => !plSelected.value.length || plSelected.value.includes(a.account_id)))
const plAllSelected = computed(() => selectableAccounts.value.length > 0 && selectableAccounts.value.every(a => plSelected.value.includes(a.account_id)))
const plSomeSelected = computed(() => !plAllSelected.value && selectableAccounts.value.some(a => plSelected.value.includes(a.account_id)))
function selectAllPelican(checked: boolean) {
  const ids = selectableAccounts.value.map(a => a.account_id)
  plSelected.value = checked ? [...new Set([...plSelected.value, ...ids])] : plSelected.value.filter(id => !ids.includes(id))
}
const pelicanKind = (r?: PelicanResult) => !r ? 'idle' : r.status === 'completed' ? 'ok' : 'err'
const pelicanLabel = (r?: PelicanResult) => !r ? '尚未测试' : r.status === 'completed' ? '已生成' : '请求出错'
const pelicanIcon = (r?: PelicanResult) => !r ? 'clock' : r.status === 'completed' ? 'check-circle' : 'alert'

function loadPage(account: Account, result: PelicanResult) {
  const id = JSON.stringify([account.account_id, result.id])
  const cached = pages.get(id)
  if (cached) return cached
  const pending = request<{html:string}>('pelican-page', {account_id:account.account_id, record_id:result.id})
    .then(page => page.html)
    .catch(error => { pages.delete(id); throw error })
  pages.set(id, pending)
  return pending
}

function openPelican(anchor: HTMLElement, account: Account, result: PelicanResult) {
  const dialog = detail.value!
  const box = anchor.getBoundingClientRect()
  activePage.value = { account, result }
  dialog.style.setProperty('--pelican-anchor-x', `${box.left + box.width / 2}px`)
  dialog.style.setProperty('--pelican-anchor-y', `${box.top}px`)
  dialog.showModal()
}

// 跨页任务固定启动时的计费 Key 和检测条件，切换标签后编辑的参数仅作用于下次提交。
const testOptions = computed(() => ({
  client_key_id: key.value, model: model.value, effort: effort.value, runs: Number(runs.value), variant: variant.value,
  concurrency: batchPreference.value.concurrency,
}))
// 按钮和表单提交共用同一组约束，键盘提交也不能绕过配置同步或冲突保护。
const batchDisabled = computed(() => !!batchError.value || !key.value || !displayed.value.length || busy.value.length > 0 ||
  (tab.value !== 'audio' && !model.value.trim()) || (tab.value === 'pelican' && clearing.value))

// 使用本次提交的回执核对结果，不为每个跨页目标重读全表。
async function testAccount(mode: InspectionMode, a: AccountRef, options = testOptions.value, signal?: AbortSignal): Promise<Outcome> {
  if (busyAccount(a) || !a.enabled || (mode === 'pelican' && clearing.value)) {
    return { kind: 'skipped', reason: '账号正忙或已停用。' }
  }
  busy.value.push(a.account_id)
  try {
    const run_id = newRunId()
    const common = { account_id: a.account_id, client_key_id: options.client_key_id, run_id }
    if (mode === 'candy' || mode === 'tibo') {
      const reply = await request<{ records: Pick<Result, 'run_id' | 'status' | 'error' | 'skipped'>[] }>(
        mode === 'tibo' ? 'tibo-run' : 'run', { ...common, model: options.model, effort: options.effort, runs: options.runs }, signal)
      return candyOutcome(reply.records, run_id, options.runs)
    }
    if (mode === 'audio') {
      const reply = await request<{ record?: AudioResult }>('audio-run', common, signal)
      return recordOutcome(reply.record)
    }
    const reply = await request<{ queued?: boolean; record?: PelicanResult }>('pelican-run', {
      ...common, model: options.model.trim(), effort: options.effort, variant: options.variant, async: true,
      // 单测沿用后台队列默认值，只有批量任务需要限制实际绘图并发。
      batch_concurrency: signal ? options.concurrency : undefined,
    }, signal)
    if (reply.queued) a.pelican_running = true
    return reply.queued ? { kind: 'queued' } : recordOutcome(reply.record)
  } catch (e) {
    if (signal?.aborted && e === signal.reason) throw e
    return { kind: 'failed', reason: e instanceof Error ? e.message : '测试请求失败，请检查宿主日志。' }
  } finally {
    busy.value = busy.value.filter(id => id !== a.account_id)
  }
}

// 单次检测完成后立即同步当前可见页。
async function runSingle(mode: InspectionMode, a: Account) {
  if (batch.value) return
  error.value = notice.value = ''
  const outcome = await testAccount(mode, a)
  if (outcome.reason) error.value = outcome.reason
  await refresh(false, true)
}

// 启动时固定跨页目标和计费参数，每次补位重新检查账号启停与运行状态。
async function runBatch(mode: InspectionMode) {
  const { targets, label } = {
    candy: { targets: textTargets.value, label: '批量糖果测试' },
    tibo: { targets: textTargets.value, label: '批量 Tibo 检测' },
    audio: { targets: auTargets.value, label: '批量音频快检' },
    pelican: { targets: plTargets.value, label: '批量绘图测试' },
  }[mode]
  if (batch.value || batchSaving.value || batchDisabled.value || !targets.length) return
  const options = testOptions.value
  const controller = new AbortController()
  const ids = targets.map(a => a.account_id)
  activeBatch.value = { label, total: ids.length, finished: 0, stopping: false, controller }
  const task = activeBatch.value
  error.value = notice.value = ''
  try {
    const outcomes = await runAccountBatch(ids, options.concurrency, controller.signal, async id => {
      const account = accountsById.value.get(id)
      return account ? testAccount(mode, account, options, controller.signal) : { kind: 'skipped' }
    }, finished => { task.finished = finished })
    const summary = batchSummary(label, outcomes, ids.length - outcomes.length)
    if (summary.ok) notice.value = summary.text
    else error.value = summary.text
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    activeBatch.value = undefined
    await refresh(false, true)
  }
}

// 清空操作仍覆盖所有页面，提交后重新读取账号的绘图摘要。
async function clearPelicans() {
  clearDialog.value?.close()
  error.value = notice.value = ''
  clearing.value = true
  try {
    await request('pelican-clear', {})
    pages.clear()
    await refresh(false, true)
    notice.value = '绘图历史已清空'
  } catch (e) { error.value = (e as Error).message }
  finally { clearing.value = false }
}
onUpdated(() => {
  if (tip.value && (!['candy','tibo','audio'].includes(tab.value) || !tip.value.anchor.isConnected)) tip.value = null
})
</script>

<template>
  <ZConfigProvider :locale="zhHans">
    <main>
      <h1 class="sr-only">Codex 降智测试</h1>
      <div class="page-navigation card">
        <div class="tabs" role="tablist" aria-label="测试类型">
          <button id="tab-candy" class="tab" role="tab" :aria-selected="tab==='candy'" aria-controls="candy-panel" @click="selectTab('candy')">糖果</button>
          <button id="tab-tibo" class="tab" role="tab" :aria-selected="tab==='tibo'" aria-controls="tibo-panel" @click="selectTab('tibo')">Tibo</button>
          <button id="tab-pelican" class="tab" role="tab" :aria-selected="tab==='pelican'" aria-controls="pelican-panel" @click="selectTab('pelican')">绘图</button>
          <button id="tab-audio" class="tab" role="tab" :aria-selected="tab==='audio'" aria-controls="audio-panel" @click="selectTab('audio')">音频快检</button>
          <button id="tab-settings" class="tab" role="tab" :aria-selected="tab==='settings'" aria-controls="settings-panel" @click="selectTab('settings')">设置</button>
        </div>
        <span v-if="snapshot" class="inspection-status">
          <span class="inspection-indicator" :class="{active:snapshot.settings.enabled}" />
          <span v-if="snapshot.settings.enabled" :title="inspectionGroup">自动巡检已开启 · {{ inspectionModeLabel(snapshot.settings.inspection_mode) }} · {{ inspectionGroup }}</span>
          <span v-else>自动巡检已关闭</span>
        </span>
        <ZButton id="refresh" variant="text" aria-label="刷新账户和模型" title="刷新账户和模型" :aria-busy="loading || pageLoading" :disabled="loading || pageLoading" @click="reload">
          <UiIcon name="refresh" :class="{spin:loading || pageLoading}" />
        </ZButton>
      </div>
      <div v-if="tab !== 'settings' && outsideInspectionGroup" class="global-flash scope-note">
        <span>列表中有账号不在巡检范围内。当前仅巡检「{{ inspectionGroup }}」。</span>
        <button type="button" @click="selectTab('settings')">修改巡检分组</button>
      </div>
      <div v-if="refreshError" class="global-flash" data-tone="error" role="alert">读取账号目录失败：{{ refreshError }}</div>
      <div v-if="groupError" class="global-flash" data-tone="warning" role="status">{{ groupError }}</div>
      <div v-if="error" class="global-flash" data-tone="warning" role="alert"><UiIcon name="alert" /><span class="notice-message">{{ error }}</span><button class="notice-close" aria-label="隐藏错误提示" @click="error=''">×</button></div>
      <div v-if="notice" class="global-flash success" role="status"><UiIcon name="check-circle" /><span class="notice-message">{{ notice }}</span><button class="notice-close" aria-label="隐藏提示" @click="notice=''">×</button></div>
      <div v-if="modelErrors[activeKey]" class="global-flash" role="alert">{{ modelErrors[activeKey] }}</div>
      <div v-if="batchError" class="global-flash scope-note" data-tone="warning" role="alert">
        {{ batchError }}<button type="button" @click="syncBatchPreference()">重新读取</button>
      </div>
      <div v-if="activeBatch" class="global-flash batch-progress" role="status">
        <span>{{ activeBatch.label }} · 并发 {{ batchPreference.concurrency }}</span>
        <progress :value="activeBatch.finished" :max="activeBatch.total" aria-label="批量进度" />
        <span class="mono">{{ activeBatch.stopping ? '正在停止' : '已处理' }} {{ activeBatch.finished }} / {{ activeBatch.total }}</span>
        <ZButton v-if="tab === 'settings'" type="danger" variant="plain" :disabled="activeBatch.stopping" @click="stopBatch">停止后续测试</ZButton>
      </div>
      <div v-if="!snapshot" class="card empty" role="status">{{ loading ? '正在读取账号目录…' : '账户数据尚未加载，请点击刷新' }}</div>
      <section v-if="snapshot && (tab==='candy' || tab==='tibo')" :key="textMode" :id="textMode+'-panel'" role="tabpanel" :aria-labelledby="'tab-'+textMode">
        <form id="toolbar" class="card toolbar" @submit.prevent="runBatch(textMode)">
          <label class="field"><span class="field-label">列表分组</span><span class="native-select"><select v-model="listGroupId" aria-label="列表分组" :disabled="batch"><option v-for="g in groupOptions" :key="g.value" :value="g.value">{{ g.label }}</option></select></span></label>
          <label class="field key-field"><span class="field-label">客户端 Key</span><span class="native-select"><select v-model="key" :disabled="batch" aria-label="客户端 Key"><option v-if="!keyOptions.length" value="">暂无可用 Key</option><option v-for="k in keyOptions" :key="k.value" :value="k.value">{{ k.label }}</option></select></span></label>
          <ModelPicker v-model="model" label="测试模型" :disabled="batch || !key" :models="modelLists[key] || []" :loading="pending.has(key)" />
          <label class="field"><span class="field-label">推理强度</span><span class="native-select"><select v-model="effort" :disabled="batch" aria-label="推理强度"><option v-for="v in effortOptions" :key="v.value" :value="v.value">{{ v.label }}</option></select></span></label>
          <label class="field"><span class="field-label">每账户次数</span><input v-model="runs" class="mono" type="number" min="1" max="10" step="1" :disabled="batch" aria-label="每账户次数" required /></label>
          <BatchControls :concurrency="batchPreference.concurrency" :active="activeBatch" :saving="batchSaving"
            :count="textTargets.length" :selected="!!textPage.selected.length"
            :disabled="batchDisabled"
            @change="syncBatchPreference" @stop="stopBatch" />
          <div class="tools-note">
            <span>使用账号代理，消耗所选 Key 的额度。<template v-if="textRows.some(row => row.score.historical)">「历史」表示当前配置暂无有效回答，显示本题所有配置的{{ rateLabel }}。</template></span>
            <details class="problem">
              <summary><UiIcon name="chevron-right" class="chev" />查看题目</summary>
              <div class="problem-body">
                <p v-if="textMode==='tibo'">让模型不联网回答是否知道 OpenAI 的 Tibo。单次回答不能确认模型是否为 Luna。</p>
                <p v-else>让模型解一道糖果题，答出 <b class="mono">21</b> 即为正确。</p>
                <pre class="mono"><code>{{ textMode==='tibo' ? snapshot.tibo_prompt : snapshot.prompt }}</code></pre>
                <div class="legend">
                  <template v-if="textMode==='tibo'">
                    <span><UiIcon name="check-circle" class="mark ok" />True · 正常</span>
                    <span><UiIcon name="x-circle" class="mark bad" />False · 疑似降智</span>
                    <span><UiIcon name="alert" class="mark err" />无法判断</span>
                  </template>
                  <template v-else>
                    <span><UiIcon name="check-circle" class="mark ok" />答对</span><span><UiIcon name="x-circle" class="mark bad" />答错</span><span><UiIcon name="alert" class="mark err" />请求出错</span>
                  </template>
                  <span><UiIcon name="ban" class="mark err" />已跳过</span><span><UiIcon name="check-circle" class="mark ok dim" />其他模型或推理强度</span><span class="rate-scope">{{ rateLabel }}按 {{ model }} / {{ effort }} 统计</span>
                </div>
              </div>
            </details>
          </div>
        </form>
        <section :id="textMode+'-credentials'" class="card accounts" aria-label="账户测试结果">
          <AccountListHeader v-model:page="page" :size="pageSize" v-model:status="accountStatus" v-model:search="search" v-model:masked="masked" :accounts="visibleAccounts" />
          <div class="list-head">
            <label class="select-cell"><input type="checkbox" :aria-label="'选择筛选范围内全部 '+selectableAccounts.length+' 个可测试账号'" title="跨页全选筛选范围内的可测试账号" :checked="allSelected" :indeterminate="someSelected" :disabled="batch || !selectableAccounts.length" @change="selectAll(($event.target as HTMLInputElement).checked)" /><span class="compact-only">全选</span></label>
            <div>账号</div><div>最近结果</div><div>{{ rateLabel }}</div><div>最近 20 次</div>
            <div>检测时间（北京时间）</div><div class="center">自动巡检</div><div class="center">操作</div>
            <span class="compact-only">时间为北京时间</span>
          </div>
          <div v-if="!visibleAccounts.length" class="empty">没有符合条件的 OpenAI 账号</div>
          <div v-if="pageError" class="global-flash" data-tone="error" role="alert">读取当前页失败：{{ pageError }}<button type="button" @click="reload">重试</button></div>
          <div v-else-if="pageLoading && !displayed.length" class="empty" role="status">正在读取第 {{ page }} 页…</div>
          <article v-for="{ account: a, records, latest, score } in textRows" :key="a.account_id" class="row">
            <div class="list-row row-main" @click="openHistory(a)">
              <label class="select-cell" @click.stop><input type="checkbox" :checked="textPage.selected.includes(a.account_id)" :aria-label="'选择 '+a.name" :disabled="!a.enabled || batch" @change="textPage.selected=toggle(textPage.selected,a.account_id)" /></label>
              <AccountInfo :account="a" :last="time(latest?.time)" :next="nextInspectionTime(a)"
                @history="openHistory(a)" />
              <div class="latest"><template v-if="busyAccount(a)"><span class="verdict"><UiIcon name="loader" class="spin" />测试中</span></template><template v-else-if="latest"><div class="latest-top"><span class="verdict" :class="textVerdict(textMode, latest).kind"><UiIcon :name="textVerdict(textMode, latest).icon" />{{ textVerdict(textMode, latest).label }}</span><span class="model-meta meta mono" :title="latest?.model+' / '+latest?.effort">{{ latest?.model }} / {{ latest?.effort }}</span></div><div class="metrics"><span class="metric" title="耗时"><UiIcon name="clock" />{{ ((latest?.duration_ms || 0)/1000).toFixed(1) }}s</span><span class="metric" title="输入 Token"><UiIcon name="arrow-down" />{{ latest?.input_tokens ?? '—' }}</span><span class="metric" title="输出 Token"><UiIcon name="arrow-up" />{{ latest?.output_tokens ?? '—' }}</span></div></template><span v-else class="none">尚未测试</span></div>
              <div class="row-meta">
                <div class="rate">
                  <span class="compact-only">{{ rateLabel }}</span>
                  <span v-if="score.historical" class="rate-history">历史</span>
                  <template v-if="score.total">
                    <b class="mono">{{ score.rate }}</b>
                    <small class="mono">{{ score.passed }}/{{ score.total }}</small>
                  </template>
                  <small v-else>{{ records.length ? '无有效回答' : '未测试' }}</small>
                </div>
                <div class="marks" aria-label="最近 20 次测试"><button v-for="r in records" :key="answerId(a,r)" class="mark-hit" type="button" :aria-describedby="tip?.id === answerId(a,r) ? 'active-result-details' : undefined"
                @mouseenter="showTip($event,a,r)" @mouseleave="hideTip"
                @focus="showTip($event,a,r)" @blur="hideTip" :aria-label="time(r.time)+' '+r.model+' '+textVerdict(textMode, r).label" aria-haspopup="dialog" @click.stop="openHistory(a,r)"><UiIcon :name="textVerdict(textMode, r).icon" class="mark" :class="[textVerdict(textMode, r).kind,{dim:!scopedResult(r)}]" /></button></div>
                <div class="inspection-cell" :class="{ 'when-enabled': !a.enabled }" @click.stop>
                  <span v-if="!a.enabled" class="meta">启用后</span>
                  <span v-else class="compact-only">自动巡检</span>
                  <label class="switch" :title="'下次巡检 '+nextInspectionTime(a)">
                    <input type="checkbox" role="switch" :checked="a.state.inspection_enabled!==false" :disabled="busyAccount(a)"
                      :aria-label="a.name+(a.enabled ? ' 自动巡检' : ' 启用后自动巡检')" @change="inspect(a)" />
                  </label>
                </div>
              </div>
              <ZButton class="test-button" size="small" type="primary" variant="plain" :disabled="busyAccount(a) || !a.enabled || !key || !model.trim() || batch" @click.stop="runSingle(textMode, a)"><UiIcon :name="busyAccount(a) ? 'loader' : 'play'" :class="{spin:busyAccount(a)}" />{{ busyAccount(a) ? '测试中' : '测试' }}</ZButton>
            </div>
          </article>
          <ZPagination v-if="visibleAccounts.length > pageSizes[0]" v-model:current-page="page" v-model:page-size="pageSize"
            class="account-pager" :total="visibleAccounts.length" :page-sizes="pageSizes"
            @current-change="showListStart" @size-change="showListStart" />
        </section>
      </section>
      <section v-if="snapshot && tab==='pelican'" id="pelican-panel" role="tabpanel" aria-labelledby="tab-pelican">
        <form id="pl-toolbar" class="card toolbar" @submit.prevent="runBatch('pelican')">
          <label class="field"><span class="field-label">列表分组</span><span class="native-select"><select v-model="listGroupId" aria-label="列表分组" :disabled="batch"><option v-for="g in groupOptions" :key="g.value" :value="g.value">{{ g.label }}</option></select></span></label>
          <label class="field key-field"><span class="field-label">客户端 Key</span><span class="native-select"><select v-model="key" aria-label="客户端 Key" :disabled="batch"><option v-if="!keyOptions.length" value="">暂无可用 Key</option><option v-for="k in keyOptions" :key="k.value" :value="k.value">{{ k.label }}</option></select></span></label>
          <ModelPicker v-model="model" label="绘图测试模型" :disabled="batch || !key" :models="modelLists[key] || []" :loading="pending.has(key)" />
          <label class="field"><span class="field-label">推理强度</span><span class="native-select"><select v-model="effort" aria-label="推理强度" :disabled="batch"><option v-for="v in effortOptions" :key="v.value" :value="v.value">{{ v.label }}</option></select></span></label>
          <label class="field"><span class="field-label">题目</span><span class="native-select"><select v-model="variant" aria-label="绘图题目" :disabled="batch"><option v-for="v in snapshot.pelican_variants" :key="v.id" :value="v.id">{{ v.label }}</option></select></span></label>
          <BatchControls :concurrency="batchPreference.concurrency" :active="activeBatch" :saving="batchSaving"
            :count="plTargets.length" :selected="!!plSelected.length"
            :disabled="batchDisabled"
            @change="syncBatchPreference" @stop="stopBatch" />
          <div class="tools-note">
            <span>绘图消耗所选 Key 的额度。停止提交后，已入队的任务会继续执行。</span>
            <details class="problem">
              <summary><UiIcon name="chevron-right" class="chev" />查看题目</summary>
              <div class="problem-body">
                <p>{{ variant === 'winnie-the-pooh' ? '手写 HTML，10 笔内画出小熊维尼。每条连续的线算一笔，放大画面可查看并保存源码。' : '选择鹈鹕骑车或小熊维尼，对比各账号的绘图效果。' }}</p>
                <pre class="mono"><code>{{ snapshot.pelican_variants.find(v => v.id === variant)?.prompt }}</code></pre>
              </div>
            </details>
          </div>
        </form>
        <section class="card accounts" aria-label="账户绘图测试结果">
          <AccountListHeader v-model:page="page" :size="pageSize" v-model:status="accountStatus" v-model:search="search" v-model:masked="masked" :accounts="visibleAccounts">
            <ZButton type="danger" variant="plain" :disabled="batch || clearing || !!busy.length || snapshot.accounts.some(a => a.pelican_running) || !snapshot.accounts.length" @click="clearDialog?.showModal()"><UiIcon name="trash" />清空绘图历史</ZButton>
          </AccountListHeader>
          <div class="list-head">
            <label class="select-cell"><input type="checkbox" :aria-label="'选择筛选范围内全部 '+selectableAccounts.length+' 个可测试账号'" title="跨页全选筛选范围内的可测试账号" :checked="plAllSelected" :indeterminate="plSomeSelected" :disabled="batch || !selectableAccounts.length" @change="selectAllPelican(($event.target as HTMLInputElement).checked)" /><span class="compact-only">全选</span></label>
            <div>账号</div><div>最近结果</div><div>画面预览</div>
            <div>检测时间（北京时间）</div><div class="center">操作</div>
            <span class="compact-only">时间为北京时间</span>
          </div>
          <div v-if="!visibleAccounts.length" class="empty">没有符合条件的 OpenAI 账号</div>
          <div v-if="pageError" class="global-flash" data-tone="error" role="alert">读取当前页失败：{{ pageError }}<button type="button" @click="reload">重试</button></div>
          <div v-else-if="pageLoading && !displayed.length" class="empty" role="status">正在读取第 {{ page }} 页…</div>
          <article v-for="a in displayed" :key="a.account_id" class="row">
            <div class="list-row row-main" @click="openHistory(a)">
              <label class="select-cell" @click.stop><input type="checkbox" :checked="plSelected.includes(a.account_id)" :aria-label="'选择 '+a.name" :disabled="!a.enabled || batch" @change="plSelected=toggle(plSelected,a.account_id)" /></label>
              <AccountInfo :account="a" :last="time(lastPelican(a)?.time)" :next="nextInspectionTime(a)"
                @history="openHistory(a)" />
              <div class="latest">
                <template v-if="busyAccount(a)"><span class="verdict"><UiIcon name="loader" class="spin" />测试中</span></template>
                <template v-else-if="lastPelican(a)">
                  <div class="latest-top">
                    <span class="verdict" :class="pelicanKind(lastPelican(a))"><UiIcon :name="pelicanIcon(lastPelican(a))" />{{ pelicanLabel(lastPelican(a)) }}</span>
                    <span class="tag">{{ variantLabel(lastPelican(a)!.variant) }}</span>
                    <span class="model-meta meta mono" :title="lastPelican(a)!.model+' / '+lastPelican(a)!.effort">{{ lastPelican(a)!.model }} / {{ lastPelican(a)!.effort }}</span>
                  </div>
                  <div class="metrics">
                    <span class="metric" title="耗时"><UiIcon name="clock" />{{ ((lastPelican(a)!.duration_ms || 0)/1000).toFixed(1) }}s</span>
                    <span v-if="lastPelican(a)!.input_tokens != null" class="metric" title="输入 Token"><UiIcon name="arrow-down" />{{ lastPelican(a)!.input_tokens }}</span>
                    <span v-if="lastPelican(a)!.output_tokens != null" class="metric" title="输出 Token"><UiIcon name="arrow-up" />{{ lastPelican(a)!.output_tokens }}</span>
                  </div>
                  <div v-if="lastPelican(a)!.error" class="detail-warning">{{ lastPelican(a)!.error }}</div>
                </template>
                <span v-else class="none">尚未测试</span>
              </div>
              <div class="row-meta">
                <PelicanPreview v-if="lastPelican(a)?.status==='completed'" :key="lastPelican(a)!.id" :result="lastPelican(a)!" :load="() => loadPage(a,lastPelican(a)!)" @open="openPelican($event,a,lastPelican(a)!)" />
                <span v-else class="none">—</span>
              </div>
              <ZButton class="test-button" size="small" type="primary" variant="plain" :disabled="busyAccount(a) || !a.enabled || !key || !model.trim() || batch || clearing" @click.stop="runSingle('pelican', a)"><UiIcon :name="busyAccount(a) ? 'loader' : 'play'" :class="{spin:busyAccount(a)}" />{{ busyAccount(a) ? '测试中' : '测试' }}</ZButton>
            </div>
          </article>
          <ZPagination v-if="visibleAccounts.length > pageSizes[0]" v-model:current-page="page" v-model:page-size="pageSize"
            class="account-pager" :total="visibleAccounts.length" :page-sizes="pageSizes"
            @current-change="showListStart" @size-change="showListStart" />
        </section>
        <dialog ref="detail" class="result-dialog pelican-dialog" aria-labelledby="pelican-detail-title" @close="activePage=undefined" @click.self="detail?.close()">
          <div class="section-head result-dialog-head"><h2 id="pelican-detail-title">{{ activePage ? variantLabel(activePage.result.variant) : '绘图' }}</h2><ZButton class="icon-button" variant="plain" aria-label="关闭画面" @click="detail?.close()"><UiIcon name="x" /></ZButton></div>
          <div v-if="activePage" class="result-dialog-body">
            <div class="result-dialog-meta">{{ variantLabel(activePage.result.variant) }} · {{ time(activePage.result.time) }} · {{ activePage.result.model }} / {{ activePage.result.effort }}<template v-if="activePage.result.duration_ms != null"> · {{ (activePage.result.duration_ms / 1000).toFixed(1) }}s</template></div>
            <PelicanPreview :key="activePage.account.account_id + ':' + activePage.result.id" full :result="activePage.result" :load="() => loadPage(activePage!.account,activePage!.result)" />
          </div>
        </dialog>
        <dialog ref="clearDialog" class="confirm" aria-labelledby="pelican-clear-title" @click.self="clearDialog?.close()">
          <h2 id="pelican-clear-title">清空绘图历史？</h2>
          <p>将删除所有账户、所有绘图题目的记录和已保存的 HTML 文件。</p>
          <div class="dialog-actions"><ZButton variant="plain" @click="clearDialog?.close()">取消</ZButton><ZButton type="danger" @click="clearPelicans">确认清空</ZButton></div>
        </dialog>
      </section>
      <section v-if="snapshot && tab==='audio'" id="audio-panel" role="tabpanel" aria-labelledby="tab-audio">
        <form id="audio-toolbar" class="card toolbar" @submit.prevent="runBatch('audio')">
          <label class="field"><span class="field-label">列表分组</span><span class="native-select"><select v-model="listGroupId" aria-label="列表分组" :disabled="batch"><option v-for="g in groupOptions" :key="g.value" :value="g.value">{{ g.label }}</option></select></span></label>
          <label class="field key-field"><span class="field-label">客户端 Key</span><span class="native-select"><select v-model="key" :disabled="batch" aria-label="客户端 Key"><option v-if="!keyOptions.length" value="">暂无可用 Key</option><option v-for="k in keyOptions" :key="k.value" :value="k.value">{{ k.label }}</option></select></span></label>
          <label class="field"><span class="field-label">探测模型（固定）</span><input class="mono" :value="audioModel + ' / low'" readonly aria-label="探测模型" /></label>
          <label class="field"><span class="field-label">样本规格</span><input class="mono" value="audio-A1 · 0.5s WAV" readonly aria-label="样本规格" /></label>
          <BatchControls :concurrency="batchPreference.concurrency" :active="activeBatch" :saving="batchSaving"
            :count="auTargets.length" :selected="!!auSelected.length" audio
            :disabled="batchDisabled"
            @change="syncBatchPreference" @stop="stopBatch" />
          <div class="tools-note">
            <span>每个账号仅发送 1 次独立无状态探测请求，不重试、不保存音频数据与原始错误正文。</span>
            <details class="problem">
              <summary><UiIcon name="chevron-right" class="chev" />判定规则</summary>
              <div class="problem-body">
                <p>发送 0.5 秒 440Hz 合成 WAV 探测音频（A1 · 固定请求 <b class="mono">{{ audioModel }}</b> / <b class="mono">low</b>）。上游明确返回 <b class="mono">400 · invalid_value · input</b> 不支持音频时直接判定降智；完整完成则判定音频已接受；其余错误或不完整响应记为无法判断。</p>
                <div class="legend">
                  <span><UiIcon name="check-circle" class="mark ok" />音频已接受</span>
                  <span><UiIcon name="x-circle" class="mark bad" />确认降智（不支持音频）</span>
                  <span><UiIcon name="alert" class="mark err" />无法判断（超时/限流/其他错误）</span>
                </div>
              </div>
            </details>
          </div>
        </form>
        <section id="audio-credentials" class="card accounts" aria-label="账户音频快检结果">
          <AccountListHeader v-model:page="page" :size="pageSize" v-model:status="accountStatus" v-model:search="search" v-model:masked="masked" :accounts="visibleAccounts" />
          <div class="list-head">
            <label class="select-cell"><input type="checkbox" :aria-label="'选择筛选范围内全部 '+selectableAccounts.length+' 个可测试账号'" title="跨页全选筛选范围内的可测试账号" :checked="auAllSelected" :indeterminate="auSomeSelected" :disabled="batch || !selectableAccounts.length" @change="selectAllAudio(($event.target as HTMLInputElement).checked)" /><span class="compact-only">全选</span></label>
            <div>账号</div><div>最近结果</div><div>最近 20 次</div>
            <div>检测时间（北京时间）</div><div class="center">自动巡检</div><div class="center">操作</div>
            <span class="compact-only">时间为北京时间</span>
          </div>
          <div v-if="!visibleAccounts.length" class="empty">没有符合条件的 OpenAI 账号</div>
          <div v-if="pageError" class="global-flash" data-tone="error" role="alert">读取当前页失败：{{ pageError }}<button type="button" @click="reload">重试</button></div>
          <div v-else-if="pageLoading && !displayed.length" class="empty" role="status">正在读取第 {{ page }} 页…</div>
          <article v-for="a in displayed" :key="a.account_id" class="row">
            <div class="list-row row-main" @click="openHistory(a)">
              <label class="select-cell" @click.stop><input type="checkbox" :checked="auSelected.includes(a.account_id)" :aria-label="'选择 '+a.name" :disabled="!a.enabled || batch" @change="auSelected=toggle(auSelected,a.account_id)" /></label>
              <AccountInfo :account="a" :last="time(lastAudio(a)?.time)" :next="nextInspectionTime(a)"
                @history="openHistory(a)" />
              <div class="latest">
                <template v-if="busyAccount(a)"><span class="verdict"><UiIcon name="loader" class="spin" />快检中</span></template>
                <template v-else-if="lastAudio(a)">
                  <div class="latest-top">
                    <span class="verdict" :class="audioKind(lastAudio(a))"><UiIcon :name="audioIcon(lastAudio(a))" />{{ audioLabel(lastAudio(a)) }}</span>
                    <span class="model-meta meta mono" :title="lastAudio(a)!.model + ' / ' + (lastAudio(a)!.sample_id || 'audio-A1')">{{ lastAudio(a)!.model }}</span>
                  </div>
                  <div class="metrics">
                    <span class="metric" title="耗时"><UiIcon name="clock" />{{ ((lastAudio(a)!.duration_ms || 0)/1000).toFixed(1) }}s</span>
                    <span v-if="lastAudio(a)!.input_tokens != null" class="metric" title="输入 Token"><UiIcon name="arrow-down" />{{ lastAudio(a)!.input_tokens }}</span>
                    <span v-if="lastAudio(a)!.output_tokens != null" class="metric" title="输出 Token"><UiIcon name="arrow-up" />{{ lastAudio(a)!.output_tokens }}</span>
                  </div>
                </template>
                <span v-else class="none">尚未测试</span>
              </div>
              <div class="row-meta">
                <div class="marks" aria-label="最近 20 次音频快检">
                  <button v-for="r in a.audios" :key="audioId(a,r)" class="mark-hit" type="button" :aria-describedby="tip?.id === audioId(a,r) ? 'active-result-details' : undefined"
                    @mouseenter="showAudioTip($event,a,r)" @mouseleave="hideTip"
                    @focus="showAudioTip($event,a,r)" @blur="hideTip" :aria-label="time(r.time)+' '+r.model+' '+audioLabel(r)" aria-haspopup="dialog" @click.stop="openHistory(a,r)"><UiIcon :name="audioIcon(r)" class="mark" :class="audioKind(r)" /></button>
                </div>
                <div class="inspection-cell" :class="{ 'when-enabled': !a.enabled }" @click.stop>
                  <span v-if="!a.enabled" class="meta">启用后</span>
                  <span v-else class="compact-only">自动巡检</span>
                  <label class="switch" :title="'下次巡检 '+nextInspectionTime(a)">
                    <input type="checkbox" role="switch" :checked="a.state.inspection_enabled!==false" :disabled="busyAccount(a)"
                      :aria-label="a.name+(a.enabled ? ' 自动巡检' : ' 启用后自动巡检')" @change="inspect(a)" />
                  </label>
                </div>
              </div>
              <ZButton class="test-button" size="small" type="primary" variant="plain" :disabled="busyAccount(a) || !a.enabled || !key || batch" @click.stop="runSingle('audio', a)"><UiIcon :name="busyAccount(a) ? 'loader' : 'audio'" :class="{spin:busyAccount(a)}" />{{ busyAccount(a) ? '快检中' : '快检' }}</ZButton>
            </div>
          </article>
          <ZPagination v-if="visibleAccounts.length > pageSizes[0]" v-model:current-page="page" v-model:page-size="pageSize"
            class="account-pager" :total="visibleAccounts.length" :page-sizes="pageSizes"
            @current-change="showListStart" @size-change="showListStart" />
        </section>
      </section>
      <section v-if="snapshot" v-show="tab==='settings'" id="settings-panel" role="tabpanel" aria-labelledby="tab-settings">
        <form class="card settings-form" @submit.prevent="save">
          <section class="settings-card"><div class="settings-card-header"><h2>自动巡检</h2><label class="switch"><input v-model="draft.enabled" type="checkbox" role="switch" aria-label="自动巡检" /><span>{{ draft.enabled ? '已开启' : '已关闭' }}</span></label></div><div class="settings-card-body settings-grid">
            <div class="field settings-span">
              <span>检测方式</span>
              <div class="mode-selector" role="radiogroup" aria-label="巡检检测方式">
                <button v-for="opt in inspectionModeOptions" :key="opt.value" type="button" class="mode-option" role="radio" :aria-checked="draft.inspection_mode === opt.value" @click="draft.inspection_mode = opt.value">{{ opt.label }}</button>
              </div>
              <p class="settings-note" aria-live="polite">
                <template v-if="draft.inspection_mode === 'candy'">答对（21）即标记正常；连续答错达到次数上限才标记降级。请求失败不判降级。</template>
                <template v-else-if="draft.inspection_mode === 'tibo'">返回 True 即标记正常；连续返回 False 达到次数上限才标记降级。其他回答或请求失败会结束本轮，不改变原判定。</template>
                <template v-else-if="draft.inspection_mode === 'pelican'">每轮按所选题目和模型生成一幅画，保存在「绘图」历史中，供人工检查。</template>
                <template v-else>使用音频快检自动巡检：固定向 <b class="mono">{{ audioModel }}</b> 发送单次 0.5 秒 A1 WAV 音频（low 推理，不重试）。上游明确返回 400 不支持音频即标记降级，完整完成标记正常，其余异常不判降级。</template>
              </p>
            </div>
            <label class="field"><span>巡检并发数</span><input v-model.number="draft.inspection_concurrency" type="number" min="1" max="10" required aria-describedby="inspection-pace" /></label>
            <label class="field"><span>换号间隔（秒）</span><input v-model.number="draft.inspection_interval_seconds" type="number" min="0" max="3600" required aria-describedby="inspection-pace" /></label>
            <p id="inspection-pace" class="settings-note settings-span" :class="{ invalid: !pace.valid }" aria-live="polite">{{ pace.text }}</p>
            <label class="field"><span>最短复检间隔（分钟）</span><input v-model.number="draft.min_wait_minutes" type="number" min="1" max="10080" required /></label>
            <label class="field"><span>最长复检间隔（分钟）</span><input v-model.number="draft.max_wait_minutes" type="number" :min="draft.min_wait_minutes" max="10080" required /></label>
            <label v-if="draft.inspection_mode === 'candy' || draft.inspection_mode === 'tibo'" class="field"><span>每账户最多测试次数</span><input v-model.number="draft.max_tests_per_account" type="number" min="1" max="10" required aria-label="每账户最多测试次数" /></label>
            <label v-else-if="draft.inspection_mode === 'pelican'" class="field"><span>绘图题目</span><span class="native-select"><select v-model="draft.pelican_variant" aria-label="巡检绘图题目"><option v-for="v in snapshot.pelican_variants" :key="v.id" :value="v.id">{{ v.label }}</option></select></span></label>
            <label v-else class="field"><span>每账户请求次数</span><input value="固定 1 次（不重试）" readonly aria-label="音频快检次数" /></label>
            <label class="field"><span>巡检分组</span><span class="native-select"><select v-model="draft.group_id" aria-label="巡检分组"><option v-for="g in groupOptions" :key="g.value" :value="g.value">{{ g.label }}</option></select></span></label>
            <p v-if="draft.group_id !== snapshot.settings.group_id" class="settings-note settings-span" role="status">
              当前已保存「{{ inspectionGroup }}」。点击「保存巡检设置」后切换到新分组。
            </p>
          </div></section>
          <section class="settings-card"><div class="settings-card-header"><h2>测试配置</h2></div><div class="settings-card-body settings-grid"><label class="field"><span>客户端 Key</span><span class="native-select"><select v-model="draft.client_key_id" aria-label="巡检客户端 Key"><option v-if="!keyOptions.length" value="">暂无可用 Key</option><option v-for="k in keyOptions" :key="k.value" :value="k.value">{{ k.label }}</option></select></span></label>
            <template v-if="draft.inspection_mode === 'audio'">
              <label class="field"><span>探测模型与推理强度（固定）</span><input class="mono" :value="audioModel + ' / low'" readonly aria-label="音频快检固定模型" /></label>
              <p class="settings-note settings-span">音频快检固定使用 <b class="mono">{{ audioModel }}</b>（A1 · 0.5 秒合成 WAV · low 推理），不受自定义巡检模型影响。每个账号使用账号管理中绑定的代理。</p>
            </template>
            <template v-else>
              <label class="field"><span>推理强度</span><span class="native-select"><select v-model="draft.effort" aria-label="巡检推理强度"><option v-for="v in effortOptions" :key="v.value" :value="v.value">{{ v.label }}</option></select></span></label>
              <ModelPicker v-model="draft.model" class="settings-span" label="巡检模型" :models="modelLists[draft.client_key_id] || []" :loading="pending.has(draft.client_key_id)" :disabled="!draft.client_key_id || saving" />
              <p class="settings-note settings-span">巡检使用账号绑定的代理，停用的账号不参与测试。</p>
            </template>
          </div></section>
          <div class="settings-save"><span role="status" class="meta">{{ saving ? '正在保存…' : '' }}</span><ZButton type="primary" native-type="submit" :disabled="saving || !pace.valid || !draft.client_key_id || (draft.inspection_mode !== 'audio' && !draft.model.trim())"><UiIcon :name="saving ? 'loader' : 'save'" :class="{spin:saving}" />保存巡检设置</ZButton></div>
        </form>
        <RelayHours v-if="relayMounted" ref="relay" class="relay-card" @updated="refresh()" />
      </section>
      <HistoryDialog v-if="historyAccount" :account="historyAccount" :mode-label="inspectionModeLabel(historyMode)"
        :mode="historyMode" :selected="historyRequest?.selected" @close="historyRequest=undefined">
        <template #summary v-if="historyRate && textRecords(historyAccount.state, textMode).length">
          <span class="history-score">全部配置 · {{ rateLabel }}
            <template v-if="historyRate.total">
              <b class="mono">{{ historyRate.rate }}</b>（{{ historyRate.passed }}/{{ historyRate.total }}）
            </template>
            <template v-else>暂无有效回答</template>
          </span>
        </template>
        <template #default="{ rows }">
          <article v-for="{ key: recordKey, record: r } in rows" :key="recordKey" class="history-card"
            :aria-current="recordKey === historyRequest?.selected">
            <div class="history-card-head">
              <div class="result-meta">
                <time class="metric" :datetime="r.time"><UiIcon name="calendar" />{{ time(r.time) }}</time>
                <span v-if="r.inspection" class="tag">自动巡检</span>
                <span v-if="'variant' in r" class="tag">{{ variantLabel(r.variant) }}</span>
                <span>{{ r.model }} / {{ 'audio_result' in r ? r.sample_id || 'audio-A1' : r.effort }}</span>
              </div>
              <div class="metrics">
                <span class="metric" title="耗时"><UiIcon name="clock" />{{ ((r.duration_ms || 0)/1000).toFixed(1) }}s</span>
                <span v-if="r.input_tokens != null">输入 {{ r.input_tokens }}</span>
                <span v-if="r.output_tokens != null">输出 {{ r.output_tokens }}</span>
                <span v-if="r.reasoning_tokens != null">推理 {{ r.reasoning_tokens }}</span>
              </div>
            </div>
            <div v-if="'variant' in r" class="history-card-body">
              <PelicanPreview v-if="r.status==='completed'" :result="r" :load="() => loadPage(historyAccount!,r)"
                @open="openPelican($event,historyAccount!,r)" />
              <span v-else class="detail-warning">{{ r.error || '未生成画面' }}</span>
            </div>
            <div v-else-if="'audio_result' in r" class="history-card-body">
              <span class="verdict" :class="audioKind(r)"><UiIcon :name="audioIcon(r)" />{{ audioLabel(r) }}</span>
              <span class="audio-detail" :class="{error: r.audio_result !== 'accepted'}">{{ r.error || r.message || '—' }}</span>
            </div>
            <div v-else class="answer" :class="{expanded:answerExpanded.includes(recordKey)}">
              <span class="verdict" :class="textVerdict(textMode, r).kind">
                <UiIcon :name="textVerdict(textMode, r).icon" />{{ textVerdict(textMode, r).label }}
              </span>
              <button type="button" class="answer-toggle" :aria-expanded="answerExpanded.includes(recordKey)"
                @click="answerExpanded=toggle(answerExpanded,recordKey)">
                <UiIcon name="chevron-right" class="chev" />{{ answerExpanded.includes(recordKey) ? '收起' : '展开' }}
              </button>
              <div class="answer-content" :class="r.error ? 'error' : 'markdown'">
                <template v-if="r.error">{{ r.error }}</template>
                <template v-else-if="textMode==='tibo' || !answerExpanded.includes(recordKey)">{{ r.answer }}</template>
                <ZMarkdown v-else :source="r.answer || ''" />
              </div>
            </div>
          </article>
        </template>
      </HistoryDialog>
      <ZPopover :model-value="!!tip" :reference-element="tip?.anchor" role="tooltip" placement="top"
        class="result-popover-host" transition="instant" @update:model-value="open => { if (!open) tip = null }">
        <template #reference></template>
        <div v-if="tip" id="active-result-details" class="result-preview">
          <div class="result-preview-head">
            <span class="verdict" :class="tip.kind"><UiIcon :name="tip.icon" />{{ tip.label }}</span>
            <time :datetime="tip.time">{{ time(tip.time) }} 北京时间</time>
          </div>
          <div class="result-preview-meta"><strong>{{ tip.meta }}</strong><span>耗时 {{ ((tip.duration_ms || 0)/1000).toFixed(1) }} 秒</span></div>
          <p class="result-preview-text">{{ tip.text || '点击查看本次检测详情' }}</p>
        </div>
      </ZPopover>
    </main>
  </ZConfigProvider>
</template>
