# CLAUDE.md – working on ORSA

Guidance for Claude Code (and other coding assistants) working in this repository. ORSA is an
AI-first MSLA resin slicer built on [mslicer](https://github.com/connorslade/mslicer) (Rust, egui,
wgpu). See `Contributing.md` for the rules that apply to every contribution.

## Layout

- `mslicer/` – the ORSA desktop app (default workspace member; binary `orsa` in the macOS bundle).
  - `src/interface/` UI (ribbon, cards, chat), `src/core/` app state and project, `src/system/`
    assistant chat, live channel, config, `src/i18n/` translations.
- `slicer/`, `format/`, `remote_print/`, `common/` – mslicer's engine, file formats and printer
  protocols. Change these only when necessary; fixes here belong upstream first.
- `integrations/` – Fusion and SolidCraft hand-off.
- `../orsa-mcp/` – sibling repository (MCP server `orsa` and the support/hole engine crates
  `analyze`, `meshkit`, `supportgen`, `holes`, used here as path dependencies). It must be cloned
  next to this repository. Its own `CLAUDE.md` is the in-app assistant's prompt, not a guide for
  coding.

## Build and check

```sh
cargo build --release --package mslicer
cargo test
cargo fmt --check
```

Run the checks before you call a change done. For UI changes, also look at the result in the app.

## Conventions

- **Translations:** all user-visible text is English in the code and goes through `tr!("…")`.
  Add the German entry to `src/i18n/de.toml` (or `de_ribbon.toml` / `de_consts.toml`). No German
  literals outside the translation tables.
- **Keep mslicer merges easy:** prefer additions in ORSA-specific modules over rewriting mslicer
  code; keep crate names unchanged.
- **Assistant actions are previews:** anything the assistant changes in the scene must be visible
  and reversible (apply/discard, undo).
- **Licensing:** GPL-3.0. Never copy code from incompatible licenses (e.g. AGPL projects such as
  UVtools or PrusaSlicer). Never commit third-party models, and no printer or resin profiles
  copied from other slicers. Manufacturer data published for reuse (e.g. Elegoo's official resin
  setting sheet in `assets/resins/`) may be included with source URL and date.
- **No secrets, personal paths or IP addresses** in code, tests, docs or screenshots.
- Small, focused commits with a message that says what changed and why.
