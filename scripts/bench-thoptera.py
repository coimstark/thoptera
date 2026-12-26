#!/usr/bin/env python3
"""Reproducible release benchmark suite for Thoptera vs DBX companion binaries."""

import json
import os
import re
import statistics
import subprocess
import time
from pathlib import Path

import Quartz

ROOT = Path(__file__).resolve().parent.parent
META = json.loads(
    subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=ROOT,
        text=True,
    )
)
TARGET_DIR = Path(META["target_directory"])
RELEASE_DIR = TARGET_DIR / "release"
OUT_PATH = ROOT / "docs" / "thoptera" / "benchmarks" / "latest.json"
OUT_PATH.parent.mkdir(parents=True, exist_ok=True)


def dir_size_bytes(path: Path) -> int:
    if not path.exists():
        return 0
    if path.is_file():
        return path.stat().st_size
    return sum(p.stat().st_size for p in path.rglob("*") if p.is_file())


def child_rss_kb(pid: int) -> int:
    out = subprocess.check_output(["ps", "-Ao", "pid=,ppid=,rss="], text=True)
    children = {}
    rss_map = {}
    for line in out.splitlines():
        parts = line.split()
        if len(parts) != 3:
            continue
        p, pp, rss = int(parts[0]), int(parts[1]), int(parts[2])
        children.setdefault(pp, []).append(p)
        rss_map[p] = rss
    total = 0
    stack = [pid]
    seen = set()
    while stack:
        cur = stack.pop()
        if cur in seen:
            continue
        seen.add(cur)
        total += rss_map.get(cur, 0)
        stack.extend(children.get(cur, []))
    return total


def measure_launch(bin_path: Path, fixture: str, runs: int = 3) -> dict:
    launch_ms = []
    rss_mb = []
    for _ in range(runs):
        t0 = time.perf_counter()
        proc = subprocess.Popen(
            [str(bin_path), "--fixture", fixture],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        wid = None
        deadline = time.time() + 15.0
        while time.time() < deadline:
            windows = Quartz.CGWindowListCopyWindowInfo(
                Quartz.kCGWindowListOptionOnScreenOnly
                | Quartz.kCGWindowListExcludeDesktopElements,
                Quartz.kCGNullWindowID,
            )
            for w in windows:
                if w.get("kCGWindowOwnerPID") == proc.pid:
                    bounds = w.get("kCGWindowBounds", {})
                    if bounds.get("Width", 0) >= 800 and bounds.get("Height", 0) >= 500:
                        wid = int(w["kCGWindowNumber"])
                        break
            if wid is not None:
                break
            time.sleep(0.01)
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        time.sleep(0.5)
        rss_kb = child_rss_kb(proc.pid)
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        if wid is not None:
            launch_ms.append(round(elapsed_ms, 1))
            rss_mb.append(round(rss_kb / 1024.0, 2))
    return {
        "fixture": fixture,
        "runs": runs,
        "cold_launch_ms": launch_ms[0] if launch_ms else None,
        "warm_median_launch_ms": round(statistics.median(launch_ms[1:]), 1)
        if len(launch_ms) > 1
        else (launch_ms[0] if launch_ms else None),
        "all_launch_ms": launch_ms,
        "median_rss_mb": round(statistics.median(rss_mb), 2) if rss_mb else None,
        "all_rss_mb": rss_mb,
    }


def main():
    thoptera_bin = RELEASE_DIR / "thoptera"
    app_bundle = ROOT / "dist" / "Thoptera.app"
    binaries = {
        "thoptera_release_bin_mb": round(dir_size_bytes(thoptera_bin) / (1024 * 1024), 2),
        "thoptera_app_bundle_mb": round(dir_size_bytes(app_bundle) / (1024 * 1024), 2),
        "dbx_cli_release_bin_mb": round(dir_size_bytes(RELEASE_DIR / "dbx") / (1024 * 1024), 2),
        "dbx_mcp_release_bin_mb": round(dir_size_bytes(RELEASE_DIR / "dbx-mcp") / (1024 * 1024), 2),
        "dbx_web_release_bin_mb": round(dir_size_bytes(RELEASE_DIR / "dbx-web") / (1024 * 1024), 2),
    }

    sql_bench = measure_launch(thoptera_bin, "sql", runs=3)
    grid_bench = measure_launch(thoptera_bin, "grid", runs=3)

    integ = subprocess.run(
        [
            "cargo",
            "test",
            "--release",
            "-p",
            "thoptera-desktop",
            "--test",
            "integration",
            "--offline",
            "--",
            "--nocapture",
        ],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    )
    combined_out = integ.stdout + "\n" + integ.stderr
    metrics_1m = {}
    for label, pat in [
        ("seed_1m_rows", r"Seeded 1,000,000 SQLite rows in ([0-9.a-zA-Zµ]+)"),
        ("page_0_100_rows", r"1M SQLite page 0 \(100 rows\): ([0-9.a-zA-Zµ]+)"),
        ("page_5000_offset_500k", r"1M SQLite page 5000 \(offset 500k\): ([0-9.a-zA-Zµ]+)"),
        ("filtered_desc_50_rows", r"1M SQLite filtered DESC \(50 rows\): ([0-9.a-zA-Zµ]+)"),
        ("integration_total", r"finished in ([0-9.]+s)"),
    ]:
        m = re.search(pat, combined_out)
        metrics_1m[label] = m.group(1) if m else None

    report = {
        "timestamp_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "machine": {
            "os": os.uname().sysname,
            "release": os.uname().release,
            "arch": os.uname().machine,
        },
        "artifacts_size_mb": binaries,
        "window_benchmarks": {
            "sql": sql_bench,
            "grid": grid_bench,
        },
        "release_integration_timings": metrics_1m,
    }
    OUT_PATH.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
