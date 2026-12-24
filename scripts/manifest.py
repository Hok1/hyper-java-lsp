"""Verify native artifacts and bind the release to this exact checkout."""
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tomllib

TARGETS = ("x86_64-pc-windows-msvc",)


def source_archive(commit, version):
    return subprocess.check_output(["git", "archive", "--format=tar.gz",
                                    f"--prefix=hyper-java-lsp-{version}/", commit])


def manifest(tag):
    package = tomllib.loads(Path("Cargo.toml").read_text())["package"]
    name, version = package["name"], package["version"]
    core = Path("docs/CORE_REVISION").read_text().strip()
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    if tag != f"v{version}":
        raise ValueError("Version mismatch")
    dist = Path("dist")
    if {p.name for p in dist.glob("*.tar.xz")} != {f"{name}-v{version}-{TARGETS[0]}.tar.xz"}:
        raise ValueError("Expected exactly the Windows x64 archive")
    assets = []
    reports = {}
    for target in TARGETS:
        stem = f"{name}-v{version}-{target}"
        path = dist / (stem + ".tar.xz")
        report = json.loads((dist / (stem + ".json")).read_bytes())
        size = path.stat().st_size
        digest = sha256(path.read_bytes()).hexdigest()
        identity = dict(version=version, commit=commit, core=core, target=target)
        expected = dict(**identity, asset=path.name, bytes=size, sha256=digest)
        if any(report[k] != v for k, v in expected.items()):
            raise ValueError("Artifact mismatch: " + target)
        chosen = report["profiles"][report["selected"]]
        with tarfile.open(path, "r:xz") as bundle:
            cli = name + (".exe" if "windows" in target else "")
            if sorted(bundle.getnames()) != sorted([cli, "LICENSE", "NOTICE", "build.json"]):
                raise ValueError("Unexpected files")
            if json.load(bundle.extractfile("build.json")) != dict(**identity, profile=report["selected"]):
                raise ValueError("Build identity mismatch")
            raw = bundle.extractfile(cli).read()
            if len(raw) != chosen["cliBytes"] or sha256(raw).hexdigest() != chosen["cliSha256"]:
                raise ValueError("CLI mismatch")
        assets.append(dict(name=path.name, target=target, bytes=size, sha256=digest))
        reports[target] = report["profiles"]
    src = dist / f"{name}-v{version}-source.tar.gz"
    if list(dist.glob("*.tar.gz")) != [src] or src.read_bytes() != source_archive(commit, version):
        raise ValueError("Source mismatch")
    with tarfile.open(src, "r:gz") as bundle:
        prefix = f"{name}-{version}/"
        if tomllib.loads(bundle.extractfile(prefix + "Cargo.toml").read().decode())["package"] != package:
            raise ValueError("Source version mismatch")
    assets.append(dict(name=src.name, target="source", bytes=src.stat().st_size,
                       sha256=sha256(src.read_bytes()).hexdigest()))
    result = dict(crate=name, version=version, tag=tag, sdk_pin=core, commit=commit,
                  assets=assets, measurements=reports)
    meta = dist / "manifest.json"
    meta.write_text(json.dumps(result, indent=2) + "\n")
    sums = "".join(f"{a['sha256']}  {a['name']}\n" for a in assets)
    sums += sha256(meta.read_bytes()).hexdigest() + "  manifest.json\n"
    (dist / "SHA256SUMS").write_text(sums, newline="\n")


if __name__ == "__main__":
    manifest(sys.argv[1])
