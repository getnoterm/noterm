# Contributing

Thanks for considering a contribution. NoTerm is pre-1.0 and macOS-only — see the note below before opening a PR.

## Dev setup

Prerequisites: Rust (stable), pnpm, Xcode Command Line Tools (macOS).

```bash
pnpm install          # frontend deps
pnpm tauri:dev        # run the desktop app in dev mode
pnpm check:all        # pre-commit gate: Biome + vue-tsc + cargo check
```

The project uses `NOTERM_SEED_DEMO=1 pnpm tauri:dev` to seed a demo project for UI work without touching your real projects — see the README's Development section.

## Before opening a PR

- `pnpm check:all` and `cargo clippy --workspace --all-targets -- -D warnings` pass; `cargo test --workspace` and `pnpm exec vitest run` pass.
- New UI follows the design spec (`docs/design/v5/DESIGN-SPEC.md` + `docs/design/UI-RULES.md`) — semantic color tokens only, no hardcoded colors.
- Commit messages in English, imperative mood (e.g. `fix(engine): ...`).
- English-first: code, comments, tests and docs are written in English; UI copy is bilingual via `src/lib/i18n.ts` (`en` is the default locale, `zh` is available in Settings).

## Scope note

macOS only for now; Windows/Linux PRs are not accepted yet (the codebase leans on Darwin specifics: process groups, `xattr`, notification identity). If you want to change that, open an issue first.

## Bug reports

The fastest-to-reproduce reports include the **activity timeline** entry for the misbehaving action, or a screenshot of the CLI tool row from the Tools view. For agent/MCP issues: the exact tool call and its output.
