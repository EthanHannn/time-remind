import { readdirSync, readFileSync } from 'node:fs'
import { expect, it } from 'vitest'

function readConfig(path) {
  return JSON.parse(readFileSync(new URL(`../src-tauri/${path}`, import.meta.url), 'utf8'))
}

const groups = new Map(readConfig('permissions/windows.json').permission.map(item => [item.identifier, item.commands.allow]))
const capabilities = readdirSync(new URL('../src-tauri/capabilities/', import.meta.url)).filter(name => name.endsWith('.json')).map(name => readConfig(`capabilities/${name}`))

function grants(label) {
  return capabilities.filter(item => item.windows.includes(label)).flatMap(item => item.permissions.flatMap(key => groups.get(key) ?? key))
}

it('keeps backup, startup and reminder management in the main window', () => {
  expect(capabilities.every(item => !item.remote && item.windows.length === 1 && !item.windows[0].includes('*'))).toBe(true)
  const main = grants('main')
  expect(main).toEqual(expect.arrayContaining(['import_data', 'export_data', 'save_settings', 'autostart:allow-enable', 'dialog:allow-message']))
  expect(main).not.toContain('respond_reminder')
  for (const label of ['main', 'notification', 'notification-preview']) {
    for (const command of ['write_file', 'read_file', 'cleanup_old_logs', 'opener:default', 'dialog:allow-save', 'dialog:allow-open', 'core:default'])
      expect(grants(label)).not.toContain(command)
  }
})

it('separates the preview from the live notification queue', () => {
  const display = ['core:event:allow-listen', 'core:event:allow-unlisten', 'resize_notification_window']
  expect(grants('notification-preview').sort()).toEqual([...display, 'core:window:allow-hide', 'get_notification_preview'].sort())
  expect(grants('notification').sort()).toEqual([...display, 'get_reminders', 'get_all_settings', 'get_action_progress', 'get_current_notification', 'respond_reminder', 'postpone_reminder', 'release_notification'].sort())
})
