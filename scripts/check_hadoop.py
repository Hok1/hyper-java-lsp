"""Check H1 replay evidence from a Windows Actions log without network or builds."""
import hashlib
import json
import re
import sys
from pathlib import Path

# The manifest and ordered URI, range and confidence stream from run 52153571338.
MANIFEST = "4286d307e210d42d21bfa620687a3774db101e3378a2079cc7109eff1720820a"
ENDPOINTS = "b16292f9e2206d6e207191bea6cdfc56cc898a42d78ae403291f3d579b45fdde"


def verify(log):
    # gh prefixes each line with the job, step and UTC timestamp.
    lines = [re.sub(r"^.*?\d\d:\d\d:\d\d\.\d+Z ", "", s).rstrip()
             for s in log.splitlines()]

    def one(prefix):
        found = [s for s in lines if s.startswith(prefix)]
        if len(found) != 1:
            raise ValueError(f"expected one {prefix} record, got {len(found)}")
        return found[0]

    core = one("java features=[] ").rsplit("#", 1)[-1]
    if not re.fullmatch("[0-9a-f]{40}", core):
        raise ValueError("invalid Core revision")
    locked = Path(__file__).resolve().parents[1] / "docs" / "CORE_REVISION"
    if core != locked.read_text(encoding="utf-8").strip():
        raise ValueError("receipt does not match this checkout's Core pin")
    source = f"git+https://github.com/Hok1/hyper-lsp-core?rev={core}#{core}"
    for features in ("", "persistent", "sources-jar", "persistent,sources-jar"):
        prefix = f"java features=[{features}] "
        if one(prefix) != f"{prefix}core=0.1.4 source={source}":
            raise ValueError("inconsistent Core feature graph")

    if one("TAIL ").split()[-1] != MANIFEST:
        raise ValueError("wrong Hadoop input manifest")
    one("STATS hadoop 12509 ")
    if one("MIX hadoop mid_cancel=") != "MIX hadoop mid_cancel=Cancelled items=0":
        raise ValueError("cancellation failed")
    if one("COUNTS total=455 ") != "COUNTS total=455 production=381 test=74 anchor=1":
        raise ValueError("test scope mismatch")
    endpoints = [s for s in lines if s.startswith("ENDPOINT ")]
    digest = hashlib.sha256(("\n".join(endpoints) + "\n").encode()).hexdigest()
    if digest != ENDPOINTS:
        raise ValueError(f"endpoint regression ({len(endpoints)} items, {digest})")

    def counters(line, fields):
        parsed = {}
        for part in line.split(" first=", 1)[0].split():
            key, _, value = part.partition("=")
            if key in fields:
                if key in parsed or not value.isdecimal():
                    raise ValueError(f"invalid counter {part}")
                parsed[key] = int(value)
        if set(parsed) != set(fields):
            raise ValueError(f"missing counters in {line}")
        return parsed

    cold = counters(one("MIX hadoop cold "),
                    "failed_files ms parses writes disk peak denials".split())
    if (cold["parses"], cold["writes"], cold["failed_files"]) != (11992, 1302, 10690):
        raise ValueError("unexpected cold coverage")
    seen = {}
    phases = [s for s in lines if s.startswith(("MIX hadoop cold ", "MIX hadoop reopen ",
                                               "MIX hadoop mid_cancel=", "MIX hadoop ws=",
                                               "ENDPOINT ", "MIX hadoop definition ",
                                               "MIX hadoop implementation ", "MIX hadoop references "))]
    if (len(phases) < 4 or not phases[0].startswith("MIX hadoop cold ")
            or not phases[1].startswith("MIX hadoop reopen ")
            or not phases[2].startswith("MIX hadoop mid_cancel=")
            or not phases[-1].startswith("MIX hadoop ws=")):
        raise ValueError("unexpected measurement order")

    if not 0 < cold["disk"] <= 100_000_000 // 3:
        raise ValueError("persistence regression or disk overflow")
    pending = set()
    pages = []
    for line in lines:
        if line.startswith("ENDPOINT "):
            op = line.split()[1]
            pending.add(op)
            seen[op] = seen.get(op, 0) + 1
        if re.match(r"MIX hadoop (definition|implementation|references) ", line):
            op = line.split()[2]
            if pending != {op}:
                raise ValueError(f"interleaved or empty page for {op}")
            pending.clear()
            pages.append((line, seen[op]))
    expected = [("definition", 1), ("implementation", 3),
                ("references", 200), ("references", 400), ("references", 455)]
    measurements = []
    for (line, emitted), (op, count) in zip(pages, expected, strict=True):
        if emitted != count:
            raise ValueError(f"wrong {op} page boundary at {emitted}")
        if not line.startswith(f"MIX hadoop {op} status=Ok complete=true n={count} exact=1 us="):
            raise ValueError(f"bad {op} page at {count}")
        numbers = counters(line, "n us reads parses hits peak denials".split())
        measurements.append(dict(operation=op, **numbers))
    # Cumulative after reopen, including the cancelled request. A faster cache
    # policy may change the trace and must be reviewed against a new receipt.
    reuse = [(m["parses"], m["hits"]) for m in measurements]
    if reuse != [(10690, 1362), (21375, 2669), (32060, 3976), (42745, 5283), (53430, 6590)]:
        raise ValueError(f"unexpected persistent reuse trace {reuse}")
    process = one("MIX hadoop ws=")
    if not re.fullmatch(r"MIX hadoop ws=[1-9]\d* pws=[1-9]\d* cpu_ms=[1-9]\d*(?:\.\d+)? exit=0", process):
        raise ValueError("missing process measurements or failed run")
    return dict(core=core, endpoints=len(endpoints), cold=cold, pages=measurements,
                reopen=counters(one("MIX hadoop reopen "), ["us"]),
                process=process, cold_over_20s=cold["ms"] > 20000)


if __name__ == "__main__":
    print(json.dumps(verify(sys.stdin.read()), indent=2))
