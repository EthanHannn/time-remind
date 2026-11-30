import { describe, expect, it } from 'vitest'
import {
  applyDownloadSection,
  classifyAsset,
  END_MARKER,
  formatBytes,
  renderDownloadSection,
  START_MARKER,
} from './release-downloads-table.mjs'

describe('release-downloads-table', () => {
  it('formats byte sizes cleanly', () => {
    expect(formatBytes(0)).toBe('')
    expect(formatBytes(512)).toBe('512 B')
    expect(formatBytes(2048)).toBe('2 KB')
    expect(formatBytes(6059578)).toBe('5.8 MB')
  })

  it('classifies real release assets and ignores updater signatures', () => {
    expect(classifyAsset({
      name: 'Time-Remind_0.1.12_windows_x64_nsis.exe',
      browser_download_url: 'https://example.com/win.exe',
      size: 4826451,
    })).toMatchObject({
      kind: 'download',
      platform: 'windows',
      arch: 'x64',
      rowKey: 'windows:x64',
      secondary: false,
    })

    expect(classifyAsset({
      name: 'Time-Remind_0.1.12_darwin_x64_app.app.tar.gz',
      browser_download_url: 'https://example.com/mac.app.tar.gz',
      size: 6328294,
    })).toMatchObject({
      kind: 'download',
      platform: 'macos',
      arch: 'x64',
      secondary: true,
    })

    expect(classifyAsset({
      name: 'SHA256SUMS.txt',
      browser_download_url: 'https://example.com/SHA256SUMS.txt',
      size: 1095,
    })).toMatchObject({
      kind: 'checksum',
      name: 'SHA256SUMS.txt',
    })

    expect(classifyAsset({
      name: 'Time-Remind_0.1.12_darwin_x64_app.app.tar.gz.sig',
      browser_download_url: 'https://example.com/mac.sig',
      size: 128,
    })).toBeNull()
  })

  it('renders an ordered Markdown download table and omits macOS updater tarballs when DMG exists', () => {
    const assets = [
      {
        name: 'SHA256SUMS.txt',
        browser_download_url: 'https://example.com/SHA256SUMS.txt',
        size: 1095,
      },
      {
        name: 'Time-Remind_0.1.12_linux_amd64_appimage.AppImage',
        browser_download_url: 'https://example.com/linux-x64.AppImage',
        size: 83151352,
      },
      {
        name: 'Time-Remind_0.1.12_linux_amd64_deb.deb',
        browser_download_url: 'https://example.com/linux-x64.deb',
        size: 7595376,
      },
      {
        name: 'Time-Remind_0.1.12_darwin_x64_app.app.tar.gz',
        browser_download_url: 'https://example.com/mac-x64.app.tar.gz',
        size: 6328294,
      },
      {
        name: 'Time-Remind_0.1.12_darwin_x64_dmg.dmg',
        browser_download_url: 'https://example.com/mac-x64.dmg',
        size: 6567142,
      },
      {
        name: 'Time-Remind_0.1.12_macOS_aarch64_app.zip',
        browser_download_url: 'https://example.com/mac-arm64.zip',
        size: 6166434,
      },
      {
        name: 'Time.Remind_0.1.12_aarch64.dmg',
        browser_download_url: 'https://example.com/mac-arm64.dmg',
        size: 6375529,
      },
      {
        name: 'Time-Remind_0.1.12_windows_x64_nsis.exe',
        browser_download_url: 'https://example.com/win-x64.exe',
        size: 4826451,
      },
    ]

    const section = renderDownloadSection(assets)
    expect(section).toContain(START_MARKER)
    expect(section).toContain(END_MARKER)
    expect(section).not.toContain('mac-x64.app.tar.gz')
    expect(section).toContain('> Checksums: [SHA256SUMS.txt](https://example.com/SHA256SUMS.txt)')

    const winIndex = section.indexOf('| **Windows** | x64')
    const macArmIndex = section.indexOf('| **macOS** | Apple Silicon')
    const macIntelIndex = section.indexOf('| **macOS** | Intel')
    const linuxIndex = section.indexOf('| **Linux** | x64')

    expect(winIndex).toBeGreaterThan(-1)
    expect(macArmIndex).toBeGreaterThan(winIndex)
    expect(macIntelIndex).toBeGreaterThan(macArmIndex)
    expect(linuxIndex).toBeGreaterThan(macIntelIndex)
    expect(section).toContain('[Installer `.dmg`](https://example.com/mac-arm64.dmg) (6.1 MB) · [App Bundle `.zip`](https://example.com/mac-arm64.zip) (5.9 MB)')
    expect(section).toContain('[Debian/Ubuntu `.deb`](https://example.com/linux-x64.deb) (7.2 MB) · [`.AppImage`](https://example.com/linux-x64.AppImage) (79.3 MB)')
  })

  it('prepends the section at the top and refreshes idempotently on re-runs', () => {
    const initialBody = '### Added\n\n- Standing desk reminder.'
    const sectionV1 = `${START_MARKER}\n### Downloads\n\nv1\n${END_MARKER}`
    const sectionV2 = `${START_MARKER}\n### Downloads\n\nv2\n${END_MARKER}`

    const once = applyDownloadSection(initialBody, sectionV1)
    expect(once).toBe(`${sectionV1}\n\n${initialBody}`)

    const twice = applyDownloadSection(once, sectionV1)
    expect(twice).toBe(once)

    const updated = applyDownloadSection(once, sectionV2)
    expect(updated).toBe(`${sectionV2}\n\n${initialBody}`)
  })

  it('leaves body untouched when there are no downloadable assets', () => {
    expect(renderDownloadSection([])).toBe('')
    expect(applyDownloadSection('### Notes', '')).toBe('### Notes')
  })
})
