// The memory tool's body and its result contract, host-free so it is unit-testable.
import { agentKeyOf, sessionOf, workspaceKeyOf } from './native.mjs'

export const MEMORY_DESCRIPTION =
  'Tier-0 memory: small, always-visible facts for this workspace. add/replace/remove/query. ' +
  'The store is capped (user 2000, agent 4000 characters); consolidate instead of growing it. ' +
  'Beliefs live in the repo (MEMORY.md, docs/); this store holds preferences and pointers.'

export const MEMORY_PARAMETERS = Object.freeze({
  action: { type: 'string', required: true, enum: ['add', 'replace', 'remove', 'query'], description: 'What to do.' },
  track: { type: 'string', enum: ['user', 'agent'], description: 'add only; defaults to agent. user = owner preferences, agent = workspace pointer.' },
  scope: { type: 'string', enum: ['user-global', 'workspace'], description: 'add only; defaults to workspace. user-global everywhere; workspace only here.' },
  text: { type: 'string', description: 'Entry text (add/replace) or the search text (query).' },
  match: { type: 'string', description: 'Unique substring identifying the entry (replace/remove).' },
  tags: { type: 'array', items: { type: 'string' }, description: 'add only. Short labels, not sentences. Use the exact label "pointer" only for a real pointer under 250 characters: for an agent-track entry, the store check then skips its retelling and missing-repo-pointer findings.' },
  limit: { type: 'number', description: 'Positive whole number of query hits (default 10).' },
})

const entryOf = (e) => ({ id: e.id, track: e.track, scope: e.scope, text: e.text })

/** The result schema a successful body must satisfy; also drives the tool's output contract. */
export const MEMORY_OUTPUT_SCHEMA = Object.freeze({
  type: 'object',
  additionalProperties: false,
  properties: {
    ok: { type: 'boolean', required: true },
    action: { type: 'string', required: true },
    id: { type: 'string' },
    entry: { type: 'object', additionalProperties: false, properties: { id: { type: 'string', required: true }, track: { type: 'string', required: true }, scope: { type: 'string', required: true }, text: { type: 'string', required: true } } },
    entries: { type: 'array', items: { type: 'object', additionalProperties: false, properties: { id: { type: 'string', required: true }, track: { type: 'string', required: true }, scope: { type: 'string', required: true }, text: { type: 'string', required: true } } } },
    usage: { type: 'object', additionalProperties: false, properties: { userUsed: { type: 'integer', required: true }, userCap: { type: 'integer', required: true }, agentUsed: { type: 'integer', required: true }, agentCap: { type: 'integer', required: true } } },
    error: { type: 'string' },
  },
})

export async function executeMemoryAction(store, args, exec) {
  exec?.signal?.throwIfAborted?.()
  try {
    switch (args.action) {
      case 'add': {
        const id = store.add(
          args.track ?? '',
          args.scope ?? '',
          args.text ?? '',
          args.tags ?? [],
          'memory-tool',
          workspaceKeyOf(exec?.agent?.session?.header?.cwd),
          agentKeyOf(exec),
          sessionOf(exec),
        )
        return { ok: true, action: 'add', id, usage: store.usage() }
      }
      case 'replace':
        return {
          ok: true,
          action: 'replace',
          entry: entryOf(store.replace(args.match ?? '', args.text ?? '', sessionOf(exec), workspaceKeyOf(exec?.agent?.session?.header?.cwd), agentKeyOf(exec))),
          usage: store.usage(),
        }
      case 'remove':
        return {
          ok: true,
          action: 'remove',
          entry: entryOf(store.remove(args.match ?? '', sessionOf(exec), workspaceKeyOf(exec?.agent?.session?.header?.cwd), agentKeyOf(exec))),
          usage: store.usage(),
        }
      case 'query': {
        // The limit is validated here, not left to the native conversion: NaN, negatives and
        // fractions must refuse cleanly instead of throwing across the boundary.
        const raw = args.limit ?? 10
        const limit = typeof raw === 'number' && Number.isSafeInteger(raw) && raw > 0 ? raw : null
        if (limit === null) {
          return { ok: false, action: 'query', error: `limit must be a positive whole number, got ${JSON.stringify(raw)}` }
        }
        return { ok: true, action: 'query', entries: store.query(args.text ?? '', limit, sessionOf(exec), workspaceKeyOf(exec?.agent?.session?.header?.cwd), agentKeyOf(exec)).map(entryOf) }
      }
      default:
        return { ok: false, action: String(args.action), error: `unknown action ${String(args.action)}` }
    }
  } catch (cause) {
    return { ok: false, action: String(args.action), error: String(cause?.message ?? cause) }
  }
}
