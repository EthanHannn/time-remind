import type { Ref } from 'vue'
import { computed, shallowRef, watch } from 'vue'

function validTime(value: string) {
  return /^(?:[01]\d|2[0-3]):[0-5]\d$/.test(value)
}

export function useDndSettings(ready: Ref<boolean>, enqueue: (values: Record<string, string>) => void) {
  const dndEnabled = shallowRef(false)
  const dndStart = shallowRef('22:00')
  const dndEnd = shallowRef('08:00')
  const invalidStart = computed(() => !validTime(dndStart.value))
  const invalidEnd = computed(() => !validTime(dndEnd.value))
  let lastValid = { enabled: false, start: dndStart.value, end: dndEnd.value }

  function loadDnd(settings: Record<string, string>) {
    dndEnabled.value = settings.dnd_enabled === 'true'
    dndStart.value = validTime(settings.dnd_start) ? settings.dnd_start : '22:00'
    dndEnd.value = validTime(settings.dnd_end) ? settings.dnd_end : '08:00'
    lastValid = { enabled: dndEnabled.value, start: dndStart.value, end: dndEnd.value }
  }

  function discardInvalidTime() {
    if (invalidStart.value)
      dndStart.value = lastValid.start
    if (invalidEnd.value)
      dndEnd.value = lastValid.end
  }

  watch([dndEnabled, dndStart, dndEnd], () => {
    if (!ready.value)
      return
    // 输入未完成时保留草稿，避免空时间阻塞其他设置的批量保存。
    if (!dndEnabled.value)
      discardInvalidTime()
    if (invalidStart.value || invalidEnd.value)
      return
    const enabled = dndEnabled.value
    const start = dndStart.value
    const end = dndEnd.value
    if (enabled === lastValid.enabled && start === lastValid.start && end === lastValid.end)
      return
    lastValid = { enabled, start, end }
    enqueue({ dnd_enabled: String(enabled), dnd_start: start, dnd_end: end })
  })
  return { dndEnabled, dndStart, dndEnd, invalidStart, invalidEnd, loadDnd, discardInvalidTime }
}
