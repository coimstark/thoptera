#!/usr/bin/env python3
"""Operates the started app from outside, as a person's keyboard and mouse do.

    native-journey.py PID SHOP.db REPORT.json     the app was started with --open-sqlite SHOP.db

The events go through the system, the answers come from the system's accessibility tree and from the
file. That is what tests/behavior cannot show: its events are GPUI's own. It types into whatever has
the keyboard and uses the clipboard, so start-package.sh runs it on machines for tests only.
Needs xa11y (https://github.com/xa11y/xa11y, MIT). Without a readable tree it fails.
"""

import json
import platform
import sqlite3
import sys
import time

import xa11y

MAIN = "Meta" if platform.system() == "Darwin" else "Ctrl"
EXAMPLE = "SELECT count(*) FROM products"

pid, shop, report = int(sys.argv[1]), sys.argv[2], sys.argv[3]
events: list[str] = []


class Failure(Exception):
    def __init__(self, what, expected, actual):
        super().__init__(what)
        self.expected, self.actual = expected, actual


def until(what, expected, look, seconds=15):
    """Waits for a state, not for a time."""
    end = time.monotonic() + seconds
    while True:
        try:
            actual = look()
        except xa11y.XA11yError as error:
            actual = f"{type(error).__name__}: {error}"
        if actual == expected:
            return
        if time.monotonic() > end:
            raise Failure(what, expected, actual)
        time.sleep(0.05)


app = xa11y.App.by_pid(pid, timeout=30)
keyboard = mouse = xa11y.input_sim()


def window():
    return app.locator("window").element()


def click(selector):
    events.append(f"click {selector}")
    app.locator(selector).wait_visible()
    mouse.click(app.locator(selector).first().element())


def press(key, *held):
    events.append("press " + "+".join([*held, key]))
    keyboard.chord(key, list(held)) if held else keyboard.press(key)


def write(text):
    events.append(f"type {text!r}")
    for letter in text:
        keyboard.type_text(letter)
        time.sleep(0.02)  # A quick typist. The app has to keep up with it.


def editor():
    """The text of the query that is open."""
    # Windows has one kind of field, however many lines it has.
    fields = [*app.locator("text_area").elements(), *app.locator("text_field").elements()]
    areas = [e for e in fields if e.bounds and e.bounds.height > 60]
    return (areas[0].value or "").rstrip("\n") if areas else None


def ask(sql):
    with sqlite3.connect(shop) as file:
        return file.execute(sql).fetchall()


def a_statement_is_typed_and_completed():
    until("the open file", True, lambda: "shop.db" in window().name)
    click("button[name='New Query']")
    until("an editor", True, lambda: editor() is not None)
    press("a", MAIN)
    for typed, whole in [("sel", "SELECT"), (" count(*) fr", "SELECT count(*) FROM"), (" pro", EXAMPLE)]:
        write(typed)
        until("the list", True, lambda: app.locator("list_item").exists() or app.locator("menu_item").exists())
        press("Tab")
        until("the text", whole, editor)


def text_goes_through_the_clipboard():
    press("a", MAIN)
    press("c", MAIN)
    press("n", MAIN)
    until("another query", True, lambda: editor() not in (None, EXAMPLE))
    press("a", MAIN)
    press("v", MAIN)
    until("the pasted text", EXAMPLE, editor)


def a_statement_changes_the_file():
    press("a", MAIN)
    write("insert into products values (2, 'Zelt')")
    press("Escape")
    press("Enter", MAIN)
    until("the row", [("Zelt",)], lambda: ask("select name from products where id = 2"))


def a_small_window_shows_the_buttons():
    window().resize_to(900, 600)
    # A window manager may count its frame, or not.
    until("the smaller window", True, lambda: abs(window().bounds.width - 900) < 20)

    def inside():
        frame, run = window().bounds, app.locator("button[name='Run']").first().element().bounds
        return run.x + run.width <= frame.x + frame.width and run.y + run.height <= frame.y + frame.height

    until("the Run button inside", True, inside)


JOURNEYS = [
    ("SQL editor, run, cancel, snippets", a_statement_is_typed_and_completed),
    ("SQL editor, run, cancel, snippets", text_goes_through_the_clipboard),
    ("SQL editor, run, cancel, snippets", a_statement_changes_the_file),
    ("Workspace: tabs, panes, keys, settings", a_small_window_shows_the_buttons),
]

results = []
for feature, journey in JOURNEYS:
    events.clear()
    start = time.monotonic()
    result = {"scenario": f"native::{journey.__name__}", "feature": feature, "kind": "native", "system": platform.system()}
    try:
        journey()
        result["result"] = "passed"
    except (Failure, xa11y.XA11yError) as error:
        result |= {"result": "failed", "message": str(error), "failed_action": events[-1] if events else None}
        result |= {"expected": repr(getattr(error, "expected", None)), "actual": repr(getattr(error, "actual", None))}
        result |= {"events": list(events), "tree": str(app.dump())}
    result["duration_ms"] = round((time.monotonic() - start) * 1000)
    results.append(result)
    print(result["result"], result["scenario"], result["duration_ms"], "ms", result.get("message", ""),
          result.get("expected", ""), result.get("actual", ""))
    if result["result"] == "failed":
        break  # The next one starts where this one should have ended.

with open(report, "w", encoding="utf-8") as file:
    json.dump({"journeys": results, "not_run": len(JOURNEYS) - len(results)}, file, ensure_ascii=False, indent=1)
sys.exit(any(r["result"] == "failed" for r in results))
