#!/usr/bin/env python3
"""All contract tests, several classes at a time – in a row they take ten minutes and more:

    python3 contract/run.py [-j 4] [part of a name …]

Every class has a server and folders of its own, so they do not get in each other's way. A new contract/test_*.py is
found by itself. Shows the whole output of what fails; ends with 1 when anything did, or when no test ran."""
from __future__ import annotations

import argparse
import concurrent.futures
import os
import re
import subprocess
import sys
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))


def classes(suite: unittest.TestSuite) -> dict[str, int]:
    """Every test class with the number of its tests. (A file that cannot be imported counts as one that fails.)"""
    found: dict[str, int] = {}
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            for name, n in classes(item).items():
                found[name] = found.get(name, 0) + n
        else:
            name = item.id() if type(item).__name__ == "_FailedTest" else f"{type(item).__module__}.{type(item).__qualname__}"
            found[name] = found.get(name, 0) + 1
    return found


def run(name: str) -> tuple[str, int, int, float, str]:
    """(name, exit code, tests run, seconds, output)"""
    started = time.monotonic()
    name = name.removeprefix("unittest.loader._FailedTest.")
    done = subprocess.run([sys.executable, "-m", "unittest", name], cwd=HERE, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    ran = re.search(r"^Ran (\d+) tests?", done.stdout, re.M)
    return name, done.returncode, int(ran[1]) if ran else 0, time.monotonic() - started, done.stdout


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("-j", type=int, default=min(4, os.cpu_count() or 1), help="how many classes at a time")
    p.add_argument("only", nargs="*", help="only classes whose name contains one of these")
    args = p.parse_args()
    sys.path.insert(0, HERE)
    found = classes(unittest.TestLoader().discover(HERE))
    wanted = {n: c for n, c in found.items() if not args.only or any(part.lower() in n.lower() for part in args.only)}
    failed, tests, started = [], 0, time.monotonic()
    with concurrent.futures.ThreadPoolExecutor(max(1, args.j)) as pool:
        # (the big ones first: started last, one of them would run alone at the end)
        jobs = [pool.submit(run, n) for n in sorted(wanted, key=lambda n: -wanted[n])]
        for job in concurrent.futures.as_completed(jobs):
            name, code, ran, seconds, out = job.result()
            tests += ran
            ok = code == 0 and ran == wanted.get(name, ran)
            print(f"{'ok    ' if ok else 'FAILED'}  {seconds:5.0f} s  {ran:3d}  {name}", flush=True)
            if not ok:
                failed.append(name)
                print(out, flush=True)
    print(f"\n{tests} tests of {len(wanted)} classes in {time.monotonic() - started:.0f} s" + (f" – FAILED: {', '.join(failed)}" if failed else " – all passed"))
    return 1 if failed or not tests else 0


if __name__ == "__main__":
    sys.exit(main())
