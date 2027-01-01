import type { Language } from '../i18n'
import type { MascotStyle } from '../utils/mascotStyles'
import type { NotificationAppearance } from '../utils/notificationAppearance'
import type { NotificationPaletteSetting } from '../utils/notificationPalette'
import type { NotificationSoundPreset } from '../utils/notificationSound'

export type ReminderMode = 'scientific' | 'focus'

export interface FrontendSettings {
  theme: 'light' | 'dark' | 'system'
  mascotStyle?: MascotStyle
  notificationAppearance?: NotificationAppearance
  notificationPalette?: NotificationPaletteSetting
  language?: Language
  reminderMode?: ReminderMode
  notificationDuration: number
  postponeOptions: number[]
  soundEnabled?: boolean
  soundPreset?: NotificationSoundPreset
  soundVolume?: number
}

export type ImportMode = 'replace' | 'merge'

export interface ImportResult {
  mode: ImportMode
  backup_path: string
  reminders_imported: number
  logs_imported: number
  settings_imported: number
  skipped_logs: number
  autostart_sync_failed: boolean
  refresh_failed: boolean
}
