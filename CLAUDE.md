# Farder — working agreement for AI assistants

Farder is a privacy-centric, self-hosted communication platform (Rust server +
crates, React/TypeScript + Tauri client). The product promise is privacy and
security: cryptographic identity, E2EE, IP masking via relays, self-hosting.
**That promise is only real if the features are actually wired up and exercised.**

## The verify-before-done rule (REQUIRED)

Do not claim any feature is "done", "working", "fixed", or "shipping" until you
have **run it and observed the result**. Code that compiles and has passing unit
tests is NOT verified — unit tests check each layer in isolation; they do not
prove the layers are wired together or that the feature is reachable in the real
flow.

Before marking work complete:

1. **Exercise the real path**, not a proxy. For a UI feature, that means the
   actual click → Tauri command → server round-trip → result. For a Rust change,
   run the relevant integration/e2e test or a one-off that drives the real path.
2. **Show the evidence** — the command output, the test result, the observed
   behavior. State plainly what you ran and what you saw. If you could not run
   it (e.g. needs the GUI/audio, which WSL lacks), say so explicitly and mark it
   UNVERIFIED rather than implying it works.
3. **For security/privacy features, verify by observation, not by reading code.**
   "The code calls `encrypt()`" is not enough. Capture the bytes that actually
   leave the process and assert they are ciphertext; confirm the server/relay
   never receives plaintext or the real client IP. Trace the *real* send path and
   confirm the security step is on it.

## Past bugs: look them up first, write them down after (REQUIRED)

- **Something is broken?** Before forming a theory, search `docs/solutions.md` by symptom
  then the fix commits (`git log -i --grep=<word>`).
  Say what you found, even if it is nothing. If it was fixed before, check whether that fix is still in place before writing
  a new one. (A hook, `.claude/hooks/recall-solutions.py`, suggests matches; they are keyword hits, not answers.)
- **Every bug fix adds an entry to `docs/solutions.md` in the same commit:** symptom, cause (or "cause not proven"), fix with
  file. If the bug came back, say why the first fix did not hold. That file is public: no personal
  details and no weakness that is not fixed yet.

## Known failure mode: the untyped frontend↔backend seam

`invoke("some_command")` in the client is a **plain string**. Nothing checks at
compile time that a matching `#[tauri::command]` exists and is registered in the
`generate_handler!` list in `client/src-tauri/src/lib.rs` (the app library; `main.rs` is a one-line wrapper). A whole feature can
"exist" on both sides yet be dead because the names don't line up or the command
was never registered (this is exactly how voice-channel join shipped broken).

When adding or touching a Tauri command:
- Confirm the `invoke("X")` name, the `#[tauri::command] fn X`, and the entry in
  `generate_handler!` all agree.
- The frontend↔backend command seam can be audited mechanically: every
  `invoke("...")` name must appear in the handler list. Keep it at zero drift.
  `python3 scripts/seam_audit.py`.

**The seam lining up is not the same as the feature being reachable.** A command
can be written, registered, documented and wrapped in `tauri-bridge.ts` while
nothing in the app ever calls the wrapper — blocking shipped with no way to
unblock, "delete my data" shipped with no UI, encrypted-channel search shipped
with nothing to search from. `python3 scripts/reachability_audit.py` asks whether
a path exists from the UI to each command, and fails on any unreachable command
not recorded in `scripts/dormant_allowlist.txt` with a reason. Run it alongside
the seam audit; if something is meant to be dormant, say so in the allowlist
rather than leaving it to be rediscovered.

`python3 scripts/doc_audit.py` is the same idea for the documentation rule
below: every registered command must appear in `docs/modules/tauri-commands.md`.
An undocumented command is invisible — it works, so nothing complains, and the
next person reads the implementation instead.

## Scope of trust

- **Higher trust:** logic that lives entirely inside Rust (crypto in
  `farder-crypto`, relay routing, transport) — compile-checked as a connected
  whole and unit-tested. Gaps are harder to create here.
- **Lower trust / always verify at runtime:** the frontend↔backend seam, and
  whether a security step is *actually invoked* on the real path rather than
  merely defined.

## UI must be styled and theme-compatible (REQUIRED)

Farder's component styling lives in the **per-theme CSS files**
(`client/src/themes/<id>/theme.css` — `xp-luna-blue`, `discord-dark`,
`hello-kitty`, …), not in one global stylesheet. There is **no default fallback
styling**: a new element with a `className` that no theme defines renders **raw and
unstyled** (this is exactly how the create-server relay choice shipped looking
broken — floating radios, squished inputs, run-together text). New UI is not "done"
until it is styled in the themes the user actually runs.

When you add or restructure any UI:
- **Prefer existing classes and theme CSS variables.** Reuse the app's established
  classes (`.template-card`, `.connect-input`, `.connect-section`, `.privacy-option`,
  …) and color variables (`var(--xp-blue)`, `var(--xp-panel-bg)`,
  `var(--xp-text-normal)`, `var(--xp-border)`, `var(--xp-sidebar)`, …). UI built from
  these inherits **every** theme automatically. Match an existing component's pattern
  rather than inventing a new look.
- **If you must add a new class, add its CSS to EVERY file in
  `client/src/themes/*/theme.css`**, driven by the theme's CSS variables — never
  hard-coded colors — so it looks right in all themes (including future ones).
- **Never ship a `className` with no CSS, and never hard-code colors.** Inline
  styles are acceptable for *layout* (flex, spacing, sizing) but every color,
  border, and background must come from a `var(--xp-…)` so it adapts to the theme.
- Before marking UI work complete, confirm the new elements render correctly across
  themes (e.g. `grep -l "<your-class>" client/src/themes/*/theme.css` should list
  all of them). An unstyled or hard-coded-color control is a bug, not a detail.

## Build / test commands

- Rust (all): `cargo test --workspace` (workspace root `/home/deez/farder`).
- Client crate only: `cd client/src-tauri && cargo build` / `cargo test voice::`.
- Frontend type-check: `cd client && npx tsc --noEmit` (no JS test runner).
- Run the desktop client: `cd client && npm run tauri dev` (needs a display +
  audio; **cannot run from WSL while WSLg is disabled** — see project memory).

## Documentation discipline

Farder is open source and growing; contributors (and AI agents) navigate it via
`ARCHITECTURE.md` (the one-page map) and the per-module docs under
`docs/modules/` (one doc per file or tightly-coupled group, using
`docs/modules/_TEMPLATE.md`). The goal: a junior dev can understand what a piece
of code does, how to call it, and what it connects to **without reading the
implementation**.

**Docs are treated like tests: drift is not "done".** When you add or change a
public surface, update the matching doc in the **same commit**. Before marking
any feature complete, run this checklist:

- [ ] New `#[tauri::command]`? → `docs/modules/tauri-commands.md` has an entry
      (name, params, return, side effects) and names the matching
      `invoke("...")` in `tauri-bridge.ts`.
- [ ] New Tauri event in `bridge.rs`? → `docs/modules/tauri-bridge.md` lists the
      event name, payload, and the `useServerEvents.ts` listener that consumes it.
- [ ] New public Rust fn in a crate? → the relevant `docs/modules/*.md` has an entry.
- [ ] New React hook / context action? → `frontend-hooks.md` / `frontend-state.md`.
- [ ] New crate, layer, or data-flow path? → `ARCHITECTURE.md` reflects it.

When auditing or onboarding, prefer reading these docs first; if a doc is
missing or stale for an area you touch, writing/fixing it IS part of the task.

## Autonomous issue runs (GitHub Action)

`.github/workflows/claude.yml` runs this agent automatically on every newly opened
issue (no `@claude` mention needed). When you are triggered that way:

- Work on a branch named `claude/issue-<n>`, open a PR against `main`, and put
  `Closes #<n>` in the PR body.
- **Everything above still applies** — especially the verify-before-done rule and the
  seam/reachability/doc discipline. Before opening the PR, run what you can headlessly:
  `cargo test --workspace`, `cd client && npx tsc --noEmit`, and the audits
  (`python3 scripts/seam_audit.py`, `scripts/reachability_audit.py`,
  `scripts/doc_audit.py`). Report in the PR exactly what you ran and saw.
- CI has **no display and no audio**, so the desktop client cannot run. Any UI or
  runtime behaviour is UNVERIFIED in CI — say so in the PR; never imply it works.
- If the issue is vague, risky, or out of scope, **do not guess**: comment on the
  issue with what you need and open no PR.
- Keep the diff minimal and update the matching `docs/modules/*` doc in the same PR.
- **Preserve each file's line endings.** Several files are CRLF (for example `crates/farder-protocol/src/server.rs`; check with
  `git ls-files --eol <file>`). Rewriting a whole file to LF turns a 100-line change into a 4000-line diff and wipes
  `git blame`. Before opening the PR, `git diff --stat` and `git diff --stat --ignore-cr-at-eol` must show the same counts.
- **Start from the newest `main`**, and if `main` moved while you worked, merge it in and resolve before opening the PR.
- **Wire compatibility:** `docs/modules/protocol.md` § Compatibility. Append fields and variants (`#[serde(default)]`), never
  rename or remove them; signed bytes stay positional (`rmp_serde::to_vec`), never the wire codec.
