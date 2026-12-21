# dsh-optimisemd

Tier-0 memory for DeepSeek Harness: a small, capped store that every session reads once at its first
assembly, plus a `memory` tool to change it. The store and its rules are Rust; the plugin is a thin
host surface.

This is a redesign of a script-based memory set (promotion, demotion, creation, checks) into one
plugin package. The package is versioned in GitHub; CI tests it and releases prebuilt addons per
platform.

## Tools

| Tool | Writes | When |
|---|---|---|
| `memory` | tier 0, the capped store (`add`/`replace`/`remove`/`query`) | preferences and the workspace pointer |
| `memory_save` | one existing owning document — a dated fact, evidence text and one-line source in its named section; never `MEMORY.md` or a daily log | facts and findings; refuses duplicates and missing owners or headings |
| `memory_keep_in_view` | `MEMORY.md` — a deliberate warning row of at most 200 characters and its date, linked to existing evidence; also reconciles generated measured counts in `docs/memory-process.md`. No owner is edited | short, fresh, high-consequence reminders worth every later session seeing |
| `memory_withdraw_warning` | `MEMORY.md` — removes the exact admitted warning row and reconciles those measured counts; evidence and owners stay intact | when the warning is no longer true or needed |
| `memory_amend` | one existing owning document — replaces or removes one exact passage; on `MEMORY.md` only one complete ordinary lookup row outside warnings; reconciles affected counts | correcting or removing existing evidence wording, or withdrawing a retained lookup row; not for appending a fact or changing a warning |
| `memory_move` | one ordinary lookup row in `MEMORY.md` → one dated evidence entry with its source in an existing owner's uniquely named section; reconciles affected counts | deliberately relocating a retained lookup row; never automatic and never creates an owner or heading |

## Prompt audit

The plugin also registers `prompt-audit`, an on-demand skill for reviewing the wording that steers a
model. Ask for an audit of project prompts or agent instructions, tool descriptions, or the request
settings and assembly code that builds them. The review reports the highest-impact findings with
evidence and a proposed unified diff. It is an advisory procedure executed by the model: it does not
scan automatically, run project code or prompts, or measure whether a change helps. Compatibility
with the target model, project, and other instructions comes first; brevity is not the goal, and a
proposed change may add text. Nothing is edited without explicit consent. Deliberately set gates and
safety, security, and permission controls are protected.

This is separate from the memory tools and repository maintenance: it audits instruction quality,
not stored facts, document links, or memory hygiene.

## Command line

The same crate ships `dsh-optimisemd`, the binary the workspace's nightlies call:

```
dsh-optimisemd promote            # candidate report only; never moves memory
dsh-optimisemd promote --apply    # explicit legacy migration only; never scheduled
dsh-optimisemd tier0 list|add|replace|remove|query|verify|history
dsh-optimisemd check              # the workspace's index check
dsh-optimisemd export             # memory/logs/memento-export.md from a read-only store copy
dsh-optimisemd index              # refresh the ranked finder
dsh-optimisemd slim               # markdown slimming report (budgets parsed from the workspace guard)
dsh-optimisemd counts             # check the measured block in docs/memory-process.md
dsh-optimisemd counts --write     # regenerate it (the workspace's nightly does this and commits the line)
dsh-optimisemd session-index      # docs/session-index.md; --check fails when stale
dsh-optimisemd session-commits    # docs/session-commits.md over --days
dsh-optimisemd session-digest     # memory/logs/session-digest.md
dsh-optimisemd log-index          # docs/memory-log-index.md
dsh-optimisemd self-repair        # find stale reports and broken guards; --fix rebuilds the reports
dsh-optimisemd landmine add …     # one hard-won line + its reproduction, guard as the gate
dsh-optimisemd check [paths…]     # the MEMORY.md index rules (the bash gate wraps this)
dsh-optimisemd docs-check         # active links, anchors, evidence coverage and lifecycle metadata
dsh-optimisemd revise request.json [--apply]
dsh-optimisemd memory-amend --owner DOC --old TEXT [--new-text TEXT]  # omit or empty --new-text removes
dsh-optimisemd memory-move --row ROW --owner DOC --anchor HEADING --text TEXT --provenance SOURCE [--date YYYY-MM-DD]
dsh-optimisemd find --context QUERY… # expand ranked hits through successors, read-only
dsh-optimisemd baseline [--request QUERY]…
```

### Maintenance interfaces

`baseline` is read-only. It records MEMORY bytes and rows, active markdown file/byte counts, and
the caller-supplied fixed requests. Each `--request` runs `find --json` against the **existing**
index and records the finder's returned sections, the context actually returned after bounded
successor expansion, and any unavailable result with its reason. It never creates or refreshes an
index and never writes memory, status or indexes. Prompt token usage is `null` with
`token_telemetry: "unavailable"`: prompt assembly happens outside this package. When the index or
finder is absent, the request still appears in the report and its unavailable reason is explicit.
Repeated identical requests are kept in order. Query words are split on whitespace for this
interface.

`find --context` is opt-in; ordinary `find` retains its existing indexing behaviour. Context retrieval
requires an existing index and finder. Each ranked hit is expanded to its current same-heading
section (at most 6000 bytes, with `truncated` marked). Superseded documents follow validated
successor markers. Invalid lifecycle metadata, a missing or unreadable source, an absent heading or
an unavailable finder is represented by an unavailable entry, never fabricated content. Exit status
is 0 only when nothing was unavailable, 1 when some content was unavailable, and 2 when no read-only
lookup could start. This identifies what was returned; it cannot attribute the tokens a host later
places into a prompt.

`docs-check` checks active workspace markdown: local links, images and references (including GitHub
heading anchors and duplicate headings), backticked lesson references in detail indexes with their
line tokens, rule rows in `docs/RULES.md`, and lifecycle metadata. Findings are reported with path,
line, code and message; exit 1 means findings. Duplicate heading fragments are reported rather than
silently choosing one target. A historical fragment link is exempt on the same line with
`<!-- optimisemd: historical-link -->`; this never exempts a missing file. An absence of evidence
on a rule row may be explicitly exempted with `<!-- optimisemd: evidence-exempt: reason -->` where
the reason is nonempty. Redirects are not assumed to prove content: registered documents and
lifecycle successors must resolve to existing regular files; unknown status, retired successors,
missing targets and cycles are findings.

Lifecycle markers live in the first three lines, either on line 1 or immediately below the top-level
heading. Only one marker per document is allowed. The supported form is
`<!-- optimisemd: lifecycle status=superseded successor=docs/new.md -->`. Status is `current`,
`superseded` or `retired`; `date` is an optional real calendar date. Only superseded documents have
a required relative markdown successor; current and retired documents may not name one. An unmarked
document is implicitly current. A superseded document resolves only through a valid chain ending
at an unmarked or current document. `retired` means deliberately inactive and terminal.

Revision requests are JSON: `path` (active markdown, not memory or logs), `find` (must occur exactly
once), `replace` (different from find), `reason`, optional string array `evidence`, optional `date`,
and optional `successor`. Dry-run prints the planned change without writing. `--apply` writes only
after validation and appends a JSON line to `memory/logs/revisions.jsonl` containing the old and new
wording, reason, evidence, time, and successor when present. Existing wording and any existing
review dates in the document are preserved; this tool does not supply a new review date. Retired
documents cannot be revised, ambiguous or already-changed wording is refused, and a supplied
successor must agree with the replacement's superseded marker and valid chain. Malformed history,
duplicate identifiers and failed writes refuse the operation.

Revision and memory saves use the same transaction mechanism. Before changing a target, the operation verifies that its contents still match the bytes it prepared from. An exclusive operating-system lock serializes cooperating writers in the same workspace from recovery through target writes, the workspace check, and commit; the lock is released if a process exits abruptly. The prepared changes, including original and intended raw bytes, are recorded in a pending journal under `memory/logs/`. Each target is then replaced atomically, and the mandatory workspace checker runs against those new contents before the transaction is marked committed. A failed check or write restores this operation's files and removes files it created. Rollback never overwrites a file changed concurrently since the write: such a conflict is reported as an incomplete rollback, the untouched file is preserved, and the pending record remains.

A process killed while targets are being written can leave a partial change visible until the transaction is recovered; the files are not committed as an all-or-nothing group. The next checked write in that workspace automatically finishes an unfinished transaction before doing its own work: it restores the original raw bytes of each file that still has the transaction's intended bytes, removes newly created files, and clears the record. A file changed again since the interrupted write is reported and left untouched. An unreadable record, an unknown version or an unsafe path refuses recovery and further checked writes. Recovery is not immediate and is not a background service; readers and writers that bypass this mechanism are not locked out.

Core creation (`Repo::save`), `Repo::save_checked`, in-place supersession, day appends, revision and memory saves, promotion application, lesson and landmine changes, report regeneration, index refreshes, and generated counts all use checked writes and the shared transaction. A missing checker refuses a write. Promotion stages all of its changes before writing and keeps its backup copies; a failed check restores the promoted documents, removes anything the failed operation created, and leaves the backup directory for inspection.

Generated counts are verified against their source content by the same workspace check as the memory index, including when `counts --write` replaces the measured block. A failed shared check restores the previous block. Reports refuse an empty output when their source has content. The new commands do not install themselves, change a scheduler, edit live memory or run against the live workspace in tests.

## Architecture

```
session first assembly ──▶ systemPrompt section (order -50) ──▶ frozen snapshot (Rust render)
model calls memory tool ──▶ lib/action.mjs ──▶ native addon ──▶ rusqlite (WAL) + audit table
```

- `crates/optimisemd-core` — the store: caps (user 2000 / agent 4000 chars), unique-substring
  replace/remove, audit rows, snapshot rendering, import from `dsh-memento`.
- `crates/optimisemd-node` — the N-API addon (napi-rs), exposed as `MemoryStore`.
- `lib/native.mjs`, `lib/action.mjs` — host-free halves: addon lookup, DB path, tool body.
- `index.mjs` — the cordis plugin: `apply` registers the tools, the snapshot section, and the
  on-demand `prompt-audit` skill. `lib/prompt-audit.mjs` supplies its registration metadata;
  `skills/prompt-audit/SKILL.md` holds the procedure read at invocation time.
- `cordis.patch.yml` — the bundle patch `dsh` composes.

The snapshot is frozen per session (a WeakMap keyed by the session), so a mid-session write never
changes the prompt prefix.

## Install

From a tag the release workflow attaches the linux-x64 and win32-x64 addons only. The darwin-arm64
addon is not built or attached by that workflow: the owner must build the current tag with
`scripts/build-macos-air.sh` and attach it to the same release. `AIR_HOST` must name the Mac alias
and is deliberately not stored in this repository. A checked-in addon may predate the installed
package version. `prepare` keeps the release's prebuilt addon when it matches the platform and only builds from source when
it is missing (or `pnpm build` forces a rebuild):

```sh
cd ~/.dsh/profiles/web
dsh plugin --profile web add github:thetoothfairy-alt/dsh-optimisemd#v0.4.3
```

`dsh` prints the exact `allowBuilds` key to paste into the profile's `pnpm-workspace.yaml` the first time (pnpm blocks
git-hosted build scripts until allowed); paste it and re-run the command. `pnpm peers check` then reports `@deepseek-ai/cordis`
and `@deepseek-ai/dsh-tools` as missing peers — the harness supplies them at runtime, the same way `dsh-memento` gets them.

From a checkout (development — needs the Rust toolchain; `prepare` builds the addon):

```sh
dsh plugin --profile web add link:/path/to/dsh-optimisemd
bash scripts/build-native.sh
```

`dsh plugin add` also appends the package to the profile's `dsh.profile.bundles`, and its own
`cordis.patch.yml` mounts the row; verify with `dsh --profile <name> --dump-config | grep -A3 'id: memory'`.
Per-profile overrides (for example a different database file) go in the profile's `cordis.patch.yml`:

```yaml
- id: memory
  config:
    dbPath: /tmp/scratch-memory.db
```

## Gated saves

The five Markdown write tools above (`memory_save`, `memory_keep_in_view`,
`memory_withdraw_warning`, `memory_amend` and `memory_move`) use the same checked transaction: backup
to `memory/logs/`, current-byte check, lock, atomic change, workspace gate with rollback on failure,
and finder refresh. An amendment accepts one nonempty exact passage that occurs once, a different
replacement, or an empty replacement to remove it. On `MEMORY.md` the passage must be one complete
ordinary lookup row outside the warning section. A move requires the exact ordinary row, an existing
owner and unique heading, nonempty evidence and a one-line source; the date defaults to today. Both
refuse malformed requests, missing or repeated matches, duplicate evidence, generated owners and
no-ops before changing files. A move restores both files if the gate or index refresh fails. They require
`scripts/check-memory-index.sh`, which must exist and pass. If it is missing, the save is refused
before any file or audit log is written and reports **not checked**. If it exists but cannot run
or reports findings, the save is rolled back. There is no built-in substitute that silently passes.
`docs-check` and `revise` use the separate active-document checker and do not depend on a workspace
script or POSIX shell. Finder invocation, however, still needs an executable or a shell to run a
script. On Windows a POSIX shell means Git for Windows; tests that require one are marked with
`REQUIRE_SHELL=1` in the Windows matrix.

## Build and test

```sh
pnpm build     # cargo build --release + native/dsh-optimisemd.<os>-<arch>.node
pnpm test      # host-free JavaScript tests
cargo test --workspace --locked # Rust store, native, CLI and temporary-fixture integration tests
```

Building stages the addon under a temporary name, then switches the destination. On Linux and
macOS, renaming keeps a running app on its loaded file until restart; the next process gets the
new one. On Windows the build uses Node's rename, which should refuse while the old addon is
loaded and leave it unchanged (with the temporary file removed). The simulated Windows failure is
tested, but replacing a loaded DLL has not been exercised on a Windows host. If the build refuses,
stop the processes using the addon and retry; the existing addon remains usable until then.

The maintenance tests create temporary fixtures only. They do not install the plugin, alter a
scheduler, write live memory or invoke the workspace finder. The full suite includes both the old
behaviour and the new maintenance interfaces.

## Releasing

A release tag is written after the gates are green, and once a release exists it is never moved or
force-pushed: the fix is a new version, because a tag is what people pin and what caches hold. A tag
that has never had a release attached may be re-pointed when CI finds a fault (0.4.9 was, twice),
and the release record says which commit it finally named.

- CI (`release.yml`) runs format, clippy, the Rust tests and the host tests on Ubuntu **and**
  Windows, then builds the linux-x64 and win32-x64 install files from the tag.
- The third install file (macOS) has no CI runner on this plan; it is produced outside CI.
- Publish is blocked by a red test run and by a tag mismatch with `package.json`. The workflow
  does not compare the tag with `Cargo.toml`; keep both versions equal when preparing a release.

## Migrating from dsh-memento

`MemoryStore.importFromMemento(path)` copies entries idempotently (same ids, audit row per import).
The migration procedure — copy the store, switch the profile, keep the old package installed for one
week, roll back by removing the row — is in the design note this repo was created from
(`docs/plans/2026-11-13-memory-plugin.md` in the workspace that owns it).

## Scope and remaining limits

The maintenance commands report and inspect; they do not decide whether prose is true or approve
their own evidence. The built-in document checker is not a full prose, security or freshness audit.
The baseline records what was returned by the existing finder and the expanded sections, not what
a particular host actually assembled into its prompt. The existing CLI command names and
arguments still work; their memory-changing operations now share the workspace checker and
transaction. A `<!-- optimisemd: redirect: docs/new.md -->` comment on the same source line redirects that
line’s local link to the named existing target; its fragment is checked on that target. Redirect
targets cannot escape the workspace and the comment does not exempt a missing destination.

Abrupt-exit recovery happens during the next checked write in that workspace; it does not run at
boot, on a timer, or when another program reads or writes the files. Read-only checks, queries and
baseline inspection do not recover an interrupted write. A conflict, unreadable journal or
unavailable checker can prevent recovery and the new operation. The lock covers only processes that
use this mechanism, and a non-cooperating editor, reader or external deletion can still race a
check or replacement. Distribution still requires the normal release and installation steps; these
local commands do not perform either.
