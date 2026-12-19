// A build may replace the addon while this app is using it. Install must switch names, not
// overwrite the bytes of the loaded library, so an active process survives for a later restart.
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { nativeFile } from '../lib/native.mjs'

const root = dirname(dirname(fileURLToPath(import.meta.url)))
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))

test('installing a rebuilt addon keeps a process that loaded the old one alive', { skip: process.platform === 'win32' || process.platform === 'freebsd' }, async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'optimisemd-native-install-'))
  const project = join(dir, 'project')
  const home = join(dir, 'home')
  const dest = join(project, 'native', nativeFile())
  const ready = join(dir, 'ready')
  const release = join(dir, 'release')
  let child
  t.after(() => {
    if (child && child.exitCode === null && child.signalCode === null) child.kill('SIGKILL')
    rmSync(dir, { recursive: true, force: true })
  })

  mkdirSync(join(project, 'scripts'), { recursive: true })
  mkdirSync(join(project, 'native'), { recursive: true })
  mkdirSync(join(project, 'target', 'release'), { recursive: true })
  mkdirSync(join(home, '.cargo', 'bin'), { recursive: true })
  copyFileSync(join(root, 'scripts', 'build-native.sh'), join(project, 'scripts', 'build-native.sh'))
  copyFileSync(join(root, 'native', nativeFile()), dest)
  const staged = join(dir, 'next.node')
  copyFileSync(join(root, 'native', nativeFile()), staged)

  // A harmless stand-in for cargo: put the freshly built library in its normal output spot.
  const lib = process.platform === 'darwin' ? 'liboptimisemd_node.dylib' : 'liboptimisemd_node.so'
  const cargo = join(home, '.cargo', 'bin', 'cargo')
  writeFileSync(cargo, `#!/bin/sh\nset -eu\ncp "$BUILD_NATIVE_TEST_SOURCE" target/release/${lib}\n`)
  chmodSync(cargo, 0o755)

  const loader = [
    "const fs = require('node:fs')",
    'const native = require(process.argv[1])',
    "const store = new native.MemoryStore(process.argv[4], 2000, 4000)",
    "store.add('user', 'user-global', 'loaded before replacement', [], 'test', '/ws', '', 's1')",
    "if (store.query('loaded before replacement', 5, 's1', '/ws', '').length !== 1) process.exit(3)",
    'fs.writeFileSync(process.argv[2], "ready")',
    'const deadline = Date.now() + 10000',
    'while (!fs.existsSync(process.argv[3])) {',
    '  if (Date.now() > deadline) process.exit(4)',
    '  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 10)',
    '}',
    "store.add('user', 'user-global', 'loaded after replacement', [], 'test', '/ws', '', 's1')",
    "if (store.query('loaded after replacement', 5, 's1', '/ws', '').length !== 1) process.exit(5)",
  ].join('\n')
  child = spawn(process.execPath, ['-e', loader, dest, ready, release, join(dir, 'old.db')])
  let childErr = ''
  child.stderr.on('data', (part) => { childErr += part })
  child.stdout.resume()
  const exited = new Promise((resolve) => child.on('exit', (code, signal) => resolve({ code, signal })))

  const deadline = Date.now() + 5000
  while (!existsSync(ready) && child.exitCode === null && child.signalCode === null && Date.now() < deadline) await sleep(20)
  assert.ok(existsSync(ready), `the old addon never loaded: ${childErr}`)

  const oldInode = statSync(dest).ino
  execFileSync('bash', [join(project, 'scripts', 'build-native.sh'), '--force'], {
    cwd: project,
    env: { ...process.env, HOME: home, BUILD_NATIVE_TEST_SOURCE: staged },
  })
  assert.notEqual(statSync(dest).ino, oldInode, 'installing must switch to a new file, not reuse the loaded one')
  assert.deepEqual(readFileSync(dest), readFileSync(staged))

  writeFileSync(release, 'continue')
  const outcome = await Promise.race([exited, new Promise((resolve) => setTimeout(() => resolve({ code: null, signal: 'test timeout' }), 10000).unref())])
  assert.deepEqual(outcome, { code: 0, signal: null }, `the process using the old addon failed: ${childErr}`)

  // A process started later gets the installed library and can use it normally.
  const installed = spawnSync(process.execPath, ['-e', [
    'const native = require(process.argv[1])',
    'const store = new native.MemoryStore(process.argv[2], 2000, 4000)',
    "store.add('user', 'user-global', 'installed copy works', [], 'test', '/ws', '', 's1')",
    "if (store.query('installed copy works', 5, 's1', '/ws', '').length !== 1) process.exit(3)",
  ].join('\n'), dest, join(dir, 'new.db')], { encoding: 'utf8' })
  assert.equal(installed.status, 0, `the new process could not use the installed addon: ${installed.stderr}`)
})

test('the simulated Windows build replaces a free addon with Node and preserves a refused destination', async (t) => {
  const { readdirSync } = await import('node:fs')
  const dir = mkdtempSync(join(tmpdir(), 'optimisemd-native-win-'))
  const project = join(dir, 'project')
  const home = join(dir, 'home')
  const bin = join(home, '.cargo', 'bin')
  const destDir = join(project, 'native')
  const dest = join(destDir, 'dsh-optimisemd.win32-x64.node')
  const staged = join(dir, 'next.node')
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  mkdirSync(join(project, 'scripts'), { recursive: true })
  mkdirSync(destDir, { recursive: true })
  mkdirSync(join(project, 'target', 'release'), { recursive: true })
  mkdirSync(bin, { recursive: true })
  copyFileSync(join(root, 'scripts', 'build-native.sh'), join(project, 'scripts', 'build-native.sh'))
  copyFileSync(join(root, 'native', nativeFile()), staged)
  writeFileSync(dest, 'old addon')
  writeFileSync(join(bin, 'cargo'), `#!/bin/sh\nset -eu\ncp "$BUILD_NATIVE_TEST_SOURCE" target/release/optimisemd_node.dll\n`)
  chmodSync(join(bin, 'cargo'), 0o755)
  writeFileSync(join(bin, 'uname'), '#!/bin/sh\nif [ "$1" = -s ]; then echo MINGW64_NT-10.0; else echo x86_64; fi\n')
  chmodSync(join(bin, 'uname'), 0o755)
  const run = () => spawnSync('bash', [join(project, 'scripts', 'build-native.sh'), '--force'], {
    cwd: project, encoding: 'utf8', env: { ...process.env, HOME: home, BUILD_NATIVE_TEST_SOURCE: staged },
  })
  const built = run()
  assert.equal(built.status, 0, built.stderr)
  assert.deepEqual(readFileSync(dest), readFileSync(staged))

  // A non-empty directory cannot be renamed over by a file: exercise Node's refusal path while
  // retaining a destination whose contents stand in for the loaded addon.
  rmSync(dest)
  mkdirSync(dest)
  writeFileSync(join(dest, 'in-use'), 'keep')
  const refused = run()
  assert.notEqual(refused.status, 0, 'a refused rename must fail the build')
  assert.match(refused.stderr, /existing addon was left unchanged/)
  assert.equal(readFileSync(join(dest, 'in-use'), 'utf8'), 'keep')
  assert.deepEqual(readdirSync(destDir), ['dsh-optimisemd.win32-x64.node'], 'failure must remove the staged temporary file')
})
