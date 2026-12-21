# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org)

This policy applies to the Windows release of ORSA – Open Resin Slicing Assistant
(`ORSA-<version>-windows-x64.zip` on the [releases page](https://github.com/vincentfuhler/orsa/releases)).

## What is signed

- `orsa.exe` – the ORSA application, built from this repository
  ([github.com/vincentfuhler/orsa](https://github.com/vincentfuhler/orsa)).
- `orsa-mcp.exe` – ORSA's assistant tools (MCP server), built from
  [github.com/vincentfuhler/orsa-mcp](https://github.com/vincentfuhler/orsa-mcp) at the commit
  pinned for the release.

Only binaries built by GitHub Actions from these repositories are signed – by the workflow
[`.github/workflows/windows.yml`](.github/workflows/windows.yml), whose run builds both programs
from source. Nothing built on a personal computer and no third-party binary is signed. The exact
source commits of both repositories are listed in the `Read me.txt` inside each release ZIP.

Both programs carry the product name **ORSA** and the ORSA release version (e.g. `0.2.0`) in their
Windows file properties.

## Team roles

- Committers and reviewers: [@vincentfuhler](https://github.com/vincentfuhler)
- Approvers: [@vincentfuhler](https://github.com/vincentfuhler)

ORSA currently has one maintainer. Contributions from others are only accepted as pull requests,
which the maintainer reviews before merging; nobody else can push to the repositories. Changes
taken over from [mslicer](https://github.com/connorslade/mslicer), the project ORSA is based on,
are reviewed the same way before they are merged.

Every signing request is approved manually by an approver. The maintainer's GitHub and SignPath
accounts are protected with multi-factor authentication.

## Privacy policy

This program will not transfer any information to other networked systems unless specifically
requested by the user or the person installing or operating it. This includes the update check:
ORSA asks GitHub for the latest ORSA release only after the user has opted in (welcome dialog or
settings), and it can be switched off at any time. The
[privacy policy](PRIVACY.md) describes every connection ORSA makes, including the update check,
the optional assistant (Claude Code by Anthropic, which has its own
[privacy policy](https://www.anthropic.com/legal/privacy)) and network printing.

## Installation and removal

The Windows release is a ZIP file: unzip it anywhere and start `orsa.exe`. ORSA does not change
system settings and does not register itself with Windows. To remove it, delete the folder and,
if you also want to remove your settings, `%APPDATA%\ORSA`.

## Reporting problems

Report a suspicious or wrongly signed file, or any other problem, at
[github.com/vincentfuhler/orsa/issues](https://github.com/vincentfuhler/orsa/issues).
