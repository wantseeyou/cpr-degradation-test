<script setup lang="ts">
import { ZButton } from '@codex-proxy/ui'
import type { AccountStatus } from './accountIdentity'
import type { AccountRef } from './api'
import UiIcon from './UiIcon.vue'

defineProps<{ accounts: AccountRef[]; size: number }>()
const page = defineModel<number>('page', { required: true })
const status = defineModel<AccountStatus>('status', { required: true })
const search = defineModel<string>('search', { required: true })
const masked = defineModel<boolean>('masked', { required: true })
const filters = [
  { value: 'enabled', label: '仅启用' },
  { value: 'disabled', label: '仅停用' },
  { value: 'all', label: '全部' },
] as const
</script>

<template>
  <div class="section-head credential-head">
    <h2>OpenAI 账号 <span class="account-count">{{ accounts.length }}</span></h2>
    <nav v-if="accounts.length > size" class="page-switch" aria-label="账号翻页">
      <button type="button" aria-label="上一页账号" :disabled="page <= 1" @click="page--"><UiIcon name="chevron-right" /></button>
      <span class="mono" aria-live="polite">{{ page }} / {{ Math.ceil(accounts.length / size) }}</span>
      <button type="button" aria-label="下一页账号" :disabled="page * size >= accounts.length" @click="page++"><UiIcon name="chevron-right" /></button>
    </nav>
    <div class="mode-selector account-status" role="group" aria-label="账号状态">
      <button v-for="filter in filters" :key="filter.value" type="button" class="mode-option"
        :aria-pressed="status === filter.value" @click="status = filter.value">{{ filter.label }}</button>
    </div>
    <div class="credential-filters">
      <input v-if="!masked" v-model="search" class="account-search" type="search" autocomplete="off"
        placeholder="搜索账号、邮箱或编号" aria-label="搜索账号、邮箱或编号" />
      <span v-else-if="search" class="meta">已筛选</span>
    </div>
    <div class="list-actions">
      <slot />
      <ZButton class="icon-button" variant="plain" :aria-label="masked ? '取消脱敏' : '脱敏'"
        :title="masked ? '取消脱敏' : '脱敏'" :aria-pressed="masked" @click="masked=!masked">
        <UiIcon :name="masked ? 'eye-off' : 'eye'" />
      </ZButton>
    </div>
    <p v-if="accounts.some(a => !a.enabled)" class="account-note">
      停用账号可查看历史，不参加巡检。如需测试，请先在 CPR「账号管理」中启用。
    </p>
  </div>
</template>
