import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { buildSnapshot, pickAsset } from './site-releases.mjs'

function asset(name, fields = {}) {
  return { name, state: 'uploaded', browser_download_url: `https://example.org/${name}`, size: 1024, ...fields }
}

function release(patch, fields = {}) {
  return {
    tag_name: `v0.1.${patch}`,
    published_at: `2026-11-${patch}T10:00:00Z`,
    assets: [asset(`Time-Remind_0.1.${patch}_windows_x64_nsis.exe`)],
    ...fields,
  }
}

describe('官网发行快照', () => {
  it('按公开时间选取最新版本，保留预发布标志，排除草稿与非版本标签', () => {
    const snapshot = buildSnapshot([
      release(11),
      release(13, { draft: true }),
      release(12, { prerelease: true }),
      release(14, { published_at: null }),
      release(15, { tag_name: 'test' }),
    ])
    expect(snapshot.releases.map(r => r.tag)).toEqual(['v0.1.12', 'v0.1.11'])
    expect(snapshot.latest.prerelease).toBe(true)
  })

  it('缺少已上传的主安装包时使用此前可用的版本', () => {
    const snapshot = buildSnapshot([
      release(12, { assets: [asset('windows_x64.exe', { size: 0 })] }),
      release(13, { assets: [asset('windows_x64.exe', { state: 'starter' })] }),
      release(14, { assets: [asset('windows_arm64.exe')] }),
      release(11),
    ])
    expect(snapshot.latest.tag).toBe('v0.1.11')
    expect(() => buildSnapshot([])).toThrow(/installer/)
  })

  it('忽略更新归档，选择匹配平台与架构的安装包', () => {
    const names = ['windows_arm64_nsis.exe', 'windows_x64_nsis.exe', 'darwin_x64_app.app.tar.gz', 'macOS_aarch64_app.zip', 'linux_amd64_deb.deb', 'SHA256SUMS.txt']
    const { assets } = buildSnapshot([release(14, { assets: names.map(name => asset(name)) })]).latest
    expect(assets).toHaveLength(4)
    expect(pickAsset(assets, 'windows').name).toBe(names[1])
    expect(pickAsset(assets, 'macos').name).toBe(names[3])
    expect(pickAsset(assets, 'linux').name).toBe(names[4])
  })

  it.each(['index.html', 'en/index.html'])('%s 的标题与下载链接来自同一份快照', (page) => {
    const { latest } = JSON.parse(readFileSync(new URL('../site/data/releases.json', import.meta.url), 'utf8'))
    const html = readFileSync(new URL(`../site/${page}`, import.meta.url), 'utf8')
    const label = latest.version + (latest.prerelease ? ' Beta' : '')
    expect(html).toContain(`<span data-site-version>${label}</span>`)
    expect(html).toContain(`<strong>v${label}</strong>`)
    const links = [...html.matchAll(/class="dl-card" href="([^"]+)" data-platform="(\w+)"/g)]
    expect(links.map(match => match[2])).toEqual(['windows', 'macos', 'linux'].filter(platform => pickAsset(latest.assets, platform)))
    for (const [, url, platform] of links)
      expect(url).toBe(pickAsset(latest.assets, platform).url)
  })
})
