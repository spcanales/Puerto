// Run in the isolated checkout of the release commit. Never edit the tag.
import { execFileSync } from 'node:child_process'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'

const tag = process.env.TAG ?? ''
const version = tag.replace(/^v/, '')
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version))
  throw new Error('Etiqueta de versión inválida')

const paths = []
function change(path, transform) {
  const text = readFileSync(path, 'utf8')
  const next = transform(text)
  if (text !== next) writeFileSync(path, next)
  paths.push(path)
}
for (const path of ['package.json', 'package-lock.json', 'src-tauri/tauri.conf.json']) {
  change(path, text => {
    const data = JSON.parse(text)
    data.version = version
    if (path === 'package-lock.json') data.packages[''].version = version
    return JSON.stringify(data, null, 2) + '\n'
  })
}
const updateCargo = (text, pattern) => {
  if (!pattern.test(text)) throw new Error('Falta la versión de Puerto en Cargo')
  return text.replace(pattern, (_, prefix) => prefix + version)
}
change('src-tauri/Cargo.toml', text => updateCargo(text, /(^version\s*=\s*")[^"]+/m))
change('src-tauri/Cargo.lock', text =>
  updateCargo(text, /(^name = "puerto"\r?\nversion = ")[^"]+/m),
)

// The v0.12.0 tag pre-dates automatic version and architecture labels.
change('src/panels.jsx', text => {
  if (!text.includes('Puerto 0.12.0 ·')) return text
  const platform = process.env.PACKAGE === 'macos-x86_64' ? 'Mac Intel' : 'Apple Silicon'
  return text.replace('Puerto 0.12.0 ·', 'Puerto ' + version + ' ·')
    .replace("'Apple Silicon'", "'" + platform + "'")
})

if (process.env.PACKAGE === 'source') {
  const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim()
  mkdirSync('packages', { recursive: true })
  git('add', '--', ...paths)
  git('archive', '--format=zip', '--prefix=Puerto-fuente/',
    '--mtime=' + git('show', '-s', '--format=%cI', 'HEAD'),
    '-o', 'packages/Puerto-' + version + '-fuente.zip', git('write-tree'))
}
