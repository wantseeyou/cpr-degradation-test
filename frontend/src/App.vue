<script setup lang="ts">
import { computed, onMounted, onUnmounted, onUpdated, reactive, ref, shallowRef, watch } from 'vue'
import { batchSummary, candyOutcome, newRunId, recordOutcome, textRecords, textScore, textVerdict, type Outcome } from './runFeedback'
import { accountGroupIds, accountGroupOptions, accountRows, clientKeyOptions } from './accountIdentity'
import { inspectionPace } from './inspection'
import ModelPicker from './ModelPicker.vue'
import RelayHours from './RelayHours.vue'
import { ZConfigProvider, ZMarkdown, ZPopover } from '@codex-proxy/ui'
import UiIcon from './UiIcon.vue'
import PelicanPreview from './PelicanPreview.vue'
import { zhHans } from '@codex-proxy/ui/locale'
import { request, type Account, type AudioResult, type InspectionMode, type PelicanResult, type Result, type Settings, type Snapshot, type TextMode } from './api'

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
  candy: { selected: [] as string[], expanded: [] as string[] },
  tibo: { selected: [] as string[], expanded: [] as string[] },
})
const textPage = computed(() => textPages[textMode.value])
const busy = ref<string[]>([])
const batch = ref(false)
const stopBatch = ref(false)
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
const accounts = computed(() => {
  const group = (snapshot.value?.accounts || []).filter(a => !draft.group_id || a.group_ids.includes(draft.group_id))
  return accountRows(group, search.value, masked.value)
})
const groupIds = computed(() => accountGroupIds(snapshot.value?.accounts || [], draft.group_id))
const groupNames = shallowRef<Record<string, string>>({})
const groupError = ref('')
const groupOptions = computed(() => accountGroupOptions(groupIds.value, groupNames.value, masked.value))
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
// 账号每五秒轮询一次，分组 ID 未变时不重复查询目录。
watch(() => groupIds.value.join('\n'), loadGroupNames)
const busyAccount = (a:Account) => a.running || a.pelican_running || a.audio_running || busy.value.includes(a.account_id)
const outcome = (r?:Result) => !r ? '尚未测试' : r.error ? '请求失败' : r.skipped ? '已跳过' : r.ok ? '通过' : '未通过'
const beijingTime = new Intl.DateTimeFormat('zh-CN', {
  timeZone: 'Asia/Shanghai', year: 'numeric', month: '2-digit', day: '2-digit',
  hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false,
})
function time(value?:string|number) {
  const ms = value == null ? NaN : new Date(value).getTime()
  return Number.isFinite(ms) ? beijingTime.format(ms) : '—'
}
function nextInspectionTime(value?: number) {
  return value != null && value > 0 ? time(value) : '—'
}
const toggle = (ids:string[],id:string) => ids.includes(id)?ids.filter(v=>v!==id):[...ids,id]

let pendingRefresh: Promise<Snapshot | undefined> | undefined
async function refresh(initial = false, afterWrite = false) {
  // A poll started before a test finished cannot confirm that test's result.
  if (afterWrite && pendingRefresh) await pendingRefresh
  return pendingRefresh ??= fetchSnapshot(initial).finally(() => { pendingRefresh = undefined })
}
async function fetchSnapshot(initial: boolean) {
  loading.value=true
  try {
    const next=await request<Snapshot>('snapshot')
    const previous = snapshot.value
    if (initial || !previous || JSON.stringify(draft, Object.keys(draft).sort()) === JSON.stringify(previous.settings, Object.keys(draft).sort())) {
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
function reload() {
  error.value = notice.value = ''
  void refresh()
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
    await refresh()
  } catch (e) { error.value = (e as Error).message }
  finally { saving.value = false }
}
async function inspect(a:Account){error.value = notice.value = '';try{await request('account',{account_id:a.account_id,expected_version:a.version,enabled:a.state.inspection_enabled===false});await refresh()}catch(e){error.value=(e as Error).message}}
let timer:ReturnType<typeof setInterval>
onMounted(()=>{void refresh(true);timer=setInterval(()=>{if(!document.hidden)void refresh()},5000)})
onUnmounted(()=>clearInterval(timer))

// Account list and history display state.
const enabledOnly = ref(true)
const answerExpanded = ref<string[]>([])
const visibleAccounts = computed(() => accounts.value.filter(a => (!enabledOnly.value || a.enabled)))
const textRows = computed(() => visibleAccounts.value.map(account => {
  const records = textRecords(account.state, textMode.value)
  return { account, records, latest: records.at(-1), score: textScore(records, model.value, effort.value) }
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
const scopedResult = (r:Result) => r.model === model.value && r.effort === effort.value
const answerId = (a:Account,r:Result) => textMode.value + '.' + a.account_id + '.' + r.run_id + '.' + r.time
const planClass = (plan?:string) => { const p=(plan || '').toLowerCase(); return p.includes('pro') ? 'plan-premium' : p.includes('plus') ? 'plan-plus' : p.includes('business') || p.includes('team') ? 'plan-business' : p.includes('go') ? 'plan-go' : '' }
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

const auSelected = ref<string[]>([])
const auExpanded = ref<string[]>([])
const auBatch = ref(false)
const auStop = ref(false)
const audioModel = computed(() => snapshot.value?.audio_model || 'gpt-6.3-astra')
const lastAudio = (a: Account) => a.audios?.at(-1)
const audioHistory = (a: Account) => [...(a.audios || [])].reverse()
const audioId = (a: Account, r: AudioResult) => `audio.${a.account_id}.${r.run_id}.${r.time}`
const audioKind = (r?: AudioResult) => !r ? 'idle' : r.audio_result === 'accepted' ? 'ok' : r.audio_result === 'unsupported' ? 'bad' : 'err'
const audioLabel = (r?: AudioResult) => !r ? '尚未测试' : r.audio_result === 'accepted' ? '音频已接受' : r.audio_result === 'unsupported' ? '确认降智' : '无法判断'
const audioIcon = (r?: AudioResult) => !r ? 'clock' : r.audio_result === 'accepted' ? 'check-circle' : r.audio_result === 'unsupported' ? 'x-circle' : 'alert'
const auTargets = computed(() => visibleAccounts.value.filter(a => a.enabled && (!auSelected.value.length || auSelected.value.includes(a.account_id))))
const auAllSelected = computed(() => selectableAccounts.value.length > 0 && selectableAccounts.value.every(a => auSelected.value.includes(a.account_id)))
const auSomeSelected = computed(() => !auAllSelected.value && selectableAccounts.value.some(a => auSelected.value.includes(a.account_id)))
function selectAllAudio(checked: boolean) {
  const ids = selectableAccounts.value.map(a => a.account_id)
  auSelected.value = checked ? [...new Set([...auSelected.value, ...ids])] : auSelected.value.filter(id => !ids.includes(id))
}

const variant = ref('original')
const plSelected = ref<string[]>([])
const plExpanded = ref<string[]>([])
const plBatch = ref(false)
const plStop = ref(false)
const clearing = ref(false)
const pages = new Map<string, Promise<string>>()
const detail = ref<HTMLDialogElement>()
const clearDialog = ref<HTMLDialogElement>()
const activePage = shallowRef<{ account: Account; result: PelicanResult }>()
const lastPelican = (a: Account) => a.pelicans?.at(-1)
const pelicanHistory = (a: Account) => [...(a.pelicans || [])].reverse()
const variantLabel = (id: string) => snapshot.value?.pelican_variants.find(v => v.id === id)?.label || id
const plTargets = computed(() => visibleAccounts.value.filter(a => a.enabled && (!plSelected.value.length || plSelected.value.includes(a.account_id))))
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

async function testAccount(mode: InspectionMode, a: Account): Promise<Outcome> {
  if (busyAccount(a) || !a.enabled || (mode === 'pelican' && clearing.value)) {
    return { kind: 'skipped', reason: '账号正忙或已停用。' }
  }
  busy.value.push(a.account_id)
  try {
    const run_id = newRunId()
    const common = { account_id: a.account_id, client_key_id: key.value, run_id }
    if (mode === 'candy' || mode === 'tibo') {
      const count = Number(runs.value)
      await request(mode === 'tibo' ? 'tibo-run' : 'run', { ...common, model: model.value, effort: effort.value, runs: count })
      const latest = await refresh(false, true)
      const account = latest?.accounts.find(item => item.account_id === a.account_id)
      // 请求期间可能切换标签，始终核对发起测试的题目。
      return candyOutcome(account && textRecords(account.state, mode), run_id, count)
    }
    if (mode === 'audio') {
      const reply = await request<{ record?: AudioResult }>('audio-run', common)
      await refresh(false, true)
      return recordOutcome(reply.record)
    }
    const reply = await request<{ queued?: boolean; record?: PelicanResult }>('pelican-run', {
      ...common, model: model.value.trim(), effort: effort.value, variant: variant.value, async: true,
    })
    if (reply.queued) a.pelican_running = true
    await refresh(false, true)
    return reply.queued ? { kind: 'queued' } : recordOutcome(reply.record)
  } catch (e) {
    return { kind: 'failed', reason: e instanceof Error ? e.message : '测试请求失败，请检查宿主日志。' }
  } finally {
    busy.value = busy.value.filter(id => id !== a.account_id)
  }
}

async function runSingle(mode: InspectionMode, a: Account) {
  error.value = notice.value = ''
  const outcome = await testAccount(mode, a)
  if (outcome.reason) error.value = outcome.reason
}

async function runBatch(mode: InspectionMode) {
  const { active, stop, targets, label } = {
    candy: { active: batch, stop: stopBatch, targets: textTargets.value, label: '批量糖果测试' },
    tibo: { active: batch, stop: stopBatch, targets: textTargets.value, label: '批量 Tibo 检测' },
    audio: { active: auBatch, stop: auStop, targets: auTargets.value, label: '批量音频快检' },
    pelican: { active: plBatch, stop: plStop, targets: plTargets.value, label: '批量绘图测试' },
  }[mode]
  if (active.value) return
  active.value = true
  stop.value = false
  error.value = notice.value = ''
  const outcomes: Outcome[] = []
  try {
    for (const target of targets) {
      if (stop.value) break
      const account = snapshot.value?.accounts.find(a => a.account_id === target.account_id)
      outcomes.push(account ? await testAccount(mode, account) : { kind: 'skipped' })
    }
    const summary = batchSummary(label, outcomes, targets.length - outcomes.length)
    if (summary.ok) notice.value = summary.text
    else error.value = summary.text
  } finally {
    active.value = false
  }
}

async function clearPelicans() {
  clearDialog.value?.close()
  error.value = notice.value = ''
  clearing.value = true
  try {
    await request('pelican-clear', {})
    pages.clear()
    await refresh()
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
      <header><h1><UiIcon name="candy" />Codex 降智测试</h1></header>
      <div class="page-navigation card">
        <div class="tabs" role="tablist" aria-label="测试类型">
          <button id="tab-candy" class="tab" role="tab" :aria-selected="tab==='candy'" aria-controls="candy-panel" @click="selectTab('candy')">糖果</button>
          <button id="tab-tibo" class="tab" role="tab" :aria-selected="tab==='tibo'" aria-controls="tibo-panel" @click="selectTab('tibo')">Tibo</button>
          <button id="tab-pelican" class="tab" role="tab" :aria-selected="tab==='pelican'" aria-controls="pelican-panel" @click="selectTab('pelican')">绘图</button>
          <button id="tab-audio" class="tab" role="tab" :aria-selected="tab==='audio'" aria-controls="audio-panel" @click="selectTab('audio')">音频快检</button>
          <button id="tab-settings" class="tab" role="tab" :aria-selected="tab==='settings'" aria-controls="settings-panel" @click="selectTab('settings')">设置</button>
        </div>
        <div class="page-actions"><button id="refresh" type="button" aria-label="刷新账户和模型" title="刷新账户和模型" :aria-busy="loading" :disabled="loading" @click="reload"><UiIcon name="refresh" /></button></div>
      </div>
      <div v-if="refreshError" class="global-flash" data-tone="error" role="alert">读取账号和历史失败：{{ refreshError }}</div>
      <div v-if="groupError" class="global-flash" data-tone="warning" role="status">{{ groupError }}</div>
      <div v-if="error" class="global-flash" data-tone="warning" role="alert"><UiIcon name="alert" /><span class="notice-message">{{ error }}</span><button class="notice-close" aria-label="隐藏错误提示" @click="error=''">×</button></div>
      <div v-if="notice" class="global-flash success" role="status"><UiIcon name="check-circle" /><span class="notice-message">{{ notice }}</span><button class="notice-close" aria-label="隐藏提示" @click="notice=''">×</button></div>
      <div v-if="modelErrors[activeKey]" class="global-flash" role="alert">{{ modelErrors[activeKey] }}</div>
      <div v-if="!snapshot" class="card empty" role="status">{{ loading ? '正在读取账号与历史…' : '账户数据尚未加载，请点击刷新' }}</div>
      <section v-if="snapshot" v-show="tab==='candy' || tab==='tibo'" :key="textMode" :id="textMode+'-panel'" role="tabpanel" :aria-labelledby="'tab-'+textMode">
        <div class="panel-intro">
          <p v-if="textMode==='tibo'">让模型不联网回答是否知道 OpenAI 的 Tibo。单次回答不能确认模型是否为 Luna。</p>
          <p v-else>让模型解一道糖果题，答出 <b class="mono">21</b> 即为正确。</p>
          <details class="problem">
            <summary><UiIcon name="chevron-right" class="chev" />查看题目</summary>
            <div class="problem-body"><pre class="mono"><code>{{ textMode==='tibo' ? snapshot.tibo_prompt : snapshot.prompt }}</code></pre></div>
          </details>
        </div>
        <form id="toolbar" class="card toolbar" @submit.prevent="runBatch(textMode)">
          <label class="field"><span class="field-label">分组</span><span class="native-select"><select v-model="draft.group_id" aria-label="账户分组" :disabled="batch"><option v-for="g in groupOptions" :key="g.value" :value="g.value">{{ g.label }}</option></select></span></label>
          <ModelPicker v-model="model" label="测试模型" :disabled="batch || plBatch || !key" :models="modelLists[key] || []" :loading="pending.has(key)" />
          <label class="field"><span class="field-label">推理强度</span><span class="native-select"><select v-model="effort" :disabled="batch" aria-label="推理强度"><option v-for="v in effortOptions" :key="v.value" :value="v.value">{{ v.label }}</option></select></span></label>
          <label class="field"><span class="field-label">每账户次数</span><input v-model="runs" class="mono" type="number" min="1" max="10" step="1" :disabled="batch" aria-label="每账户次数" required /></label>
          <button v-if="batch" class="btn ghost danger" type="button" @click="stopBatch=true"><UiIcon name="square" />停止后续测试</button>
          <button v-else class="btn" type="submit" :disabled="!key || !model.trim() || !textTargets.length || busy.length>0"><UiIcon name="play" />{{ textPage.selected.length ? '测试所选' : '测试全部' }}<span v-if="textPage.selected.length" class="mono">{{ textPage.selected.length }}</span></button>
          <div class="key-context"><label class="field key-field"><span class="field-label">客户端 Key</span><span class="native-select"><select v-model="key" :disabled="batch || plBatch" aria-label="客户端 Key"><option v-if="!keyOptions.length" value="">暂无可用 Key</option><option v-for="k in keyOptions" :key="k.value" :value="k.value">{{ k.label }}</option></select></span></label><p>每个账号使用账号管理中绑定的代理，测试消耗所选 Key 的用量。</p></div>
        </form>
        <div class="legend">
          <template v-if="textMode==='tibo'">
            <span><UiIcon name="check-circle" class="mark ok" />True · 正常</span>
            <span><UiIcon name="x-circle" class="mark bad" />False · 疑似降智</span>
            <span><UiIcon name="alert" class="mark err" />无法判断</span>
          </template>
          <template v-else>
            <span><UiIcon name="check-circle" class="mark ok" />答对</span><span><UiIcon name="x-circle" class="mark bad" />答错</span><span><UiIcon name="alert" class="mark err" />请求出错</span>
          </template>
          <span><UiIcon name="ban" class="mark err" />已跳过</span><span><UiIcon name="check-circle" class="mark ok dim" />其他模型或推理强度</span><span class="rate-scope">{{ textMode==='tibo' ? '正常率' : '正确率' }}按 {{ model }} / {{ effort }} 统计</span>
        </div>
        <section :id="textMode+'-credentials'" class="card" aria-label="账户测试结果">
          <div class="section-head credential-head candy-head">
            <h2>账户 <span class="account-count">{{ visibleAccounts.length }}</span></h2>
            <label class="switch credential-enabled-filter"><input v-model="enabledOnly" type="checkbox" role="switch" aria-label="仅启用" /><span>仅启用</span></label>
            <span class="inspection-status"><span class="inspection-indicator" :class="{active:snapshot.settings.enabled}" />{{ snapshot.settings.enabled ? `自动巡检已开启 · ${inspectionModeLabel(snapshot.settings.inspection_mode)}` : '自动巡检已关闭' }}</span>
            <div class="credential-filters"><input v-if="!masked" v-model="search" class="account-search" type="search" autocomplete="off" placeholder="搜索账号、邮箱或编号" aria-label="搜索账号、邮箱或编号" /><span v-else-if="search" class="meta">已筛选</span></div>
            <div class="list-actions"><button class="btn ghost icon-button" type="button" :aria-label="masked ? '取消脱敏' : '脱敏'" :title="masked ? '取消脱敏' : '脱敏'" :aria-pressed="masked" @click="masked=!masked"><UiIcon :name="masked ? 'eye-off' : 'eye'" /></button></div>
          </div>
          <div class="list-head"><input type="checkbox" aria-label="选择全部可测试账户" :checked="allSelected" :indeterminate="someSelected" :disabled="batch || !selectableAccounts.length" @change="selectAll(($event.target as HTMLInputElement).checked)" /><div>账户 <small>（北京时间）</small></div><div>最近一次</div><div>{{ textMode==='tibo' ? '正常率' : '正确率' }}</div><div>最近 20 次</div><div>启用</div><div>启用自动巡检</div><div></div></div>
          <div v-if="!visibleAccounts.length" class="empty">没有符合条件的 OpenAI 账号</div>
          <article v-for="{ account: a, records, latest, score } in textRows" :key="a.account_id" class="row" :class="{open:textPage.expanded.includes(a.account_id)}">
            <div class="list-row row-main" @click="textPage.expanded=toggle(textPage.expanded,a.account_id)">
              <label class="select-cell" @click.stop><input type="checkbox" :checked="textPage.selected.includes(a.account_id)" :aria-label="'选择 '+a.name" :disabled="!a.enabled || batch" @change="textPage.selected=toggle(textPage.selected,a.account_id)" /></label>
              <div class="credential"><div class="account-identity"><button class="toggle" type="button" :aria-expanded="textPage.expanded.includes(a.account_id)" :aria-controls="'history-'+a.account_id" @click.stop="textPage.expanded=toggle(textPage.expanded,a.account_id)"><UiIcon name="chevron-right" class="chev" /><span class="name" :title="a.name">{{ a.name }}</span></button>
                <span v-if="a.email" class="account-email">{{ a.email }}</span>
                <span class="account-test-time"><UiIcon name="clock" />最近检测
                  <time v-if="latest?.time" :datetime="latest?.time">{{ time(latest?.time) }}</time><span v-else>尚无记录</span>
                </span>
                <span class="account-test-time"><UiIcon name="clock" />下次巡检
                  <span>{{ nextInspectionTime(a.next_inspection_at_ms) }}</span>
                </span>
              </div><div class="tags"><span class="tag">OpenAI</span><span v-if="a.plan_type" class="tag" :class="planClass(a.plan_type)">{{ a.plan_type }}</span><span v-if="!a.enabled" class="tag">已停用</span><span v-if="a.state.verdict==='degraded'" class="tag warn">巡检降级</span><span v-else-if="a.state.verdict==='normal'" class="tag inspection-normal">巡检正常</span></div></div>
              <div class="latest"><template v-if="busyAccount(a)"><span class="verdict"><UiIcon name="loader" class="spin" />测试中</span></template><template v-else-if="latest"><div class="latest-top"><span class="verdict" :class="textVerdict(textMode, latest).kind"><UiIcon :name="textVerdict(textMode, latest).icon" />{{ textVerdict(textMode, latest).label }}</span><span class="model-meta meta mono" :title="latest?.model+' / '+latest?.effort">{{ latest?.model }} / {{ latest?.effort }}</span></div><div class="metrics"><span class="metric" title="耗时"><UiIcon name="clock" />{{ ((latest?.duration_ms || 0)/1000).toFixed(1) }}s</span><span class="metric" title="输入 Token"><UiIcon name="arrow-down" />{{ latest?.input_tokens ?? '—' }}</span><span class="metric" title="输出 Token"><UiIcon name="arrow-up" />{{ latest?.output_tokens ?? '—' }}</span></div></template><span v-else class="none">尚未测试</span></div>
              <div class="row-meta" :class="{untested:!latest}"><div class="rate"><b class="mono">{{ score.rate }}</b><small v-if="score.total" class="mono">{{ score.passed }}/{{ score.total }}</small></div><div class="marks" aria-label="最近 20 次测试"><button v-for="r in records" :key="answerId(a,r)" class="mark-hit" type="button" :aria-describedby="tip?.id === answerId(a,r) ? 'active-result-details' : undefined"
                @mouseenter="showTip($event,a,r)" @mouseleave="hideTip"
                @focus="showTip($event,a,r)" @blur="hideTip" :aria-label="time(r.time)+' '+r.model+' '+textVerdict(textMode, r).label" @click.stop="textPage.expanded.includes(a.account_id) || (textPage.expanded=toggle(textPage.expanded,a.account_id))"><UiIcon :name="textVerdict(textMode, r).icon" class="mark" :class="[textVerdict(textMode, r).kind,{dim:!scopedResult(r)}]" /></button></div><label class="switch" title="账号启停在账号管理中调整" @click.stop><input type="checkbox" role="switch" :checked="a.enabled" :aria-label="a.name+' 账号启用状态（只读）'" disabled /></label><div class="inspection-cell" @click.stop><label class="switch" :title="'下次巡检 '+time(a.next_inspection_at_ms)"><input type="checkbox" role="switch" :checked="a.state.inspection_enabled!==false" :disabled="busyAccount(a)" :aria-label="a.name+' 自动巡检'" @change="inspect(a)" /></label></div></div>
              <button class="btn" type="button" :disabled="busyAccount(a) || !a.enabled || !key || !model.trim() || batch" @click.stop="runSingle(textMode, a)"><UiIcon :name="busyAccount(a) ? 'loader' : 'play'" :class="{spin:busyAccount(a)}" />{{ busyAccount(a) ? '测试中' : '测试' }}</button>
            </div>
            <section v-if="textPage.expanded.includes(a.account_id)" :id="'history-'+a.account_id" class="history-panel"><div class="history-title">历史记录 <span class="meta">下次巡检 {{ time(a.next_inspection_at_ms) }}</span></div><div class="result-history"><div v-if="!records.length" class="none">暂无测试记录</div><article v-for="r in [...records].reverse()" :key="answerId(a,r)" class="history-card"><div class="history-card-head record-meta"><div class="result-meta"><span class="metric"><UiIcon name="calendar" />{{ time(r.time) }}</span><span class="metric mono">{{ r.model }} / {{ r.effort }}</span><span v-if="r.inspection" class="tag">自动巡检</span></div><span class="metrics"><span class="metric" title="耗时"><UiIcon name="clock" />{{ ((r.duration_ms || 0)/1000).toFixed(1) }}s</span><span class="metric">输入 {{ r.input_tokens ?? '—' }}</span><span class="metric">输出 {{ r.output_tokens ?? '—' }}</span><span class="metric">推理 {{ r.reasoning_tokens ?? '—' }}</span></span></div><div class="history-card-body"><div class="answer" :class="{expanded:answerExpanded.includes(answerId(a,r))}"><span class="verdict" :class="textVerdict(textMode, r).kind"><UiIcon :name="textVerdict(textMode, r).icon" />{{ textVerdict(textMode, r).label }}</span><button class="answer-toggle" type="button" :aria-expanded="answerExpanded.includes(answerId(a,r))" @click="answerExpanded=toggle(answerExpanded,answerId(a,r))"><UiIcon name="chevron-right" class="chev" />{{ answerExpanded.includes(answerId(a,r)) ? '收起' : '展开' }}</button><div class="answer-content" :class="r.error ? 'error' : 'markdown'"><template v-if="r.error">{{ r.error }}</template><template v-else-if="textMode==='tibo'">{{ r.answer }}</template><ZMarkdown v-else :source="r.answer || ''" /></div></div></div></article></div></section>
          </article>
        </section>
      </section>
      <section v-if="snapshot && tab==='pelican'" id="pelican-panel" role="tabpanel" aria-labelledby="tab-pelican">
        <div class="panel-intro">
          <p>{{ variant === 'winnie-the-pooh' ? '手写 HTML，10 笔内画出小熊维尼。每条连续的线算一笔，放大画面可查看并保存源码。' : '选择鹈鹕骑车或小熊维尼，对比各账号的绘图效果。' }}</p>
          <details class="problem"><summary><UiIcon name="chevron-right" class="chev" />查看题目</summary>
            <div class="problem-body"><pre class="mono"><code>{{ snapshot.pelican_variants.find(v => v.id === variant)?.prompt }}</code></pre></div>
          </details>
        </div>
        <form id="pl-toolbar" class="card toolbar" @submit.prevent="runBatch('pelican')">
          <label class="field"><span class="field-label">分组</span><span class="native-select"><select v-model="draft.group_id" aria-label="账户分组" :disabled="plBatch"><option v-for="g in groupOptions" :key="g.value" :value="g.value">{{ g.label }}</option></select></span></label>
          <ModelPicker v-model="model" label="绘图测试模型" :disabled="batch || plBatch || !key" :models="modelLists[key] || []" :loading="pending.has(key)" />
          <label class="field"><span class="field-label">推理强度</span><span class="native-select"><select v-model="effort" aria-label="推理强度" :disabled="plBatch"><option v-for="v in effortOptions" :key="v.value" :value="v.value">{{ v.label }}</option></select></span></label>
          <label class="field"><span class="field-label">题目</span><span class="native-select"><select v-model="variant" aria-label="绘图题目" :disabled="plBatch"><option v-for="v in snapshot.pelican_variants" :key="v.id" :value="v.id">{{ v.label }}</option></select></span></label>
          <button v-if="plBatch" class="btn ghost danger" type="button" @click="plStop=true"><UiIcon name="square" />停止后续测试</button>
          <button v-else class="btn" type="submit" :disabled="!key || !model.trim() || !plTargets.length || busy.length>0 || clearing"><UiIcon name="play" />{{ plSelected.length ? '测试所选' : '测试全部' }}<span v-if="plSelected.length" class="mono">{{ plSelected.length }}</span></button>
          <div class="key-context"><label class="field key-field"><span class="field-label">客户端 Key</span><span class="native-select"><select v-model="key" aria-label="客户端 Key" :disabled="plBatch || batch"><option v-if="!keyOptions.length" value="">暂无可用 Key</option><option v-for="k in keyOptions" :key="k.value" :value="k.value">{{ k.label }}</option></select></span></label><p>每个账号使用账号管理中绑定的代理，点击缩略图可放大查看作品。</p></div>
        </form>
        <section class="card" aria-label="账户绘图测试结果">
          <div class="section-head credential-head">
            <h2>账户 <span class="account-count">{{ visibleAccounts.length }}</span></h2>
            <label class="switch credential-enabled-filter"><input v-model="enabledOnly" type="checkbox" role="switch" aria-label="仅启用" /><span>仅启用</span></label>
            <span class="inspection-status"><span class="inspection-indicator" :class="{active:snapshot.settings.enabled}" />{{ snapshot.settings.enabled ? `自动巡检已开启 · ${inspectionModeLabel(snapshot.settings.inspection_mode)}` : '自动巡检已关闭' }}</span>
            <div class="credential-filters"><input v-if="!masked" v-model="search" class="account-search" type="search" autocomplete="off" placeholder="搜索账号、邮箱或编号" aria-label="搜索账号、邮箱或编号" /><span v-else-if="search" class="meta">已筛选</span></div>
            <div class="list-actions">
              <button class="btn ghost danger" type="button" :disabled="plBatch || clearing || !!busy.length || snapshot.accounts.some(a => a.pelican_running) || !snapshot.accounts.some(lastPelican)" @click="clearDialog?.showModal()"><UiIcon name="trash" />清空绘图历史</button>
              <button class="btn ghost icon-button" type="button" :aria-label="masked ? '取消脱敏' : '脱敏'" :title="masked ? '取消脱敏' : '脱敏'" :aria-pressed="masked" @click="masked=!masked"><UiIcon :name="masked ? 'eye-off' : 'eye'" /></button>
            </div>
          </div>
          <div class="list-head"><input type="checkbox" aria-label="选择全部可测试账户" :checked="plAllSelected" :indeterminate="plSomeSelected" :disabled="plBatch || !selectableAccounts.length" @change="selectAllPelican(($event.target as HTMLInputElement).checked)" /><div>账户 <small>（北京时间）</small></div><div>最近一次</div><div>画面预览</div><div>启用</div><div></div></div>
          <div v-if="!visibleAccounts.length" class="empty">没有符合条件的 OpenAI 账号</div>
          <article v-for="a in visibleAccounts" :key="a.account_id" class="row" :class="{open:plExpanded.includes(a.account_id)}">
            <div class="list-row row-main" @click="plExpanded=toggle(plExpanded,a.account_id)">
              <label class="select-cell" @click.stop><input type="checkbox" :checked="plSelected.includes(a.account_id)" :aria-label="'选择 '+a.name" :disabled="!a.enabled || plBatch" @change="plSelected=toggle(plSelected,a.account_id)" /></label>
              <div class="credential">
                <div class="account-identity">
                  <button class="toggle" type="button" :aria-expanded="plExpanded.includes(a.account_id)" :aria-controls="'pl-history-'+a.account_id" @click.stop="plExpanded=toggle(plExpanded,a.account_id)"><UiIcon name="chevron-right" class="chev" /><span class="name" :title="a.name">{{ a.name }}</span></button>
                  <span v-if="a.email" class="account-email">{{ a.email }}</span>
                  <span class="account-test-time"><UiIcon name="clock" />最近检测
                    <time v-if="lastPelican(a)?.time" :datetime="lastPelican(a)?.time">{{ time(lastPelican(a)?.time) }}</time><span v-else>尚无记录</span>
                  </span>
                  <span class="account-test-time"><UiIcon name="clock" />下次巡检
                    <span>{{ nextInspectionTime(a.next_inspection_at_ms) }}</span>
                  </span>
                </div>
                <div class="tags"><span class="tag">OpenAI</span><span v-if="a.plan_type" class="tag" :class="planClass(a.plan_type)">{{ a.plan_type }}</span><span v-if="!a.enabled" class="tag">已停用</span></div>
              </div>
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
              <div class="row-meta" :class="{untested:!lastPelican(a)}">
                <PelicanPreview v-if="lastPelican(a)?.status==='completed'" :key="lastPelican(a)!.id" :result="lastPelican(a)!" :load="() => loadPage(a,lastPelican(a)!)" @open="openPelican($event,a,lastPelican(a)!)" />
                <span v-else class="none">—</span>
                <label class="switch" title="账号启停在账号管理中调整" @click.stop><input type="checkbox" role="switch" :checked="a.enabled" :aria-label="a.name+' 账号启用状态（只读）'" disabled /></label>
              </div>
              <button class="btn" type="button" :disabled="busyAccount(a) || !a.enabled || !key || !model.trim() || plBatch || clearing" @click.stop="runSingle('pelican', a)"><UiIcon :name="busyAccount(a) ? 'loader' : 'play'" :class="{spin:busyAccount(a)}" />{{ busyAccount(a) ? '测试中' : '测试' }}</button>
            </div>
            <section v-if="plExpanded.includes(a.account_id)" :id="'pl-history-'+a.account_id" class="history-panel">
              <div class="history-title">绘图历史记录</div>
              <div class="result-history">
                <div v-if="!a.pelicans?.length" class="none">暂无测试记录</div>
                <article v-for="r in pelicanHistory(a)" :key="r.id" class="history-card">
                  <div class="history-card-head record-meta">
                    <div class="result-meta"><span class="metric"><UiIcon name="calendar" />{{ time(r.time) }}</span><span class="tag">{{ variantLabel(r.variant) }}</span><span class="metric mono">{{ r.model }} / {{ r.effort }}</span><span v-if="r.inspection" class="tag">自动巡检</span></div>
                    <span class="metrics"><span class="metric" title="耗时"><UiIcon name="clock" />{{ ((r.duration_ms || 0)/1000).toFixed(1) }}s</span><span v-if="r.input_tokens != null" class="metric">输入 {{ r.input_tokens }}</span><span v-if="r.output_tokens != null" class="metric">输出 {{ r.output_tokens }}</span><span v-if="r.reasoning_tokens != null" class="metric">推理 {{ r.reasoning_tokens }}</span></span>
                  </div>
                  <div class="history-card-body"><PelicanPreview v-if="r.status==='completed'" :result="r" :load="() => loadPage(a,r)" @open="openPelican($event,a,r)" /><span v-else class="detail-warning">{{ r.error || '未生成画面' }}</span></div>
                </article>
              </div>
            </section>
          </article>
        </section>
        <dialog ref="detail" class="result-dialog pelican-dialog" aria-labelledby="pelican-detail-title" @close="activePage=undefined" @click.self="detail?.close()">
          <div class="section-head result-dialog-head"><h2 id="pelican-detail-title">{{ activePage ? variantLabel(activePage.result.variant) : '绘图' }}</h2><button class="btn ghost icon-button" type="button" aria-label="关闭画面" @click="detail?.close()"><UiIcon name="x" /></button></div>
          <div v-if="activePage" class="result-dialog-body">
            <div class="result-dialog-meta">{{ variantLabel(activePage.result.variant) }} · {{ time(activePage.result.time) }} · {{ activePage.result.model }} / {{ activePage.result.effort }}<template v-if="activePage.result.duration_ms != null"> · {{ (activePage.result.duration_ms / 1000).toFixed(1) }}s</template></div>
            <PelicanPreview :key="activePage.account.account_id + ':' + activePage.result.id" full :result="activePage.result" :load="() => loadPage(activePage!.account,activePage!.result)" />
          </div>
        </dialog>
        <dialog ref="clearDialog" class="confirm" aria-labelledby="pelican-clear-title" @click.self="clearDialog?.close()">
          <h2 id="pelican-clear-title">清空绘图历史？</h2>
          <p>将删除所有账户、所有绘图题目的记录和已保存的 HTML 文件。</p>
          <div class="dialog-actions"><button class="btn ghost" type="button" @click="clearDialog?.close()">取消</button><button class="btn danger" type="button" @click="clearPelicans">确认清空</button></div>
        </dialog>
      </section>
      <section v-if="snapshot" v-show="tab==='audio'" id="audio-panel" role="tabpanel" aria-labelledby="tab-audio">
        <div class="panel-intro">
          <p>发送 0.5 秒 440Hz 合成 WAV 探测音频（A1 · 固定请求 <b class="mono">{{ audioModel }}</b> / <b class="mono">low</b>）。上游明确返回 <b class="mono">400 · invalid_value · input</b> 不支持音频时直接判定降智；完整完成则判定音频已接受；其余错误或不完整响应记为无法判断。</p>
        </div>
        <form id="audio-toolbar" class="card toolbar" @submit.prevent="runBatch('audio')">
          <label class="field"><span class="field-label">分组</span><span class="native-select"><select v-model="draft.group_id" aria-label="账户分组" :disabled="auBatch"><option v-for="g in groupOptions" :key="g.value" :value="g.value">{{ g.label }}</option></select></span></label>
          <label class="field"><span class="field-label">探测模型（固定）</span><input class="mono" :value="audioModel + ' / low'" readonly aria-label="探测模型" /></label>
          <label class="field"><span class="field-label">样本规格</span><input class="mono" value="audio-A1 · 0.5s WAV" readonly aria-label="样本规格" /></label>
          <button v-if="auBatch" class="btn ghost danger" type="button" @click="auStop=true"><UiIcon name="square" />停止后续快检</button>
          <button v-else class="btn" type="submit" :disabled="!key || !auTargets.length || busy.length>0"><UiIcon name="play" />{{ auSelected.length ? '快检所选' : '快检全部' }}<span v-if="auSelected.length" class="mono">{{ auSelected.length }}</span></button>
          <div class="key-context"><label class="field key-field"><span class="field-label">客户端 Key</span><span class="native-select"><select v-model="key" :disabled="batch || plBatch || auBatch" aria-label="客户端 Key"><option v-if="!keyOptions.length" value="">暂无可用 Key</option><option v-for="k in keyOptions" :key="k.value" :value="k.value">{{ k.label }}</option></select></span></label><p>每个账号仅发送 1 次独立无状态探测请求，不重试、不保存音频数据与原始错误正文。</p></div>
        </form>
        <div class="legend">
          <span><UiIcon name="check-circle" class="mark ok" />音频已接受</span>
          <span><UiIcon name="x-circle" class="mark bad" />确认降智（不支持音频）</span>
          <span><UiIcon name="alert" class="mark err" />无法判断（超时/限流/其他错误）</span>
        </div>
        <section id="audio-credentials" class="card" aria-label="账户音频快检结果">
          <div class="section-head credential-head candy-head">
            <h2>账户 <span class="account-count">{{ visibleAccounts.length }}</span></h2>
            <label class="switch credential-enabled-filter"><input v-model="enabledOnly" type="checkbox" role="switch" aria-label="仅启用" /><span>仅启用</span></label>
            <span class="inspection-status"><span class="inspection-indicator" :class="{active:snapshot.settings.enabled}" />{{ snapshot.settings.enabled ? `自动巡检已开启 · ${inspectionModeLabel(snapshot.settings.inspection_mode)}` : '自动巡检已关闭' }}</span>
            <div class="credential-filters"><input v-if="!masked" v-model="search" class="account-search" type="search" autocomplete="off" placeholder="搜索账号、邮箱或编号" aria-label="搜索账号、邮箱或编号" /><span v-else-if="search" class="meta">已筛选</span></div>
            <div class="list-actions"><button class="btn ghost icon-button" type="button" :aria-label="masked ? '取消脱敏' : '脱敏'" :title="masked ? '取消脱敏' : '脱敏'" :aria-pressed="masked" @click="masked=!masked"><UiIcon :name="masked ? 'eye-off' : 'eye'" /></button></div>
          </div>
          <div class="list-head"><input type="checkbox" aria-label="选择全部可测试账户" :checked="auAllSelected" :indeterminate="auSomeSelected" :disabled="auBatch || !selectableAccounts.length" @change="selectAllAudio(($event.target as HTMLInputElement).checked)" /><div>账户 <small>（北京时间）</small></div><div>最近一次</div><div>最近 20 次</div><div>启用</div><div>启用自动巡检</div><div></div></div>
          <div v-if="!visibleAccounts.length" class="empty">没有符合条件的 OpenAI 账号</div>
          <article v-for="a in visibleAccounts" :key="a.account_id" class="row" :class="{open:auExpanded.includes(a.account_id)}">
            <div class="list-row row-main" @click="auExpanded=toggle(auExpanded,a.account_id)">
              <label class="select-cell" @click.stop><input type="checkbox" :checked="auSelected.includes(a.account_id)" :aria-label="'选择 '+a.name" :disabled="!a.enabled || auBatch" @change="auSelected=toggle(auSelected,a.account_id)" /></label>
              <div class="credential">
                <div class="account-identity">
                  <button class="toggle" type="button" :aria-expanded="auExpanded.includes(a.account_id)" :aria-controls="'audio-history-'+a.account_id" @click.stop="auExpanded=toggle(auExpanded,a.account_id)"><UiIcon name="chevron-right" class="chev" /><span class="name" :title="a.name">{{ a.name }}</span></button>
                  <span v-if="a.email" class="account-email">{{ a.email }}</span>
                  <span class="account-test-time"><UiIcon name="clock" />最近检测
                    <time v-if="lastAudio(a)?.time" :datetime="lastAudio(a)?.time">{{ time(lastAudio(a)?.time) }}</time><span v-else>尚无记录</span>
                  </span>
                  <span class="account-test-time"><UiIcon name="clock" />下次巡检
                    <span>{{ nextInspectionTime(a.next_inspection_at_ms) }}</span>
                  </span>
                </div>
                <div class="tags"><span class="tag">OpenAI</span><span v-if="a.plan_type" class="tag" :class="planClass(a.plan_type)">{{ a.plan_type }}</span><span v-if="!a.enabled" class="tag">已停用</span><span v-if="a.state.verdict==='degraded'" class="tag warn">巡检降级</span><span v-else-if="a.state.verdict==='normal'" class="tag inspection-normal">巡检正常</span></div>
              </div>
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
              <div class="row-meta" :class="{untested:!lastAudio(a)}">
                <div class="marks" aria-label="最近 20 次音频快检">
                  <button v-for="r in a.audios" :key="audioId(a,r)" class="mark-hit" type="button" :aria-describedby="tip?.id === audioId(a,r) ? 'active-result-details' : undefined"
                    @mouseenter="showAudioTip($event,a,r)" @mouseleave="hideTip"
                    @focus="showAudioTip($event,a,r)" @blur="hideTip" :aria-label="time(r.time)+' '+r.model+' '+audioLabel(r)" @click.stop="auExpanded.includes(a.account_id) || (auExpanded=toggle(auExpanded,a.account_id))"><UiIcon :name="audioIcon(r)" class="mark" :class="audioKind(r)" /></button>
                </div>
                <label class="switch" title="账号启停在账号管理中调整" @click.stop><input type="checkbox" role="switch" :checked="a.enabled" :aria-label="a.name+' 账号启用状态（只读）'" disabled /></label>
                <div class="inspection-cell" @click.stop><label class="switch" :title="'下次巡检 '+time(a.next_inspection_at_ms)"><input type="checkbox" role="switch" :checked="a.state.inspection_enabled!==false" :disabled="busyAccount(a)" :aria-label="a.name+' 自动巡检'" @change="inspect(a)" /></label></div>
              </div>
              <button class="btn" type="button" :disabled="busyAccount(a) || !a.enabled || !key || auBatch" @click.stop="runSingle('audio', a)"><UiIcon :name="busyAccount(a) ? 'loader' : 'audio'" :class="{spin:busyAccount(a)}" />{{ busyAccount(a) ? '快检中' : '快检' }}</button>
            </div>
            <section v-if="auExpanded.includes(a.account_id)" :id="'audio-history-'+a.account_id" class="history-panel">
              <div class="history-title">音频快检历史 <span class="meta">下次巡检 {{ time(a.next_inspection_at_ms) }}</span></div>
              <div class="result-history">
                <div v-if="!audioHistory(a).length" class="none">暂无音频快检记录</div>
                <article v-for="r in audioHistory(a)" :key="audioId(a,r)" class="history-card">
                  <div class="history-card-head record-meta">
                    <div class="result-meta"><span class="metric"><UiIcon name="calendar" />{{ time(r.time) }}</span><span class="metric mono">{{ r.model }} / {{ r.sample_id || 'audio-A1' }}</span><span v-if="r.inspection" class="tag">自动巡检</span></div>
                    <span class="metrics"><span class="metric" title="耗时"><UiIcon name="clock" />{{ ((r.duration_ms || 0)/1000).toFixed(1) }}s</span><span v-if="r.input_tokens != null" class="metric">输入 {{ r.input_tokens }}</span><span v-if="r.output_tokens != null" class="metric">输出 {{ r.output_tokens }}</span><span v-if="r.reasoning_tokens != null" class="metric">推理 {{ r.reasoning_tokens }}</span></span>
                  </div>
                  <div class="history-card-body audio-card-body">
                    <span class="verdict" :class="audioKind(r)"><UiIcon :name="audioIcon(r)" />{{ audioLabel(r) }}</span>
                    <span class="audio-detail" :class="{error: r.audio_result === 'inconclusive' || r.audio_result === 'unsupported'}">{{ r.error || r.message || '—' }}</span>
                  </div>
                </article>
              </div>
            </section>
          </article>
        </section>
      </section>
      <section v-if="snapshot" v-show="tab==='settings'" id="settings-panel" role="tabpanel" aria-labelledby="tab-settings">
        <div class="panel-intro"><p>服务时段可在插件内独立保存。列表中的巡检时间按北京时间显示。</p></div>
        <RelayHours v-if="relayMounted" ref="relay" class="relay-card" @updated="refresh()" />
        <form class="settings-form" @submit.prevent="save">
          <section class="card settings-card"><div class="settings-card-header"><h2>自动巡检</h2><label class="switch"><input v-model="draft.enabled" type="checkbox" role="switch" aria-label="自动巡检" /><span>{{ draft.enabled ? '已开启' : '已关闭' }}</span></label></div><div class="settings-card-body settings-grid">
            <div class="field settings-span">
              <span>检测方式</span>
              <div class="mode-selector" role="radiogroup" aria-label="巡检检测方式">
                <button v-for="opt in inspectionModeOptions" :key="opt.value" type="button" class="mode-option" :class="{active: draft.inspection_mode === opt.value}" role="radio" :aria-checked="draft.inspection_mode === opt.value" @click="draft.inspection_mode = opt.value">{{ opt.label }}</button>
              </div>
              <p class="settings-note" aria-live="polite">
                <template v-if="draft.inspection_mode === 'candy'">使用糖果题自动巡检：首次答对（输出 21）即结束本轮并标记正常，连续达到测试次数仍答错则标记降级，请求失败不判降级。</template>
                <template v-else-if="draft.inspection_mode === 'tibo'">返回 True 即标记正常；连续返回 False 达到次数上限才标记降级。其他回答或请求失败会结束本轮，不改变原判定。</template>
                <template v-else-if="draft.inspection_mode === 'pelican'">每轮按所选题目和模型生成一幅画，保存在「绘图」历史中，供人工检查。</template>
                <template v-else>使用音频快检自动巡检：固定向 <b class="mono">{{ audioModel }}</b> 发送单次 0.5 秒 A1 WAV 音频（low 推理，不重试）。上游明确返回 400 不支持音频即标记降级，完整完成标记正常，其余异常不判降级。</template>
              </p>
            </div>
            <p class="settings-note settings-span">自动巡检遵循上方的时段设置；手动测试不受巡检时段限制。</p>
            <label class="field"><span>巡检并发数</span><input v-model.number="draft.inspection_concurrency" type="number" min="1" max="10" required aria-describedby="inspection-pace" /></label>
            <label class="field"><span>换号间隔（秒）</span><input v-model.number="draft.inspection_interval_seconds" type="number" min="0" max="3600" required aria-describedby="inspection-pace" /></label>
            <p id="inspection-pace" class="settings-note settings-span" :class="{ invalid: !pace.valid }" aria-live="polite">{{ pace.text }}</p>
            <label class="field"><span>同一账号最短复检间隔（分钟）</span><input v-model.number="draft.min_wait_minutes" type="number" min="1" max="10080" required /></label>
            <label class="field"><span>同一账号最长复检间隔（分钟）</span><input v-model.number="draft.max_wait_minutes" type="number" :min="draft.min_wait_minutes" max="10080" required /></label>
            <label v-if="draft.inspection_mode === 'candy' || draft.inspection_mode === 'tibo'" class="field"><span>每账户最多测试次数</span><input v-model.number="draft.max_tests_per_account" type="number" min="1" max="10" required aria-label="每账户最多测试次数" /></label>
            <label v-else-if="draft.inspection_mode === 'pelican'" class="field"><span>绘图题目</span><span class="native-select"><select v-model="draft.pelican_variant" aria-label="巡检绘图题目"><option v-for="v in snapshot.pelican_variants" :key="v.id" :value="v.id">{{ v.label }}</option></select></span></label>
            <label v-else class="field"><span>每账户请求次数</span><input value="固定 1 次（不重试）" readonly aria-label="音频快检次数" /></label>
            <label class="field"><span>账户分组</span><span class="native-select"><select v-model="draft.group_id" aria-label="巡检账户分组"><option v-for="g in groupOptions" :key="g.value" :value="g.value">{{ g.label }}</option></select></span></label>
          </div></section>
          <section class="card settings-card"><div class="settings-card-header"><h2>测试配置</h2></div><div class="settings-card-body settings-grid"><label class="field"><span>客户端 Key</span><span class="native-select"><select v-model="draft.client_key_id" aria-label="巡检客户端 Key"><option v-if="!keyOptions.length" value="">暂无可用 Key</option><option v-for="k in keyOptions" :key="k.value" :value="k.value">{{ k.label }}</option></select></span></label>
            <template v-if="draft.inspection_mode === 'audio'">
              <label class="field"><span>探测模型与推理强度（固定）</span><input class="mono" :value="audioModel + ' / low'" readonly aria-label="音频快检固定模型" /></label>
              <p class="settings-note settings-span">音频快检固定使用 <b class="mono">{{ audioModel }}</b>（A1 · 0.5 秒合成 WAV · low 推理），不受自定义巡检模型影响。每个账号使用账号管理中绑定的代理。</p>
            </template>
            <template v-else>
              <label class="field"><span>推理强度</span><span class="native-select"><select v-model="draft.effort" aria-label="巡检推理强度"><option v-for="v in effortOptions" :key="v.value" :value="v.value">{{ v.label }}</option></select></span></label>
              <ModelPicker v-model="draft.model" class="settings-span" label="巡检模型" :models="modelLists[draft.client_key_id] || []" :loading="pending.has(draft.client_key_id)" :disabled="!draft.client_key_id || saving" />
              <p class="settings-note settings-span">每个账号使用账号管理中绑定的代理。停用账号不参与测试，账号启停在账号管理中调整。</p>
            </template>
          </div></section>
          <div class="settings-save"><span role="status" class="meta">{{ saving ? '正在保存…' : '' }}</span><button class="btn" type="submit" :disabled="saving || !pace.valid || !draft.client_key_id || (draft.inspection_mode !== 'audio' && !draft.model.trim())"><UiIcon :name="saving ? 'loader' : 'save'" :class="{spin:saving}" />保存巡检设置</button></div>
        </form>
      </section>
      <ZPopover :model-value="!!tip" :reference-element="tip?.anchor" role="tooltip" placement="top"
        class="result-popover-host" transition="instant" @update:model-value="open => { if (!open) tip = null }">
        <template #reference></template>
        <div v-if="tip" id="active-result-details" class="result-preview">
          <div class="result-preview-head">
            <span class="verdict" :class="tip.kind"><UiIcon :name="tip.icon" />{{ tip.label }}</span>
            <time :datetime="tip.time">{{ time(tip.time) }} 北京时间</time>
          </div>
          <div class="result-preview-meta"><strong>{{ tip.meta }}</strong><span>耗时 {{ ((tip.duration_ms || 0)/1000).toFixed(1) }} 秒</span></div>
          <p v-if="tip.text" class="result-preview-text">{{ tip.text }}</p>
        </div>
      </ZPopover>
      <footer class="page-footer"><span>Codex 降智测试 · Codex Candy Eval UI</span></footer>
    </main>
  </ZConfigProvider>
</template>
