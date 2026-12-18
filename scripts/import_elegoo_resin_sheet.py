#!/usr/bin/env python3
"""Convert ELEGOO's official resin settings sheet (xlsx) into `assets/resins/elegoo_official.toml`.

ORSA compiles that TOML file into the binary (`mslicer/src/core/official_resins.rs`) and offers
its rows as read-only resin profiles for the selected Elegoo printer.

Source: https://www.elegoo.com/blogs/3d-printer-user-guide/elegoo-printers-resin-setting-sheet
("ELEGOO resin settings on Mars Series & Saturn Series & Jupiter Series (official)").
The xlsx itself is not committed; download it from the page above.

Usage (macOS / Linux):

    python3 -m venv /tmp/elegoo-venv
    /tmp/elegoo-venv/bin/pip install openpyxl
    /tmp/elegoo-venv/bin/python -I scripts/import_elegoo_resin_sheet.py \
        ~/Downloads/ELEGOO-resin-settings.xlsx --date 2026-10-15

`--date` is the "as of" date of the sheet (part of its file name, e.g. `-20261015`); without it
the script reads it from the file name. Output defaults to `assets/resins/elegoo_official.toml`
relative to the repository root.

The xlsx is treated as untrusted input: it is only read (openpyxl, read-only, cached values, no
formulas or macros), every cell is validated, and anything unexpected aborts the conversion.

Choices (documented here and in the generated file):
- Sheet machine names are normalised (NFKC: full-width brackets, non-breaking spaces; collapsed
  whitespace) and mapped to ORSA printer presets (`assets/printers.toml`, brand Elegoo) with the
  explicit table `MACHINES` below. An unknown machine name aborts the conversion, so a new sheet
  is always reviewed. Machines without an ORSA preset stay in the file with `printers = []`.
- Speed variants: for "Mars 4 Ultra" and "Saturn 3 Ultra" the sheet has three blocks (normal
  resin + normal speed, normal resin + fast printing, fast resin + fast printing). Only the
  normal-speed block is kept; the fast blocks need hollow models and other conditions and are
  dropped (their row count is reported).
- Ranges ("27-32") become [min, max]; a single value becomes [v, v]. Two-stage lift values
  ("3+4", "65+180", "180+65") become [stage1, stage2]. "/" (not applicable: tilt-vat printers
  such as the Saturn 4 Ultra 16K) leaves the key out.
- Resin display names drop the words "Resin" and "Photopolymer" ("Standard Resin 1.0" ->
  "Standard 1.0"); the original type stays in `type`. Rows that repeat a (name, colour) pair of
  the same machine with identical values are dropped; differing duplicates abort.
"""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
import unicodedata
from pathlib import Path

SOURCE_URL = "https://www.elegoo.com/blogs/3d-printer-user-guide/elegoo-printers-resin-setting-sheet"

HEADER = [
    "Machine Type",
    "Resin Type",
    "Notes",
    "Color",
    "Bottom Exposure(s)",
    "Normal Exposure(s)",
    "Layer Height(mm)",
    "Z Lifting Distance(mm)",
    "Z Lifting Speed(mm/min)",
    "Z Retract Speed(mm/min)",
    "Rest Time After Retract(s)",
]

DROP = "drop"

# Sheet machine name (normalised) -> ORSA Elegoo presets (names as in assets/printers.toml),
# `[]` = no ORSA preset yet, DROP = speed variant that is not offered.
MACHINES: dict[str, list[str] | str] = {
    "Jupiter": ["Jupiter"],
    "Jupiter SE": ["Jupiter Se"],
    "Jupiter 2": [],
    "Mars": ["Mars"],
    "Mars Pro": ["Mars Pro"],
    "Mars 2 Pro/Mars 2": ["Mars 2 Pro", "Mars 2"],
    "Mars 3 / Mars 3 Pro": ["Mars 3", "Mars 3 Pro"],
    "Mars 4": ["Mars 4"],
    "Mars 4 MAX": ["Mars 4 Max"],
    "Mars 4 DLP": ["Mars 4 Dlp"],
    "Mars 4 Ultra(normal resin+normal speed)": ["Mars 4 Ultra"],
    "Mars 4 Ultra(normal resin+fast printing)": DROP,
    "Mars 4 Ultra(fast resin+fast printing)": DROP,
    "Mars 5": ["Mars 5"],
    "Mars 5 Ultra": ["Mars 5 Ultra"],
    "Saturn / Saturn S": ["Saturn", "Saturn S"],
    "Saturn 2": ["Saturn 2"],
    "Saturn 3": ["Saturn 3"],
    "Saturn 3 Ultra(normal resin+normal speed)": ["Saturn 3 Ultra"],
    "Saturn 3 Ultra(normal resin+fast printing)": DROP,
    "Saturn 3 Ultra(fast resin+fast printing)": DROP,
    "Saturn 4": ["Saturn 4"],
    "Saturn 4 Ultra": ["Saturn 4 Ultra"],
    "Saturn 4 Ultra 16K": ["Saturn 4 Ultra 16K"],
    "Saturn 8K": ["Saturn 8K"],
}

NUM = r"\d+(?:\.\d+)?"


def norm(text: object) -> str:
    """NFKC (full-width brackets, NBSP) and collapsed whitespace."""
    if text is None:
        return ""
    s = unicodedata.normalize("NFKC", str(text))
    return re.sub(r"\s+", " ", s).strip()


def fail(msg: str) -> None:
    sys.exit(f"error: {msg}")


def number(s: str, where: str) -> float:
    if not re.fullmatch(NUM, s):
        fail(f"{where}: not a number: {s!r}")
    v = float(s)
    if not (0 <= v < 100000):
        fail(f"{where}: out of range: {s!r}")
    return v


def value_range(cell: object, where: str) -> list[float]:
    s = norm(cell)
    m = re.fullmatch(rf"({NUM})\s*-\s*({NUM})", s)
    if m:
        lo, hi = number(m[1], where), number(m[2], where)
        if lo > hi:
            fail(f"{where}: range min > max: {s!r}")
        return [lo, hi]
    v = number(s, where)
    return [v, v]


def stages(cell: object, where: str) -> list[float] | None:
    s = norm(cell)
    if s == "/":
        return None
    m = re.fullmatch(rf"({NUM})\s*\+\s*({NUM})", s)
    if m:
        return [number(m[1], where), number(m[2], where)]
    return [number(s, where)]


def single(cell: object, where: str) -> float | None:
    s = norm(cell)
    if s == "/":
        return None
    return number(s, where)


def display_name(resin_type: str) -> str:
    s = re.sub(r"\b(Photopolymer|Resin)\b", " ", resin_type)
    s = re.sub(r"\s+", " ", s).strip()
    s = re.sub(r"(\d) \+$", r"\1+", s)  # "ABS-Like 3.0 +" -> "ABS-Like 3.0+"
    return s


def toml_str(s: str) -> str:
    out = s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n")
    if any(ord(c) < 0x20 for c in out):
        fail(f"control character in {s!r}")
    return f'"{out}"'


def toml_num(v: float) -> str:
    return repr(float(v))


def toml_list(vs: list[float]) -> str:
    return "[" + ", ".join(toml_num(v) for v in vs) + "]"


def date_from_name(path: Path) -> str | None:
    m = re.search(r"(20\d\d)(\d\d)(\d\d)", path.name)
    return f"{m[1]}-{m[2]}-{m[3]}" if m else None


def orsa_elegoo_printers(repo: Path) -> set[str]:
    with open(repo / "assets" / "printers.toml", "rb") as f:
        data = tomllib.load(f)
    return {p["name"] for p in data.get("Elegoo", [])}


def main() -> None:
    repo = Path(__file__).resolve().parent.parent
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("xlsx", type=Path)
    ap.add_argument("--date", help="as-of date of the sheet, YYYY-MM-DD (default: from file name)")
    ap.add_argument("--out", type=Path, default=repo / "assets" / "resins" / "elegoo_official.toml")
    args = ap.parse_args()

    date = args.date or date_from_name(args.xlsx)
    if not date or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date):
        fail("sheet date unknown – pass --date YYYY-MM-DD")

    import openpyxl  # only needed here, so `--help` works without it

    wb = openpyxl.load_workbook(args.xlsx, read_only=True, data_only=True)
    ws = wb[wb.sheetnames[0]]
    rows = list(ws.iter_rows(values_only=True))
    if len(rows) < 3:
        fail("sheet too short")
    sheet_note = norm(rows[0][0])
    header = [norm(c) for c in rows[1][: len(HEADER)]]
    if header != HEADER:
        fail(f"unexpected header: {header}")

    known = orsa_elegoo_printers(repo)
    for target in MACHINES.values():
        if target != DROP:
            for p in target:
                if p not in known:
                    fail(f"mapping names unknown ORSA printer {p!r}")

    machines: dict[str, dict] = {}
    order: list[str] = []
    unknown: dict[str, int] = {}
    dropped: dict[str, int] = {}
    duplicates = 0
    for i, row in enumerate(rows[2:], start=3):
        row = list(row) + [None] * (len(HEADER) - len(row))
        if all(c is None or norm(c) == "" for c in row[: len(HEADER)]):
            continue
        machine = norm(row[0])
        where = f"row {i} ({machine})"
        target = MACHINES.get(machine)
        if target is None:
            unknown[machine] = unknown.get(machine, 0) + 1
            continue
        if target == DROP:
            dropped[machine] = dropped.get(machine, 0) + 1
            continue
        resin_type = norm(row[1])
        color = norm(row[3])
        if not resin_type or not color:
            fail(f"{where}: resin type or colour missing")
        entry = {
            "type": resin_type,
            "name": display_name(resin_type),
            "color": color,
            "bottom_exposure_s": value_range(row[4], where),
            "exposure_s": value_range(row[5], where),
            "layer_height_mm": single(row[6], where),
            "lift_mm": stages(row[7], where),
            "lift_speed_mm_min": stages(row[8], where),
            "retract_speed_mm_min": stages(row[9], where),
            "rest_after_retract_s": single(row[10], where),
        }
        if entry["layer_height_mm"] is None:
            fail(f"{where}: layer height missing")
        lifts = [entry[k] is None for k in ("lift_mm", "lift_speed_mm_min", "retract_speed_mm_min")]
        if any(lifts) and not all(lifts):
            fail(f"{where}: lift values partly missing")
        if machine not in machines:
            variant = None
            m = re.search(r"\((.*)\)$", machine)
            if m:
                variant = m[1].replace("+", " + ")
            sheet_name = re.sub(r"\(.*\)$", "", machine).strip()
            machines[machine] = {"sheet_name": sheet_name, "variant": variant, "printers": target, "rows": []}
            order.append(machine)
        rows_out = machines[machine]["rows"]
        same = [r for r in rows_out if (r["name"], r["color"]) == (entry["name"], entry["color"])]
        if same:
            a = {k: v for k, v in same[0].items() if k != "type"}
            b = {k: v for k, v in entry.items() if k != "type"}
            if a != b:
                fail(f"{where}: {entry['name']} {color} appears twice with different values")
            duplicates += 1
            continue
        rows_out.append(entry)

    if unknown:
        fail("machines missing in MACHINES (review and add them): " + ", ".join(sorted(unknown)))

    lines = [
        "# ELEGOO resin settings (official), converted by scripts/import_elegoo_resin_sheet.py –",
        "# do not edit by hand. ORSA compiles this file into the app and offers the rows as",
        "# read-only resin profiles for the selected Elegoo printer.",
        "#",
        "# Per row: `bottom_exposure_s` and `exposure_s` are ranges [min, max] in seconds;",
        "# `lift_mm`, `lift_speed_mm_min` and `retract_speed_mm_min` are the sheet's lift stages",
        "# (\"3+4\" -> [3.0, 4.0]); missing lift keys mean \"/\" in the sheet (tilt vat, the printer",
        "# controls the movement). `rest_after_retract_s` is the sheet's rest time after retract.",
        "# Speed variants: only \"normal resin + normal speed\" is kept (fast-printing blocks dropped).",
        "# `printers` are ORSA presets (brand Elegoo, assets/printers.toml); [] = no ORSA preset yet.",
        "",
        f"source_url = {toml_str(SOURCE_URL)}",
        f"source_date = {toml_str(date)}",
        f"attribution = {toml_str(f'Official Elegoo recommendation (ELEGOO Resin Setting Sheet, as of {date})')}",
        f"sheet_note = {toml_str(sheet_note)}",
    ]
    total = 0
    for key in order:
        m = machines[key]
        lines += ["", "[[machine]]", f"sheet_name = {toml_str(m['sheet_name'])}"]
        if m["variant"]:
            lines.append(f"variant = {toml_str(m['variant'])}")
        lines.append("printers = [" + ", ".join(toml_str(p) for p in m["printers"]) + "]")
        lines.append("resins = [")
        for r in m["rows"]:
            parts = [
                f"type = {toml_str(r['type'])}",
                f"name = {toml_str(r['name'])}",
                f"color = {toml_str(r['color'])}",
                f"bottom_exposure_s = {toml_list(r['bottom_exposure_s'])}",
                f"exposure_s = {toml_list(r['exposure_s'])}",
                f"layer_height_mm = {toml_num(r['layer_height_mm'])}",
            ]
            for k in ("lift_mm", "lift_speed_mm_min", "retract_speed_mm_min"):
                if r[k] is not None:
                    parts.append(f"{k} = {toml_list(r[k])}")
            if r["rest_after_retract_s"] is not None:
                parts.append(f"rest_after_retract_s = {toml_num(r['rest_after_retract_s'])}")
            lines.append("    { " + ", ".join(parts) + " },")
            total += 1
        lines.append("]")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text("\n".join(lines) + "\n", encoding="utf-8")

    # check: the output parses
    with open(args.out, "rb") as f:
        tomllib.load(f)

    print(f"wrote {args.out} ({total} rows, {len(order)} machines, sheet date {date})")
    for key in order:
        m = machines[key]
        target = ", ".join(m["printers"]) or "UNMAPPED (no ORSA preset)"
        print(f"  {key}: {len(m['rows'])} rows -> {target}")
    for key, n in sorted(dropped.items()):
        print(f"  dropped speed variant {key}: {n} rows")
    if duplicates:
        print(f"  dropped {duplicates} duplicate rows (same name, colour and values)")
    mapped = {p for m in machines.values() for p in m["printers"]}
    missing = sorted(known - mapped)
    if missing:
        print("  ORSA Elegoo presets without sheet data: " + ", ".join(missing))


if __name__ == "__main__":
    main()
