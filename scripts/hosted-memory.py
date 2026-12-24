"""Compare legacy and shared paths in separate Windows debug test children."""
import ctypes as ct
import json
import subprocess

cmd = ["cargo", "test", "-j1", "--offline", "--locked", "--test", "hosted",
       "--no-run", "--message-format=json"]
events = map(json.loads, subprocess.check_output(cmd).splitlines())
exe, = [e["executable"] for e in events if e.get("executable")
        and e["target"]["name"] == "hosted"]


class Counters(ct.Structure):
    _fields_ = [("cb", ct.c_ulong), ("faults", ct.c_ulong),
                ("peak", ct.c_size_t), ("rest", ct.c_size_t * 7)]


def measure(case):
    with subprocess.Popen([exe, "--ignored", "--exact", case, "--nocapture",
                           "--test-threads=1"], stdout=subprocess.PIPE) as child:
        result, _ = child.communicate()
        if child.returncode or b"1 passed" not in result:
            raise RuntimeError(result)
        data = Counters()
        data.cb = ct.sizeof(data)
        if not ct.windll.psapi.GetProcessMemoryInfo(
                ct.c_void_p(int(child._handle)), ct.byref(data), data.cb):
            raise ct.WinError()
        print(case, "PeakWorkingSetSize bytes", data.peak, flush=True)


for _ in range(3):
    measure("real_pairs")
    measure("shared_pairs")
