"""Windows, one cached Cargo lib-test target and sequential child processes."""
import ctypes as ct
import json
import os
from pathlib import Path
import subprocess
import sys

root, stage, profile = sys.argv[1:]
cmd = ["cargo", "test", "-j1", "--offline", "--locked", "--lib",
       "--no-run", "--message-format=json"]
if profile == "release":
    cmd.append("--release")
events = map(json.loads, subprocess.check_output(cmd).splitlines())
exe, = [e["executable"] for e in events if e.get("executable")]
out = Path("target/route-probe")
out.mkdir(exist_ok=True)
rows = []
for mode in ["legacy", "shared", "legacy-single", "shared-single"]:
    for i in range(3):
        env = dict(os.environ, ROUTE_ROOT=root, ROUTE_MODE=mode, ROUTE_COMPARE=str(out))
        if stage == "before" and profile == "debug" and i == 0 and mode.startswith("legacy"):
            env["ROUTE_RECORD"] = "1"
        with subprocess.Popen([exe, "--ignored", "--exact", "route_probe::timing",
                               "--nocapture", "--test-threads=1"], env=env,
                              stdout=subprocess.PIPE) as child:
            result, _ = child.communicate()
            if child.returncode or b"1 passed" not in result:
                raise RuntimeError(result)
            data = (ct.c_size_t * 12)()
            size = 2 * ct.sizeof(ct.c_ulong) + 8 * ct.sizeof(ct.c_size_t)
            if not ct.windll.psapi.GetProcessMemoryInfo(
                    ct.c_void_p(int(child._handle)), ct.byref(data), size):
                raise ct.WinError()
            row = json.loads(result.split(b"METRIC ")[1].splitlines()[0])
            row.update(peakBytes=data[1], profile=profile, stage=stage)
            rows.append(row)
            print(mode, i, row["files"], [(v["us"], v["count"], v["parses"]) for v in row["rows"]], flush=True)
(out / f"{stage}-{profile}.json").write_text(json.dumps(rows, indent=2), encoding="utf8")
