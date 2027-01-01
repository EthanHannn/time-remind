<script setup lang="ts">
import type { NotificationPreviewRequest } from './types/notificationPreview'
import type { ActionProgress, Reminder } from './types/reminder'
import type { MascotStyle } from './utils/mascotStyles'
import type { NotificationAppearance } from './utils/notificationAppearance'
import type { NotificationPaletteSetting } from './utils/notificationPalette'
import type { NotificationSoundPreset } from './utils/notificationSound'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { respondReminder } from './api/reminder'
import NotificationCard from './components/NotificationCard.vue'
import { useAppEvents } from './composables/useAppEvents'
import { useTheme } from './composables/useTheme'
import { loadLanguage, useI18n } from './i18n'
import { normalizeMascotStyle } from './utils/mascotStyles'
import { normalizeNotificationAppearance } from './utils/notificationAppearance'
import { normalizeNotificationPalette, resolveNotificationPalette } from './utils/notificationPalette'
import { playNotificationSound } from './utils/notificationSound'
import { getLocalizedReminderVisual } from './utils/reminderVisuals'
import { withTimeout } from './utils/withTimeout'

const props = defineProps<{
  preview?: boolean
  previewRequest?: NotificationPreviewRequest
}>()

const emit = defineEmits<{ closed: [] }>()

const { applyTheme } = useTheme()

const mascotStyle = shallowRef<MascotStyle>('classic')
const notificationAppearance = shallowRef<NotificationAppearance>('soft')
const notificationPalette = shallowRef<NotificationPaletteSetting>('auto')
const resolvedPalette = computed(() => resolveNotificationPalette(notificationPalette.value, mascotStyle.value))
const name = ref('')
const message = ref('')
const reminderId = ref('')
const notificationId = ref('')
const reminderType = ref('custom')
const reminderIcon = ref('custom_star')
const actionEnabled = ref(false)
const actionTitle = ref('')
const actionTitleIsDefault = shallowRef(false)
const actionMessage = ref('')
const actionDurationSeconds = ref(0)
const visible = ref(false)
const notificationDuration = ref(30000)
const soundEnabled = ref(true)
const soundPreset = ref<NotificationSoundPreset>('soft')
const soundVolume = ref(60)
const breakMode = ref(false)
const completed = shallowRef(false)
const suppressed = shallowRef(false)
const collapsed = shallowRef(false)
const interacting = shallowRef(false)
const breakRemainingSeconds = ref(0)
const breakCountdownRunning = shallowRef(false)
const pendingCount = ref(0)
const { locale, t, formatError, unit, clock } = useI18n()

interface SettingsPayload {
  theme?: string
  mascotStyle?: MascotStyle
  notificationAppearance?: NotificationAppearance
  notificationPalette?: NotificationPaletteSetting
  notificationDuration?: number
  postponeOptions?: number[]
  soundEnabled?: boolean
  soundPreset?: NotificationSoundPreset
  soundVolume?: number
}

interface NotificationOption {
  label: string
  minutes: number
}

interface NotificationPayload {
  queue_revision: number
  notification_id?: string
  reminder_id?: string
  name?: string
  message?: string
  reminder_type?: string
  icon?: string
  break_duration_minutes?: number
  break_notification_enabled?: boolean
  action_enabled?: boolean
  action_title?: string
  action_title_is_default?: boolean
  action_message?: string
  action_duration_seconds?: number
  action_completion_mode?: 'auto' | 'manual'
  action_remaining_seconds?: number | null
  visible?: boolean
  system_paused?: boolean
  pending_count?: number
}

interface NotificationQueuePayload {
  queue_revision: number
  current_notification_id?: string | null
  current_reminder_id?: string | null
  pending_count?: number
}

interface NotificationPresentationPayload {
  notification_id: string
  reminder_id: string
  visible: boolean
}

interface ResumePayload {
  reason?: string
  paused_seconds?: number | null
}

const visual = computed(() => getLocalizedReminderVisual(reminderType.value, locale.value, reminderIcon.value, mascotStyle.value))

const breakCountdownLabel = computed(() => clock(breakRemainingSeconds.value, true))
const displayActionTitle = computed(() => {
  if (completed.value) {
    return t(
      reminderType.value === 'rest'
        ? 'notificationStatus.breakCompleted'
        : reminderType.value === 'stand'
          ? 'presets.standCompleted'
          : 'notificationStatus.actionCompleted',
    )
  }
  if (breakMode.value && reminderType.value === 'rest' && actionTitleIsDefault.value)
    return t('notificationStatus.breakInProgress')
  if (breakMode.value && reminderType.value === 'stand' && actionTitleIsDefault.value)
    return t('presets.standInProgress')
  return actionTitle.value || t(
    reminderType.value === 'eye_care'
      ? 'notification.startEyeCare'
      : reminderType.value === 'rest'
        ? 'notification.startBreak'
        : reminderType.value === 'stand'
          ? 'presets.standActionTitle'
          : 'ui.startAction',
  )
})

const pendingLabel = computed(() => {
  const count = Math.max(0, pendingCount.value)
  return count > 0 ? t('notification.pendingCount', { count }) : ''
})

function buildPostponeOptions(values?: number[]): NotificationOption[] {
  const source = values && values.length > 0 ? values : [5, 10, 15]
  return source.map(minutes => ({
    label: unit(minutes, 'minute'),
    minutes,
  }))
}

const postponeOptions = ref<NotificationOption[]>(buildPostponeOptions())

function normalizeSoundPreset(value?: string): NotificationSoundPreset {
  return value === 'bright' || value === 'calm' || value === 'anime' || value === 'arcade' ? value : 'soft'
}

function normalizeSoundVolume(value?: number): number {
  const safe = Number.isFinite(value) ? Number(value) : 60
  return Math.min(Math.max(Math.round(safe), 0), 100)
}

function getLegacySettings(): SettingsPayload | null {
  const saved = localStorage.getItem('app-settings')
  if (!saved)
    return null

  try {
    return JSON.parse(saved) as SettingsPayload
  }
  catch {
    return null
  }
}

let disposed = false
let displaySettingsRevision = 0
async function loadDisplaySettings() {
  const revision = ++displaySettingsRevision
  try {
    const settings = await invoke<Record<string, string>>('get_all_settings')
    if (disposed || revision !== displaySettingsRevision)
      return
    mascotStyle.value = normalizeMascotStyle(settings.mascot_style)
    notificationAppearance.value = normalizeNotificationAppearance(settings.notification_appearance)
    notificationPalette.value = normalizeNotificationPalette(settings.notification_palette)
    notificationDuration.value = Math.min(Math.max(Number(settings.notification_duration || 30), 5), 120) * 1000
    soundEnabled.value = settings.sound_enabled !== 'false'
    soundPreset.value = normalizeSoundPreset(settings.sound_preset)
    soundVolume.value = normalizeSoundVolume(Number(settings.sound_volume || 60))
    await loadLanguage(settings)
    if (disposed || revision !== displaySettingsRevision)
      return
    postponeOptions.value = buildPostponeOptions(settings.postpone_options ? JSON.parse(settings.postpone_options) as number[] : undefined)
    applyTheme(settings.theme || 'system')
  }
  catch {
    if (disposed || revision !== displaySettingsRevision)
      return
    await loadLanguage({})
    if (disposed || revision !== displaySettingsRevision)
      return
    const legacy = getLegacySettings()
    mascotStyle.value = normalizeMascotStyle(legacy?.mascotStyle)
    notificationAppearance.value = normalizeNotificationAppearance(legacy?.notificationAppearance)
    notificationPalette.value = normalizeNotificationPalette(legacy?.notificationPalette)
    notificationDuration.value = Math.min(Math.max(legacy?.notificationDuration || 30, 5), 120) * 1000
    soundEnabled.value = legacy?.soundEnabled ?? true
    soundPreset.value = normalizeSoundPreset(legacy?.soundPreset)
    soundVolume.value = normalizeSoundVolume(legacy?.soundVolume)
    postponeOptions.value = buildPostponeOptions(legacy?.postponeOptions)
    applyTheme(legacy?.theme || 'system')
  }
}

let autoDismissTimer: ReturnType<typeof setTimeout> | null = null
let autoDismissDeadline: number | null = null
let autoDismissWindowMs = 0
let autoDismissRemainingMs: number | null = null
let breakTimer: ReturnType<typeof setInterval> | null = null
let completionTimer: ReturnType<typeof setTimeout> | null = null
let unlistenPreview: (() => void) | null = null
const notificationEvents = useAppEvents(() => t('feedback.loadTimeout'), (name, handler) => getCurrentWebviewWindow().listen(name, handler))
let snapshotRequest: AbortController | undefined
let snapshotRetry: ReturnType<typeof setTimeout> | undefined
let reconnectTimer: ReturnType<typeof setTimeout> | undefined
let syncRequest: AbortController | undefined
let syncRetry: ReturnType<typeof setTimeout> | undefined
let systemTimersPaused = false
let latestQueueRevision = -1
let notificationRevision = 0
const actionPending = ref(false)
const actionError = ref('')
const baseHeight = computed(() => notificationAppearance.value === 'illustrated' ? 256 : notificationAppearance.value === 'minimal' ? 212 : 232)
const compact = computed(() => collapsed.value && breakMode.value)
const actionAvailable = computed(() => actionEnabled.value && actionDurationSeconds.value > 0)
// Keep the visible card height identical between reminder and active countdown states
// so starting rest/eye-care never jumps vertically or triggers a native window resize.
const contentHeight = computed(() => (compact.value ? 84 : baseHeight.value) + (actionError.value ? 44 : 0))
const windowSize = computed(() => ({
  width: compact.value ? 320 : 400,
  height: contentHeight.value,
}))
let resizeQueue = Promise.resolve()
watch([visible, () => windowSize.value.width, () => windowSize.value.height], () => {
  if (!visible.value || props.previewRequest)
    return
  resizeQueue = resizeQueue.then(async () => {
    if (!disposed && visible.value)
      await invoke('resize_notification_window', windowSize.value)
  }).catch(error => console.error('Failed to resize notification:', error))
})
function setInteracting(active: boolean) {
  interacting.value = active
  if (active)
    pauseAutoDismiss()
  else if (!systemTimersPaused)
    resumeAutoDismiss()
}
let breakDeadline = 0

async function showPreview(request: NotificationPreviewRequest) {
  const revision = ++notificationRevision
  clearAutoDismiss()
  stopBreakCountdown()
  clearCompletion()
  visible.value = false
  await loadLanguage({ language: request.settings.language || locale.value })
  if (disposed || revision !== notificationRevision)
    return

  mascotStyle.value = normalizeMascotStyle(request.mascotStyle)
  notificationAppearance.value = normalizeNotificationAppearance(request.settings.notificationAppearance)
  notificationPalette.value = normalizeNotificationPalette(request.settings.notificationPalette)
  reminderType.value = request.reminderType
  reminderIcon.value = request.icon || request.reminderType
  applyTheme(request.settings.theme)
  notificationDuration.value = Math.min(Math.max(request.settings.notificationDuration || 30, 5), 120) * 1000
  postponeOptions.value = buildPostponeOptions(request.settings.postponeOptions)
  name.value = visual.value.defaultName
  message.value = visual.value.shortMessage
  actionEnabled.value = request.reminderType === 'rest' || request.reminderType === 'eye_care' || request.reminderType === 'stand'
  actionDurationSeconds.value = visual.value.defaultActionDurationSeconds || 0
  actionTitle.value = ''
  actionTitleIsDefault.value = true
  actionMessage.value = ''
  actionPending.value = false
  breakMode.value = false
  collapsed.value = false
  pendingCount.value = 0
  visible.value = true
  if (request.settings.soundEnabled !== false) {
    playNotificationSound({
      preset: normalizeSoundPreset(request.settings.soundPreset),
      volume: normalizeSoundVolume(request.settings.soundVolume),
    })
  }
  startAutoDismiss()
}

watch(() => props.previewRequest, (request) => {
  if (props.preview && request)
    void showPreview(request)
}, { immediate: true })

function handlePreviewKeydown(event: KeyboardEvent) {
  if (props.preview && event.key === 'Escape')
    closeNotificationWindow()
}

// 预览事件不传设置，连续点击时只展示最后一次成功回读的内容。
async function syncPreview() {
  snapshotRequest?.abort()
  const request = new AbortController()
  snapshotRequest = request
  const revision = ++notificationRevision
  try {
    const preview = await withTimeout(invoke<NotificationPreviewRequest | null>('get_notification_preview'), t('feedback.loadTimeout'), request.signal)
    if (preview && !disposed && revision === notificationRevision)
      await showPreview(preview)
  }
  catch {
    if (!disposed && revision === notificationRevision)
      closeNotificationWindow()
  }
}

async function refreshReminderCopy() {
  const id = reminderId.value
  const revision = notificationRevision
  if (!visible.value || !id)
    return
  try {
    const reminders = await invoke<Reminder[]>('get_reminders')
    if (disposed || revision !== notificationRevision || id !== reminderId.value)
      return
    const reminder = reminders.find(item => item.id === id)
    if (reminder) {
      name.value = reminder.name
      message.value = reminder.message
      actionTitle.value = reminder.action_title
      actionTitleIsDefault.value = !reminder.action_title || Boolean(reminder.template_fields?.includes('action_title'))
      actionMessage.value = reminder.action_message
    }
  }
  catch (error) {
    console.error('Failed to refresh reminder translations:', error)
  }
}

onMounted(async () => {
  if (props.preview) {
    window.addEventListener('keydown', handlePreviewKeydown)
    if (props.previewRequest)
      return

    const appWindow = getCurrentWebviewWindow()
    const stop = await appWindow.listen('notification:preview', () => {
      void syncPreview()
    })
    if (disposed) {
      stop()
      return
    }
    unlistenPreview = stop
    await syncPreview()
    return
  }
  await connectNotifications()
})

function presentNotification(data: NotificationPayload) {
  if (disposed || !data?.notification_id || !data.reminder_id || !data.name || data.queue_revision < latestQueueRevision)
    return
  latestQueueRevision = data.queue_revision
  pendingCount.value = Math.max(0, Number(data.pending_count || 0))
  // 启动回读与队列更新可能重叠，同一实例不重放提示音或重置计时。
  if (visible.value && notificationId.value === data.notification_id)
    return

  const revision = ++notificationRevision
  actionPending.value = false
  actionError.value = ''
  clearAutoDismiss()
  stopBreakCountdown()
  clearCompletion()
  suppressed.value = data.visible === false
  systemTimersPaused = data.system_paused ?? systemTimersPaused
  breakMode.value = false
  collapsed.value = false
  name.value = data.name
  message.value = data.message || ''
  reminderId.value = data.reminder_id
  notificationId.value = data.notification_id
  reminderType.value = data.reminder_type || 'custom'
  reminderIcon.value = data.icon || data.reminder_type || 'custom_star'
  actionEnabled.value = Boolean(data.action_enabled)
  actionTitle.value = data.action_title || ''
  actionTitleIsDefault.value = !data.action_title || Boolean(data.action_title_is_default)
  actionMessage.value = data.action_message || ''
  actionDurationSeconds.value = data.action_duration_seconds || 0
  visible.value = true
  if (data.action_remaining_seconds != null)
    startBreakCountdown(data.action_remaining_seconds)

  void loadDisplaySettings().then(() => {
    if (disposed || !visible.value || breakMode.value || completed.value || actionPending.value || revision !== notificationRevision)
      return

    if (soundEnabled.value && !suppressed.value && !systemTimersPaused) {
      playNotificationSound({
        preset: soundPreset.value,
        volume: soundVolume.value,
      })
    }
    startAutoDismiss()
  })
}

function updateQueue(data: NotificationQueuePayload) {
  if (!data || data.queue_revision < latestQueueRevision)
    return
  latestQueueRevision = data.queue_revision
  if (!data.current_reminder_id) {
    closeNotificationWindow()
    return
  }
  if (data.current_notification_id && data.current_notification_id !== notificationId.value) {
    // 只有通知窗口可以读取当前提醒正文，后到的旧快照按队列版本丢弃。
    if (visible.value)
      closeNotificationWindow()
    void syncCurrentNotification()
    return
  }
  if (data.current_reminder_id === reminderId.value)
    pendingCount.value = Math.max(0, Number(data.pending_count || 0))
}

function matchesCurrent(payload: NotificationPresentationPayload) {
  return payload.notification_id === notificationId.value && payload.reminder_id === reminderId.value
}

function updateVisibility(payload: NotificationPresentationPayload) {
  if (!matchesCurrent(payload))
    return
  suppressed.value = !payload.visible
  if (suppressed.value) {
    interacting.value = false
    pauseAutoDismiss()
  }
  else {
    resumeAutoDismiss()
  }
}

async function syncCurrentNotification(retryDelay = 1000) {
  clearTimeout(snapshotRetry)
  snapshotRequest?.abort()
  const request = new AbortController()
  snapshotRequest = request
  try {
    const current = await withTimeout(invoke<NotificationPayload | null>('get_current_notification'), t('feedback.loadTimeout'), request.signal)
    if (request.signal.aborted)
      return
    if (current)
      presentNotification(current)
    else if (!visible.value)
      void loadDisplaySettings()
  }
  catch (error) {
    if (!request.signal.aborted) {
      console.error('通知快照读取失败，将重试', error)
      snapshotRetry = setTimeout(() => syncCurrentNotification(Math.min(retryDelay * 2, 15000)), retryDelay)
    }
  }
}

async function connectNotifications() {
  try {
    await notificationEvents.connect(listen => Promise.all([
      listen('settings:changed', () => { void loadDisplaySettings().then(refreshReminderCopy) }),
      listen<NotificationQueuePayload>('notification:queue-updated', ({ payload }) => updateQueue(payload)),
      listen('system:paused', pauseLocalTimers),
      listen<ResumePayload>('system:resumed', ({ payload }) => { void resumeLocalTimers(payload) }),
      listen<NotificationPresentationPayload>('notification:visibility', ({ payload }) => updateVisibility(payload)),
      listen<NotificationPresentationPayload>('notification:completed', ({ payload }) => {
        if (matchesCurrent(payload))
          showCompletion()
      }),
    ]))
    if (disposed)
      return
    // 先订阅再读取，补上原生窗口加载期间已派发的提醒。
    await syncCurrentNotification()
  }
  catch (error) {
    if (!disposed) {
      console.error('通知窗口同步失败，将重试', error)
      reconnectTimer = setTimeout(connectNotifications, 1000)
    }
  }
}

onUnmounted(() => {
  disposed = true
  notificationRevision += 1
  window.removeEventListener('keydown', handlePreviewKeydown)
  unlistenPreview?.()
  snapshotRequest?.abort()
  clearTimeout(snapshotRetry)
  clearTimeout(reconnectTimer)
  clearAutoDismiss()
  stopBreakCountdown()
  clearCompletion()
})

function clearAutoDismiss() {
  if (autoDismissTimer) {
    clearTimeout(autoDismissTimer)
    autoDismissTimer = null
  }
  autoDismissDeadline = null
  autoDismissRemainingMs = null
}

function startAutoDismiss(durationMs = notificationDuration.value) {
  clearAutoDismiss()
  if (!visible.value || breakMode.value || completed.value)
    return

  if (systemTimersPaused || interacting.value || suppressed.value) {
    autoDismissRemainingMs = durationMs
    return
  }

  const revision = notificationRevision
  const deadline = Date.now() + durationMs
  autoDismissDeadline = deadline
  autoDismissWindowMs = durationMs
  function dismiss() {
    if (revision !== notificationRevision || autoDismissDeadline !== deadline)
      return
    autoDismissTimer = null
    autoDismissDeadline = null
    autoDismissRemainingMs = null
    void handleAction('timeout')
  }
  autoDismissTimer = setTimeout(() => {
    if (revision !== notificationRevision || autoDismissDeadline !== deadline)
      return
    // 休眠后过期的浏览器回调可能先到，留出一次原生电源轮询的时间。
    if (!props.preview && Date.now() - deadline > 1000)
      autoDismissTimer = setTimeout(dismiss, 1500)
    else
      dismiss()
  }, durationMs)
}

function pauseAutoDismiss() {
  if (!autoDismissTimer || autoDismissDeadline === null)
    return

  autoDismissRemainingMs = Math.max(0, autoDismissDeadline - Date.now())
  clearTimeout(autoDismissTimer)
  autoDismissTimer = null
  autoDismissDeadline = null
}

function resumeAutoDismiss() {
  if (autoDismissRemainingMs === null || !visible.value || breakMode.value || completed.value || systemTimersPaused || interacting.value || suppressed.value)
    return

  const remainingMs = autoDismissRemainingMs
  autoDismissRemainingMs = null
  if (remainingMs <= 0) {
    void handleAction('timeout')
    return
  }

  startAutoDismiss(remainingMs)
}

function stopBreakCountdown() {
  syncRequest?.abort()
  syncRequest = undefined
  clearTimeout(syncRetry)
  breakCountdownRunning.value = false
  if (breakTimer) {
    clearInterval(breakTimer)
    breakTimer = null
  }
}

function runBreakCountdown() {
  if (systemTimersPaused || completed.value)
    return

  stopBreakCountdown()
  breakDeadline = Date.now() + breakRemainingSeconds.value * 1000
  breakCountdownRunning.value = true
  breakTimer = setInterval(() => {
    breakRemainingSeconds.value = Math.max(0, Math.ceil((breakDeadline - Date.now()) / 1000))
    if (breakRemainingSeconds.value <= 0) {
      stopBreakCountdown()
      void closeBreakPrompt(false)
    }
  }, 1000)
}

function startBreakCountdown(seconds = actionDurationSeconds.value) {
  stopBreakCountdown()
  breakMode.value = true
  breakRemainingSeconds.value = seconds
  runBreakCountdown()
}

function pauseLocalTimers() {
  if (systemTimersPaused)
    return

  systemTimersPaused = true
  pauseAutoDismiss()
  stopBreakCountdown()
}

function applyActionProgress(progress: ActionProgress) {
  actionEnabled.value = true
  actionDurationSeconds.value = Math.max(progress.duration_seconds ?? actionDurationSeconds.value, progress.remaining_seconds)
  startBreakCountdown(progress.remaining_seconds)
}

async function syncActionProgress(retryDelay = 1000) {
  if (disposed || !visible.value || !breakMode.value || completed.value || systemTimersPaused || actionPending.value)
    return

  stopBreakCountdown()
  const request = new AbortController()
  syncRequest = request
  try {
    const progress = await withTimeout(invoke<ActionProgress | null>('get_action_progress', {
      reminderId: reminderId.value,
      notificationId: notificationId.value,
    }), t('feedback.loadTimeout'), request.signal)
    if (request.signal.aborted)
      return
    actionError.value = ''
    if (progress) {
      applyActionProgress(progress)
    }
    else {
      breakMode.value = false
      collapsed.value = false
      startAutoDismiss()
    }
  }
  catch (error) {
    if (request.signal.aborted)
      return
    // 唤醒后本地截止时间已不可靠，等原生调度器确认后再继续计时。
    actionError.value = t('feedback.failed', { error: formatError(error) })
    syncRetry = setTimeout(() => syncActionProgress(Math.min(retryDelay * 2, 15000)), retryDelay)
  }
}

async function resumeLocalTimers(payload: ResumePayload = {}) {
  const wasPaused = systemTimersPaused
  systemTimersPaused = false
  if (completed.value)
    return
  if (breakMode.value) {
    // 无锁屏的休眠唤醒仅有恢复事件，也必须重新对时。
    await syncActionProgress()
    return
  }
  // 锁屏、全屏或交互暂停已有冻结的剩余时间，仅补偿未冻结的提示。
  const slept = payload.paused_seconds ?? 0
  if (!wasPaused && payload.reason === 'wake' && slept > 0 && autoDismissDeadline !== null && !interacting.value && !suppressed.value) {
    const remaining = autoDismissDeadline + slept * 1000 - Date.now()
    startAutoDismiss(Math.max(0, Math.min(remaining, autoDismissWindowMs)))
    return
  }
  resumeAutoDismiss()
}

function resetNotificationState() {
  clearCompletion()
  suppressed.value = false
  notificationRevision += 1
  actionPending.value = false
  actionError.value = ''
  name.value = ''
  message.value = ''
  reminderId.value = ''
  notificationId.value = ''
  reminderType.value = 'custom'
  actionEnabled.value = false
  actionTitle.value = ''
  actionMessage.value = ''
  actionDurationSeconds.value = 0
  breakRemainingSeconds.value = 0
  pendingCount.value = 0
}

function clearCompletion() {
  if (completionTimer)
    clearTimeout(completionTimer)
  completionTimer = null
  completed.value = false
}

function showCompletion() {
  if (!visible.value || completed.value)
    return
  clearAutoDismiss()
  stopBreakCountdown()
  actionPending.value = false
  actionError.value = ''
  if (suppressed.value) {
    closeNotificationWindow()
    return
  }
  completed.value = true
  breakMode.value = true
  breakRemainingSeconds.value = 0
  const revision = notificationRevision
  completionTimer = setTimeout(() => {
    if (revision === notificationRevision)
      closeNotificationWindow()
  }, 1800)
}

function closeNotificationWindow() {
  visible.value = false
  breakMode.value = false
  collapsed.value = false
  interacting.value = false
  clearAutoDismiss()
  stopBreakCountdown()
  resetNotificationState()
  if (props.preview) {
    emit('closed')
    if (!props.previewRequest)
      void getCurrentWebviewWindow().hide().catch(console.error)
  }
}

async function closeBreakPrompt(finishBreakNow: boolean) {
  if (!visible.value || actionPending.value || completed.value)
    return
  if (props.preview) {
    showCompletion()
    return
  }
  actionPending.value = true
  const revision = notificationRevision
  stopBreakCountdown()
  actionError.value = ''

  try {
    await invoke('release_notification', {
      notificationId: notificationId.value,
      reminderId: reminderId.value,
      finishBreakNow,
    })
    if (revision === notificationRevision)
      showCompletion()
  }
  catch (error) {
    if (revision === notificationRevision) {
      actionPending.value = false
      actionError.value = t('feedback.failed', { error: formatError(error) })
      if (finishBreakNow && breakRemainingSeconds.value > 0)
        runBreakCountdown()
      else
        syncRetry = setTimeout(syncActionProgress, 1000)
    }
  }
}

async function handleAction(action: string) {
  if (!visible.value || actionPending.value)
    return
  actionPending.value = true
  const revision = notificationRevision
  clearAutoDismiss()

  const shouldHoldForBreak = action === 'completed'
    && actionDurationSeconds.value > 0
    && actionEnabled.value

  if (props.preview) {
    actionPending.value = false
    if (shouldHoldForBreak)
      startBreakCountdown()
    else
      closeNotificationWindow()
    return
  }

  try {
    const progress = await respondReminder(reminderId.value, notificationId.value, action, shouldHoldForBreak)

    if (revision !== notificationRevision)
      return
    actionPending.value = false
    // 弹窗展示后提醒可能已被编辑，实际是否计时由响应决定。
    if (progress) {
      applyActionProgress(progress)
      return
    }

    closeNotificationWindow()
  }
  catch (err) {
    if (revision === notificationRevision) {
      actionPending.value = false
      actionError.value = t('feedback.failed', { error: formatError(err) })
      startAutoDismiss()
    }
    console.error('Failed to respond:', err)
  }
}

async function handlePostpone(minutes: number) {
  if (!visible.value || actionPending.value)
    return
  if (props.preview) {
    closeNotificationWindow()
    return
  }
  actionPending.value = true
  const revision = notificationRevision
  clearAutoDismiss()

  try {
    await invoke('postpone_reminder', {
      notificationId: notificationId.value,
      reminderId: reminderId.value,
      minutes,
    })

    if (revision === notificationRevision)
      closeNotificationWindow()
  }
  catch (err) {
    if (revision === notificationRevision) {
      actionPending.value = false
      actionError.value = t('feedback.failed', { error: formatError(err) })
      startAutoDismiss()
    }
    console.error('Failed to postpone:', err)
  }
}
</script>

<template>
  <NotificationCard
    :style="previewRequest ? { height: `${windowSize.height}px` } : undefined"
    :content-height="contentHeight"
    :appearance="notificationAppearance"
    :palette="resolvedPalette"
    :collapsed="collapsed"
    :completed="completed"
    :suppressed="suppressed"
    :visible="visible"
    :pending="actionPending"
    :error="actionError"
    :visual="visual"
    :name="name"
    :message="message"
    :break-mode="breakMode"
    :action-title="displayActionTitle"
    :action-message="completed ? t('notificationStatus.completionMessage') : actionMessage || t('ui.breakCountdownHint')"
    :action-enabled="actionAvailable"
    :remaining-progress="actionDurationSeconds > 0 ? breakRemainingSeconds / actionDurationSeconds : 0"
    :remaining-seconds="breakRemainingSeconds"
    :countdown-running="breakCountdownRunning"
    :break-countdown-label="breakCountdownLabel"
    :pending-label="pendingLabel"
    :postpone-options="postponeOptions"
    :preview="preview"
    @complete="handleAction('completed')"
    @skip="handleAction('skipped')"
    @postpone="handlePostpone"
    @finish="closeBreakPrompt(true)"
    @collapse="collapsed = $event"
    @interaction="setInteracting"
  />
</template>
