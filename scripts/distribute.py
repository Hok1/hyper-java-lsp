"""Build native CLI and measure a minimal Core vs Java Hosted consumer."""
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
from release_smoke import smoke
from manifest import source_archive
import urllib.request


def output(*args):
    return subprocess.check_output(args, text=True, encoding="utf8").strip()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def notices(packages):
    parts = []
    for p in sorted(packages, key=lambda p: p["id"]):
        root = Path(p["manifest_path"]).parent
        texts = [x.read_bytes() for x in sorted(root.iterdir())
                 if x.is_file() and x.name.upper().startswith(("LICENSE", "NOTICE", "COPYING"))]
        if not texts and p["name"] in ("tree-sitter", "tree-sitter-java"):
            sha = json.loads((root / ".cargo_vcs_info.json").read_bytes())["git"]["sha1"]
            url = f"https://raw.githubusercontent.com/tree-sitter/{p['name']}/{sha}/LICENSE"
            with urllib.request.urlopen(url, timeout=30) as response:
                texts = [response.read()]
        if not texts:
            raise RuntimeError("Missing notice: " + p["name"])
        parts.append(f"{p['name']} {p['version']} {p['license']}\n".encode() + b"\n".join(texts))
    return b"\n\n".join(parts)


def archive(files):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:xz", preset=9) as tar:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mode = 0o755 if name.startswith("hyper-java-lsp") else 0o644
            tar.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def main():
    sha = output("git", "rev-parse", "HEAD")
    if sha != os.environ["GITHUB_SHA"]:
        raise RuntimeError("Checkout mismatch")
    target = output("rustc", "-vV").split("host: ")[1].splitlines()[0]
    if target != os.environ["TARGET"]:
        raise RuntimeError("Runner target mismatch: " + target)
    meta = json.loads(output("cargo", "metadata", "--locked", "--offline", "--format-version", "1"))
    package, = [p for p in meta["packages"] if p["name"] == "hyper-java-lsp"]
    core, = [p for p in meta["packages"] if p["name"] == "hyper-lsp-core"]
    revision = Path("docs/CORE_REVISION").read_text().strip()
    if not core["source"].endswith("#" + revision):
        raise RuntimeError("Core revision mismatch")
    version = package["version"]
    stem = f"hyper-java-lsp-v{version}-{target}"
    out = Path("dist")
    out.mkdir(exist_ok=True)
    (out / f"hyper-java-lsp-v{version}-source.tar.gz").write_bytes(source_archive(sha, version))
    files = {"LICENSE": Path("LICENSE").read_bytes(), "NOTICE": notices(meta["packages"])}
    info = dict(version=version, commit=sha, target=target, core=revision,
                rustc=output("rustc", "--version"), features=[], profiles={})
    suffix = ".exe" if os.name == "nt" else ""
    exe = "hyper-java-lsp" + suffix
    smallest = None
    for profile in ("release", "compact"):
        subprocess.run(["cargo", "build", "--locked", "--offline", "--profile", profile,
                        "--lib", "--bin", "hyper-java-lsp", "--example", "hosted_core",
                        "--example", "hosted_java"], check=True)
        root = Path("target") / profile
        binary = root / exe
        if output(binary, "--version") != "hyper-java-lsp " + version:
            raise RuntimeError("Wrong version")
        if json.loads(output(binary, "index", "--root", "tests/sample", "--json"))["files"] != 3:
            raise RuntimeError("Bad index")
        sizes = {}
        for probe, expected in (("hosted_core", "0 0"), ("hosted_java", "4 4")):
            path = root / "examples" / (probe + suffix)
            if output(path, "interface I { void run(); } class A implements I { public void run(){} }") != expected:
                raise RuntimeError("Unexpected Hosted results: " + probe)
            sizes[probe] = path.stat().st_size
        raw = binary.read_bytes()
        identity = dict(version=version, commit=sha, target=target, core=revision, profile=profile)
        data = archive({exe: raw, "build.json": json.dumps(identity).encode(), **files})
        sizes.update(hostedDelta=sizes["hosted_java"] - sizes["hosted_core"],
                     cliBytes=len(raw), cliSha256=digest(raw), archiveBytes=len(data))
        info["profiles"][profile] = sizes
        if smallest is None or len(data) < len(smallest):
            smallest = data
            info["selected"] = profile
    name = stem + ".tar.xz"
    info.update(asset=name, bytes=len(smallest), sha256=digest(smallest),
                belowTarget=len(smallest) < 1_000_000)
    with tempfile.TemporaryDirectory() as tmp:
        with tarfile.open(fileobj=io.BytesIO(smallest), mode="r:xz") as tar:
            tar.extractall(tmp, filter="data")
        smoke(Path(tmp) / exe, version)
    (out / name).write_bytes(smallest)
    (out / (stem + ".json")).write_text(json.dumps(info, indent=2), encoding="utf8")
    print(json.dumps(info, indent=2))


if __name__ == "__main__":
    main()
