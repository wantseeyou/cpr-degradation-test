<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { ZButton } from '@codex-proxy/ui'
import { historySize, readHistoryPage, type Account, type InspectionMode } from './api'
import { historyEntries, historyKey } from './runFeedback'
import UiIcon from './UiIcon.vue'

const props = defineProps<{ account: Account; modeLabel: string; mode: InspectionMode; selected?: string }>()
defineEmits<{ close: [] }>()

const dialog = ref<HTMLDialogElement>()
const list = ref<HTMLElement>()
let observer: IntersectionObserver
// 打开时固定倒序索引，按标记直接跳转目标页，无需逐页下载或遍历正文。
const entries = historyEntries(props.account, props.mode)
const count = entries.length
const pages = Math.ceil(count / historySize)
const selectedIndex = Math.max(0, entries.findIndex(r => r.key === props.selected))
const page = ref(1 + Math.floor(selectedIndex / historySize))
const rows = shallowRef<typeof entries>([])
const loading = ref(false)
const error = ref('')
const retry = ref(0)

// 只定位首次打开或主动翻页的新内容；弹窗被宿主重新定位时保留阅读位置。
function scrollToRecord() {
  const selected = list.value?.querySelector<HTMLElement>('[aria-current="true"]')
  if (list.value) list.value.scrollTop = selected?.offsetTop ?? 0
}

watch([page, retry], async ([current], _, onCleanup) => {
  if (!count) return
  const keys = entries.slice((current - 1) * historySize, current * historySize).map(item => item.key)
  let expired = false
  onCleanup(() => { expired = true })
  // 慢请求期间保留列表高度，避免分页按钮随着加载提示上下跳动。
  if (list.value) list.value.style.height = list.value.offsetHeight + 'px'
  loading.value = true
  error.value = ''
  rows.value = []
  try {
    const records = await readHistoryPage(props.account.account_id, props.mode, keys)
    if (expired) return
    if (records.some((r, i) => historyKey(r) !== keys[i])) throw new Error('历史已更新，请重新打开。')
    rows.value = records.map(record => ({ key: historyKey(record), record }))
  } catch (e) {
    if (!expired) error.value = (e as Error).message
  } finally {
    if (!expired) {
      loading.value = false
      if (list.value) list.value.style.height = ''
      await nextTick()
      scrollToRecord()
    }
  }
}, { immediate: true })

// CPR 让外层页面滚动，iframe 可能高达数万像素；按实际可见区域居中，避免弹窗落在屏幕外。
function measureViewport() {
  observer.disconnect()
  observer.observe(document.documentElement)
}

// 只在首次打开时定位点选的记录，后续重排和后台刷新不打断阅读。
function positionDialog([entry]: IntersectionObserverEntry[]) {
  const panel = dialog.value
  if (!panel) return
  if (entry.target === panel) {
    if (panel.open && entry.intersectionRatio < 0.95) measureViewport()
    return
  }
  const { top, height } = entry.intersectionRect
  if (!height) return
  panel.style.setProperty('--history-center', (top + height / 2) + 'px')
  panel.style.setProperty('--history-height', height + 'px')
  if (!panel.open) {
    panel.showModal()
    scrollToRecord()
  }
  // 外层滚动条也能移动整个 iframe；弹窗被裁切时再重新获取可见范围。
  observer.disconnect()
  observer.observe(panel)
}

onMounted(() => {
  observer = new IntersectionObserver(positionDialog, { threshold: 0.95 })
  measureViewport()
  window.addEventListener('resize', measureViewport)
})
onBeforeUnmount(() => {
  observer.disconnect()
  window.removeEventListener('resize', measureViewport)
  dialog.value?.close()
})
</script>

<template>
  <dialog ref="dialog" class="history-dialog" aria-labelledby="history-title" aria-describedby="history-account"
    @close="$emit('close')" @click.self="dialog?.close()" @wheel.self.prevent @touchmove.self.prevent>
    <header class="history-header">
      <div class="history-identity">
        <h2 id="history-title">{{ modeLabel }} · 历史记录 <span class="account-count">{{ count }} 条</span></h2>
        <div id="history-account">
          <span class="name" :title="account.name">{{ account.name }}</span>
          <span v-if="!account.enabled" class="tag">已停用</span>
          <span class="zone">北京时间</span>
        </div>
        <slot name="summary" />
      </div>
      <ZButton class="icon-button" variant="text" aria-label="关闭历史记录" @click="dialog?.close()"><UiIcon name="x" /></ZButton>
    </header>
    <div ref="list" class="result-history" tabindex="0" role="region" aria-label="逐次检测记录" :aria-busy="loading">
      <div v-if="loading" class="empty" role="status">正在读取记录…</div>
      <div v-else-if="error" class="empty error" role="alert">{{ error }} <button type="button" @click="retry++">重试</button></div>
      <slot v-else-if="count" :rows="rows" />
      <div v-else class="empty">该账号暂无检测记录</div>
    </div>
    <nav v-if="pages > 1" class="history-pages page-switch" aria-label="历史记录翻页">
      <span class="mono" aria-live="polite">第 {{ (page - 1) * historySize + 1 }}–{{ Math.min(page * historySize, count) }} 条</span>
      <button type="button" aria-label="上一页记录" :disabled="page === 1" @click="page--"><UiIcon name="chevron-right" /></button>
      <button v-for="n in pages" :key="n" type="button" :aria-current="n === page ? 'page' : undefined"
        :aria-label="'第 ' + n + ' 页记录'" @click="page = n">{{ n }}</button>
      <button type="button" aria-label="下一页记录" :disabled="page === pages" @click="page++"><UiIcon name="chevron-right" /></button>
    </nav>
  </dialog>
</template>

<style scoped>
.history-dialog {
  position: fixed; inset: var(--history-center) auto auto 50%; transform: translate(-50%, -50%);
  margin: 0; padding: 0; width: min(900px, calc(100vw - 32px)); max-width: none;
  max-height: min(760px, calc(var(--history-height) * .86)); overflow: hidden;
  background: var(--surface); color: var(--ink);
}
.history-dialog[open] { display: flex; flex-direction: column; }
.history-header { display: flex; gap: 12px; align-items: center; justify-content: space-between; padding: var(--space); border-bottom: 1px solid var(--line); }
.history-identity { min-width: 0; flex: 1; display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; }
.history-identity :slotted(.history-score) { grid-column: 2; grid-row: 1 / 3; margin-left: 12px; color: var(--muted); font-size: var(--z-font-size); }
h2, #history-account { grid-column: 1; display: flex; gap: 9px; align-items: center; }
#history-account { color: var(--muted); font-size: var(--z-font-size); margin-top: 4px; }
.tag, .zone { flex: none; }
.zone { padding-left: 9px; border-left: 1px solid var(--line); color: var(--soft); }
.result-history { position: relative; overflow: auto; overscroll-behavior: contain; }
.history-pages { padding: 12px var(--space); border-top: 1px solid var(--line); flex: none; }
.history-pages span { margin-right: auto; }
.result-history:focus-visible { outline: 2px solid var(--z-color-primary); outline-offset: -2px; }
@media (max-width: 640px) {
  .history-identity :slotted(.history-score) { grid-column: 1; grid-row: auto; margin: 4px 0 0; }
}
@media (max-width: 500px) {
  .history-dialog { width: calc(100vw - 20px); max-height: calc(var(--history-height) * .92); }
}
</style>
