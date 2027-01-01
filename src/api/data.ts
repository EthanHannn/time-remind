import type { ImportMode, ImportResult } from '../types/data'
import { invoke } from '@tauri-apps/api/core'

// 路径和文件内容留在原生端，取消操作分别返回 false 和 null。
export function exportData(): Promise<boolean> {
  return invoke('export_data')
}

export function importData(mode: ImportMode): Promise<ImportResult | null> {
  return invoke('import_data', { mode })
}
