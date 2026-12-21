// The audit is an on-demand procedure for the model, not a parser of user prompts.
// Keep it in a runtime skill so it reaches the catalog without enlarging every system prompt.
import { readFileSync } from 'node:fs'

export const PROMPT_AUDIT_NAME = 'prompt-audit'
export const PROMPT_AUDIT_DESCRIPTION = 'Audit prompts, tool descriptions, and agent instructions for obsolete, conflicting, or misdirected guidance. Produces a report and proposed diff; changes nothing without explicit consent.'

export const PROMPT_AUDIT_SKILL = Object.freeze({
  name: PROMPT_AUDIT_NAME,
  description: PROMPT_AUDIT_DESCRIPTION,
  source: 'runtime',
  invocation: Object.freeze({ modelInvocable: true, userInvocable: true }),
  content: readFileSync(new URL('../skills/prompt-audit/SKILL.md', import.meta.url), 'utf8'),
})

export function registerPromptAuditSkill(ctx) {
  // `skills` is optional. Keep older hosts and test doubles working when it is absent;
  // a real Cordis host may provide it through optional child injection.
  if (typeof ctx?.skills?.register !== 'function') return undefined
  return ctx.skills.register(PROMPT_AUDIT_SKILL)
}
