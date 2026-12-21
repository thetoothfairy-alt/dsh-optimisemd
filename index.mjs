// dsh-optimisemd — tier-0 memory for DSH: a Rust store behind a native addon, plus the frozen snapshot the
// session reads at its first assembly. The host surface is small on purpose: tools + systemPrompt, plus an optional
// runtime skill when the host offers a skill registry.
// Everything that can be wrong (caps, unique-match, audit) lives in Rust, and the host-free halves live
// in lib/ so they can be tested without a harness.

import { defineTool } from '@deepseek-ai/dsh-tools'
import Schema from '@deepseek-ai/schemastery'
import { dbPathOf, loadNative } from './lib/native.mjs'
import { registerPromptAuditSkill } from './lib/prompt-audit.mjs'
import { MEMORY_DESCRIPTION, MEMORY_OUTPUT_SCHEMA, MEMORY_PARAMETERS, executeMemoryAction } from './lib/action.mjs'
import { RECORD_DESCRIPTION, RECORD_OUTPUT_SCHEMA, RECORD_PARAMETERS, WARNING_PARAMETERS, WARNING_OUTPUT_SCHEMA, WITHDRAW_PARAMETERS, AMEND_DESCRIPTION, AMEND_PARAMETERS, AMEND_OUTPUT_SCHEMA, MOVE_DESCRIPTION, MOVE_PARAMETERS, MOVE_OUTPUT_SCHEMA, executeRecord, executeKeepInView, executeWithdrawWarning, executeAmend, executeMove, renderRecord, renderWarning, renderAmend, renderMove } from './lib/repo-action.mjs'

export const name = 'memory'
export const inject = ['tools', 'systemPrompt']

export const DEFAULT_BUDGETS = Object.freeze({ user: 2000, agent: 4000 })
export const DEFAULT_SNAPSHOT_ORDER = -50

export const Config = Schema.object({
  dbPath: Schema.string().default('').description('SQLite file; empty = $DSH_HOME/dsh-optimisemd/memory.db'),
  userCap: Schema.number().default(DEFAULT_BUDGETS.user).description('Characters for user/user-global'),
  agentCap: Schema.number().default(DEFAULT_BUDGETS.agent).description('Characters for agent/workspace'),
  snapshotOrder: Schema.number().default(DEFAULT_SNAPSHOT_ORDER).description('systemPrompt section order'),
})

export function makeSaveTool(RepoWriter) {
  return defineTool({
    name: 'memory_save',
    description: RECORD_DESCRIPTION,
    parameters: RECORD_PARAMETERS,
    output: { schema: RECORD_OUTPUT_SCHEMA, render: (_args, value) => [{ type: 'text', text: renderRecord(value) }] },
    execute: (args, exec) => executeRecord(RepoWriter, args, exec),
  })
}

export function makeKeepInViewTool(RepoWriter) {
  return defineTool({
    name: 'memory_keep_in_view',
    description: 'Admit a short always-read warning that references existing evidence. Changes MEMORY.md and reconciles generated counts in docs/memory-process.md, never the evidence owner.',
    parameters: WARNING_PARAMETERS,
    output: { schema: WARNING_OUTPUT_SCHEMA, render: (_args, value) => [{ type: 'text', text: renderWarning(value, 'admit') }] },
    execute: (args, exec) => executeKeepInView(RepoWriter, args, exec),
  })
}

export function makeWithdrawWarningTool(RepoWriter) {
  return defineTool({
    name: 'memory_withdraw_warning',
    description: 'Withdraw one exact warning row from MEMORY.md and reconcile generated counts in docs/memory-process.md. The evidence owner stays intact.',
    parameters: WITHDRAW_PARAMETERS,
    output: { schema: WARNING_OUTPUT_SCHEMA, render: (_args, value) => [{ type: 'text', text: renderWarning(value, 'withdraw') }] },
    execute: (args, exec) => executeWithdrawWarning(RepoWriter, args, exec),
  })
}

export function makeAmendTool(RepoWriter) {
  return defineTool({
    name: 'memory_amend',
    description: AMEND_DESCRIPTION,
    parameters: AMEND_PARAMETERS,
    output: { schema: AMEND_OUTPUT_SCHEMA, render: (_args, value) => [{ type: 'text', text: renderAmend(value) }] },
    execute: (args, exec) => executeAmend(RepoWriter, args, exec),
  })
}

export function makeMoveTool(RepoWriter) {
  return defineTool({
    name: 'memory_move',
    description: MOVE_DESCRIPTION,
    parameters: MOVE_PARAMETERS,
    output: { schema: MOVE_OUTPUT_SCHEMA, render: (_args, value) => [{ type: 'text', text: renderMove(value) }] },
    execute: (args, exec) => executeMove(RepoWriter, args, exec),
  })
}

export function makeMemoryTool(store, native) {
  return defineTool({
    name: 'memory',
    description: MEMORY_DESCRIPTION,
    parameters: MEMORY_PARAMETERS,
    output: { schema: MEMORY_OUTPUT_SCHEMA, render: (_args, value) => [{ type: 'text', text: native.renderMemory(JSON.stringify(value)) }] },
    execute: (args, exec) => executeMemoryAction(store, args, exec),
  })
}

export function apply(ctx, config = {}) {
  if (typeof ctx.inject === 'function') {
    // Optional: a host without a skill registry still gets every memory tool.
    ctx.inject(['skills'], (scoped) => registerPromptAuditSkill(scoped))
  } else {
    registerPromptAuditSkill(ctx)
  }
  const native = loadNative()
  const budgets = { user: config.userCap ?? DEFAULT_BUDGETS.user, agent: config.agentCap ?? DEFAULT_BUDGETS.agent }
  const store = new native.MemoryStore(dbPathOf(config), budgets.user, budgets.agent)
  const snapshots = new WeakMap()

  ctx.tools.register(makeMemoryTool(store, native))
  ctx.tools.register(makeSaveTool(native.RepoWriter))
  ctx.tools.register(makeKeepInViewTool(native.RepoWriter))
  ctx.tools.register(makeWithdrawWarningTool(native.RepoWriter))
  ctx.tools.register(makeAmendTool(native.RepoWriter))
  ctx.tools.register(makeMoveTool(native.RepoWriter))

  ctx.systemPrompt.section({
    name: 'dsh-optimisemd:memory',
    order: config.snapshotOrder ?? DEFAULT_SNAPSHOT_ORDER,
    // Literal, never interpolated: a `{{…}}` inside an entry must not be expanded — or throw —
    // during prompt assembly for every model step of every session in the workspace.
    interpolate: false,
    text: (assemble) => {
      const session = assemble?.agent?.session
      if (session == null) return ''
      // Frozen per session: the first assembly's snapshot stays the session's, keyed on the session
      // object AND its id, so a mid-session write never rewrites the prompt prefix.
      const sid = String(session.id ?? '')
      const prior = snapshots.get(session)
      if (prior !== undefined && prior.id === sid) return prior.frozen
      const frozen = store.snapshot(String(session?.header?.cwd ?? process.cwd()), String(session?.header?.agentPreset ?? ''))
      snapshots.set(session, { id: sid, frozen })
      return frozen
    },
  })
}
