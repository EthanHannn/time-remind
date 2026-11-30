#!/usr/bin/env node
/**
 * Generate and prepend a direct-download Markdown table at the top of GitHub
 * Release notes based on the assets actually uploaded to each release.
 *
 * Usage:
 *   node scripts/release-downloads-table.mjs --tag v0.1.14
 *   node scripts/release-downloads-table.mjs --tag v0.1.14 --ignore-missing
 *   node scripts/release-downloads-table.mjs --all
 *   node scripts/release-downloads-table.mjs --all --dry-run
 *
 * Optional env vars:
 *   GH_TOKEN / GITHUB_TOKEN   GitHub token with contents:write (falls back to `gh auth token`)
 *   GH_REPO / GITHUB_REPOSITORY  owner/repo (default: EthanHannn/time-remind)
 */

import { execFileSync } from 'node:child_process'
import { resolve } from 'node:path'
import process from 'node:process'
import { pathToFileURL } from 'node:url'

export const START_MARKER = '<!-- release-downloads:start -->'
export const END_MARKER = '<!-- release-downloads:end -->'

const DEFAULT_REPO = 'EthanHannn/time-remind'

const ROW_META = {
  'windows:x64': {
    order: 10,
    platform: 'Windows',
    arch: 'x64 (64-bit, Recommended)',
    status: 'Verified',
  },
  'windows:arm64': {
    order: 20,
    platform: 'Windows',
    arch: 'ARM64',
    status: 'Preview',
  },
  'windows:unknown': {
    order: 29,
    platform: 'Windows',
    arch: 'Other',
    status: 'Preview',
  },
  'macos:universal': {
    order: 30,
    platform: 'macOS',
    arch: 'Universal (Apple Silicon + Intel)',
    status: 'Community Preview',
  },
  'macos:arm64': {
    order: 35,
    platform: 'macOS',
    arch: 'Apple Silicon (M1–M4)',
    status: 'Community Preview',
  },
  'macos:x64': {
    order: 40,
    platform: 'macOS',
    arch: 'Intel (x64)',
    status: 'Community Preview',
  },
  'macos:unknown': {
    order: 49,
    platform: 'macOS',
    arch: 'Other',
    status: 'Community Preview',
  },
  'linux:x64': {
    order: 50,
    platform: 'Linux',
    arch: 'x64 (amd64)',
    status: 'Community Preview',
  },
  'linux:arm64': {
    order: 60,
    platform: 'Linux',
    arch: 'ARM64 (aarch64)',
    status: 'Community Preview',
  },
  'linux:unknown': {
    order: 69,
    platform: 'Linux',
    arch: 'Other',
    status: 'Community Preview',
  },
}

export function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0)
    return ''
  const mb = bytes / (1024 * 1024)
  if (mb >= 1)
    return `${mb.toFixed(1)} MB`
  const kb = bytes / 1024
  if (kb >= 1)
    return `${Math.round(kb)} KB`
  return `${bytes} B`
}

function detectPlatform(lowerName) {
  if (lowerName.includes('windows') || lowerName.includes('win32') || lowerName.endsWith('.exe') || lowerName.endsWith('.msi'))
    return 'windows'
  if (lowerName.includes('darwin') || lowerName.includes('macos') || lowerName.endsWith('.dmg') || lowerName.endsWith('.app.zip') || lowerName.endsWith('.app.tar.gz') || lowerName.endsWith('.pkg'))
    return 'macos'
  if (lowerName.includes('linux') || lowerName.endsWith('.deb') || lowerName.endsWith('.appimage') || lowerName.endsWith('.rpm'))
    return 'linux'
  return null
}

function detectArch(lowerName) {
  if (lowerName.includes('universal'))
    return 'universal'
  if (/(?:^|[._-])(?:aarch64|arm64)(?:[._-]|$)/i.test(lowerName))
    return 'arm64'
  if (/(?:^|[._-])(?:x86_64|amd64|x64)(?:[._-]|$)/i.test(lowerName))
    return 'x64'
  return 'unknown'
}

function detectFormat(platform, lowerName) {
  if (platform === 'windows') {
    if (lowerName.endsWith('.exe'))
      return { label: 'Installer `.exe`', priority: 10, secondary: false }
    if (lowerName.endsWith('.msi'))
      return { label: 'MSI `.msi`', priority: 20, secondary: false }
    if (lowerName.endsWith('.zip'))
      return { label: 'Portable `.zip`', priority: 30, secondary: false }
  }
  if (platform === 'macos') {
    if (lowerName.endsWith('.dmg'))
      return { label: 'Installer `.dmg`', priority: 10, secondary: false }
    if (lowerName.endsWith('.zip'))
      return { label: 'App Bundle `.zip`', priority: 20, secondary: false }
    if (lowerName.endsWith('.pkg'))
      return { label: 'Installer `.pkg`', priority: 30, secondary: false }
    if (lowerName.endsWith('.app.tar.gz'))
      return { label: 'App Archive `.tar.gz`', priority: 90, secondary: true }
  }
  if (platform === 'linux') {
    if (lowerName.endsWith('.deb'))
      return { label: 'Debian/Ubuntu `.deb`', priority: 10, secondary: false }
    if (lowerName.endsWith('.appimage'))
      return { label: '`.AppImage`', priority: 20, secondary: false }
    if (lowerName.endsWith('.rpm'))
      return { label: 'RPM `.rpm`', priority: 30, secondary: false }
    if (lowerName.endsWith('.tar.gz'))
      return { label: 'Archive `.tar.gz`', priority: 40, secondary: false }
  }
  return { label: `\`${lowerName.split('.').pop() || 'file'}\``, priority: 80, secondary: false }
}

/**
 * Classify a GitHub Release asset into checksum, ignored metadata, or a
 * downloadable platform entry.
 */
export function classifyAsset(asset) {
  const name = String(asset?.name || '')
  const url = String(asset?.browser_download_url || asset?.url || '')
  const size = Number(asset?.size || 0)
  if (!name || !url)
    return null

  const lower = name.toLowerCase()
  if (/^sha256sums(?:\.txt)?$/i.test(name))
    return { kind: 'checksum', name, url, size }

  if (lower.endsWith('.sig') || lower === 'latest.json')
    return null

  const platform = detectPlatform(lower)
  if (!platform)
    return null

  const arch = detectArch(lower)
  const format = detectFormat(platform, lower)
  return {
    kind: 'download',
    name,
    url,
    size,
    platform,
    arch,
    rowKey: `${platform}:${arch}`,
    ...format,
  }
}

function escapeMarkdownUrl(url) {
  return String(url).replace(/\(/g, '%28').replace(/\)/g, '%29')
}

function formatDownloadLink(item) {
  const sizeText = formatBytes(item.size)
  const link = `[${item.label}](${escapeMarkdownUrl(item.url)})`
  return sizeText ? `${link} (${sizeText})` : link
}

/**
 * Render the Markdown downloads block (including HTML markers) for a release's
 * assets array. Returns an empty string if no downloadable assets exist.
 */
export function renderDownloadSection(assets) {
  const classified = (assets || []).map(classifyAsset).filter(Boolean)
  const checksum = classified.find(item => item.kind === 'checksum')
  const downloads = classified.filter(item => item.kind === 'download')

  if (downloads.length === 0)
    return ''

  const grouped = new Map()
  for (const item of downloads) {
    if (!grouped.has(item.rowKey))
      grouped.set(item.rowKey, [])
    grouped.get(item.rowKey).push(item)
  }

  const rows = [...grouped.entries()]
    .map(([rowKey, items]) => {
      const meta = ROW_META[rowKey] || {
        order: 99,
        platform: rowKey.split(':')[0],
        arch: rowKey.split(':')[1] || 'Other',
        status: 'Community Preview',
      }
      const primaryItems = items.filter(item => !item.secondary)
      const visibleItems = (primaryItems.length > 0 ? primaryItems : items)
        .sort((a, b) => a.priority - b.priority || a.name.localeCompare(b.name))

      const links = visibleItems.map(formatDownloadLink).join(' · ')
      return {
        order: meta.order,
        line: `| **${meta.platform}** | ${meta.arch} | ${links} | ${meta.status} |`,
      }
    })
    .sort((a, b) => a.order - b.order)

  const lines = [
    START_MARKER,
    '### Downloads',
    '',
    '| Platform | Architecture | Download | Status |',
    '| :--- | :--- | :--- | :--- |',
    ...rows.map(row => row.line),
  ]

  if (checksum) {
    lines.push('')
    lines.push(`> Checksums: [${checksum.name}](${escapeMarkdownUrl(checksum.url)})`)
  }

  lines.push(END_MARKER)
  return lines.join('\n')
}

/**
 * Prepend or idempotently refresh the downloads block at the very top of a
 * GitHub Release body while preserving all remaining release notes.
 */
export function applyDownloadSection(currentBody, section) {
  const normalizedBody = String(currentBody || '').replace(/\r\n/g, '\n')
  if (!section)
    return normalizedBody

  const markerRegex = new RegExp(
    `${START_MARKER.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}[\\s\\S]*?${END_MARKER.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`,
    'g',
  )

  const stripped = normalizedBody.replace(markerRegex, '').trimStart()
  if (!stripped)
    return section

  return `${section}\n\n${stripped}`
}

function resolveToken() {
  const envToken = process.env.GH_TOKEN || process.env.GITHUB_TOKEN
  if (envToken)
    return envToken.trim()

  try {
    return execFileSync('gh', ['auth', 'token'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim()
  }
  catch {
    return ''
  }
}

async function githubRequest(path, { method = 'GET', token = '', body } = {}) {
  const headers = {
    'Accept': 'application/vnd.github+json',
    'User-Agent': 'time-remind-release-downloads-table',
    'X-GitHub-Api-Version': '2022-11-28',
  }
  if (token)
    headers.Authorization = `Bearer ${token}`
  if (body !== undefined)
    headers['Content-Type'] = 'application/json'

  const response = await fetch(`https://api.github.com${path}`, {
    method,
    headers,
    body: body !== undefined ? JSON.stringify(body) : undefined,
  })

  if (response.status === 404)
    return { status: 404, data: null }

  if (!response.ok) {
    const text = await response.text()
    throw new Error(`GitHub API ${method} ${path} failed (${response.status}): ${text}`)
  }

  const data = await response.json()
  return { status: response.status, data }
}

async function fetchAllReleases(repo, token) {
  const releases = []
  for (let page = 1; ; page += 1) {
    const { data } = await githubRequest(`/repos/${repo}/releases?per_page=100&page=${page}`, { token })
    if (!Array.isArray(data) || data.length === 0)
      break
    releases.push(...data)
    if (data.length < 100)
      break
  }
  return releases
}

async function fetchReleaseByTag(repo, tag, token) {
  const direct = await githubRequest(`/repos/${repo}/releases/tags/${encodeURIComponent(tag)}`, { token })
  if (direct.status !== 404 && direct.data)
    return direct.data

  if (!token)
    return null

  // Draft releases are omitted by /releases/tags/{tag}; scan the full list.
  const all = await fetchAllReleases(repo, token)
  return all.find(release => release.tag_name === tag) || null
}

function parseArgs(argv) {
  const options = {
    repo: process.env.GH_REPO || process.env.GITHUB_REPOSITORY || DEFAULT_REPO,
    tag: '',
    all: false,
    dryRun: false,
    ignoreMissing: false,
  }

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i]
    if (arg === '--all') {
      options.all = true
    }
    else if (arg === '--dry-run') {
      options.dryRun = true
    }
    else if (arg === '--ignore-missing') {
      options.ignoreMissing = true
    }
    else if (arg === '--tag' && argv[i + 1]) {
      options.tag = argv[++i]
    }
    else if (arg === '--repo' && argv[i + 1]) {
      options.repo = argv[++i]
    }
    else {
      throw new Error(`Unknown or incomplete argument: ${arg}`)
    }
  }

  if (!options.all && !options.tag)
    throw new Error('Specify either --tag <tag> or --all')

  return options
}

async function updateRelease(repo, release, { token, dryRun }) {
  const section = renderDownloadSection(release.assets)
  if (!section) {
    console.log(`[skip] ${release.tag_name}: no downloadable assets found`)
    return { status: 'skipped' }
  }

  const currentBody = String(release.body || '').replace(/\r\n/g, '\n')
  const nextBody = applyDownloadSection(currentBody, section)

  if (nextBody === currentBody) {
    console.log(`[unchanged] ${release.tag_name}`)
    return { status: 'unchanged' }
  }

  if (dryRun) {
    console.log(`[dry-run] ${release.tag_name} (${release.assets.length} assets):`)
    console.log(section)
    console.log('')
    return { status: 'dry-run' }
  }

  await githubRequest(`/repos/${repo}/releases/${release.id}`, {
    method: 'PATCH',
    token,
    body: { body: nextBody },
  })
  console.log(`[updated] ${release.tag_name}`)
  return { status: 'updated' }
}

async function main() {
  const options = parseArgs(process.argv.slice(2))
  const token = resolveToken()

  if (!options.dryRun && !token)
    throw new Error('GitHub token required to edit releases. Set GH_TOKEN / GITHUB_TOKEN or run `gh auth login`.')

  if (options.all) {
    const releases = await fetchAllReleases(options.repo, token)
    let updated = 0
    let unchanged = 0
    let skipped = 0

    for (const release of releases) {
      const result = await updateRelease(options.repo, release, { token, dryRun: options.dryRun })
      if (result.status === 'updated' || result.status === 'dry-run')
        updated += 1
      else if (result.status === 'unchanged')
        unchanged += 1
      else
        skipped += 1
    }

    console.log(`Done: ${updated} ${options.dryRun ? 'would update' : 'updated'}, ${unchanged} unchanged, ${skipped} skipped (${releases.length} total).`)
    return
  }

  const release = await fetchReleaseByTag(options.repo, options.tag, token)
  if (!release) {
    if (options.ignoreMissing) {
      console.log(`[skip] Release ${options.tag} not found`)
      return
    }
    throw new Error(`Release ${options.tag} not found in ${options.repo}`)
  }

  await updateRelease(options.repo, release, { token, dryRun: options.dryRun })
}

const isDirectExecution = Boolean(
  process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url,
)
if (isDirectExecution) {
  main().catch((err) => {
    console.error(`release-downloads-table failed: ${err.message}`)
    process.exitCode = 1
  })
}
