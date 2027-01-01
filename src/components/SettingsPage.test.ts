// @vitest-environment jsdom
import { invoke } from '@tauri-apps/api/core'
import { confirm } from '@tauri-apps/plugin-dialog'
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { useI18n } from '../i18n'
import SettingsPage from './SettingsPage.vue'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/plugin-autostart', () => ({ isEnabled: vi.fn().mockResolvedValue(false), enable: vi.fn(), disable: vi.fn() }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ confirm: vi.fn() }))

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  localStorage.clear()
  vi.mocked(confirm).mockReset()
  vi.stubGlobal('matchMedia', vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  vi.mocked(invoke).mockReset().mockImplementation(async (command) => {
    if (command === 'get_all_settings')
      return { language: 'zh-CN', sound_volume: '0', dnd_enabled: 'true', dnd_start: '23:00', dnd_end: '07:00' }
    if (command === 'get_platform_capabilities')
      return { supportsAutostart: true, supportsSilentStart: true, supportsFullscreenDetection: true }
    return undefined
  })
})
afterEach(() => {
  vi.useRealTimers()
})

function renderSettings() {
  return mount(SettingsPage, { global: { stubs: { LanguageSelect: true, MascotStyleSettings: true, NotificationAppearanceSettings: true } } })
}

it.each([false, true])('preserves preferences when platform support is absent or unknown (failed: %s)', async (failed) => {
  let unavailable = true
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === 'get_all_settings')
      return { language: 'zh-CN', auto_start: 'true', silent_start: 'true', fullscreen_detection_enabled: 'true' }
    if (command === 'get_platform_capabilities') {
      if (failed && unavailable)
        throw new Error('offline')
      return { supportsAutostart: false, supportsSilentStart: false, supportsFullscreenDetection: !unavailable }
    }
  })
  const wrapper = renderSettings()
  await flushPromises()
  await wrapper.findAll('.settings-tab')[2]!.trigger('click')
  const fullscreen = wrapper.get('.settings-panel:last-child .setting-row:not(.setting-card) input[type="checkbox"]')
  expect(fullscreen.attributes('disabled')).toBeDefined()
  if (failed) {
    unavailable = false
    await wrapper.get('[role="alert"] button').trigger('click')
    await flushPromises()
    expect(fullscreen.attributes('disabled')).toBeUndefined()
    expect((fullscreen.element as HTMLInputElement).checked).toBe(true)
  }
  await vi.advanceTimersByTimeAsync(400)
  expect(vi.mocked(invoke).mock.calls.filter(([name]) => name.startsWith('save_setting'))).toEqual([])
  wrapper.unmount()
})

it.each([true, false])('discards an empty time on disable or close, preserving other preferences (disable: %s)', async (disable) => {
  const wrapper = renderSettings()
  await flushPromises()
  await wrapper.findAll('.settings-tab')[1]!.trigger('click')
  const start = wrapper.findAll('input[type="time"]')[0]!
  await start.setValue('')
  await vi.advanceTimersByTimeAsync(400)
  expect(start.attributes('aria-invalid')).toBe('true')
  if (disable)
    await wrapper.get('.settings-panel:nth-child(2) .setting-section:last-child input[type="checkbox"]').setValue(false)
  await wrapper.findAll('.theme-button')[1]!.trigger('click')
  await wrapper.get('.close-button').trigger('click')
  await flushPromises()
  const writes = vi.mocked(invoke).mock.calls.filter(([command]) => command === 'save_settings')
  expect(writes).toHaveLength(1)
  expect(writes[0]![1]).toMatchObject({ settings: { theme: 'dark' } })
  if (disable)
    expect(writes[0]![1]).toMatchObject({ settings: { dnd_enabled: 'false', dnd_start: '23:00', dnd_end: '07:00' } })
  expect(wrapper.emitted('close')).toHaveLength(1)
  wrapper.unmount()
})

it('retries a failed valid do-not-disturb update after correcting a draft', async () => {
  const wrapper = renderSettings()
  await flushPromises()
  await wrapper.findAll('.settings-tab')[1]!.trigger('click')
  const start = wrapper.findAll('input[type="time"]')[0]!
  await start.setValue('')
  await start.setValue('21:45')
  vi.mocked(invoke).mockRejectedValueOnce('disk full')
  await wrapper.get('.close-button').trigger('click')
  await flushPromises()
  expect(wrapper.emitted('close')).toBeUndefined()
  await wrapper.get('[role="alert"] button').trigger('click')
  await flushPromises()
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  expect(invoke).toHaveBeenLastCalledWith('save_settings', { settings: { dnd_enabled: 'true', dnd_start: '21:45', dnd_end: '07:00' } })
  wrapper.unmount()
})

it('excludes a former standing preset whose type was changed', async () => {
  const original = vi.mocked(invoke).getMockImplementation()!
  vi.mocked(invoke).mockImplementation((command, args, options) => command === 'get_reminders'
    ? Promise.resolve([{ id: 'default-stand', reminder_type: 'custom', enabled: true }])
    : original(command, args, options))
  const wrapper = renderSettings()
  await flushPromises()
  expect((wrapper.get('.rhythm-standing-row input').element as HTMLInputElement).checked).toBe(false)
  wrapper.unmount()
})

it('does not save while loading and reports a failed batch with a working retry', async () => {
  const wrapper = mount(SettingsPage, { global: { stubs: { LanguageSelect: true, MascotStyleSettings: true, NotificationAppearanceSettings: true } } })
  await flushPromises()
  await vi.advanceTimersByTimeAsync(400)
  expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === 'save_settings')).toHaveLength(0)
  vi.mocked(invoke).mockRejectedValueOnce('disk full')
  await wrapper.findAll('.theme-button')[1]!.trigger('click')
  await vi.advanceTimersByTimeAsync(400)
  await flushPromises()
  expect(wrapper.find('[role="alert"]').text()).toContain(useI18n().t('operations.unexpected'))
  vi.mocked(invoke).mockResolvedValueOnce(undefined)
  await wrapper.find('[role="alert"] button').trigger('click')
  await flushPromises()
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  const saves = vi.mocked(invoke).mock.calls.filter(([name]) => name === 'save_settings')
  expect(saves).toHaveLength(2)
  expect(saves[1]![1]).toMatchObject({ settings: { theme: 'dark', sound_volume: '0' } })
  wrapper.unmount()
})

it('flushes pending settings before export and prevents concurrent import or close', async () => {
  let finish!: () => void
  const original = vi.mocked(invoke).getMockImplementation()!
  vi.mocked(invoke).mockImplementation((command, args, options) => {
    if (command === 'save_settings') {
      return new Promise<void>((resolve) => {
        finish = resolve
      })
    }
    if (command === 'export_data')
      return Promise.resolve(true)
    return original(command, args, options)
  })
  const wrapper = renderSettings()
  await flushPromises()
  await wrapper.findAll('.theme-button')[1]!.trigger('click')
  await wrapper.findAll('.settings-tab')[2]!.trigger('click')
  const buttons = wrapper.findAll('.data-actions .data-button')
  await buttons[0]!.trigger('click')
  await buttons[1]!.trigger('click')
  await wrapper.get('.close-button').trigger('click')
  expect(wrapper.emitted('close')).toBeUndefined()
  expect(confirm).not.toHaveBeenCalled()
  expect(vi.mocked(invoke).mock.calls.some(([name]) => name === 'export_data')).toBe(false)
  finish()
  await flushPromises()
  expect(invoke).toHaveBeenCalledWith('export_data')
  expect(wrapper.get('[role="status"]').text()).toContain(useI18n().t('settings.exportSuccess'))
  wrapper.unmount()
})

it.each(['export_data', 'import_data'])('cancels %s without changing cached data or reporting success', async (command) => {
  vi.mocked(confirm).mockResolvedValue(true)
  const wrapper = renderSettings()
  await flushPromises()
  localStorage.setItem('app-settings', '{}')
  await wrapper.findAll('.settings-tab')[2]!.trigger('click')
  const button = wrapper.findAll('.data-actions .data-button')[command === 'export_data' ? 0 : 1]!
  vi.mocked(invoke).mockResolvedValueOnce(command === 'export_data' ? false : null)
  await button.trigger('click')
  await flushPromises()
  expect(vi.mocked(invoke).mock.lastCall?.[0]).toBe(command)
  expect(localStorage.getItem('app-settings')).toBe('{}')
  expect(wrapper.find('.message').exists()).toBe(false)
  expect(button.attributes('disabled')).toBeUndefined()
  wrapper.unmount()
})

it('explains startup changes and stops before file selection when confirmation is declined', async () => {
  vi.mocked(confirm).mockResolvedValue(false)
  const wrapper = renderSettings()
  await flushPromises()
  await wrapper.findAll('.data-actions .data-button')[1]!.trigger('click')
  await flushPromises()
  expect(confirm).toHaveBeenCalledWith(expect.stringContaining(useI18n().t('operations.importStartup')), expect.anything())
  expect(vi.mocked(invoke).mock.calls.some(([name]) => name === 'import_data')).toBe(false)
  wrapper.unmount()
})

it('keeps cached settings on failed merge and allows another change afterwards', async () => {
  vi.mocked(confirm).mockResolvedValue(true)
  const original = vi.mocked(invoke).getMockImplementation()!
  vi.mocked(invoke).mockImplementation((command, args, options) => {
    if (command === 'import_data')
      return Promise.reject(new Error('disk full'))
    return original(command, args, options)
  })
  const wrapper = renderSettings()
  await flushPromises()
  localStorage.setItem('app-settings', '{"theme":"light"}')
  await wrapper.findAll('.settings-tab')[2]!.trigger('click')
  await wrapper.findAll('.mode-button')[1]!.trigger('click')
  await wrapper.findAll('.data-actions .data-button')[1]!.trigger('click')
  await flushPromises()
  expect(invoke).toHaveBeenCalledWith('import_data', { mode: 'merge' })
  expect(localStorage.getItem('app-settings')).toBe('{"theme":"light"}')
  expect(wrapper.get('[role="alert"]').text()).toContain(useI18n().t('operations.unexpected'))
  await wrapper.findAll('.settings-tab')[0]!.trigger('click')
  await wrapper.findAll('.theme-button')[1]!.trigger('click')
  await vi.advanceTimersByTimeAsync(400)
  expect(invoke).toHaveBeenLastCalledWith('save_settings', { settings: expect.objectContaining({ theme: 'dark' }) })
  wrapper.unmount()
})

it.each([false, true])('renders structured import feedback with an explicit warning state (%s)', async (warning) => {
  vi.mocked(confirm).mockResolvedValue(true)
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === 'get_all_settings')
      return { language: 'en-US' }
    if (command === 'get_platform_capabilities')
      return { supportsAutostart: true, supportsSilentStart: true, supportsFullscreenDetection: true }
    if (command === 'import_data')
      return { mode: 'replace', reminders_imported: 1, logs_imported: 2, settings_imported: 3, skipped_logs: 4, backup_path: 'before-import.json', autostart_sync_failed: warning }
  })
  const wrapper = mount(SettingsPage, { global: { stubs: { LanguageSelect: true, MascotStyleSettings: true, NotificationAppearanceSettings: true } } })
  await flushPromises()
  await wrapper.findAll('.data-actions .data-button')[1]!.trigger('click')
  await flushPromises()
  expect(confirm).toHaveBeenCalled()
  expect(invoke).toHaveBeenCalledWith('import_data', { mode: 'replace' })
  const message = wrapper.find('.message')
  expect(message.text()).toContain('Reminders: 1; logs: 2; settings: 3; skipped logs: 4')
  expect(message.text()).toContain('before-import.json')
  expect(message.classes().includes('message-error')).toBe(warning)
  expect(message.attributes('role')).toBe(warning ? 'alert' : 'status')
  wrapper.unmount()
})

it('rejects malformed backup JSON with a localized message before importing', async () => {
  vi.mocked(confirm).mockResolvedValue(true)
  const wrapper = renderSettings()
  await flushPromises()
  vi.mocked(invoke).mockRejectedValueOnce('time-remind:{"code":"invalidBackup","params":{}}')
  await wrapper.findAll('.data-actions .data-button')[1]!.trigger('click')
  await flushPromises()
  expect(wrapper.find('[role="alert"]').text()).toContain(useI18n().t('operations.invalidBackup'))
  expect(vi.mocked(invoke).mock.calls.some(([command]) => command === 'read_file')).toBe(false)
  wrapper.unmount()
})

it.each(['cache', 'event', 'reload', 'reminders'])('preserves the import receipt if %s fails after commit', async (source) => {
  vi.mocked(confirm).mockResolvedValue(true)
  const wrapper = renderSettings()
  await flushPromises()
  const cache = vi.spyOn(Storage.prototype, 'removeItem')
  if (source === 'cache')
    cache.mockImplementationOnce(() => { throw new Error('disabled') })
  try {
    vi.mocked(invoke).mockResolvedValueOnce({ mode: 'replace', reminders_imported: 1, logs_imported: 2, settings_imported: 3, skipped_logs: 4, backup_path: 'before.json', refresh_failed: source === 'event' })
    if (source === 'reload')
      vi.mocked(invoke).mockRejectedValueOnce('unavailable')
    if (source === 'reminders')
      vi.mocked(invoke).mockResolvedValueOnce({ language: 'zh-CN' }).mockRejectedValueOnce('unavailable')
    await wrapper.findAll('.data-actions .data-button')[1]!.trigger('click')
    await flushPromises()
    const receipt = wrapper.get('.transfer-feedback')
    expect(receipt.text()).toContain('before.json')
    expect(receipt.element.closest('[inert], [role="tabpanel"]')).toBeNull()
    if (source === 'reload' || source === 'reminders') {
      await wrapper.get('.save-error-banner button').trigger('click')
      await flushPromises()
      expect(wrapper.find('.save-error-banner').exists()).toBe(false)
    }
    expect(wrapper.text()).toContain(useI18n().t('operations.importRefresh'))
    expect(vi.mocked(invoke).mock.calls.filter(([name]) => name === 'import_data')).toHaveLength(1)
  }
  finally {
    cache.mockRestore()
    wrapper.unmount()
  }
})

it('switches between the three settings tabs cleanly', async () => {
  const wrapper = mount(SettingsPage, { global: { stubs: { LanguageSelect: true, MascotStyleSettings: true, NotificationAppearanceSettings: true } } })
  await flushPromises()
  const tabs = wrapper.findAll('.settings-tab')
  const panels = wrapper.findAll('.settings-panel')
  expect(tabs).toHaveLength(3)
  expect(tabs[0]!.attributes('aria-selected')).toBe('true')
  expect((panels[0]!.element as HTMLElement).style.display).not.toBe('none')
  expect((panels[1]!.element as HTMLElement).style.display).toBe('none')

  await tabs[1]!.trigger('click')
  expect(tabs[1]!.attributes('aria-selected')).toBe('true')
  expect((panels[0]!.element as HTMLElement).style.display).toBe('none')
  expect((panels[1]!.element as HTMLElement).style.display).not.toBe('none')

  await tabs[2]!.trigger('click')
  expect(tabs[2]!.attributes('aria-selected')).toBe('true')
  expect((panels[2]!.element as HTMLElement).style.display).not.toBe('none')
  wrapper.unmount()
})

it('switches rhythm modes, toggles standing desk reminder, and restores defaults after confirmation', async () => {
  vi.mocked(confirm).mockResolvedValue(true)
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === 'get_all_settings')
      return { language: 'zh-CN', reminder_mode: 'scientific' }
    if (command === 'get_reminders')
      return [{ id: 'default-stand', reminder_type: 'stand', enabled: false }]
    if (command === 'get_platform_capabilities')
      return { supportsAutostart: true, supportsSilentStart: true, supportsFullscreenDetection: true }
    if (command === 'apply_reminder_mode')
      return [{ id: 'default-stand', reminder_type: 'stand', enabled: false }]
    if (command === 'set_standing_reminder_enabled')
      return { id: 'default-stand', reminder_type: 'stand', enabled: true }
    if (command === 'reset_default_reminders')
      return [{ id: 'default-stand', reminder_type: 'stand', enabled: true }]
    return undefined
  })

  const wrapper = mount(SettingsPage, { global: { stubs: { LanguageSelect: true, MascotStyleSettings: true, NotificationAppearanceSettings: true } } })
  await flushPromises()
  await wrapper.findAll('.settings-tab')[1]!.trigger('click')

  const modeCards = wrapper.findAll('.rhythm-mode-card')
  expect(modeCards).toHaveLength(2)
  expect(modeCards[0]!.attributes('aria-checked')).toBe('true')
  await modeCards[1]!.trigger('click')
  await flushPromises()
  expect(invoke).toHaveBeenCalledWith('apply_reminder_mode', { mode: 'focus' })
  expect(modeCards[1]!.attributes('aria-checked')).toBe('true')

  const standingCheckbox = wrapper.get('.rhythm-standing-row input[type="checkbox"]')
  await standingCheckbox.setValue(true)
  await flushPromises()
  expect(invoke).toHaveBeenCalledWith('set_standing_reminder_enabled', { enabled: true })

  await wrapper.get('.reset-defaults-button').trigger('click')
  await flushPromises()
  expect(confirm).toHaveBeenCalled()
  expect(invoke).toHaveBeenCalledWith('reset_default_reminders', { mode: 'focus' })
  expect(wrapper.get('.preset-feedback').text()).toContain(useI18n().t('presets.resetDefaultsSuccess'))
  wrapper.unmount()
})
