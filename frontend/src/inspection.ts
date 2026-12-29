import type { Settings } from './api'

// 在保存前解释并发和换号节奏；宿主转发的表单提交不一定触发浏览器原生校验。
export function inspectionPace(settings: Pick<Settings, 'inspection_concurrency' | 'inspection_interval_seconds'>) {
  const { inspection_concurrency: count, inspection_interval_seconds: seconds } = settings
  if (!Number.isInteger(count) || count < 1 || count > 10) {
    return { valid: false, text: '巡检并发数请输入 1–10 的整数。' }
  }
  if (!Number.isInteger(seconds) || seconds < 0 || seconds > 3600) {
    return { valid: false, text: '换号间隔请输入 0–3600 的整数。' }
  }
  const wait = seconds === 0 ? '立即' : `等待 ${seconds} 秒再`
  return { valid: true, text: `最多同时检测 ${count} 个账号。每测完一个，${wait}检测下一个到期账号。` }
}
