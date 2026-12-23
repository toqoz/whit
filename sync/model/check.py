"""Compare the actual Driver's finite transition graph with TLC 2.19 (TLA+ 1.7.4)."""

import difflib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

MODEL = Path(__file__).resolve().parent
FIELDS = "job push sync refresh alarm failed parity demand held".split()


def graph(dot):
    """Normalize TLC's action-labeled DOT, keeping explicit self-loops."""
    nodes, edges, initial = {}, set(), []
    for line in dot.read_text().splitlines():
        if node := re.match(r'^(-?\d+) \[label="(.*)"', line):
            if "style = filled" in line:
                initial.append(node[1])
            fields = dict(re.findall(r'(\w+) = (TRUE|FALSE|-?\d+|\\"\w+\\")', node[2]))
            if set(fields) != {*FIELDS, "owePush", "hadFailure"}:
                raise SystemExit(f"Unexpected TLC state: {line}")
            nodes[node[1]] = ",".join(
                {"TRUE": "1", "FALSE": "0"}.get(fields[k], fields[k].strip('\\"'))
                for k in FIELDS
            )
        elif edge := re.match(r'^(-?\d+) -> (-?\d+) \[label="(\w+)"', line):
            edges.add((edge[1], edge[3], edge[2]))
        elif " -> " in line and not re.fullmatch(r'(-?\d+) -> \1 \[style="dashed"\];', line):
            raise SystemExit(f"Unexpected TLC edge: {line}")
    # The two extra history monitors must not distinguish merged states.
    if len(initial) != 1 or not edges or len(set(nodes.values())) != len(nodes):
        raise SystemExit("Empty graph or ambiguous TLC state projection")
    lines = sorted(f"{nodes[s]}\t{a}\t{nodes[t]}\n" for s, a, t in edges)
    return (f"initial\t{nodes[initial[0]]}\n" + "".join(lines)).encode()


def check(work, jar):
    for name in ("Resume.tla", "Resume.cfg"):
        shutil.copyfile(MODEL / name, work / name)
    subprocess.run(
        ["java", "-Xmx256m", "-XX:+UseParallelGC", "-cp", str(jar), "tlc2.TLC",
         "-workers", "1", "-fp", "0", "-seed", "0", "-metadir", "states",
         "-dump", "dot,actionlabels,colorize", "resume.dot", "Resume"],
        cwd=work, check=True, timeout=90,
    )
    expected = graph(work / "resume.dot")
    dump = work / "driver.tsv"
    subprocess.run(
        ["cargo", "test", "--locked", "-p", "whit-sync", "--lib",
         "driver::model::check_driver", "--", "--exact"],
        cwd=MODEL.parents[1], env={**os.environ, "WHIT_SYNC_GRAPH": str(dump)}, check=True,
    )
    if not dump.is_file() or not dump.stat().st_size:
        raise SystemExit("The Driver test did not produce a graph")
    actual = dump.read_bytes()
    if actual != expected:
        diff = difflib.unified_diff(expected.decode().splitlines(True),
                                    actual.decode().splitlines(True), "TLC", "Driver", n=1)
        raise SystemExit("".join(diff))
    print(f"TLC and Driver agree on {len(actual.splitlines()) - 1} labeled transitions and the initial state.")


if __name__ == "__main__":
    jar = Path(os.environ.get("TLA_JAR", "")).expanduser().resolve()
    if not jar.is_file():
        raise SystemExit("Set TLA_JAR to the path of tla2tools.jar from TLA+ 1.7.4")
    with tempfile.TemporaryDirectory() as path:
        check(Path(path).resolve(), jar)
