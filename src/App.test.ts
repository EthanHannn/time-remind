// @vitest-environment jsdom
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { createReminder, toggleReminder } from './api/reminder'
import App from './App.vue'
import AddReminderForm from './components/AddReminderForm.vue'
import { loadLanguage } from './i18n'

const mocks = vi.hoisted(() => ({
  overview: vi.fn(),
  listeners: {} as Record<string, (event: any) => void>,
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue({}) }))
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name, callback) => {
    mocks.listeners[name] = callback
    return () => {}
  }),
}))
vi.mock('./api/reminder', () => ({
  getReminderOverview: mocks.overview,
  createReminder: vi.fn(),
  updateReminder: vi.fn(),
  deleteReminder: vi.fn(),
  toggleReminder: vi.fn(),
}))
vi.mock('./i18n', () => ({ loadLanguage: vi.fn(), useI18n: () => ({ formatError: () => 'operations.unexpected', t: (key: string) => key }) }))
vi.mock('./utils/reminderVisuals', () => ({ emptyReminders: '' }))

function snapshot(paused: boolean, seconds: number) {
  return { reminders: [{ id: 'one', enabled: true }], all_paused: paused, countdowns: { one: seconds } }
}
function render() {
  return mount(App, { global: { stubs: {
    AppTitleBar: true,
    AppResizeHandles: true,
    SettingsPage: true,
    StatsPage: true,
    AddReminderForm: true,
    ConfirmDialog: true,
    ReminderCard: { name: 'ReminderCard', props: ['globallyPaused', 'remainingSeconds'], template: '<div class="card">{{ globallyPaused }}:{{ remainingSeconds }}</div>' },
  } } })
}
beforeEach(() => {
  vi.clearAllMocks()
  mocks.overview.mockReset()
  mocks.listeners = {}
})

afterEach(() => {
  vi.useRealTimers()
})

it('ends a stalled initial load with a retry and ignores the late response', async () => {
  vi.useFakeTimers()
  let resolveOld!: (value: ReturnType<typeof snapshot>) => void
  mocks.overview.mockReturnValueOnce(new Promise((resolve) => {
    resolveOld = resolve
  }))
  const wrapper = render()
  await flushPromises()
  expect(wrapper.text()).toContain('feedback.loading')
  await vi.advanceTimersByTimeAsync(15_000)
  expect(wrapper.find('[role="alert"]').text()).toContain('feedback.failed')
  expect(wrapper.text()).not.toContain('feedback.loading')
  mocks.overview.mockResolvedValueOnce(snapshot(true, 300))
  await wrapper.find('[role="alert"] button').trigger('click')
  await flushPromises()
  expect(wrapper.find('.card').text()).toBe('true:300')
  resolveOld(snapshot(false, 0))
  await flushPromises()
  expect(wrapper.find('.card').text()).toBe('true:300')
  wrapper.unmount()
})

it('shows a slow first overview and coalesces repeated queue snapshots', async () => {
  vi.useFakeTimers()
  mocks.overview.mockImplementation(() => new Promise(resolve => setTimeout(() => resolve(snapshot(false, 60)), 1500)))
  const wrapper = render()
  await flushPromises()
  for (let i = 0; i < 20; i++) {
    await vi.advanceTimersByTimeAsync(1000)
    mocks.listeners['notification:queue-updated']({ payload: { queue_revision: 1, current_reminder_id: null, pending_count: 0 } })
  }
  await flushPromises()
  expect(wrapper.get('.card').text()).toBe('false:60')
  expect(mocks.overview.mock.calls.length).toBeLessThanOrEqual(2)
  wrapper.unmount()
})

it('keeps the initial timeout effective under changing queue updates', async () => {
  vi.useFakeTimers()
  mocks.overview.mockImplementation(() => new Promise(() => {}))
  const wrapper = render()
  await flushPromises()
  for (let revision = 0; revision < 16; revision++) {
    mocks.listeners['notification:queue-updated']({ payload: { queue_revision: revision } })
    await vi.advanceTimersByTimeAsync(1000)
  }
  expect(wrapper.get('[role="alert"]').text()).toContain('feedback.failed')
  mocks.overview.mockResolvedValue(snapshot(false, 90))
  await wrapper.get('[role="alert"] button').trigger('click')
  await flushPromises()
  expect(wrapper.get('.card').text()).toBe('false:90')
  wrapper.unmount()
})

it('reports failed event registration and reconnects on retry', async () => {
  vi.mocked(listen).mockRejectedValueOnce('event connection failed')
  mocks.overview.mockResolvedValue(snapshot(false, 60))
  const wrapper = render()
  await flushPromises()
  expect(wrapper.find('[role="alert"]').text()).toContain('feedback.failed')
  await wrapper.find('[role="alert"] button').trigger('click')
  await flushPromises()
  expect(wrapper.find('.card').text()).toBe('false:60')
  expect(mocks.listeners['reminders:state']).toBeTypeOf('function')
  wrapper.unmount()
})

it('times out pending event registration and disposes late listeners after retry', async () => {
  vi.useFakeTimers()
  const stopOldListener = vi.fn()
  let resolveOld!: (stop: () => void) => void
  vi.mocked(listen).mockImplementationOnce(() => new Promise((resolve) => {
    resolveOld = resolve
  }))
  mocks.overview.mockResolvedValue(snapshot(false, 60))
  const wrapper = render()
  await flushPromises()
  await vi.advanceTimersByTimeAsync(15_000)
  expect(wrapper.find('[role="alert"]').exists()).toBe(true)
  await wrapper.find('[role="alert"] button').trigger('click')
  await flushPromises()
  expect(wrapper.find('.card').text()).toBe('false:60')
  resolveOld(stopOldListener)
  await flushPromises()
  expect(stopOldListener).toHaveBeenCalledOnce()
  expect(wrapper.find('.card').text()).toBe('false:60')
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  wrapper.unmount()
})

it('cleans up listeners and loading timers when unmounted during startup', async () => {
  vi.useFakeTimers()
  const stopLateListener = vi.fn()
  const stopListener = vi.fn()
  let resolveLate!: (stop: () => void) => void
  vi.mocked(listen).mockImplementationOnce(() => new Promise((resolve) => {
    resolveLate = resolve
  }))
  for (let i = 0; i < 5; i++)
    vi.mocked(listen).mockResolvedValueOnce(stopListener)
  const wrapper = render()
  await flushPromises()
  wrapper.unmount()
  await flushPromises()
  expect(stopListener).toHaveBeenCalledTimes(5)
  expect(vi.getTimerCount()).toBe(0)
  resolveLate(stopLateListener)
  await flushPromises()
  expect(stopLateListener).toHaveBeenCalledOnce()
  expect(mocks.overview).not.toHaveBeenCalled()
})

it('shares one settings read for language and appearance and discards older results', async () => {
  let finish!: (value: unknown) => void
  const latest = { language: 'zh-CN', theme: 'light' }
  vi.mocked(invoke).mockImplementationOnce(() => new Promise((resolve) => {
    finish = resolve
  })).mockResolvedValueOnce(latest)
  mocks.overview.mockResolvedValue(snapshot(false, 60))
  const wrapper = render()
  await flushPromises()
  mocks.listeners['settings:changed']({})
  await flushPromises()
  finish({ language: 'en-US', theme: 'dark' })
  await flushPromises()
  expect(vi.mocked(invoke).mock.calls).toEqual([['get_all_settings'], ['get_all_settings']])
  expect(loadLanguage).toHaveBeenCalledOnce()
  expect(loadLanguage).toHaveBeenCalledWith(latest)
  expect(document.documentElement.hasAttribute('data-theme')).toBe(false)
  wrapper.unmount()
})

it('refreshes immediately on restore without replacing newer countdowns', async () => {
  mocks.overview.mockResolvedValueOnce({ ...snapshot(false, 120), revision: 1 })
  const wrapper = render()
  await flushPromises()
  mocks.overview.mockResolvedValueOnce({ ...snapshot(false, 60), revision: 2 })
  mocks.listeners['main:shown']({})
  await flushPromises()
  expect(wrapper.get('.card').text()).toBe('false:60')
  mocks.listeners['reminders:state']({ payload: { ...snapshot(false, 119), revision: 1 } })
  await flushPromises()
  expect(wrapper.get('.card').text()).toBe('false:60')
  expect(mocks.overview).toHaveBeenCalledTimes(2)
  wrapper.unmount()
})

it('guards repeated create requests and keeps a failed form available to retry', async () => {
  mocks.overview.mockResolvedValue(snapshot(false, 60))
  let reject!: (reason: string) => void
  vi.mocked(createReminder).mockImplementationOnce(() => new Promise((_, fail) => {
    reject = fail
  }))
  const wrapper = render()
  await flushPromises()
  await wrapper.find('.header-button-primary').trigger('click')
  const form = wrapper.findComponent(AddReminderForm)
  form.vm.$emit('submit', { name: 'Custom' })
  form.vm.$emit('submit', { name: 'Custom' })
  await flushPromises()
  expect(createReminder).toHaveBeenCalledTimes(1)
  expect(form.attributes('pending')).toBe('true')
  reject('disk full')
  await flushPromises()
  expect(form.attributes('error')).toBe('feedback.failed')
  expect(wrapper.findComponent(AddReminderForm).exists()).toBe(true)
  vi.mocked(createReminder).mockResolvedValueOnce({} as any)
  form.vm.$emit('submit', { name: 'Custom' })
  await flushPromises()
  expect(createReminder).toHaveBeenCalledTimes(2)
  expect(wrapper.findComponent(AddReminderForm).exists()).toBe(false)
  wrapper.unmount()
})

it('shows a load failure instead of an empty list and allows retry', async () => {
  mocks.overview.mockRejectedValueOnce('offline').mockResolvedValue(snapshot(false, 60))
  const wrapper = render()
  await flushPromises()
  expect(wrapper.find('[role="alert"]').text()).toContain('feedback.failed')
  expect(wrapper.find('.empty-state').exists()).toBe(false)
  await wrapper.find('[role="alert"] button').trigger('click')
  await flushPromises()
  expect(wrapper.find('.card').exists()).toBe(true)
  wrapper.unmount()
})

it('keeps the enabled state when a toggle fails and reports the failure', async () => {
  mocks.overview.mockResolvedValue(snapshot(false, 60))
  vi.mocked(toggleReminder).mockRejectedValueOnce('offline')
  const wrapper = render()
  await flushPromises()
  wrapper.findComponent({ name: 'ReminderCard' }).vm.$emit('toggle', 'one')
  await flushPromises()
  expect(wrapper.find('[role="alert"]').text()).toContain('feedback.failed')
  expect(wrapper.find('.card').text()).toBe('false:60')
  wrapper.unmount()
})
it('preserves the frozen countdown during pause and updates on resume', async () => {
  mocks.overview.mockResolvedValue(snapshot(true, 300))
  const wrapper = render()
  await flushPromises()
  expect(wrapper.find('.global-status').text()).toBe('reminder.paused')
  mocks.listeners['reminders:state']({ payload: { revision: 1, all_paused: true, countdowns: { one: 300 } } })
  await flushPromises()
  expect(wrapper.find('.card').text()).toBe('true:300')
  mocks.overview.mockResolvedValue(snapshot(false, 300))
  mocks.listeners['reminders:changed']({})
  await flushPromises()
  mocks.listeners['reminders:state']({ payload: { revision: 2, all_paused: false, countdowns: { one: 299 } } })
  await flushPromises()
  expect(wrapper.find('.card').text()).toBe('false:299')
  wrapper.unmount()
})
it('ignores an older overview that resolves after a pause update', async () => {
  let resolveOld!: (value: ReturnType<typeof snapshot>) => void
  mocks.overview.mockReturnValueOnce(new Promise((resolve) => {
    resolveOld = resolve
  }))
  const wrapper = render()
  await flushPromises()
  mocks.overview.mockResolvedValue(snapshot(true, 300))
  mocks.listeners['reminders:changed']({})
  await flushPromises()
  resolveOld(snapshot(false, 0))
  await flushPromises()
  expect(wrapper.find('.card').text()).toBe('true:300')
  wrapper.unmount()
})

it('replaces a stale countdown with authoritative state and rejects older state', async () => {
  mocks.overview.mockResolvedValue(snapshot(false, 1))
  const wrapper = render()
  await flushPromises()
  mocks.listeners['reminders:state']({ payload: { revision: 3, all_paused: false, countdowns: { one: 0 }, states: { one: { state: 'notifying' } } } })
  mocks.listeners['reminders:state']({ payload: { revision: 2, all_paused: false, countdowns: { one: 1 } } })
  await flushPromises()
  expect(wrapper.find('.card').text()).toBe('false:0')
  mocks.listeners['reminders:state']({ payload: { revision: 4, all_paused: false, countdowns: { one: 300 }, states: { one: { state: 'dnd' } }, suppression: { state: 'dnd', reason: 'temporary' } } })
  await flushPromises()
  expect(wrapper.find('.global-status').text()).toBe('settings.dnd')
  wrapper.unmount()
})
