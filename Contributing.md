# Contributing to ORSA

Thanks for your interest! Bug reports, printer reports, translations and pull requests are all
welcome.

## Before you start

- **Bugs and printer reports:** open an [issue](https://github.com/vincentfuhler/orsa/issues) or use
  **Help › Report a Problem** in the app. Please include your printer, the ORSA version and, if
  possible, the model or project file.
- **Bigger changes:** open an issue first so we can agree on the direction before you spend time on
  a pull request.
- **Slicing engine, file formats, printer protocols:** these come from
  [mslicer](https://github.com/connorslade/mslicer). Fixes there are best proposed upstream (see
  mslicer's own contributing guide); ORSA picks them up from there.

## Building

ORSA needs its MCP server repository as a neighbour folder, because the app uses its support and
hole engine as a library:

```sh
git clone https://github.com/vincentfuhler/orsa
git clone https://github.com/vincentfuhler/orsa-mcp
cd orsa && cargo build --release --package mslicer
```

Run `cargo test` and `cargo fmt --check` before opening a pull request.

## Guidelines

- **Small, focused pull requests** with a clear description of what changes and why.
- **User-visible text** stays English in the code and goes through `tr!("…")`; add the German
  translation to `mslicer/src/i18n/de*.toml`. Please don't leave untranslated strings behind.
- **No code from incompatible licenses** (for example AGPL projects) and no third-party models,
  printer or resin profiles copied from other slicers.
- **No secrets, personal paths or IP addresses** in code, tests or screenshots.

## AI-assisted contributions

ORSA itself is largely written with Claude (via Claude Code), so AI-assisted contributions are
welcome – on the same terms as any other code:

- **You are the author.** Read and understand every line you submit, and be ready to explain it.
- **Test it.** Build, run the tests and try the change in the app. Say in the pull request how you
  tested it.
- **Say so.** Mention in the pull request which parts were generated or drafted with an AI tool.
- **Keep it reviewable.** No large unreviewed dumps of generated code; split big changes.

If you use Claude Code, the [CLAUDE.md](CLAUDE.md) in this repository gives it the project's
conventions.

## License

By contributing you agree that your contribution is licensed under the GPL-3.0, like the rest of
ORSA and mslicer.
