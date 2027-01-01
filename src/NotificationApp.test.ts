// @vitest-environment jsdom
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import NotificationApp from './NotificationApp.vue'

const mocks = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  invoke: vi.fn(),
  hide: vi.fn(),
  sound: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('@tauri-apps/api/webviewWindow', () => ({
  getCurrentWebviewWindow: () => ({
    hide: mocks.hide,
    listen: async (name: string, callback: (event: { payload: unknown }) => void) => {
      mocks.listeners.set(name, callback)
      return () => mocks.listeners.delete(name)
    },
  }),
}))
vi.mock('./i18n', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./i18n')>()
  return {
    ...actual,
    loadLanguage: async () => {},
    useI18n: () => ({ ...actual.useI18n(), locale: ref('en-US'), t: (key: string) => key }),
  }
})
vi.mock('./utils/notificationSound', () => ({ playNotificationSound: mocks.sound }))
vi.mock('./utils/reminderVisuals', () => ({
  appIconMain: '/test-app-icon.png',
  getLocalizedReminderVisual: (type: string) => ({
    type,
    label: type === 'custom' ? 'Custom reminder' : type === 'rest' ? 'Rest reminder' : 'Drink',
    accent: '#abc',
    accentSoft: '#def',
    borderSoft: '#123',
    iconText: 'D',
  }),
}))

function emit(name: string, payload: unknown = {}) {
  const listener = mocks.listeners.get(name)
  expect(listener, `listener for ${name}`).toBeDefined()
  listener!({ payload })
}

const notification = { queue_revision: 1, notification_id: 'instance-1', reminder_id: 'drink', name: 'Drink', action_enabled: true, action_duration_seconds: 10 }

function queueUpdate(data: Pick<typeof notification, 'queue_revision' | 'notification_id' | 'reminder_id'>) {
  emit('notification:queue-updated', {
    queue_revision: data.queue_revision,
    current_notification_id: data.notification_id,
    current_reminder_id: data.reminder_id,
    pending_count: 0,
  })
}

function showNotification<T extends typeof notification>(data: T) {
  mocks.invoke.mockResolvedValueOnce(data)
  queueUpdate(data)
}

describe('notification cancellation', () => {
  let wrapper: ReturnType<typeof mount>

  beforeEach(async () => {
    vi.useFakeTimers()
    mocks.invoke.mockReset().mockImplementation(async (command: string, args) => {
      if (command === 'respond_reminder')
        return args.holdNotification ? { remaining_seconds: 10 } : null
      return command === 'get_all_settings' ? { theme: 'light', notification_duration: '5' } : undefined
    })
    mocks.hide.mockReset().mockResolvedValue(undefined)
    mocks.sound.mockReset()
    wrapper = mount(NotificationApp)
    await flushPromises()
    showNotification(notification)
    await flushPromises()
  })

  afterEach(() => {
    wrapper.unmount()
    mocks.listeners.clear()
    vi.useRealTimers()
  })

  it('only reads the current notification through its command and ignores duplicate updates', async () => {
    expect(mocks.listeners.has('notification:show')).toBe(false)
    mocks.invoke.mockClear()
    queueUpdate(notification)
    await flushPromises()
    expect(mocks.invoke).not.toHaveBeenCalled()
    const next = { ...notification, queue_revision: 2, name: 'Current', notification_id: 'new-id' }
    mocks.invoke.mockResolvedValueOnce(next)
    queueUpdate(next)
    await flushPromises()
    expect(mocks.invoke).toHaveBeenCalledWith('get_current_notification')
    expect(wrapper.get('.notification-title').text()).toBe('Current')
  })

  it('shows an action enabled after the prompt opened and trusts the backend duration', async () => {
    showNotification({ ...notification, queue_revision: 2, notification_id: 'edited', action_enabled: false, action_duration_seconds: 0 })
    await flushPromises()
    mocks.invoke.mockResolvedValueOnce({ remaining_seconds: 120, duration_seconds: 180 })
    await wrapper.get('.complete-button').trigger('click')
    await flushPromises()
    expect(wrapper.get('.break-countdown').text()).toBe('02:00')
    expect(wrapper.get('.countdown-fill').attributes('style')).toContain('scaleX(0.666')
  })

  it('closes instead of starting an obsolete action when the backend returns no progress', async () => {
    mocks.invoke.mockResolvedValueOnce(null)
    await wrapper.get('.complete-button').trigger('click')
    await flushPromises()
    expect(wrapper.find('.notification-shell').exists()).toBe(false)
    await vi.advanceTimersByTimeAsync(11000)
    expect(mocks.invoke.mock.calls.some(([name]) => name === 'release_notification')).toBe(false)
  })

  it('resynchronizes an active countdown on wake without a prior lock and retries failed reads', async () => {
    await wrapper.get('.complete-button').trigger('click')
    await flushPromises()
    let reads = 0
    mocks.invoke.mockImplementation(async (command: string) => {
      if (command !== 'get_action_progress')
        return
      if (++reads === 1)
        throw new Error('offline')
      return { remaining_seconds: 7 }
    })
    vi.setSystemTime(Date.now() + 300000)
    emit('system:resumed', { reason: 'wake' })
    await flushPromises()
    expect(wrapper.get('[role="alert"]').text()).toContain('feedback.failed')
    await vi.advanceTimersByTimeAsync(1000)
    expect(reads).toBe(2)
    expect(wrapper.get('.break-countdown').text()).toBe('00:07')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(mocks.invoke.mock.calls.some(([name]) => name === 'release_notification')).toBe(false)
  })

  it('preserves the remaining prompt duration if the expired timer runs just before wake', async () => {
    await vi.advanceTimersByTimeAsync(2000)
    vi.setSystemTime(Date.now() + 60000)
    await vi.advanceTimersByTimeAsync(3000)
    expect(mocks.invoke.mock.calls.some(([name]) => name === 'respond_reminder')).toBe(false)
    emit('system:resumed', { reason: 'wake', paused_seconds: 63 })
    await vi.advanceTimersByTimeAsync(2999)
    expect(wrapper.find('.notification-shell').exists()).toBe(true)
    await vi.advanceTimersByTimeAsync(1)
    expect(mocks.invoke).toHaveBeenCalledWith('respond_reminder', expect.objectContaining({ action: 'timeout' }))
  })

  it.each(['lock', 'hover', 'fullscreen'])('does not compensate a frozen %s prompt twice', async (cause) => {
    const identity = { notification_id: notification.notification_id, reminder_id: notification.reminder_id }
    await vi.advanceTimersByTimeAsync(2000)
    if (cause === 'lock')
      emit('system:paused')
    if (cause === 'hover')
      await wrapper.get('.notification-shell').trigger('mouseenter')
    if (cause === 'fullscreen')
      emit('notification:visibility', { ...identity, visible: false })
    vi.setSystemTime(Date.now() + 60000)
    emit('system:resumed', { reason: 'wake', paused_seconds: 60 })
    if (cause === 'hover')
      await wrapper.get('.notification-shell').trigger('mouseleave')
    if (cause === 'fullscreen')
      emit('notification:visibility', { ...identity, visible: true })
    await vi.advanceTimersByTimeAsync(2999)
    expect(wrapper.find('.notification-shell').exists()).toBe(true)
    await vi.advanceTimersByTimeAsync(1)
    expect(mocks.invoke).toHaveBeenCalledWith('respond_reminder', expect.objectContaining({ action: 'timeout' }))
  })

  it('cannot dismiss the next instance with the previous prompt’s late timer', async () => {
    vi.setSystemTime(Date.now() + 60000)
    await vi.advanceTimersByTimeAsync(5000)
    showNotification({ ...notification, notification_id: 'fresh', queue_revision: 2 })
    await flushPromises()
    await vi.advanceTimersByTimeAsync(2000)
    expect(mocks.invoke.mock.calls.some(([name]) => name === 'respond_reminder')).toBe(false)
    expect(wrapper.find('.notification-shell').exists()).toBe(true)
  })

  it('rejects progress from an earlier wake after another pause and resume', async () => {
    await wrapper.get('.complete-button').trigger('click')
    await flushPromises()
    let finish!: (result: { remaining_seconds: number }) => void
    mocks.invoke.mockImplementationOnce(() => new Promise((resolve) => {
      finish = resolve
    }))
    emit('system:paused')
    emit('system:resumed', { reason: 'unlocked' })
    emit('system:paused')
    mocks.invoke.mockResolvedValueOnce({ remaining_seconds: 4 })
    emit('system:resumed', { reason: 'unlocked' })
    await flushPromises()
    finish({ remaining_seconds: 0 })
    await flushPromises()
    expect(wrapper.get('.break-countdown').text()).toBe('00:04')
  })

  it('recovers a hidden, paused action when the webview starts after delivery', async () => {
    wrapper.unmount()
    mocks.sound.mockClear()
    mocks.invoke.mockImplementation(async (command: string) => {
      if (command === 'get_current_notification')
        return { ...notification, visible: false, system_paused: true, action_remaining_seconds: 6 }
      if (command === 'get_action_progress')
        return { remaining_seconds: 5 }
      if (command === 'get_all_settings')
        return { theme: 'light' }
    })
    wrapper = mount(NotificationApp)
    await flushPromises()
    expect(wrapper.get('.break-countdown').text()).toBe('00:06')
    await vi.advanceTimersByTimeAsync(2000)
    expect(wrapper.get('.break-countdown').text()).toBe('00:06')
    emit('system:resumed', { reason: 'unlocked' })
    await flushPromises()
    expect(wrapper.get('.break-countdown').text()).toBe('00:05')
    expect(mocks.sound).not.toHaveBeenCalled()
  })

  it('does not restart the timeout or play sound twice for a late snapshot of the same prompt', async () => {
    wrapper.unmount()
    mocks.sound.mockClear()
    let finish!: (result: typeof notification) => void
    const original = mocks.invoke.getMockImplementation()!
    mocks.invoke.mockImplementation((command: string, args) => command === 'get_current_notification'
      ? new Promise((resolve) => { finish = resolve })
      : original(command, args))
    wrapper = mount(NotificationApp)
    await flushPromises()
    showNotification(notification)
    await flushPromises()
    await vi.advanceTimersByTimeAsync(3000)
    finish(notification)
    await flushPromises()
    await vi.advanceTimersByTimeAsync(2000)
    expect(mocks.sound).toHaveBeenCalledTimes(1)
    expect(mocks.invoke).toHaveBeenCalledWith('respond_reminder', expect.objectContaining({ action: 'timeout' }))
  })

  it('retries a cold-start snapshot without losing live events or reviving a cancelled prompt', async () => {
    wrapper.unmount()
    mocks.sound.mockClear()
    const original = mocks.invoke.getMockImplementation()!
    let reads = 0
    let finish!: (result: typeof notification) => void
    mocks.invoke.mockImplementation(async (command: string, args) => {
      if (command !== 'get_current_notification')
        return original(command, args)
      if (++reads === 1)
        throw new Error('offline')
      return new Promise((resolve) => {
        finish = resolve
      })
    })
    wrapper = mount(NotificationApp)
    await flushPromises()
    await vi.advanceTimersByTimeAsync(1000)
    expect(reads).toBe(2)
    emit('notification:queue-updated', { queue_revision: 2, current_reminder_id: null })
    finish(notification)
    await flushPromises()
    expect(wrapper.find('.notification-shell').exists()).toBe(false)
    expect(mocks.sound).not.toHaveBeenCalled()
  })

  it('recovers a prompt when a later queue revision arrives first', async () => {
    const next = { ...notification, notification_id: 'second', name: 'Second' }
    mocks.invoke.mockResolvedValueOnce({ ...next, queue_revision: 3 })
    emit('notification:queue-updated', { queue_revision: 3, current_notification_id: 'second', current_reminder_id: 'drink' })
    queueUpdate({ ...next, queue_revision: 2 })
    await flushPromises()
    expect(wrapper.get('.notification-title').text()).toBe('Second')
    expect(mocks.sound).toHaveBeenCalledTimes(2)
  })

  it('preloads settings while idle without overwriting a newer prompt with the late response', async () => {
    wrapper.unmount()
    let finish!: (settings: Record<string, string>) => void
    let loads = 0
    mocks.invoke.mockImplementation(async (command: string) => {
      if (command !== 'get_all_settings')
        return null
      if (++loads === 1) {
        return new Promise((resolve) => {
          finish = resolve
        })
      }
      return { theme: 'light', notification_appearance: 'illustrated' }
    })
    wrapper = mount(NotificationApp)
    await flushPromises()
    expect(loads).toBe(1)
    showNotification(notification)
    await flushPromises()
    finish({ theme: 'light', notification_appearance: 'minimal' })
    await flushPromises()
    expect(wrapper.find('.appearance-illustrated').exists()).toBe(true)
  })

  it('cancels a hidden notification without recording a timeout', async () => {
    emit('notification:queue-updated', { queue_revision: 2, current_reminder_id: null, pending_count: 0 })
    await vi.advanceTimersByTimeAsync(6000)
    expect(wrapper.find('.notification-shell').exists()).toBe(false)
    expect(mocks.invoke.mock.calls.filter(([command]) => command === 'respond_reminder')).toHaveLength(0)
  })

  it('stops a cancelled break countdown', async () => {
    await wrapper.find('.complete-button').trigger('click')
    await flushPromises()
    expect(wrapper.find('.break-countdown').exists()).toBe(true)
    emit('notification:queue-updated', { queue_revision: 2, current_reminder_id: null })
    await vi.advanceTimersByTimeAsync(11000)
    expect(mocks.invoke.mock.calls.filter(([command]) => command === 'release_notification')).toHaveLength(0)
  })

  it('keeps a failed completion visible and retries without starting a second action', async () => {
    await wrapper.find('.complete-button').trigger('click')
    await flushPromises()
    mocks.invoke.mockRejectedValueOnce('disk full')
    await wrapper.find('.finish-button').trigger('click')
    await flushPromises()
    expect(wrapper.find('.break-countdown').exists()).toBe(true)
    expect(wrapper.find('[role="alert"]').text()).toContain('feedback.failed')
    expect(wrapper.find('.finish-button').attributes('disabled')).toBeUndefined()
    await wrapper.find('.finish-button').trigger('click')
    await flushPromises()
    expect(wrapper.find('[role="status"]').text()).toContain('notificationStatus.actionCompleted')
    await vi.advanceTimersByTimeAsync(1800)
    expect(wrapper.find('.notification-shell').exists()).toBe(false)
    expect(mocks.invoke.mock.calls.filter(([command]) => command === 'respond_reminder')).toHaveLength(1)
    expect(mocks.invoke.mock.calls.filter(([command]) => command === 'release_notification')).toHaveLength(2)
  })

  it('uses the remaining duration returned by the backend', async () => {
    mocks.invoke.mockResolvedValueOnce({ remaining_seconds: 3 })
    await wrapper.find('.complete-button').trigger('click')
    await flushPromises()
    expect(wrapper.find('.break-countdown').text()).toBe('00:03')
    await vi.advanceTimersByTimeAsync(3000)
    expect(mocks.invoke).toHaveBeenCalledWith('release_notification', {
      reminderId: 'drink',
      notificationId: 'instance-1',
      finishBreakNow: false,
    })
  })

  it.each([
    ['soft', 232],
    ['minimal', 212],
    ['illustrated', 256],
  ])('starts an action in %s without resizing, jumping height, or remounting the native popup', async (appearance, height) => {
    mocks.invoke.mockImplementation(async (command: string) => {
      if (command === 'get_all_settings')
        return { theme: 'light', notification_appearance: appearance }
      if (command === 'respond_reminder')
        return { remaining_seconds: 10 }
      if (command === 'get_reminders')
        return []
    })
    emit('settings:changed')
    await flushPromises()
    const shell = wrapper.get('.notification-shell').element
    const wrapperStyleBefore = wrapper.get('.notification-wrapper').attributes('style')
    const resizes = () => mocks.invoke.mock.calls.filter(([command]) => command === 'resize_notification_window')
    expect(resizes().slice(-1)[0]?.[1]).toEqual({ width: 400, height })
    const count = resizes().length
    await wrapper.get('.complete-button').trigger('click')
    await flushPromises()
    expect(wrapper.get('.break-countdown').text()).toBe('00:10')
    expect(wrapper.get('.notification-shell').element).toBe(shell)
    expect(wrapper.get('.notification-wrapper').attributes('style')).toBe(wrapperStyleBefore)
    expect(resizes()).toHaveLength(count)
    await wrapper.get('.collapse-button').trigger('click')
    await flushPromises()
    expect(resizes().slice(-1)[0]?.[1]).toEqual({ width: 320, height: 84 })
    await wrapper.get('.compact-expand').trigger('click')
    await flushPromises()
    expect(resizes().slice(-1)[0]?.[1]).toEqual({ width: 400, height })
  })

  it('refreshes visible built-in copy after a language change without restarting the activity', async () => {
    await wrapper.find('.complete-button').trigger('click')
    await flushPromises()
    await vi.advanceTimersByTimeAsync(3000)
    const remaining = wrapper.find('.break-countdown').text()
    mocks.invoke.mockImplementation(async (command: string) => {
      if (command === 'get_all_settings')
        return { language: 'fr-FR', notification_duration: '5' }
      if (command === 'get_reminders')
        return [{ id: 'drink', name: 'Boire', message: 'Buvez de l’eau', action_title: 'Petite pause', action_message: 'Détendez-vous' }]
    })
    emit('settings:changed')
    await flushPromises()
    expect(wrapper.find('.notification-title').text()).toBe('Petite pause')
    expect(wrapper.find('.notification-message').text()).toBe('Détendez-vous')
    expect(wrapper.find('.break-countdown').text()).toBe(remaining)
    expect(mocks.invoke.mock.calls.filter(([name]) => name === 'respond_reminder')).toHaveLength(1)
  })

  it('does not let an old response close a new notification', async () => {
    let finish!: () => void
    mocks.invoke.mockImplementationOnce(() => new Promise<void>((resolve) => {
      finish = resolve
    }))
    await wrapper.find('.skip-button').trigger('click')
    emit('notification:queue-updated', { queue_revision: 2, current_reminder_id: null })
    showNotification({ ...notification, queue_revision: 3, notification_id: 'instance-2', name: 'New drink' })
    await flushPromises()
    finish()
    await flushPromises()
    expect(wrapper.find('.notification-title').text()).toBe('New drink')
    expect(mocks.hide).not.toHaveBeenCalled()
  })

  it('does not restart a timer when cancelled settings finish loading', async () => {
    let finish!: (settings: Record<string, string>) => void
    showNotification({ ...notification, queue_revision: 3, notification_id: 'slow-settings' })
    mocks.invoke.mockImplementationOnce(() => new Promise((resolve) => {
      finish = resolve
    }))
    await flushPromises()
    emit('notification:queue-updated', { queue_revision: 2, current_reminder_id: null })
    emit('notification:queue-updated', { queue_revision: 4, current_reminder_id: null })
    finish({ theme: 'light', notification_duration: '5' })
    await vi.advanceTimersByTimeAsync(6000)
    expect(mocks.invoke.mock.calls.filter(([command]) => command === 'respond_reminder')).toHaveLength(0)
  })

  it('starts a fresh timeout after cancellation and resume', async () => {
    await vi.advanceTimersByTimeAsync(4000)
    emit('notification:queue-updated', { queue_revision: 2, current_reminder_id: null })
    showNotification({ ...notification, queue_revision: 3 })
    await flushPromises()
    await vi.advanceTimersByTimeAsync(1000)
    expect(mocks.invoke.mock.calls.filter(([command]) => command === 'respond_reminder')).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(4000)
    expect(mocks.invoke).toHaveBeenCalledWith('respond_reminder', {
      reminderId: 'drink',
      notificationId: 'instance-1',
      action: 'timeout',
      holdNotification: false,
    })
  })

  it('ignores an old empty snapshot after a new notification is shown', async () => {
    emit('notification:queue-updated', { queue_revision: 0, current_reminder_id: null, pending_count: 1 })
    await flushPromises()
    expect(wrapper.find('.notification-shell').exists()).toBe(true)
    await vi.advanceTimersByTimeAsync(5000)
    expect(mocks.invoke).toHaveBeenCalledWith('respond_reminder', {
      notificationId: 'instance-1',
      reminderId: 'drink',
      action: 'timeout',
      holdNotification: false,
    })
  })

  it('does not resurrect a notification when an old queue update arrives after cancellation', async () => {
    emit('notification:queue-updated', { queue_revision: 2, current_reminder_id: null })
    queueUpdate(notification)
    await vi.advanceTimersByTimeAsync(6000)
    expect(wrapper.find('.notification-shell').exists()).toBe(false)
    expect(mocks.invoke.mock.calls.filter(([command]) => command === 'respond_reminder')).toHaveLength(0)
  })

  it('pauses the remaining prompt timeout while fullscreen hides it', async () => {
    await vi.advanceTimersByTimeAsync(2000)
    const identity = { notification_id: 'instance-1', reminder_id: 'drink' }
    emit('notification:visibility', { ...identity, visible: false })
    await vi.advanceTimersByTimeAsync(20000)
    expect(mocks.invoke.mock.calls.filter(([command]) => command === 'respond_reminder')).toHaveLength(0)
    emit('notification:visibility', { ...identity, visible: true })
    await vi.advanceTimersByTimeAsync(2999)
    expect(wrapper.find('.notification-shell').exists()).toBe(true)
    await vi.advanceTimersByTimeAsync(1)
    expect(mocks.invoke).toHaveBeenCalledWith('respond_reminder', expect.objectContaining({ action: 'timeout' }))
  })

  it('continues an action while hidden and dismisses its hidden completion', async () => {
    await wrapper.get('.complete-button').trigger('click')
    await flushPromises()
    emit('notification:visibility', { notification_id: 'instance-1', reminder_id: 'drink', visible: false })
    await vi.advanceTimersByTimeAsync(10000)
    expect(mocks.invoke).toHaveBeenCalledWith('release_notification', expect.objectContaining({ finishBreakNow: false }))
    expect(wrapper.find('.notification-shell').exists()).toBe(false)
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
  })

  it('shows a backend completion once without responding twice or playing another sound', async () => {
    await wrapper.get('.complete-button').trigger('click')
    await flushPromises()
    const soundCount = mocks.sound.mock.calls.length
    const completion = { notification_id: 'instance-1', reminder_id: 'drink', visible: true }
    emit('notification:completed', completion)
    await flushPromises()
    expect(wrapper.get('[role="status"]').text()).toContain('notificationStatus.actionCompleted')
    expect(wrapper.find('[role="timer"]').exists()).toBe(false)
    await vi.advanceTimersByTimeAsync(1000)
    emit('notification:completed', completion)
    await vi.advanceTimersByTimeAsync(799)
    expect(wrapper.find('.notification-shell').exists()).toBe(true)
    await vi.advanceTimersByTimeAsync(1)
    expect(wrapper.find('.notification-shell').exists()).toBe(false)
    expect(mocks.invoke.mock.calls.filter(([command]) => command === 'release_notification')).toHaveLength(0)
    expect(mocks.sound).toHaveBeenCalledTimes(soundCount)
  })

  it('does not let stale visibility or completion events affect the next notification', async () => {
    emit('notification:completed', { notification_id: 'instance-1', reminder_id: 'drink', visible: true })
    showNotification({ ...notification, queue_revision: 2, notification_id: 'instance-2', name: 'Next drink' })
    await flushPromises()
    emit('notification:visibility', { notification_id: 'instance-1', reminder_id: 'drink', visible: false })
    emit('notification:completed', { notification_id: 'instance-1', reminder_id: 'drink', visible: true })
    await vi.advanceTimersByTimeAsync(1800)
    expect(wrapper.get('.notification-title').text()).toBe('Next drink')
    await vi.advanceTimersByTimeAsync(3200)
    expect(mocks.invoke).toHaveBeenCalledWith('respond_reminder', expect.objectContaining({ notificationId: 'instance-2', action: 'timeout' }))
  })

  it('shows the app name in the header tag for custom reminders while keeping built-in type labels', async () => {
    showNotification({ ...notification, queue_revision: 2, notification_id: 'custom-1', reminder_type: 'custom', name: 'Stand up' })
    await flushPromises()
    expect(wrapper.get('.notification-tag').text()).toBe('common.appName')
    showNotification({ ...notification, queue_revision: 3, notification_id: 'rest-1', reminder_type: 'rest', name: 'Rest' })
    await flushPromises()
    expect(wrapper.get('.notification-tag').text()).toBe('Rest reminder')
  })

  it.each([true, false])('updates only the default rest title while counting (default: %s)', async (isDefault) => {
    showNotification({ ...notification, queue_revision: 2, notification_id: 'rest-2', reminder_type: 'rest', action_title: 'Custom rest', action_title_is_default: isDefault })
    await flushPromises()
    await wrapper.get('.complete-button').trigger('click')
    await flushPromises()
    expect(wrapper.get('.notification-title').text()).toBe(isDefault ? 'notificationStatus.breakInProgress' : 'Custom rest')
    await wrapper.get('.collapse-button').trigger('click')
    await flushPromises()
    expect(wrapper.get('.compact-title').text()).toBe(isDefault ? 'notificationStatus.breakInProgress' : 'Custom rest')
    emit('notification:completed', { notification_id: 'rest-2', reminder_id: 'drink', visible: true })
    await flushPromises()
    expect(wrapper.get('.compact-title').text()).toBe('notificationStatus.breakCompleted')
  })
})
