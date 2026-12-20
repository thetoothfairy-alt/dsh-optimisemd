// Destination-first saves: evidence belongs in its owner; an always-visible warning is a separate act.
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync, chmodSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { loadNative } from '../lib/native.mjs'

const { RepoWriter } = loadNative()
const fixture = (finderFails = false, countsGate = false) => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-canonical-'))
  for (const p of ['scripts', 'docs/memory-details', 'docs/runbooks', 'memory/logs', 'bin']) mkdirSync(join(dir, p), { recursive: true })
  const memory = '# Index\n\n## Read these first when something looks wrong\n- **Existing warning.** (2026-01-01) — `docs/memory-details/01.md`\n\n## Subject facts\n- **Existing finding.** (2026-01-02) — `docs/memory-details/01.md`\n'
  const owner = '# Machine\n\n## Hardware\nExisting hardware notes.\n\n## Other\nUnrelated material.\n'
  writeFileSync(join(dir, 'MEMORY.md'), memory)
  writeFileSync(join(dir, 'docs/memory-details/01.md'), owner)
  writeFileSync(join(dir, 'docs/runbooks/work.md'), '# Work\n\n## Run it\nSteps.\n')
  const script = (rel, text) => { writeFileSync(join(dir, rel), text); chmodSync(join(dir, rel), 0o755) }
  script('scripts/check-memory-index.sh', countsGate
    ? '#!/bin/sh\nwant=$(grep -o \'[0-9][0-9]* fact rows\' docs/memory-process.md | head -1 | cut -d\' \' -f1)\nhave=$(grep -c \'^- \\*\\*\' MEMORY.md)\n[ -n "$want" ] && [ "$want" = "$have" ]\n'
    : '#!/bin/sh\nexit 0\n')
  script('bin/dsh-belfind', `#!/bin/sh\n[ "$1" = index ] || exit 9\necho index >> memory/logs/indexer-calls\nexit ${finderFails ? 1 : 0}\n`)
  return { dir, repo: new RepoWriter(dir), owner, memory }
}
const dayText = (dir, day) => {
  try { return readFileSync(join(dir, `memory/${day}.md`), 'utf8') } catch (e) { if (e.code === 'ENOENT') return ''; throw e }
}
test('record appends dated evidence to the owned section without a MEMORY or daily copy', () => {
  const { dir, repo, owner, memory } = fixture()
  try {
    const got = repo.recordChecked('The measured ceiling is 51k.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware', 'ordinary-category pilot')
    assert.deepEqual({ ...got }, { owner: 'docs/memory-details/01.md', anchor: 'Hardware' })
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
    assert.equal(dayText(dir, '2026-12-20'), '', 'ordinary save must not write a daily copy')
    const after = readFileSync(join(dir, 'docs/memory-details/01.md'), 'utf8')
    assert.ok(after.startsWith(owner.slice(0, owner.indexOf('## Other'))))
    assert.match(after, /2026-12-20.*The measured ceiling is 51k\./)
    assert.match(after, /ordinary-category pilot/)
    assert.match(after, /## Other\nUnrelated material\.\n$/)
    assert.equal(readFileSync(join(dir, 'memory/logs/indexer-calls'), 'utf8'), 'index\n')
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('a missing or ambiguous owner section fails without writing or indexing', () => {
  for (const [owner, anchor] of [['docs/runbooks/missing.md', 'Work'], ['docs/runbooks/work.md', 'No such section'], ['../outside.md', 'Hardware']]) {
    const { dir, repo, memory } = fixture()
    try {
      assert.throws(() => repo.recordChecked('Must not land.', '2026-12-20', owner, anchor, 'pilot'))
      assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
      assert.equal(readFileSync(join(dir, 'docs/memory-details/01.md'), 'utf8'), '# Machine\n\n## Hardware\nExisting hardware notes.\n\n## Other\nUnrelated material.\n')
      assert.throws(() => readFileSync(join(dir, 'memory/logs/indexer-calls'), 'utf8'))
    } finally { rmSync(dir, { recursive: true, force: true }) }
  }
})

test('a failed gate or index refresh rolls the canonical write back', () => {
  for (const fail of ['gate', 'finder']) {
    const { dir, repo, owner } = fixture(fail === 'finder')
    try {
      if (fail === 'gate') writeFileSync(join(dir, 'scripts/check-memory-index.sh'), '#!/bin/sh\nexit 1\n')
      assert.throws(() => repo.recordChecked('Must roll back.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware', 'pilot'))
      assert.equal(readFileSync(join(dir, 'docs/memory-details/01.md'), 'utf8'), owner)
      if (fail === 'finder') assert.equal((readFileSync(join(dir, 'memory/logs/indexer-calls'), 'utf8').match(/index/g) || []).length, 2, 'failed indexer is called again after rollback')
      assert.equal(dayText(dir, '2026-12-20'), '')
    } finally { rmSync(dir, { recursive: true, force: true }) }
  }
})

test('a warning is admitted and withdrawn separately; evidence is never rewritten', () => {
  const { dir, repo, owner, memory } = fixture()
  try {
    const got = repo.keepInViewChecked('Never change the measured ceiling without a new trial.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware')
    assert.match(got.row, /Never change the measured ceiling/)
    const withWarning = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
    assert.ok(withWarning.includes(got.row), 'admitted warning is appended verbatim')
    assert.equal(withWarning, memory.replace('\n\n## Subject facts', '\n' + got.row + '\n\n## Subject facts'))
    assert.equal(readFileSync(join(dir, 'docs/memory-details/01.md'), 'utf8'), owner)
    assert.equal(dayText(dir, '2026-12-20'), '')
    assert.throws(() => repo.keepInViewChecked('Unsupported warning.', '2026-12-20', 'docs/memory-details/01.md', 'Absent'))
    repo.withdrawWarningChecked(got.row)
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
    assert.equal(readFileSync(join(dir, 'docs/memory-details/01.md'), 'utf8'), owner)
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('warning changes reconcile generated counts in the same checked transaction', () => {
  const { dir, repo, memory } = fixture(false, true)
  const measured = '**Measured 2026-12-20 — generated by `bin/dsh-optimisemd counts --write`; never hand-edited:** 2 fact rows · 0 rules · 0 daily logs · 0 memory-detail parts · 1 runbooks · 0 nightly steps · `MEMORY.md` 0 KB · `AGENTS.md` 0 lines / 0 chars · plugin store 0/4,000 (agent) and 0/2,000 (preferences)'
  const doc = '# Process\n\n<!-- measured:start — do not hand-edit; run `bin/dsh-optimisemd counts --write` -->\n' + measured + '\n<!-- measured:end -->\n\n## After\n'
  writeFileSync(join(dir, 'docs/memory-process.md'), doc)
  try {
    const got = repo.keepInViewChecked('A warning adds a counted row.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware')
    assert.ok(readFileSync(join(dir, 'MEMORY.md'), 'utf8').includes(got.row))
    const after = readFileSync(join(dir, 'docs/memory-process.md'), 'utf8')
    assert.match(after, /:\*\* 3 fact rows · 0 rules /)
    assert.match(after, / · 1 memory-detail parts · 1 runbooks /)
    assert.ok(after.startsWith('# Process\n\n<!-- measured:start'))
    assert.ok(after.endsWith('\n<!-- measured:end -->\n\n## After\n'))
    repo.withdrawWarningChecked(got.row)
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
    const restored = readFileSync(join(dir, 'docs/memory-process.md'), 'utf8')
    assert.match(restored, /\*\* 2 fact rows ·/)
    assert.equal(restored.replace('2 fact rows', '3 fact rows'), after, 'withdrawal reverses only the measured change')
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('a rejected warning admission or withdrawal restores MEMORY and its reconciled counts together', () => {
  const { dir, repo, memory } = fixture(false, true)
  const measured = '**Measured 2026-12-20 — generated by `bin/dsh-optimisemd counts --write`; never hand-edited:** 2 fact rows · 0 rules · 0 daily logs · 0 memory-detail parts · 1 runbooks · 0 nightly steps · `MEMORY.md` 0 KB · `AGENTS.md` 0 lines / 0 chars · plugin store 0/4,000 (agent) and 0/2,000 (preferences)'
  const doc = '# Process\n\n<!-- measured:start — do not hand-edit; run `bin/dsh-optimisemd counts --write` -->\n' + measured + '\n<!-- measured:end -->\n\n## After\n'
  writeFileSync(join(dir, 'docs/memory-process.md'), doc)
  try {
    const gate = readFileSync(join(dir, 'scripts/check-memory-index.sh'), 'utf8')
    writeFileSync(join(dir, 'scripts/check-memory-index.sh'), '#!/bin/sh\nexit 1\n')
    assert.throws(() => repo.keepInViewChecked('This admission must leave no partial pair.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware'))
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
    assert.equal(readFileSync(join(dir, 'docs/memory-process.md'), 'utf8'), doc)
    writeFileSync(join(dir, 'scripts/check-memory-index.sh'), gate)
    repo.keepInViewChecked('This admission is kept for the withdrawal check.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware')
    const admitted = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
    const counted = readFileSync(join(dir, 'docs/memory-process.md'), 'utf8')
    writeFileSync(join(dir, 'scripts/check-memory-index.sh'), '#!/bin/sh\nexit 1\n')
    assert.throws(() => repo.withdrawWarningChecked(admitted.split('\n').find(line => line.includes('withdrawal check'))))
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), admitted)
    assert.equal(readFileSync(join(dir, 'docs/memory-process.md'), 'utf8'), counted)
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('duplicate and ambiguous destinations are refused; withdrawal cannot remove canonical rows', () => {
  const { dir, repo, memory } = fixture()
  try {
    const ownerPath = join(dir, 'docs/memory-details/01.md')
    const original = readFileSync(ownerPath, 'utf8')
    assert.throws(() => repo.recordChecked('Existing hardware notes.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware', 'pilot'), /Duplicate/i)
    writeFileSync(ownerPath, original + '\n## Hardware\nA second section.\n')
    const doubled = readFileSync(ownerPath, 'utf8')
    assert.throws(() => repo.recordChecked('Must not guess the section.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware', 'pilot'), /more than one/i)
    assert.equal(readFileSync(ownerPath, 'utf8'), doubled)
    writeFileSync(ownerPath, original)
    assert.throws(() => repo.recordChecked('Bad date.', '2026-02-30', 'docs/memory-details/01.md', 'Hardware', 'pilot'))
    assert.throws(() => repo.recordChecked('Bad source.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware', 'line one\nline two'))
    assert.throws(() => repo.recordChecked('Bad anchor.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware #', 'pilot'))
    assert.equal(readFileSync(ownerPath, 'utf8'), original)
    assert.throws(() => repo.withdrawWarningChecked('- **Existing finding.** (2026-01-02) — `docs/memory-details/01.md`'), /not an admitted warning/)
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
    assert.throws(() => repo.keepInViewChecked('A\nsecond line.', '2026-12-20', 'docs/memory-details/01.md', 'Hardware'))
    assert.throws(() => repo.keepInViewChecked('x'.repeat(201), '2026-12-20', 'docs/memory-details/01.md', 'Hardware'))
    assert.throws(() => repo.keepInViewChecked('Wrong anchor.', '2026-12-20', 'docs/memory-details/01.md', 'Absent'))
    assert.throws(() => repo.keepInViewChecked('Traversal.', '2026-12-20', '../outside.md', 'Hardware'))
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
    assert.equal(readFileSync(ownerPath, 'utf8'), original)
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('fenced headings are not destinations and insertion stays outside a code block', () => {
  const { dir, repo } = fixture()
  try {
    const rel = 'docs/runbooks/work.md'
    const path = join(dir, rel)
    const original = '# Work\n\n## Run it\nSteps.\n\n```sh\n## literal example\nnot a heading\n```\n\n## Real end\nDone.\n'
    writeFileSync(path, original)
    assert.throws(() => repo.recordChecked('Not code.', '2026-12-20', rel, 'literal example', 'fence proof'), /heading|section|anchor/i)
    assert.equal(readFileSync(path, 'utf8'), original)
    assert.equal(repo.recordChecked('Real fact.', '2026-12-20', rel, 'Real end', 'fence proof').anchor, 'Real end')
    const updated = readFileSync(path, 'utf8')
    assert.ok(updated.indexOf('- **2026-12-20** — Real fact.') > updated.indexOf('```\n\n## Real end'))
    assert.ok(updated.includes('```sh\n## literal example\nnot a heading\n```'))
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('generated reports refuse amendments and move destinations without changing files', () => {
  const { dir, repo, memory } = fixture()
  try {
    const reports = ['docs/docs-index.md', 'docs/lesson-details.md', 'docs/hard-won.md', 'docs/memory-process.md',
      'docs/md-slimming-report.md', 'docs/memory-log-index.md', 'docs/session-index.md', 'docs/session-commits.md']
    for (const rel of reports) {
      const doc = '# Report\n\nExisting generated line.\n'
      writeFileSync(join(dir, rel), doc)
      assert.throws(() => repo.amendChecked(rel, 'Existing generated line.', 'Changed.'), /generated|process document/, rel)
      assert.throws(() => repo.moveChecked(memory.split('\n')[6], rel, 'Report', 'New evidence.', '2026-12-20', 'machine audit'), /generated|process document/, rel)
      assert.equal(readFileSync(join(dir, rel), 'utf8'), doc, rel)
      assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory, rel)
    }
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('a symbolic link inside docs cannot turn evidence into a warning or another document', () => {
  const { dir, repo, memory } = fixture()
  try {
    symlinkSync(join(dir, 'MEMORY.md'), join(dir, 'docs/memory-details/link.md'))
    assert.throws(() => repo.recordChecked('Must stay canonical.', '2026-12-20', 'docs/memory-details/link.md', 'Read these first when something looks wrong', 'link proof'), /owner|resolve|symbolic/i)
    assert.throws(() => repo.keepInViewChecked('Must stay canonical.', '2026-12-20', 'docs/memory-details/link.md', 'Read these first when something looks wrong'), /owner|resolve|symbolic/i)
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('an owner passage can be revised or removed only by one exact match', () => {
  const { dir, repo, owner, memory } = fixture()
  try {
    const rel = 'docs/memory-details/01.md'
    assert.deepEqual({ ...repo.amendChecked(rel, 'Existing hardware notes.', 'Revised hardware notes.') }, { owner: rel })
    assert.equal(readFileSync(join(dir, rel), 'utf8'), owner.replace('Existing hardware notes.', 'Revised hardware notes.'))
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
    repo.amendChecked(rel, 'Revised hardware notes.', '')
    assert.equal(readFileSync(join(dir, rel), 'utf8'), owner.replace('Existing hardware notes.\n', '\n').replace('Revised hardware notes.\n', ''))
    assert.equal(readFileSync(join(dir, 'memory/logs/indexer-calls'), 'utf8'), 'index\nindex\n')
    const after = readFileSync(join(dir, rel), 'utf8')
    for (const [find, replace] of [['', 'x'], ['Absent.', 'x'], ['Existing hardware notes.', 'Existing hardware notes.'], ['Existing', 'x']]) {
      if (find === 'Existing') writeFileSync(join(dir, rel), after + '\nExisting / Existing.\n')
      else writeFileSync(join(dir, rel), after)
      const before = readFileSync(join(dir, rel), 'utf8')
      assert.throws(() => repo.amendChecked(rel, find, replace))
      assert.equal(readFileSync(join(dir, rel), 'utf8'), before)
    }
    for (const bad of ['../outside.md', 'docs/missing.md', 'docs/memory-process.md', 'docs/hard-won.md', 'MEMORY.md']) {
      assert.throws(() => repo.amendChecked(bad, 'x', 'y'), /owner|MEMORY|warning|generated|exactly|found|process|evidence/)
    }
    assert.equal(readFileSync(join(dir, 'memory/logs/indexer-calls'), 'utf8'), 'index\nindex\n')
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('MEMORY lookup rows can be amended or removed but warnings and structure cannot', () => {
  const { dir, repo, memory } = fixture()
  const measured = '**Measured 2026-12-20 — generated by `bin/dsh-optimisemd counts --write`; never hand-edited:** 2 fact rows · 0 rules · 0 daily logs · 0 memory-detail parts · 1 runbooks · 0 nightly steps · `MEMORY.md` 0 KB · `AGENTS.md` 0 lines / 0 chars · plugin store 0/4,000 (agent) and 0/2,000 (preferences)'
  const doc = '# Process\n\n<!-- measured:start — do not hand-edit; run `bin/dsh-optimisemd counts --write` -->\n' + measured + '\n<!-- measured:end -->\n\n## After\n'
  writeFileSync(join(dir, 'docs/memory-process.md'), doc)
  try {
    const old = '- **Existing finding.** (2026-01-02) — `docs/memory-details/01.md`'
    const short = '- **Existing finding.** — `docs/memory-details/01.md`'
    assert.deepEqual({ ...repo.amendChecked('MEMORY.md', old, short) }, { owner: 'MEMORY.md' })
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory.replace(old, short))
    assert.match(readFileSync(join(dir, 'docs/memory-process.md'), 'utf8'), /\*\* 1 fact rows ·/)
    repo.amendChecked('MEMORY.md', short, '')
    const removed = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
    assert.ok(!removed.includes('Existing finding'))
    assert.match(readFileSync(join(dir, 'docs/memory-process.md'), 'utf8'), /\*\* 1 fact rows ·/)
    for (const [find, replace] of [
      [memory.split('\n')[3], '- **Changed warning.**'],
      ['## Subject facts', '## Changed heading'],
      ['- **Missing.**', 'x'],
    ]) {
      assert.throws(() => repo.amendChecked('MEMORY.md', find, replace))
    }
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), removed)
    assert.equal(readFileSync(join(dir, 'memory/logs/indexer-calls'), 'utf8'), 'index\nindex\n')
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('a lookup row moves into its owner as dated evidence in one checked write', () => {
  const { dir, repo, memory } = fixture()
  const measured = '**Measured 2026-12-20 — generated by `bin/dsh-optimisemd counts --write`; never hand-edited:** 2 fact rows · 0 rules · 0 daily logs · 0 memory-detail parts · 1 runbooks · 0 nightly steps · `MEMORY.md` 0 KB · `AGENTS.md` 0 lines / 0 chars · plugin store 0/4,000 (agent) and 0/2,000 (preferences)'
  const doc = '# Process\n\n<!-- measured:start — do not hand-edit; run `bin/dsh-optimisemd counts --write` -->\n' + measured + '\n<!-- measured:end -->\n\n## After\n'
  writeFileSync(join(dir, 'docs/memory-process.md'), doc)
  try {
    const rel = 'docs/memory-details/01.md'
    const row = '- **Existing finding.** (2026-01-02) — `docs/memory-details/01.md`'
    const text = 'Existing finding.'
    assert.deepEqual({ ...repo.moveChecked(row, rel, 'Other', text, '2026-12-20', 'machine audit') }, { owner: rel, anchor: 'Other' })
    const owner = readFileSync(join(dir, rel), 'utf8')
    assert.ok(owner.includes('- **2026-12-20** — Existing finding.'))
    assert.match(owner, /machine audit/)
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory.replace(row + '\n', ''))
    assert.match(readFileSync(join(dir, 'docs/memory-process.md'), 'utf8'), /\*\* 1 fact rows ·/)
    assert.equal(readFileSync(join(dir, 'memory/logs/indexer-calls'), 'utf8'), 'index\n')
    const settled = readFileSync(join(dir, rel), 'utf8')
    const gone = readFileSync(join(dir, 'MEMORY.md'), 'utf8')
    for (const args of [
      [row, rel, 'Other', text, '2026-12-20', 'machine audit'],
      [memory.split('\n')[3], rel, 'Hardware', 'New evidence.', '2026-12-20', 'machine audit'],
      ['## Subject facts', rel, 'Hardware', 'New evidence.', '2026-12-20', 'machine audit'],
      [memory.split('\n')[6], rel, 'Hardware', 'Existing hardware notes.', '2026-12-20', 'machine audit'],
      [memory.split('\n')[6], rel, 'Absent', 'New evidence.', '2026-12-20', 'machine audit'],
      [memory.split('\n')[6], rel, 'Hardware', 'New evidence.', '2026-02-30', 'machine audit'],
      [memory.split('\n')[6], rel, 'Hardware', 'New evidence.', '2026-12-20', 'bad\nsource'],
    ]) assert.throws(() => repo.moveChecked(...args))
    assert.equal(readFileSync(join(dir, rel), 'utf8'), settled)
    assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), gone)
    assert.equal(readFileSync(join(dir, 'memory/logs/indexer-calls'), 'utf8'), 'index\n')
  } finally { rmSync(dir, { recursive: true, force: true }) }
})

test('a failed move gate or refresh restores the owner, lookup row and counts together', () => {
  for (const fail of ['gate', 'finder']) {
    const { dir, repo, memory, owner } = fixture(fail === 'finder')
    const measured = '**Measured 2026-12-20 — generated by `bin/dsh-optimisemd counts --write`; never hand-edited:** 2 fact rows · 0 rules · 0 daily logs · 0 memory-detail parts · 1 runbooks · 0 nightly steps · `MEMORY.md` 0 KB · `AGENTS.md` 0 lines / 0 chars · plugin store 0/4,000 (agent) and 0/2,000 (preferences)'
    const doc = '# Process\n\n<!-- measured:start — do not hand-edit; run `bin/dsh-optimisemd counts --write` -->\n' + measured + '\n<!-- measured:end -->\n\n## After\n'
    writeFileSync(join(dir, 'docs/memory-process.md'), doc)
    if (fail === 'gate') writeFileSync(join(dir, 'scripts/check-memory-index.sh'), '#!/bin/sh\nexit 1\n')
    try {
      const row = '- **Existing finding.** (2026-01-02) — `docs/memory-details/01.md`'
      assert.throws(() => repo.moveChecked(row, 'docs/memory-details/01.md', 'Hardware', 'New evidence.', '2026-12-20', 'audit'))
      assert.equal(readFileSync(join(dir, 'MEMORY.md'), 'utf8'), memory)
      assert.equal(readFileSync(join(dir, 'docs/memory-details/01.md'), 'utf8'), owner)
      assert.equal(readFileSync(join(dir, 'docs/memory-process.md'), 'utf8'), doc)
    } finally { rmSync(dir, { recursive: true, force: true }) }
  }
})
