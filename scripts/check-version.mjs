import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import process from 'node:process'

const pkg = JSON.parse(readFileSync('package.json', 'utf8'))
const tauri = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'))
const metadata = JSON.parse(execFileSync('cargo', [
  'metadata',
  '--format-version',
  '1',
  '--no-deps',
  '--locked',
  '--manifest-path',
  'src-tauri/Cargo.toml',
], { encoding: 'utf8' }))
const backend = metadata.packages.find(entry => entry.name === pkg.name)
const versions = { frontend: pkg.version, tauri: tauri.version, rust: backend?.version }
const changelog = readFileSync('CHANGELOG.md', 'utf8')
versions.changelog = changelog.match(/^## (\d+\.\d+\.\d+)(?:\s|$)/m)?.[1]
if (process.env.EXPECTED_VERSION)
  versions.release = process.env.EXPECTED_VERSION.replace(/^v/, '')

if (!pkg.version || Object.values(versions).some(version => version !== pkg.version))
  throw new Error(`版本号不一致 ${JSON.stringify(versions)}`)

console.log(`Time Remind v${pkg.version}`)
