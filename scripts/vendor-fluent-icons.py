#!/usr/bin/env python3
"""Copies the Fluent UI System Icons that Thoptera uses into the native app.

Usage: vendor-fluent-icons.py PACKAGE_DIR
PACKAGE_DIR is the unpacked npm package @fluentui/svg-icons at VERSION. Nothing is
downloaded and no JavaScript runs. The SVG files are copied unchanged.
"""
import json
import pathlib
import re
import shutil
import sys

VERSION = "1.1.348"
ROOT = pathlib.Path(__file__).resolve().parent.parent / "apps/native-desktop"
OUT = ROOT / "assets/icons/fluent"

# Lucide name that PRISM and GPUI ask for -> Fluent icon that is drawn instead.
SUBSTITUTES = {
    "activity": "pulse", "archive": "archive", "arrow-down": "arrow_down", "arrow-left": "arrow_left",
    "arrow-left-right": "arrow_swap", "arrow-right": "arrow_right", "arrow-up": "arrow_up", "blocks": "apps",
    "bookmark": "bookmark", "bookmark-plus": "bookmark_add", "bot": "bot", "braces": "braces", "calendar": "calendar",
    "check": "checkmark", "chevron-down": "chevron_down", "chevron-left": "chevron_left",
    "chevron-right": "chevron_right", "chevron-up": "chevron_up", "chevrons-left": "chevron_double_left",
    "chevrons-right": "chevron_double_right", "chevrons-up-down": "chevron_up_down", "circle-alert": "error_circle",
    "circle-check": "checkmark_circle", "circle-x": "dismiss_circle", "clock": "clock", "code": "code",
    "columns-3": "column_triple", "copy": "copy", "database": "database", "download": "arrow_download",
    "ellipsis": "more_horizontal", "ellipsis-vertical": "more_vertical", "external-link": "open", "eye": "eye",
    "eye-off": "eye_off", "file": "document", "file-code": "document_code", "file-text": "document_text",
    "folder": "folder", "folder-open": "folder_open", "funnel": "filter", "git-branch": "branch",
    "git-compare": "branch_compare", "globe": "globe", "hard-drive": "hard_drive", "house": "home", "info": "info",
    "key": "key", "key-round": "key", "layers": "layer", "layout-dashboard": "board", "layout-list": "apps_list_detail",
    "link": "link", "list": "text_bullet_list_ltr", "loader-circle": "spinner_ios", "loader": "spinner_ios",
    "lock": "lock_closed", "maximize": "maximize", "menu": "navigation", "minimize": "arrow_minimize",
    "minus": "subtract", "moon": "weather_moon", "network": "organization", "panel-left": "panel_left",
    "panel-right": "panel_right", "pause": "pause", "pencil": "edit", "pin": "pin", "play": "play",
    "plug": "plug_connected", "plus": "add", "radio": "channel", "redo": "arrow_redo", "refresh-cw": "arrow_clockwise",
    "save": "save", "search": "search", "send": "send", "server": "server", "settings": "settings", "share": "share",
    "shield": "shield", "shield-check": "shield_checkmark", "sliders-horizontal": "options", "sparkles": "sparkle",
    "square": "stop", "square-check": "checkbox_checked", "star": "star", "sun": "weather_sunny", "table": "table",
    "tag": "tag", "terminal": "window_console", "square-terminal": "window_console", "trash": "delete", "triangle-alert": "warning",
    "undo": "arrow_undo", "unplug": "plug_disconnected", "upload": "arrow_upload", "user": "person", "users": "people",
    "wand-sparkles": "wand", "workflow": "flowchart", "wrench": "wrench", "x": "dismiss", "zap": "flash",
    "asterisk": "text_asterisk", "ban": "prohibited", "book-open": "book_open",
    "case-sensitive": "text_case_title", "close": "dismiss", "delete": "delete", "inbox": "mail_inbox",
    "inspector": "panel_right", "mic": "mic", "panel-bottom": "panel_bottom",
    "panel-bottom-open": "panel_bottom_expand", "panel-left-close": "panel_left_contract",
    "panel-left-open": "panel_left_expand", "panel-right-close": "panel_right_contract",
    "panel-right-open": "panel_right_expand", "replace": "arrow_swap", "sort-ascending": "text_sort_ascending",
    "sort-descending": "text_sort_descending", "undo-2": "arrow_undo", "window-close": "dismiss",
    "window-maximize": "maximize", "window-minimize": "subtract", "window-restore": "square_multiple",
}

LICENSE = """MIT License

Copyright (c) 2020 Microsoft Corporation

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"""


def pick(source: pathlib.Path, name: str, style: str) -> pathlib.Path:
    """The 20 px drawing suits 14-20 px rendering best; fall back to the nearest size."""
    for size in (20, 24, 16, 28, 32):
        candidate = source / f"{name}_{size}_{style}.svg"
        if candidate.is_file():
            return candidate
    raise SystemExit(f"no Fluent icon named {name} in style {style}")


def main() -> None:
    package = pathlib.Path(sys.argv[1])
    found = json.loads((package / "package.json").read_text())["version"]
    if found != VERSION:
        raise SystemExit(f"expected @fluentui/svg-icons {VERSION}, found {found}")
    source = package / "icons"
    nav = (ROOT / "src/components/nav_icon.rs").read_text()
    wanted = sorted(set(re.findall(r'"icons/fluent/([a-z0-9_]+\.svg)"', nav)))
    shutil.rmtree(OUT, ignore_errors=True)
    OUT.mkdir(parents=True)
    for name in wanted:
        shutil.copyfile(source / name, OUT / name)
    (OUT / "lucide").mkdir()
    for lucide, fluent in sorted(SUBSTITUTES.items()):
        shutil.copyfile(pick(source, fluent, "regular"), OUT / "lucide" / f"{lucide}.svg")
    (OUT / "README.md").write_text(
        f"Microsoft Fluent UI System Icons, unchanged, from npm `@fluentui/svg-icons` {VERSION} "
        "(https://github.com/microsoft/fluentui-system-icons, MIT, see LICENSE).\n\n"
        "Generated by `scripts/vendor-fluent-icons.py`. `lucide/` holds Fluent drawings stored under the "
        "Lucide names that PRISM and GPUI components request.\n"
    )
    (OUT / "LICENSE").write_text(LICENSE)
    print(f"{len(wanted)} product icons, {len(SUBSTITUTES)} substitutes")


if __name__ == "__main__":
    main()
