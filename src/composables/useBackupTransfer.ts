import type { Ref } from 'vue'
import type { ExportData, ImportMode } from '../types/data'
import { confirm, open, save } from '@tauri-apps/plugin-dialog'
import { computed, shallowRef } from 'vue'
import { exportData, importData, readTextFile, writeTextFile } from '../api/data'
import { useI18n } from '../i18n'

interface BackupOptions {
  settingsLoaded: Ref<boolean>
  loadFailed: Readonly<Ref<boolean>>
  flush: () => Promise<void>
  reload: () => Promise<boolean>
  notify: (message: string, error?: boolean) => void
}

const filters = [{ name: 'JSON', extensions: ['json'] }]

export function useBackupTransfer({ settingsLoaded, loadFailed, flush, reload, notify }: BackupOptions) {
  const { t, formatError } = useI18n()
  const exporting = shallowRef(false)
  const importing = shallowRef(false)
  const importMode = shallowRef<ImportMode>('replace')
  const importModeDescription = computed(() => t(importMode.value === 'replace' ? 'settings.replaceDescription' : 'settings.mergeDescription'))
  const importRiskLabel = computed(() => t(importMode.value === 'replace' ? 'settings.replaceRisk' : 'settings.mergeRisk'))

  async function handleExport() {
    if (exporting.value || importing.value)
      return
    exporting.value = true
    notify('')
    try {
      await flush()
      const content = JSON.stringify(await exportData(), null, 2)
      const filePath = await save({ defaultPath: 'time-remind-backup.json', filters })
      if (!filePath)
        return
      await writeTextFile(filePath, content)
      notify(t('settings.exportSuccess'))
    }
    catch (error) {
      notify(t('settings.exportFailed', { error: formatError(error) }), true)
    }
    finally {
      exporting.value = false
    }
  }

  async function handleImport() {
    if (importing.value || exporting.value)
      return
    importing.value = true
    notify('')
    const mode = importMode.value
    try {
      await flush()
      const confirmed = await confirm(t(mode === 'replace' ? 'settings.importConfirmReplace' : 'settings.importConfirmMerge'), {
        title: t('settings.importConfirmTitle'),
        okLabel: t('settings.importConfirmOk'),
        cancelLabel: t('common.cancel'),
      })
      if (!confirmed)
        return
      const filePath = await open({ multiple: false, filters })
      if (!filePath)
        return

      const data = JSON.parse(await readTextFile(filePath)) as ExportData
      // 从落库到回读结束期间暂停自动保存，避免旧设置覆盖新导入的数据。
      settingsLoaded.value = false
      const result = await importData(data, mode)
      localStorage.removeItem('app-settings')
      if (mode === 'replace')
        localStorage.removeItem('app-language')
      await reload()
      const summary = t('operations.importSummary', {
        mode: t(result.mode === 'replace' ? 'settings.replaceImport' : 'settings.mergeImport'),
        reminders: result.reminders_imported,
        logs: result.logs_imported,
        settings: result.settings_imported,
        skipped: result.skipped_logs,
        path: `\u2068${result.backup_path}\u2069`,
      })
      const warning = result.autostart_sync_failed
      notify(warning ? `${summary} ${t('operations.autostartSyncFailed')}` : summary, warning)
    }
    catch (error) {
      notify(t('settings.importFailed', { error: error instanceof SyntaxError ? t('operations.invalidBackup') : formatError(error) }), true)
    }
    finally {
      settingsLoaded.value = !loadFailed.value
      importing.value = false
    }
  }

  return { exporting, importing, importMode, importModeDescription, importRiskLabel, handleExport, handleImport }
}
