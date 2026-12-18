# scripts

Random scripts I wrote to aid in the development of mslicer... Written in [YSH](https://oils.pub/ysh.html).

## ORSA

- `import_elegoo_resin_sheet.py` – converts Elegoo's official resin settings sheet (xlsx, not
  committed) into `assets/resins/elegoo_official.toml`, which ORSA compiles in as read-only resin
  profiles. Needs Python 3.11+ with `openpyxl` in a venv; usage in the script's docstring.
