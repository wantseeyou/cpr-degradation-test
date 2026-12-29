<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { ZButton } from '@codex-proxy/ui'
import type { Account } from './api'
import UiIcon from './UiIcon.vue'

defineProps<{ account: Account; modeLabel: string; count: number }>()
defineEmits<{ close: [] }>()

const dialog = ref<HTMLDialogElement>()
const list = ref<HTMLElement>()
let observer: IntersectionObserver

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
    const selected = list.value?.querySelector<HTMLElement>('[aria-current="true"]')
    if (selected && list.value) list.value.scrollTop = selected.offsetTop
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
    <div ref="list" class="result-history" tabindex="0" role="region" aria-label="逐次检测记录">
      <slot v-if="count" />
      <div v-else class="empty">该账号暂无检测记录</div>
    </div>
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
.result-history:focus-visible { outline: 2px solid var(--z-color-primary); outline-offset: -2px; }
@media (max-width: 640px) {
  .history-identity :slotted(.history-score) { grid-column: 1; grid-row: auto; margin: 4px 0 0; }
}
@media (max-width: 500px) {
  .history-dialog { width: calc(100vw - 20px); max-height: calc(var(--history-height) * .92); }
}
</style>
