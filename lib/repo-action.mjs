// The repo-side tool's body, host-free. One call creates a fact the way the memory process says: a dated index row, its
// detail section, and the day's line.
import { resolve } from 'node:path'

export const SAVE_DESCRIPTION =
  'Save a fact to the workspace memory: a dated row in MEMORY.md (max 200 characters), optionally its section in a ' +
  'docs/memory-details part, and the line in memory/<date>.md. The pointer must be a detail part, a runbook, a skill or ' +
  'docs/hard-won.md. Refuses duplicates and rows that are too long.'

export const SAVE_PARAMETERS = Object.freeze({
  text: { type: 'string', required: true, description: 'The fact, one sentence, max 200 characters.' },
  pointer: { type: 'string', required: true, description: 'Where the detail lives: docs/memory-details/<part>.md, a runbook, a skill, or docs/hard-won.md.' },
  section: { type: 'string', description: 'MEMORY.md ### heading to insert under. Required when the file has no "## Subject facts": pass one of its "## " headings.' },
  part: { type: 'string', description: 'Detail part file name, e.g. 12-my-subject.md (with slug and detail).' },
  slug: { type: 'string', description: 'Section slug inside the part (no spaces).' },
  detail: { type: 'string', description: 'The long form for the part section.' },
  date: { type: 'string', description: 'YYYY-MM-DD (default: today, local).' },
})

export const SAVE_OUTPUT_SCHEMA = Object.freeze({
  type: 'object',
  additionalProperties: false,
  properties: {
    ok: { type: 'boolean', required: true },
    row: { type: 'string' },
    part: { type: 'string' },
    day: { type: 'string' },
    error: { type: 'string' },
  },
})

export const localDate = (d = new Date()) =>
  `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`

export async function executeRepoAction(repoCtor, args, exec) {
  exec?.signal?.throwIfAborted?.()
  try {
    // Defence in depth: the Rust side refuses these too, but tool input must not even reach a join
    // that could point outside the workspace (a `..` part once wrote arbitrary files).
    const part = args.part ?? null
    if (part != null && (part.includes('..') || part.includes('/') || part.includes('\\') || !part.endsWith('.md'))) {
      return { ok: false, error: `part must be one file name like 01-subject.md inside docs/memory-details, got ${JSON.stringify(part)}` }
    }
    const slug = args.slug ?? null
    if (slug != null && !/^[a-z0-9-]+$/.test(slug)) {
      return { ok: false, error: `slug must be lowercase letters, digits and dashes, got ${JSON.stringify(slug)}` }
    }
    const pointer = args.pointer ?? ''
    if (pointer.includes('..') || pointer.includes('`') || /[\n\r\\]/.test(pointer)) {
      return {
        ok: false,
        error: `pointer refused: ${JSON.stringify(pointer)} is not a docs/memory-details/ part, a runbook, a skill or docs/hard-won.md`,
      }
    }
    const root = resolve(exec?.agent?.session?.header?.cwd ?? process.cwd())
    const repo = new repoCtor(root)
    const written = repo.saveChecked(
      args.text ?? '',
      args.date ?? '',
      args.pointer ?? '',
      args.section ?? null,
      args.part ?? null,
      args.slug ?? null,
      args.detail ?? null,
    )
    return { ok: true, row: written.row, part: written.part ?? '', day: written.day ?? '' }
  } catch (cause) {
    return { ok: false, error: String(cause?.message ?? cause) }
  }
}


// Default saves go to the record's owner. MEMORY.md admission is a separate deliberate action.
export const RECORD_DESCRIPTION = 'Record a dated fact in an existing owning document section. Does not edit MEMORY.md or a daily log.'

export const RECORD_PARAMETERS = Object.freeze({
  text: { type: 'string', required: true, description: 'The fact to record, in its established wording.' },
  owner: { type: 'string', required: true, description: 'Existing owning markdown document, relative to the workspace.' },
  anchor: { type: 'string', required: true, description: 'Exact title of one existing heading inside the owner.' },
  provenance: { type: 'string', required: true, description: 'One line naming where this came from.' },
  date: { type: 'string', description: 'YYYY-MM-DD (default: today, local).' },
})

export const RECORD_OUTPUT_SCHEMA = Object.freeze({
  type: 'object', additionalProperties: false,
  properties: {
    ok: { type: 'boolean', required: true }, owner: { type: 'string' }, anchor: { type: 'string' }, error: { type: 'string' },
  },
})

export const AMEND_DESCRIPTION = 'Revise or remove one exact passage in an owning document, or one lookup row in MEMORY.md. Changes are checked, backed up and logged; MEMORY.md changes also reconcile generated counts.'
export const AMEND_PARAMETERS = Object.freeze({
  owner: { type: 'string', required: true, description: 'Owning markdown document, or MEMORY.md for one lookup row.' },
  old: { type: 'string', required: true, description: 'Exact passage to replace. For MEMORY.md, one complete lookup row, without its line ending.' },
  newText: { type: 'string', description: 'Replacement passage; omit or pass an empty string to remove the old passage.' },
})
export const AMEND_OUTPUT_SCHEMA = Object.freeze({
  type: 'object', additionalProperties: false,
  properties: { ok: { type: 'boolean', required: true }, owner: { type: 'string' }, error: { type: 'string' } },
})
export const MOVE_DESCRIPTION = 'Move one exact lookup row from MEMORY.md into an existing section of its owning document as dated evidence. The lookup, evidence and generated counts change together or not at all.'
export const MOVE_PARAMETERS = Object.freeze({
  row: { type: 'string', required: true, description: 'Exact lookup row in MEMORY.md, without its line ending.' },
  owner: { type: 'string', required: true, description: 'Existing owning markdown document, relative to the workspace.' },
  anchor: { type: 'string', required: true, description: 'Exact title of one existing heading inside the owner.' },
  text: { type: 'string', required: true, description: 'Evidence wording to record in the owner.' },
  date: { type: 'string', description: 'YYYY-MM-DD for the evidence (default: today, local).' },
  provenance: { type: 'string', required: true, description: 'One line naming where the evidence came from.' },
})
export const MOVE_OUTPUT_SCHEMA = RECORD_OUTPUT_SCHEMA

export const WARNING_PARAMETERS = Object.freeze({
  text: { type: 'string', required: true, description: 'Short operative warning or prohibition, one line, at most 200 characters.' },
  owner: { type: 'string', required: true, description: 'Existing owning document holding the evidence.' },
  anchor: { type: 'string', required: true, description: 'Exact title of one existing heading in that owner.' },
  date: { type: 'string', description: 'YYYY-MM-DD (default: today, local).' },
})

export const WARNING_OUTPUT_SCHEMA = Object.freeze({
  type: 'object', additionalProperties: false,
  properties: { ok: { type: 'boolean', required: true }, row: { type: 'string' }, error: { type: 'string' } },
})

export const WITHDRAW_PARAMETERS = Object.freeze({
  row: { type: 'string', required: true, description: 'Exact warning row returned when it was admitted.' },
})

function workspaceRoot(exec) { return resolve(exec?.agent?.session?.header?.cwd ?? process.cwd()) }

function failure(cause) { return { ok: false, error: String(cause?.message ?? cause) } }

export async function executeRecord(repoCtor, args, exec) {
  exec?.signal?.throwIfAborted?.()
  try {
    const repo = new repoCtor(workspaceRoot(exec))
    const got = repo.recordChecked(args.text ?? '', args.date ?? '', args.owner ?? '', args.anchor ?? '', args.provenance ?? '')
    return { ok: true, owner: got.owner, anchor: got.anchor }
  } catch (cause) { return failure(cause) }
}

export async function executeKeepInView(repoCtor, args, exec) {
  exec?.signal?.throwIfAborted?.()
  try {
    const repo = new repoCtor(workspaceRoot(exec))
    const got = repo.keepInViewChecked(args.text ?? '', args.date ?? '', args.owner ?? '', args.anchor ?? '')
    return { ok: true, row: got.row }
  } catch (cause) { return failure(cause) }
}

export async function executeWithdrawWarning(repoCtor, args, exec) {
  exec?.signal?.throwIfAborted?.()
  try {
    const repo = new repoCtor(workspaceRoot(exec))
    const got = repo.withdrawWarningChecked(args.row ?? '')
    return { ok: true, row: got.row }
  } catch (cause) { return failure(cause) }
}

export async function executeAmend(repoCtor, args, exec) {
  exec?.signal?.throwIfAborted?.()
  try {
    const repo = new repoCtor(workspaceRoot(exec))
    const got = repo.amendChecked(args.owner ?? '', args.old ?? '', args.newText ?? '')
    return { ok: true, owner: got.owner }
  } catch (cause) { return failure(cause) }
}

export async function executeMove(repoCtor, args, exec) {
  exec?.signal?.throwIfAborted?.()
  try {
    const repo = new repoCtor(workspaceRoot(exec))
    const got = repo.moveChecked(args.row ?? '', args.owner ?? '', args.anchor ?? '', args.text ?? '', args.date ?? '', args.provenance ?? '')
    return { ok: true, owner: got.owner, anchor: got.anchor }
  } catch (cause) { return failure(cause) }
}

export function renderRecord(value) {
  if (!value?.ok) return `record failed: ${value?.error ?? ''}`
  return `recorded in ${value.owner} § ${value.anchor}`
}
export function renderWarning(value, action) {
  if (!value?.ok) return `${action} failed: ${value?.error ?? ''}`
  return action === 'admit' ? `in view: ${value.row}` : `withdrawn: ${value.row}`
}

export function renderAmend(value) {
  if (!value?.ok) return `amend failed: ${value?.error ?? ''}`
  return `amended ${value.owner}`
}
export function renderMove(value) {
  if (!value?.ok) return `move failed: ${value?.error ?? ''}`
  return `moved to ${value.owner} § ${value.anchor}`
}
