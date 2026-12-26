#!/usr/bin/env python3
"""Run a build and kill its whole process tree before the disk gets too full.

    scripts/guarded-build.py [--floor-gb 5] [--reserve-gb 4] -- cargo build -p thoptera-desktop

The command gets its own process group. When free space reaches the floor, the group is
sent SIGTERM, then SIGKILL: SIGINT is not used, because background jobs may ignore it.
Exit status: the command's own, 75 when stopped by the guard, 69 when not started.
"""

import argparse
import os
import signal
import subprocess
import sys
import time

GIB = 1024**3
STOPPED, NOT_STARTED = 75, 69


def free_gb(path):
    st = os.statvfs(path)
    return st.f_bavail * st.f_frsize / GIB


def group_alive(pgid):
    # ps, not killpg(0): zombies waiting for a parent must not count as running.
    out = subprocess.run(["ps", "-axo", "pgid=,stat="], capture_output=True, text=True, check=True).stdout
    return any(int(p) == pgid and not s.startswith("Z") for p, s in (line.split(None, 1) for line in out.splitlines()))


def stop_group(child, grace):
    for sig, wait in ((signal.SIGTERM, grace), (signal.SIGKILL, 10)):
        try:
            os.killpg(child.pid, sig)
        except ProcessLookupError:
            pass
        end = time.monotonic() + wait
        while time.monotonic() < end:
            child.poll()
            if not group_alive(child.pid):
                return True
            time.sleep(0.2)
    return False


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--floor-gb", type=float, default=5, help="stop the build at this much free space")
    ap.add_argument("--reserve-gb", type=float, default=4, help="extra space required to start (linking, LTO)")
    ap.add_argument("--path", default=os.path.expanduser("~"), help="any path on the volume to watch")
    ap.add_argument("--grace", type=float, default=3, help="seconds between SIGTERM and SIGKILL")
    ap.add_argument("command", nargs=argparse.REMAINDER)
    args = ap.parse_args()
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command:
        ap.error("no command given")

    start = lowest = free_gb(args.path)
    if start < args.floor_gb + args.reserve_gb:
        print(f"guard: not started, {start:.1f} GiB free, need {args.floor_gb + args.reserve_gb:.1f}", file=sys.stderr)
        return NOT_STARTED

    child = subprocess.Popen(command, start_new_session=True)

    def forward(signum, _frame):
        gone = stop_group(child, args.grace)
        print(f"guard: signal {signum}, build tree {'stopped' if gone else 'STILL RUNNING'}", file=sys.stderr)
        sys.exit(128 + signum)

    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, forward)

    while child.poll() is None:
        now = free_gb(args.path)
        lowest = min(lowest, now)
        if now <= args.floor_gb:
            gone = stop_group(child, args.grace)
            print(f"guard: stopped at {now:.1f} GiB free, build tree {'gone' if gone else 'STILL RUNNING'}", file=sys.stderr)
            return STOPPED
        time.sleep(0.5)
    print(f"guard: exit {child.returncode}, free {start:.1f} -> {free_gb(args.path):.1f} GiB, lowest {lowest:.1f}", file=sys.stderr)
    return child.returncode if child.returncode >= 0 else 128 - child.returncode


if __name__ == "__main__":
    sys.exit(main())
