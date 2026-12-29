<script setup lang="ts">
import type { Account } from './api'
import UiIcon from './UiIcon.vue'

defineProps<{
  account: Account
  last: string
  next: string
}>()
defineEmits<{ history: [] }>()
</script>

<template>
  <div class="credential">
    <button class="history-trigger" type="button" aria-haspopup="dialog" :aria-label="'查看 ' + account.name + ' 的历史记录'" @click.stop="$emit('history')">
      <UiIcon name="history" />
      <span class="name" :title="account.name">{{ account.name }}</span>
    </button>
    <span v-if="account.email" class="account-email" :title="account.email">{{ account.email }}</span>
    <div class="tags">
      <span v-if="account.plan_type" class="tag">{{ account.plan_type }}</span>
      <span title="账号启停在账号管理中调整">{{ account.enabled ? '已启用' : '已停用' }}</span>
      <span v-if="account.state.verdict === 'degraded'" class="bad">巡检降级</span>
      <span v-else-if="account.state.verdict === 'normal'" class="ok">巡检正常</span>
    </div>
  </div>
  <div class="account-times" aria-label="北京时间">
    <span>最近检测</span><span>{{ last }}</span>
    <span>下次巡检</span><span>{{ next }}</span>
  </div>
</template>
