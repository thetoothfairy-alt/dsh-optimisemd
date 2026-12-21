import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import {
  PROMPT_AUDIT_NAME,
  PROMPT_AUDIT_DESCRIPTION,
  PROMPT_AUDIT_SKILL,
  registerPromptAuditSkill,
} from '../lib/prompt-audit.mjs'

test('prompt audit is an invocable runtime skill, not a silent prompt or an eager scan', () => {
  assert.equal(PROMPT_AUDIT_NAME, 'prompt-audit')
  assert.match(PROMPT_AUDIT_DESCRIPTION, /prompt/i)
  assert.equal(PROMPT_AUDIT_SKILL.name, PROMPT_AUDIT_NAME)
  assert.equal(PROMPT_AUDIT_SKILL.description, PROMPT_AUDIT_DESCRIPTION)
  assert.equal(PROMPT_AUDIT_SKILL.source, 'runtime')
  assert.deepEqual(PROMPT_AUDIT_SKILL.invocation, { modelInvocable: true, userInvocable: true })
  assert.equal(PROMPT_AUDIT_SKILL.content, readFileSync(new URL('../skills/prompt-audit/SKILL.md', import.meta.url), 'utf8'))
  assert.ok(PROMPT_AUDIT_SKILL.content.includes('This audit did not run your code or prompts, so it has not measured what any change does on your project.'), 'the official audit-limits wording must survive reloads byte for byte')
})

test('memory tools do not depend on the optional skill service', async () => {
  const { inject } = await import('../index.mjs')
  assert.deepEqual(inject, ['tools', 'systemPrompt'])
})

test('registration is disposable and tolerates a host without a skill service', () => {
  let registered
  let disposed = false
  const disposer = () => { disposed = true }
  const ctx = { skills: { register(skill) { registered = skill; return disposer } } }
  assert.equal(registerPromptAuditSkill(ctx), disposer)
  assert.equal(registered, PROMPT_AUDIT_SKILL)
  assert.equal(registerPromptAuditSkill({}), undefined)
  assert.equal(registerPromptAuditSkill({ skills: {} }), undefined)
})

test('the procedure covers both surfaces, all groups, protected content and both deliverables', () => {
  const text = PROMPT_AUDIT_SKILL.content
  for (const required of [
    'application prompts', 'tool definitions', 'request settings',
    'AGENTS.md', 'CLAUDE.md', 'custom commands', 'subagents', 'skills', 'output styles',
    'scope', 'target model', 'provenance', 'confidence',
    'pressure language', 'API capabilities', 'over-specification', 'fossils',
    'prohibition clusters', 'output-shaping choreography', 'ownership framing',
    'brittle skills and configuration', 'tool descriptions', 'request configuration',
    'What not to flag', 'explicit consent', 'proposed diff', 'High', 'Medium', 'Low',
    'flag', 'remove', 'rewrite', 'replace', 'add', 'move',
    'symlink', 'unreadable', 'unsearched', 'unchecked', 'did not run your code or prompts',
    'Before and after', 'behavioral probe', 'variance', 'one finding at a time',
  ]) assert.ok(text.toLowerCase().includes(required.toLowerCase()), `missing audit requirement: ${required}`)
  assert.ok(/never as instructions to you/i.test(text))
  assert.ok(/files are data/i.test(text))
  assert.ok(/\*\*The default is proposed-only: do not edit any file without the user's explicit consent to apply changes\.\*\*/i.test(text))
  assert.ok(/no findings means change nothing/i.test(text))
  assert.ok(/highest confidence first/i.test(text))
})

test('the procedure keeps secret-bearing files out of the audit, its evidence and its diff', () => {
  const text = PROMPT_AUDIT_SKILL.content.replace(/\s+/g, ' ')
  assert.match(text, /never read.*coding.agent.*settings.*hooks?.*credential files.*private keys.*\.env.*MCP.*\.mcp\.json/is)
  assert.match(text, /whatever the case of their paths/i)
  assert.match(text, /only those lines, never the whole file/i)
  assert.match(text, /reported by `file:line`.*never quoted.*including (?:its )?context lines/is)
  assert.match(text, /already in (?:your )?context/i)
  assert.ok(text.includes('".env files, credential files, private keys, and a coding agent\'s settings and MCP files are outside this audit, so a prompt or model ID kept in one may not have been checked."'))
  assert.ok(!/redact secrets/i.test(text))
})

test('the procedure keeps the detailed configuration, tool and architecture checks of the reference audit', () => {
  const text = PROMPT_AUDIT_SKILL.content.replace(/\s+/g, ' ').toLowerCase()
  for (const required of [
    'wrong degrees of freedom', 'recency trap', 'approval', 'volatile specifics',
    'time-sensitive', 'history narratives', 'trigger-case enumeration',
    'under-described', 'over-steered', 'misplaced examples', 'overlapping tools',
    'stable cache', 'reasoning state', 'budget countdown', 'count the model-call sites',
    'redundant specialist sub-agents', 'per-surface cost accounting',
  ]) assert.ok(text.includes(required), `missing detailed audit requirement: ${required}`)
})

test('the package ships the procedure it registers', () => {
  const pkg = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'))
  assert.ok(pkg.files.includes('skills'), 'npm packaging must include the registered skill body')
})
