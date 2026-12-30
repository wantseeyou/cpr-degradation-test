<script setup lang="ts">
import { ZButton } from '@codex-proxy/ui'
import { maxBatchConcurrency } from './batch'
import UiIcon from './UiIcon.vue'

defineProps<{
  concurrency: number
  saving: boolean
  active?: { stopping: boolean }
  count: number
  selected: boolean
  disabled: boolean
  audio?: boolean
}>()
defineEmits<{ change: [value: number]; stop: [] }>()
</script>

<template>
  <label class="field">
    <span class="field-label">{{ saving ? '正在同步…' : '批量并发数' }}</span>
    <span class="native-select">
      <select aria-label="批量并发数" :value="concurrency" :disabled="saving || !!active"
        @change="$emit('change', Number(($event.target as HTMLSelectElement).value))">
        <option v-for="n in maxBatchConcurrency" :key="n" :value="n">{{ n }} 个账号</option>
      </select>
    </span>
  </label>
  <ZButton v-if="active" type="danger" variant="plain" native-type="button" :disabled="active.stopping" @click="$emit('stop')">
    <UiIcon name="square" />{{ active.stopping ? '正在停止…' : '停止后续测试' }}
  </ZButton>
  <ZButton v-else type="primary" native-type="submit" :disabled="disabled || saving || !count">
    <template v-if="!count">{{ selected ? '无可用所选账号' : '无可测账号' }}</template>
    <template v-else><UiIcon name="play" />{{ audio ? '快检' : '测试' }}{{ selected ? '所选' : '全部' }}<span class="mono">{{ count }}</span></template>
  </ZButton>
</template>
