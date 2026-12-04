// Sets Fireplace's version everywhere it is written down, in one go:
//   npm run version:set 0.1.2
// package.json, package-lock.json, src-tauri/tauri.conf.json, both Cargo.toml files and
// their entries in Cargo.lock. The updater compares this version with the one in a
// release's latest.json, so they must never drift apart.

import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const version = process.argv[2] ?? ''

// Plain x.y.z (optionally -pre.N): what semver, Cargo and the updater all accept.
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/.test(version)) {
  console.error('Usage: npm run version:set <x.y.z>   (e.g. 0.1.2)')
  process.exit(1)
}

const read = (rel) => readFileSync(join(root, rel), 'utf8')
const write = (rel, text) => writeFileSync(join(root, rel), text)

function setJson(rel, apply) {
  const text = read(rel)
  const data = JSON.parse(text)
  apply(data)
  write(rel, JSON.stringify(data, null, 2) + (text.endsWith('\n') ? '\n' : ''))
}

/** Replace `version = "…"` inside the first `[package]` table only. */
function setCargoToml(rel) {
  const text = read(rel)
  const next = text.replace(/(\[package\][^[]*?\nversion\s*=\s*")[^"]*(")/, `$1${version}$2`)
  if (next === text && !text.includes(`version = "${version}"`)) throw new Error(`No [package] version found in ${rel}`)
  write(rel, next)
}

/** Replace the version of the named packages in Cargo.lock. */
function setCargoLock(rel, names) {
  let text = read(rel)
  for (const name of names) {
    const pattern = new RegExp(`(\\[\\[package\\]\\]\\r?\\nname = "${name}"\\r?\\nversion = ")[^"]*(")`)
    if (!pattern.test(text)) throw new Error(`${name} not found in ${rel}`)
    text = text.replace(pattern, `$1${version}$2`)
  }
  write(rel, text)
}

setJson('package.json', (p) => (p.version = version))
setJson('package-lock.json', (p) => {
  p.version = version
  if (p.packages?.['']) p.packages[''].version = version
})
setJson('src-tauri/tauri.conf.json', (c) => (c.version = version))
setCargoToml('src-tauri/Cargo.toml')
setCargoToml('src-tauri/crates/fireplace-core/Cargo.toml')
setCargoLock('src-tauri/Cargo.lock', ['fireplace', 'fireplace-core'])

console.log(`Fireplace is now version ${version}. Commit, then tag v${version} to release it.`)
