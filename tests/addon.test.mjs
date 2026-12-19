// The addon is the whole mechanism: caps, unique-match, audit, snapshot visibility.
import { existsSync, mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync, chmodSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { loadNative } from '../lib/native.mjs'
import { localDate } from '../lib/repo-action.mjs'
import { executeMemoryAction } from '../lib/action.mjs'

const { MemoryStore, RepoWriter } = loadNative()
const fresh = () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-optimisemd-'))
  return { store: new MemoryStore(join(dir, 'memory.db'), 2000, 4000), dir }
}

test('add, usage, snapshot and query round-trip', () => {
  const { store, dir } = fresh()
  try {
    store.add('user', 'user-global', 'Prefer small, plain answers.', ['pref'], 'test', '/ws', '', 's1')
    assert.deepEqual(store.usage(), { userUsed: 28, userCap: 2000, agentUsed: 0, agentCap: 4000 })
    const snap = store.snapshot('/ws', '')
    assert.match(snap, /Tier-0 memory — user 28\/2000 · agent 0\/4000/)
    assert.match(snap, /\[user\/user-global\]\n- Prefer small, plain answers\./)
    assert.deepEqual(store.query('plain', 5, 's1', '/ws', '').map((e) => e.text), ['Prefer small, plain answers.'])
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})

const installGate = (dir) => {
  mkdirSync(join(dir, 'scripts'), { recursive: true })
  const gate = join(dir, 'scripts', 'check-memory-index.sh')
  writeFileSync(gate, '#!/bin/sh\nexit 0\n')
  chmodSync(gate, 0o755)
}

test('the Rust addon supplies the tool defaults', () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-optimisemd-default-'))
  try {
    const store = new MemoryStore(join(dir, 'memory.db'), 2000, 4000)
    store.add('', '', 'A defaulted fact.', [], 'test', '/ws', '', 's1')
    const hit = store.query('defaulted', 5, 's1', '/ws', '')[0]
    assert.equal(hit.track, 'agent')
    assert.equal(hit.scope, 'workspace')

    // A save is checked: this fixture supplies a successful gate.
    installGate(dir)
    mkdirSync(join(dir, 'docs/memory-details'), { recursive: true })
    writeFileSync(
      join(dir, 'MEMORY.md'),
      '# MEMORY.md\n\n## Subject facts\n- **An existing row.** (2026-01-01) — `docs/memory-details/01.md`\n',
    )
    const written = new RepoWriter(dir).saveChecked(
      'A saved fact.',
      '',
      'docs/memory-details/01.md',
      null,
      null,
      null,
      null,
    )
    const today = new Date()
    const iso = `${today.getFullYear()}-${String(today.getMonth() + 1).padStart(2, '0')}-${String(today.getDate()).padStart(2, '0')}`
    assert.equal(written.day, join(dir, 'memory', `${iso}.md`))
    assert.ok(readFileSync(written.day, 'utf8').includes('A saved fact.'))
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})

test('the save date is computed in Rust and caller dates are calendar-checked', () => {
  // v0.4.8: today() no longer shells out to `date` — there is no command left to lie about the
  // date — and a malformed caller date must refuse before any write. (The v0.4.5 test stubbed the
  // `date` command on PATH; that surface is gone by construction, so the stub is gone too.)
  const dir = mkdtempSync(join(tmpdir(), 'dsh-optimisemd-baddate-'))
  try {
    installGate(dir)
    mkdirSync
    mkdirSync(join(dir, 'docs/memory-details'), { recursive: true })
    writeFileSync(join(dir, 'MEMORY.md'), '# MEMORY.md\n\n## Subject facts\n- **An existing row.** (2026-01-01) — `docs/memory-details/01.md`\n')
    const attempt = (dateArg) => {
      try {
        new RepoWriter(dir).saveChecked('A fact.', dateArg, 'docs/memory-details/01.md', null, null, null, null)
        return null
      } catch (e) {
        return String(e?.message ?? e)
      }
    }
    new RepoWriter(dir).saveChecked('A fact.', '', 'docs/memory-details/01.md', null, null, null, null)
    const today = localDate()
    const body = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
    assert.match(body, new RegExp(`\\(${today}\\)`))
    assert.ok(existsSync(join(dir, 'memory', `${today}.md`)))
    // Caller-supplied dates are calendar-checked before any write.
    for (const lying of ['2026-02-30', '2026-99-99']) {
      assert.match(attempt(lying), /date/)
      assert.equal(existsSync(join(dir, 'memory', `${lying}.md`)), false)
    }
    // The refused attempts changed nothing.
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), body)
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})

test('the addon renders the tool text', () => {
  const { renderMemory, renderSave } = loadNative()
  assert.equal(
    renderMemory(JSON.stringify({ ok: true, action: 'add', usage: { userUsed: 0, userCap: 2000, agentUsed: 19, agentCap: 4000 } })),
    'memory added (user 0/2000, agent 19/4000)',
  )
  assert.equal(renderMemory(JSON.stringify({ ok: true, action: 'query', entries: [] })), 'memory query: no matches')
  assert.equal(
    renderMemory(JSON.stringify({ ok: true, action: 'query', entries: [{ track: 'user', scope: 'user-global', text: 'A.' }] })),
    'memory query: [user/user-global] A.',
  )
  assert.equal(
    renderMemory(JSON.stringify({ ok: true, action: 'replace', entry: { track: 'agent', scope: 'workspace' }, usage: { userUsed: 0, userCap: 0, agentUsed: 1, agentCap: 2 } })),
    'memory replaced [agent/workspace] (user 0/0, agent 1/2)',
  )
  assert.equal(renderMemory(JSON.stringify({ ok: false, action: 'add', error: 'x' })), 'memory add failed: x')
  assert.equal(renderSave(JSON.stringify({ ok: true, row: 'r', part: 'p', day: 'd' })), 'saved: r · part p · d')
  assert.equal(renderSave(JSON.stringify({ ok: false, error: 'e' })), 'memory_save failed: e')
})

test('the cap refuses instead of growing; consolidate is the only route', () => {
  const { store, dir } = fresh()
  try {
    store.add('user', 'user-global', 'x'.repeat(1990), [], 'test', '/ws', '', 's1')
    assert.throws(() => store.add('user', 'user-global', 'y'.repeat(20), [], 'test', '/ws', '', 's1'), /budget/)
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})

test('replace and remove need exactly one match', () => {
  const { store, dir } = fresh()
  try {
    store.add('agent', 'workspace', 'first fact about the finder', [], 'test', '/ws', '', 's1')
    store.add('agent', 'workspace', 'second fact about the finder', [], 'test', '/ws', '', 's1')
    assert.throws(() => store.replace('finder', 'new text', 's1', '/ws', ''), /ambiguous/)
    const replaced = store.replace('first fact', 'first fact, corrected', 's1', '/ws', '')
    assert.equal(replaced.text, 'first fact, corrected')
    assert.throws(() => store.remove('nothing here', 's1', '/ws', ''), /not found/)
    const removed = store.remove('second fact', 's1', '/ws', '')
    assert.match(removed.text, /second fact/)
    assert.equal(store.listEntries().length, 1)
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})

test('a workspace entry is invisible in another workspace', () => {
  const { store, dir } = fresh()
  try {
    store.add('user', 'user-global', 'everywhere', [], 'test', '/ws', '', 's1')
    store.add('agent', 'workspace', 'only here', [], 'test', '/ws', '', 's1')
    const other = store.snapshot('/elsewhere', '')
    assert.match(other, /everywhere/)
    assert.doesNotMatch(other, /only here/)
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})

test('save_checked refuses a caller date that is not a real calendar day', () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-optimisemd-baddate-'))
  try {
    installGate(dir)
    mkdirSync(join(dir, 'docs/memory-details'), { recursive: true })
    writeFileSync(join(dir, 'MEMORY.md'), '# MEMORY.md\n\n## Subject facts\n')
    const rw = new RepoWriter(dir)
    assert.throws(() => rw.saveChecked('A fact.', '2026-99-99', 'docs/memory-details/01.md', null, null, null, null), /date/)
    assert.throws(() => rw.saveChecked('A fact.', '2026-02-30', 'docs/memory-details/01.md', null, null, null, null), /date/)
    assert.ok(!existsSync(join(dir, 'memory', '2026-99-99.md')))
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})

test('the snapshot renders every stored pair', () => {
  const { store, dir } = fresh()
  try {
    store.add('user', 'workspace', 'a per-workspace preference', [], 'test', '/ws', '', 's1')
    store.add('agent', 'user-global', 'a shared agent note', [], 'test', '/ws', '', 's1')
    const snap = store.snapshot('/ws', '')
    assert.match(snap, /\[user\/workspace\]\n- a per-workspace preference/)
    assert.match(snap, /\[agent\/user-global\]\n- a shared agent note/)
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})

test('usage and caps count one total for each whole track', () => {
  const { store, dir } = fresh()
  try {
    store.add('user', 'workspace', 'A'.repeat(900), [], 'test', '/ws-a', '', 's1')
    store.add('user', 'user-global', 'B'.repeat(1000), [], 'test', '/ws-a', '', 's1')
    assert.deepEqual(store.usage(), { userUsed: 1900, userCap: 2000, agentUsed: 0, agentCap: 4000 })
    assert.match(store.snapshot('/ws-a', ''), /Tier-0 memory — user 1900\/2000 · agent 0\/4000/)
    assert.throws(
      () => store.add('user', 'user-global', 'C'.repeat(101), [], 'test', '/ws-a', '', 's1'),
      /budget/,
    )

    store.add('agent', 'workspace', 'D'.repeat(1900), [], 'test', '/ws-a', 'preset', 's1')
    store.add('agent', 'user-global', 'E'.repeat(2000), [], 'test', '/ws-a', 'preset', 's1')
    assert.deepEqual(store.usage(), { userUsed: 1900, userCap: 2000, agentUsed: 3900, agentCap: 4000 })
    assert.throws(
      () => store.add('agent', 'workspace', 'F'.repeat(101), [], 'test', '/ws-a', 'preset', 's1'),
      /budget/,
    )
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})

test('the tool sees and edits only its own workspace and agent layer', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-optimisemd-scope-'))
  try {
    const { MemoryStore } = loadNative()
    const store = new MemoryStore(join(dir, 'memory.db'), 2000, 4000)
    const wsA = join(dir, 'ws-a')
    const wsB = join(dir, 'ws-b')
    mkdirSync(wsA, { recursive: true })
    mkdirSync(wsB, { recursive: true })
    const exec = (cwd, agentPreset) => ({
      agent: { session: { id: 's1', header: { cwd, agentPreset } } },
    })
    const a = exec(wsA, 'preset-a')
    const b = exec(wsB, 'preset-b')
    const presetB = exec(wsA, 'preset-b')
    const shared = exec(wsA, '')

    const added = await executeMemoryAction(
      store,
      { action: 'add', track: 'agent', scope: 'workspace', text: 'alpha private fact' },
      a,
    )
    assert.equal(added.ok, true, added.error)
    assert.equal(
      (await executeMemoryAction(store, { action: 'query', text: 'alpha private' }, b)).entries.length,
      0,
      'another workspace must not read a private note',
    )
    assert.equal(
      (await executeMemoryAction(store, { action: 'replace', match: 'alpha private', text: 'leaked' }, b)).ok,
      false,
    )
    assert.equal(
      (await executeMemoryAction(store, { action: 'remove', match: 'alpha private' }, b)).ok,
      false,
    )
    assert.equal(
      (await executeMemoryAction(store, { action: 'query', text: 'alpha private' }, presetB)).entries.length,
      0,
      'another agent preset must not read a private note in the same workspace',
    )
    assert.equal(
      (await executeMemoryAction(store, { action: 'query', text: 'alpha private' }, shared)).entries.length,
      0,
      'the shared agent layer must not read a preset private note',
    )
    assert.equal(
      (await executeMemoryAction(store, { action: 'query', text: 'alpha private' }, a)).entries.length,
      1,
    )
    assert.equal(store.listEntries().length, 1, 'refused edits leave the note intact')

    await executeMemoryAction(
      store,
      { action: 'add', track: 'user', scope: 'user-global', text: 'beta shared fact' },
      a,
    )
    assert.equal(
      (await executeMemoryAction(store, { action: 'query', text: 'beta shared' }, b)).entries.length,
      1,
      'a user-global note is visible in another workspace',
    )
  } finally {
    try { rmSync(dir, { recursive: true, force: true }) } catch {}
  }
})
