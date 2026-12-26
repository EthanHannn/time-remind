#!/usr/bin/env node
import { cp, mkdir, readFile, writeFile } from 'node:fs/promises'
import { dirname, resolve } from 'node:path'
// 生成中英文下载卡片、历史版本和静态快照。--offline 复用本地快照。
import process from 'node:process'
import { fileURLToPath, pathToFileURL } from 'node:url'

const HERE = dirname(fileURLToPath(import.meta.url))
const ROOT = resolve(HERE, '..')
const SITE = resolve(ROOT, 'site')
const DATA_DIR = resolve(SITE, 'data')
const DATA_FILE = resolve(DATA_DIR, 'releases.json')

const REPO = process.env.SITE_REPO || 'EthanHannn/time-remind'
const REPO_URL = `https://github.com/${REPO}`
const OFFLINE = process.argv.includes('--offline')
const TOKEN = process.env.GITHUB_TOKEN || process.env.GH_TOKEN || ''

// 快照和页面分别保留最近的 12 版与 6 版。
const KEEP = 12
const HISTORY = 6

const PLATFORM_LABEL = {
  windows: 'Windows',
  macos: 'macOS',
  linux: 'Linux',
}

const ICONS = {
  windows: '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M3 5.5l7.4-1v7H3v-6zm0 13l7.4 1v-7H3v6zm8.6 1.2L21 21V12.5h-9.4v7.2zM11.6 4.3v7.2H21V3l-9.4 1.3z"/></svg>',
  macos: '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M16.4 12.7c0-2.4 2-3.6 2.1-3.6-1.1-1.7-2.9-1.9-3.5-1.9-1.5-.2-2.8.9-3.6.9-.8 0-1.9-.9-3.1-.9-1.6 0-3.1.9-3.9 2.4-1.7 2.9-.4 7.2 1.2 9.5.8 1.2 1.8 2.5 3 2.4 1.2 0 1.7-.8 3.1-.8 1.4 0 1.9.8 3.1.8 1.3 0 2.1-1.2 2.9-2.4.9-1.3 1.3-2.6 1.3-2.7-.1 0-3-.9-3-3.7zM14 5.1c.6-.8 1.1-1.9 1-3-.9 0-2 .6-2.7 1.4-.6.7-1.1 1.8-1 2.9 1 .1 2-.5 2.7-1.3z"/></svg>',
  linux: '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M12 2c-1.9 0-3.2 1.6-3.2 3.7 0 1.1.2 2 .2 3-.3.9-1.3 2-1.9 3.2-.7 1.4-.4 2.4-1 3.6-.4.8-1 1.4-1 2.1 0 .6.4 1 .9 1.3.6.4 1.2.3 1.7.9.4.5.6 1.2 1.5 1.7.7.4 1.8.5 2.7.5s1.9-.1 2.6-.5c.9-.5 1.1-1.2 1.5-1.7.5-.6 1.1-.5 1.7-.9.5-.3.9-.7.9-1.3 0-.7-.6-1.3-1-2.1-.6-1.2-.3-2.2-1-3.6-.6-1.2-1.6-2.3-1.9-3.2 0-1 .2-1.9.2-3C15.2 3.6 13.9 2 12 2zm0 1.6c1 0 1.6.9 1.6 2.1 0 .8-.1 1.5-.2 2.2h-2.8c-.1-.7-.2-1.4-.2-2.2 0-1.2.6-2.1 1.6-2.1zm-1.2 5.6h2.4c.3.5.6 1.1.7 1.6-.6.3-1.2.4-1.9.4s-1.3-.1-1.9-.4c.1-.5.4-1.1.7-1.6zm-2.1 4c.5 0 .9.5.9 1.1s-.4 1.1-.9 1.1-.9-.5-.9-1.1.4-1.1.9-1.1zm6.6 0c.5 0 .9.5.9 1.1s-.4 1.1-.9 1.1-.9-.5-.9-1.1.4-1.1.9-1.1z"/></svg>',
}

const HINT = {
  windows: 'Windows 10 / 11 · 双击安装，首次运行可能提示未知发布者',
  macos: 'macOS 社区预览 · 未签名，Gatekeeper 可能拦截',
  linux: 'Linux 社区预览 · 建议先看平台说明',
}

const HINT_EN = {
  windows: 'Windows 10 / 11 · run the installer; SmartScreen may warn once',
  macos: 'macOS community preview · unsigned, Gatekeeper may block it',
  linux: 'Linux community preview · read the platform notes first',
}

function platformOf(name) {
  const n = name.toLowerCase()
  if (n.endsWith('.exe') || n.endsWith('.msi'))
    return 'windows'
  if (n.endsWith('.dmg') || n.endsWith('.app.zip') || /(?:darwin|macos).*_app\.zip$/.test(n))
    return 'macos'
  if (n.endsWith('.deb') || n.endsWith('.appimage') || n.endsWith('.rpm'))
    return 'linux'
  return null
}

const X64 = /amd64|x86_64|x64/i
const ARM64 = /aarch64|arm64/i

function platformLabel(platform, name) {
  const label = PLATFORM_LABEL[platform]
  if (X64.test(name))
    return label + (platform === 'macos' ? ' · Intel x64' : ' · x64')
  if (ARM64.test(name))
    return label + (platform === 'macos' ? ' · Apple Silicon' : ' · ARM64')
  return label
}

// 主下载入口优先展示 x64，所有架构仍可从发行页获取。
function pickByArch(candidates) {
  return candidates.find(a => X64.test(a.name))
    || candidates.find(a => ARM64.test(a.name))
    || candidates[0]
}

function humanSize(bytes) {
  if (!bytes)
    return ''
  const mb = bytes / 1024 / 1024
  return mb >= 1 ? `${mb.toFixed(1)} MB` : `${(bytes / 1024).toFixed(0)} KB`
}

function formatDate(iso) {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime()))
    return ''
  return `${d.getUTCFullYear()}-${String(d.getUTCMonth() + 1).padStart(2, '0')}-${String(d.getUTCDate()).padStart(2, '0')}`
}

function esc(s) {
  return String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', '\'': '&#39;' }[c]))
}

export function pickAsset(assets, platform) {
  const pool = assets.filter(a => a.platform === platform)
  if (pool.length === 0)
    return null

  if (platform === 'windows') {
    return pickByArch(pool.filter(a => /_nsis\.exe$/i.test(a.name)))
      || pickByArch(pool.filter(a => /\.exe$/i.test(a.name)))
      || pickByArch(pool.filter(a => /\.msi$/i.test(a.name)))
  }
  if (platform === 'macos') {
    // 排除仅供更新程序使用的归档。
    return pickByArch(pool.filter(a => /\.dmg$/i.test(a.name)))
      || pickByArch(pool.filter(a => /\.app\.zip$/i.test(a.name)))
      || pickByArch(pool.filter(a => /\.zip$/i.test(a.name)))
  }
  if (platform === 'linux') {
    return pickByArch(pool.filter(a => /\.deb$/i.test(a.name)))
      || pickByArch(pool.filter(a => /\.appimage$/i.test(a.name)))
      || pickByArch(pool.filter(a => /\.rpm$/i.test(a.name)))
  }
  return pickByArch(pool)
}

function renderDownloads({ version, assets, prerelease }, dict) {
  const found = ['windows', 'macos', 'linux']
    .map(p => ({ platform: p, asset: pickAsset(assets, p) }))
    .filter(x => x.asset)

  const cards = found.map(({ platform, asset }) => {
    const size = humanSize(asset.size)
    return `          <a class="dl-card" href="${esc(asset.url)}" data-platform="${platform}">
            <span class="dl-card__icon">${ICONS[platform]}</span>
            <span class="dl-card__body">
              <span class="dl-card__platform">${platformLabel(platform, asset.name)}</span>
              <span class="dl-card__file">${esc(asset.name)}</span>
              <span class="dl-card__meta">${size ? `${size} · ` : ''}${esc(dict.hint[platform])}</span>
            </span>
            <span class="dl-card__cta">${esc(dict.download)}</span>
          </a>`
  }).join('\n')

  return `<!-- site:downloads:start -->
        <p class="dl-version">${esc(dict.current)} <strong>v${esc(version)}${prerelease ? ' Beta' : ''}</strong>${esc(dict.platforms(found.length))}</p>
${cards}
        <p class="dl-all"><a href="${REPO_URL}/releases" target="_blank" rel="noopener">${esc(dict.all)} →</a></p>
        <!-- site:downloads:end -->`
}

function renderHistory(releases, dict) {
  const rows = releases.slice(0, HISTORY).map((r) => {
    const bits = []
    if (r.assets.some(a => a.platform === 'windows'))
      bits.push('Windows')
    if (r.assets.some(a => a.platform === 'macos'))
      bits.push(dict.macPreview)
    if (r.assets.some(a => a.platform === 'linux'))
      bits.push(dict.linuxPreview)
    return `            <li>
              <a href="${esc(r.url)}" target="_blank" rel="noopener">
                <span class="rel-tag">${esc(r.tag)}${r.prerelease ? ' Beta' : ''}</span>
                <span class="rel-date">${esc(r.date)}</span>
                <span class="rel-platforms">${esc(bits.join(' · '))}</span>
              </a>
            </li>`
  }).join('\n')

  return `<!-- site:history:start -->
          <ul class="rel-list">
${rows}
          </ul>
          <!-- site:history:end -->`
}

function replaceBlock(html, name, replacement) {
  const re = new RegExp(`<!-- site:${name}:start[\\s\\S]*?site:${name}:end -->`)
  if (!re.test(html))
    throw new Error(`Missing site block: ${name}`)
  return html.replace(re, () => replacement)
}

async function loadOffline() {
  const raw = await readFile(DATA_FILE, 'utf8')
  return JSON.parse(raw)
}

async function fetchReleases() {
  const headers = { 'Accept': 'application/vnd.github+json', 'User-Agent': 'time-remind-site-sync' }
  if (TOKEN)
    headers.Authorization = `Bearer ${TOKEN}`
  const res = await fetch(`https://api.github.com/repos/${REPO}/releases?per_page=100`, { headers })
  if (!res.ok)
    throw new Error(`GitHub API ${res.status} ${res.statusText}`)
  return res.json()
}

export function buildSnapshot(releases) {
  // 按公开发布时间选择版本。上传期间缺少已验证的 Windows x64 安装包时保留上一版。
  const published = releases
    .filter(r => !r.draft && /^v\d+\.\d+\.\d+$/.test(r.tag_name) && Number.isFinite(Date.parse(r.published_at)))
    .sort((a, b) => Date.parse(b.published_at) - Date.parse(a.published_at))
    .map(r => ({
      tag: r.tag_name,
      name: r.name || r.tag_name,
      version: r.tag_name.slice(1),
      date: formatDate(r.published_at),
      url: r.html_url,
      prerelease: Boolean(r.prerelease),
      assets: (r.assets || [])
        .filter(a => a.state === 'uploaded' && a.size > 0 && a.browser_download_url)
        .map(a => ({ name: a.name, size: a.size, platform: platformOf(a.name), url: a.browser_download_url }))
        .filter(a => a.platform),
    }))
    .filter(r => r.assets.some(a => a.platform === 'windows' && X64.test(a.name)))
    .slice(0, KEEP)
  if (!published.length)
    throw new Error('No published release has a Windows x64 installer')
  return {
    repo: REPO,
    repoUrl: REPO_URL,
    syncedAt: new Date().toISOString(),
    latest: published[0],
    releases: published,
  }
}

async function main() {
  // 保持站点目录可独立部署，并与仓库说明使用相同的截图。
  await mkdir(resolve(SITE, 'assets'), { recursive: true })
  await cp(resolve(ROOT, 'assets', 'screenshots'), resolve(SITE, 'assets', 'screenshots'), { recursive: true })
  console.log('synced assets/screenshots -> site/assets/screenshots')

  let snapshot
  let latest

  if (OFFLINE) {
    snapshot = await loadOffline()
    latest = snapshot.latest
    console.log(`offline: using ${DATA_FILE}`)
  }
  else {
    snapshot = buildSnapshot(await fetchReleases())
    latest = snapshot.latest
    await mkdir(DATA_DIR, { recursive: true })
    await writeFile(DATA_FILE, `${JSON.stringify(snapshot, null, 2)}\n`, 'utf8')
    console.log(`wrote ${DATA_FILE} (${snapshot.releases.length} releases, latest ${latest.tag})`)
  }

  if (!latest)
    throw new Error('no latest release available')

  const DICT_ZH = {
    download: '下载',
    current: '当前版本',
    platforms: n => ` · ${n} 个平台可选`,
    all: '查看全部版本与其他架构',
    hint: HINT,
    macPreview: 'macOS 预览',
    linuxPreview: 'Linux 预览',
  }

  const DICT_EN = {
    download: 'Download',
    current: 'Current release',
    platforms: n => ` · ${n} platforms available`,
    all: 'All releases and architectures',
    hint: HINT_EN,
    macPreview: 'macOS preview',
    linuxPreview: 'Linux preview',
  }

  const targets = [
    { path: resolve(SITE, 'index.html'), dict: DICT_ZH },
    { path: resolve(SITE, 'en', 'index.html'), dict: DICT_EN },
  ]

  for (const target of targets) {
    let html = await readFile(target.path, 'utf8')
    html = replaceBlock(html, 'downloads', renderDownloads(latest, target.dict))
    html = replaceBlock(html, 'history', renderHistory(snapshot.releases, target.dict))
    html = html.replace(/<span data-site-version>[^<]*<\/span>/g, `<span data-site-version>${esc(latest.version)}${latest.prerelease ? ' Beta' : ''}</span>`)

    await writeFile(target.path, html, 'utf8')
    console.log(`  updated ${target.path}`)
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  main().catch((err) => {
    console.error(`site-releases failed: ${err.message}`)
    process.exitCode = 1
  })
}
