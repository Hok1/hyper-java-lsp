"""Offline Java G2 check. Run from the Java repository root."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tarfile

sha = "e7e155063cfd8d6993625835b5bd3910260cc981"
archive = Path("target/real/RuoYi-Vue.tar.gz")
web = Path(sys.argv[1])
out = Path("target/g2")
out.mkdir(parents=True, exist_ok=True)


def run(data, *args):
    cmd = ["cargo", "run", "--offline", "--locked", "--quiet", "--example", "g2", "--", *args]
    return json.loads(subprocess.check_output(cmd, input=json.dumps(data).encode()))


def save(name, data):
    (out / name).write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf8")


digest = hashlib.sha256(archive.read_bytes()).hexdigest()
if digest != "efa904bae8cb012959088a7541ff4e13c2f8219e69cc5e0fc6a399b8bb11546f":
    sys.exit("Unexpected archive")
docs = {}
with tarfile.open(archive) as tar:
    if tar.pax_headers.get("comment") != sha:
        sys.exit("Unexpected backend revision")
    for entry in tar:
        if entry.isfile() and entry.name.endswith(".java"):
            path = Path(entry.name).relative_to("RuoYi-Vue-" + sha)
            docs[path.as_posix()] = tar.extractfile(entry).read().decode("utf8")

facts = run(docs)
save("java-definitions.json", facts)
calls = json.loads((web / "web-calls.json").read_bytes())
expected = json.loads((web / "java-expected.json").read_bytes())
if len(calls) != 17 or len(expected) != 17:
    sys.exit("Expected 17 pairs")
matrix = run([(c, d) for c in calls for d in facts], "compare")
if any(a != b for a, b in matrix):
    sys.exit("Asymmetric compatibility")
if len({(c["method"], c["path"]) for c in calls}) != 17:
    sys.exit("Duplicate call keys")
rows = []
negative = []
for i, (call, exp) in enumerate(zip(calls, expected), 1):
    checks = matrix[(i-1)*len(facts):i*len(facts)]
    forward = [j for j, pair in enumerate(checks) if pair[0]]
    compatible = forward
    forward = [j for j in compatible if facts[j]["path"] == call["path"]]
    reverse = [k + 1 for k in range(len(calls))
               if len(forward) == 1 and matrix[k*len(facts)+forward[0]][1]]
    if len(forward) != 1 or reverse != [i]:
        sys.exit(f"Case {i}: non-unique or asymmetric {forward}, {reverse}")
    j = forward[0]
    actual = facts[j]
    delta = sorted(k for k in actual.keys() | exp.keys() if actual.get(k) != exp.get(k))
    rows.append(dict(case=i, definitionIndex=j, compatibleIndices=compatible,
                     reverseCases=reverse, differences=delta))
    for key, value in dict(workspaceId="W2", revision=8, method="PATCH", path=call["path"]+"/").items():
        negative.append(({**call, key: value}, actual))
        rows[-1].setdefault("variants", {})[key] = value

results = iter(run(negative, "compare"))
for row in rows:
    row["negativeMatches"] = {key: next(results) for key in row["variants"]}
save("comparison.json", rows)
print(len(docs), "sources", len(facts), "facts", len(rows), "pairs", len(negative), "variants")
bad = [(r["case"], r["differences"]) for r in rows if r["differences"] or any(map(any, r["negativeMatches"].values()))]
if bad:
    sys.exit(f"Failed cases {bad}")
