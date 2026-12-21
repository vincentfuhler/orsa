# ORSA – Open Resin Slicing Assistant

**Talk to your resin slicer.** Drop in a model, say *"get this ready to print"*, and ORSA's
assistant picks an orientation, places supports, checks for islands, suction cups and resin traps,
and slices – while you watch every step happen live in the app and stay in control of each decision.

![ORSA: the assistant has oriented and supported a teapot and explains its choices in the chat](docs/screenshots/hero.jpg)

> **Unofficial project based on mslicer.** ORSA is built on
> [mslicer](https://github.com/connorslade/mslicer) by Connor Slade and is maintained by
> Vincent Fuhler, with support from [HEPTACOM](https://www.heptacom.de). It is not affiliated
> with or endorsed by mslicer or the Open Resin Alliance. Please report problems with ORSA here,
> not upstream.

## Why ORSA?

Preparing a resin print means a dozen small judgement calls: Which way up? Where do supports go?
Will that hollow act as a suction cup? Is the exposure right for this resin? Most slicers give you
the knobs; ORSA gives you a co-pilot that turns the knobs with you and **explains why**.

- **Ask in plain language.** "Orient this for the fewest supports", "make the supports lighter on
  the face", "is this safe to print?" – no hunting through menus.
- **Every step is visible and reversible.** Suggestions arrive as previews you apply or discard;
  the assistant never silently changes your model.
- **Checks you'd otherwise forget.** Islands, suction cups, resin traps, closed cavities, peel area
  and support length are measured, not guessed – and reported with numbers.
- **Still a real slicer.** Everything also works with buttons. Under the hood is mslicer's fast
  slicing engine with output for Elegoo (`.goo`), Chitu (`.ctb`) and NanoDLP.

## How it works

**1. The assistant suggests an orientation** – as a preview, with the reasons (overhang area,
peel area, islands). You apply it or ask for another one.

![Orientation suggestion shown as a preview with Apply and Discard](docs/screenshots/orientation.jpg)

**2. Supports and a risk check** follow automatically: supports are placed, islands are verified,
and a risk map shows anything critical before you waste resin. *(See the screenshot at the top.)*

**3. Slice and review.** The assistant asks which resin you use, slices, reads the file back and
tells you what still needs checking – for example an exposure test for an uncalibrated resin.

![Slice result with layer preview, print time and resin usage](docs/screenshots/slice.jpg)

## What ORSA adds to mslicer

- **Assistant chat** – operate the slicer through Claude (via the Claude Code CLI) and the
  [ORSA MCP server](https://github.com/vincentfuhler/orsa-mcp): orientation, supports, island and
  risk checks, drain holes, slicing
- **Redesigned interface** – a ribbon with Model / Orient / Supports / Slice / Print tabs and
  floating cards instead of the dock layout
- **Printer selection** on first start – pick your model from the list; build plate and file
  format follow, and you can switch any time from the title bar
- **Drain and vent holes** – suggested where resin would be trapped or a suction cup forms,
  previewed with the risk before and after, then drilled; or place and drag holes yourself
- **Risk check** – a traffic light for suction cups, resin traps, cavities, overhangs and support
  hold, with **Show** to jump to each zone
- **3MF import** and one-click hand-off from **Fusion** and **SolidCraft** ("send to slicer"
  opens the part in ORSA; sending it again offers to replace the model; macOS only for now)
- **Resin profiles** as TOML files, selectable per project, plus Elegoo's official resin settings
  as read-only starting values for Elegoo printers
- **Calibration test body** and a guided **tank cleaning** with a printable grip
- **Multilingual interface** – English and German, more to come
- **Live channel** (local only, `127.0.0.1`, TCP port 47830; on while the assistant is enabled or
  with `--live`) so the assistant tools and other local programs can drive the app

## Try it

ORSA is developed on macOS (Apple Silicon) with an Elegoo Saturn 4 Ultra 16K. Other printers
supported by mslicer should work but are untested.

### Download (macOS, Apple Silicon)

1. Download the DMG from the [latest release](https://github.com/vincentfuhler/orsa/releases/latest)
   and drag `ORSA.app` onto *Applications*. The assistant's instructions and the MCP server are
   inside the app.
2. For the assistant, install the [Claude Code CLI](https://docs.claude.com/en/docs/claude-code/setup)
   with the native installer and sign in:

   ```sh
   curl -fsSL https://claude.ai/install.sh | bash
   claude   # then /login
   ```

The app is signed and notarized. Intel Macs and Linux: build from source for now.

### Download (Windows, preview)

1. Download the ZIP from the [latest release](https://github.com/vincentfuhler/orsa/releases/latest),
   unzip it anywhere and start `orsa.exe`. Keep `orsa.exe`, `orsa-mcp.exe` and the folder
   `orsa-mcp` together.
2. Windows releases are signed through SignPath Foundation (see [Code signing policy](#code-signing-policy)).
   Releases published before that are unsigned: on the first start SmartScreen warns – click
   **More info → Run anyway**.
3. For the assistant, install [Claude Code for Windows](https://docs.claude.com/en/docs/claude-code/setup)
   and sign in. It needs [Git for Windows](https://git-scm.com/downloads/win).

ORSA keeps its settings in `%APPDATA%\ORSA`. The Fusion and SolidCraft integrations are not
available on Windows yet.

### Build from source

1. Install the latest stable [Rust toolchain](https://rustup.rs). On Windows you also need the Visual Studio C++
   build tools and CMake.
2. Clone both repositories next to each other and build them:

   ```sh
   git clone https://github.com/vincentfuhler/orsa
   git clone https://github.com/vincentfuhler/orsa-mcp
   (cd orsa-mcp && cargo build --release -p mslicer-mcp)
   cd orsa && cargo run --release --package mslicer
   ```

3. For the assistant, install the [Claude Code CLI](https://docs.claude.com/en/docs/claude-code)
   and sign in. ORSA finds the MCP server in the neighbouring `orsa-mcp` folder (or wherever
   `ORSA_MCP_DIR` points).

Without Claude Code, ORSA still works as a regular slicer with all the buttons.

New to ORSA? The step-by-step guide [Getting started with ORSA](docs/getting-started.md)
walks you through printer, model, orientation, supports, holes and slicing
([Deutsch: Erste Schritte mit ORSA](docs/getting-started.de.md)).

## Status – please read before printing

ORSA is **early work in progress**. Point supports with cross-bracing for long supports (no tree
supports yet), and the bundled resin exposure values are the manufacturers' starting values, not
calibrated settings: run an exposure test before trusting a profile. The assistant says so too.

## Roadmap

- Prebuilt downloads for Intel Macs and Linux; a signed Windows installer
- More interface languages and more tested printers
- Tree supports and smarter support editing by conversation
- Deeper CAD-to-print: design a part and print it in one conversation

Ideas, bug reports and printer reports are very welcome – open an
[issue](https://github.com/vincentfuhler/orsa/issues) or use **Help › Report a Problem** in the app.

## Privacy

ORSA has no telemetry. It connects to other systems only for the update check (GitHub, only after
you opt in), the assistant chat (your own Claude Code, only when you use it) and network printing (only
when you use it). Details: [Privacy policy](PRIVACY.md).

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)

Only Windows binaries built by GitHub Actions from this repository and from
[orsa-mcp](https://github.com/vincentfuhler/orsa-mcp) are signed, and every signing request is
approved manually. Roles, rules and the privacy policy: [Code signing policy](CODE_SIGNING_POLICY.md).

## Credits and license

ORSA would not exist without [mslicer](https://github.com/connorslade/mslicer) by Connor Slade
and its contributors – the slicing engine, file formats, printer protocols and 3D viewer are theirs.

Much of ORSA's own code is written with Claude (Anthropic) via Claude Code.
Claude is a trademark of Anthropic; ORSA is not affiliated with Anthropic.

GPL-3.0, like mslicer (see `License.txt`). Original work © Connor Slade and contributors.
Modified by Vincent Fuhler since 2026-12-07; see the commit history for all changes.
