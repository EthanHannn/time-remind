import type { Language } from '../i18n'
import type { MascotStyle } from '../utils/mascotStyles'
import type { NotificationAppearance } from '../utils/notificationAppearance'
import type { NotificationPaletteSetting } from '../utils/notificationPalette'
import type { NotificationSoundPreset } from '../utils/notificationSound'
import type { Reminder } from './reminder'

export interface ReminderLog {
  id: string
  reminder_id: string
  action: string
  triggered_at: string
  responded_at: string | null
}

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

export interface ExportData {
  version: string
  exported_at: string
  reminders: Reminder[]
  logs: ReminderLog[]
  settings: Record<string, string>
  frontend_settings?: FrontendSettings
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
}
