import type { Reminder, RuntimeSnapshot } from '../types/reminder'
import { onUnmounted, shallowRef } from 'vue'
import { getReminderOverview } from '../api/reminder'
import { useI18n } from '../i18n'
import { withTimeout } from '../utils/withTimeout'

export function useReminderOverview(applyRuntime: (snapshot: RuntimeSnapshot) => void) {
  const { t, formatError } = useI18n()
  const reminders = shallowRef<Reminder[]>([])
  const loaded = shallowRef(false)
  const loadError = shallowRef('')
  let current: AbortController | undefined
  let queueRevision = -1
  let queued = false
  let disposed = false

  function cancelOverview() {
    current?.abort()
    current = undefined
    queued = false
  }

  async function loadReminders() {
    if (disposed)
      return
    // 明确的配置变更可抢占旧请求，队列刷新只能排到当前请求之后。
    cancelOverview()
    const request = new AbortController()
    current = request
    try {
      const overview = await withTimeout(getReminderOverview(), t('feedback.loadTimeout'), request.signal)
      if (current !== request)
        return
      reminders.value = overview.reminders
      applyRuntime(overview)
      loadError.value = ''
      loaded.value = true
    }
    catch (error) {
      if (current === request)
        loadError.value = t('feedback.failed', { error: formatError(error) })
    }
    finally {
      if (current === request) {
        current = undefined
        if (queued && !loadError.value)
          void loadReminders()
      }
    }
  }

  function onQueueUpdate(revision: number) {
    if (revision <= queueRevision)
      return
    queueRevision = revision
    if (current)
      queued = true
    else if (!loadError.value)
      void loadReminders()
  }

  onUnmounted(() => {
    disposed = true
    cancelOverview()
  })
  return { reminders, loaded, loadError, loadReminders, onQueueUpdate, cancelOverview }
}
