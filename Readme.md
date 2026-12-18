# ORSA – Open Resin Slicing Assistant

An AI-first slicer for MSLA resin printers: describe what you want to print, and the assistant
orients the model, places supports, checks for islands and slices – while you watch every step
live in the app.

> **Unofficial project based on mslicer.** ORSA is built on
> [mslicer](https://github.com/connorslade/mslicer) by Connor Slade and is maintained by
> Vincent Fuhler, with support from [HEPTACOM](https://www.heptacom.de). It is not affiliated
> with or endorsed by mslicer or the Open Resin Alliance. Please report problems with ORSA here,
> not upstream.

ORSA is early work in progress. It is developed and tested with an Elegoo Saturn 4 Ultra 16K;
other printers supported by mslicer should work but are untested.

## What ORSA adds to mslicer

- Assistant chat: operate the slicer through Claude (via the Claude Code CLI) and the
  [ORSA MCP server](https://github.com/vincentfuhler/orsa-mcp) – orientation, supports, island and
  risk checks, drain holes, slicing
- Redesigned interface: ribbon with Model / Orient / Supports / Slice / Print tabs and floating
  cards instead of the dock layout
- Multilingual interface (English, German; more to come)
- Resin profiles as TOML files, selectable per project
- Opt-in local live channel (`--live`, TCP port 47830) for external tools

Much of ORSA's code is written with Claude (Anthropic) via Claude Code.
Claude is a trademark of Anthropic; ORSA is not affiliated with Anthropic.

## Building

Install the latest stable [Rust toolchain](https://rustup.rs) and run:

```sh
git clone https://github.com/vincentfuhler/orsa
cd orsa
cargo build --release --package mslicer
```

The assistant chat additionally needs the [Claude Code CLI](https://docs.claude.com/en/docs/claude-code)
and a build of the [ORSA MCP server](https://github.com/vincentfuhler/orsa-mcp).

## License

GPL-3.0, like mslicer (see `License.txt`). Original work © Connor Slade and contributors.
Modified by Vincent Fuhler since 2026-12-07; see the commit history for all changes.
