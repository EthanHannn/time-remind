import type { Ref } from 'vue'
import type { ImportMode } from '../types/data'
import { confirm } from '@tauri-apps/plugin-dialog'
import { computed, shallowRef } from 'vue'
import { exportData, importData } from '../api/data'
import { useI18n } from '../i18n'

interface BackupOptions {
  settingsLoaded: Ref<boolean>
  loadFailed: Readonly<Ref<boolean>>
  flush: () => Promise<void>
  reload: () => Promise<boolean>
  notify: (message: string, error?: boolean) => void
}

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
      if (await exportData())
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
      const prompt = t(mode === 'replace' ? 'settings.importConfirmReplace' : 'settings.importConfirmMerge')
      const confirmed = await confirm([prompt, t('operations.importStartup')].join('\n\n'), {
        title: t('settings.importConfirmTitle'),
        okLabel: t('settings.importConfirmOk'),
        cancelLabel: t('common.cancel'),
      })
      if (!confirmed)
        return
      // 从选择文件到回读结束期间暂停自动保存，避免旧设置覆盖新数据。
      settingsLoaded.value = false
      const result = await importData(mode)
      if (!result)
        return

      // 已经提交，清缓存或刷新失败都不能提示用户重新执行导入。
      let refreshFailed = result.refresh_failed
      try {
        localStorage.removeItem('app-settings')
        if (mode === 'replace')
          localStorage.removeItem('app-language')
      }
      catch {
        refreshFailed = true
      }
      try {
        if (!await reload())
          refreshFailed = true
      }
      catch {
        refreshFailed = true
      }
      const summary = t('operations.importSummary', {
        mode: t(result.mode === 'replace' ? 'settings.replaceImport' : 'settings.mergeImport'),
        reminders: result.reminders_imported,
        logs: result.logs_imported,
        settings: result.settings_imported,
        skipped: result.skipped_logs,
        path: `\u2068${result.backup_path}\u2069`,
      })
      const notices = [summary]
      if (result.autostart_sync_failed)
        notices.push(t('operations.autostartSyncFailed'))
      if (refreshFailed)
        notices.push(t('operations.importRefresh'))
      notify(notices.join(' '), notices.length > 1)
    }
    catch (error) {
      notify(t('settings.importFailed', { error: formatError(error) }), true)
    }
    finally {
      settingsLoaded.value = !loadFailed.value
      importing.value = false
    }
  }

  return { exporting, importing, importMode, importModeDescription, importRiskLabel, handleExport, handleImport }
}
