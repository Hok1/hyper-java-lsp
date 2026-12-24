import tomllib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from distribute import archive, digest, output
from manifest import TARGETS, manifest, source_archive


class ReleaseTest(unittest.TestCase):
    def test_bound_artifacts(self):
        sha = output("git", "rev-parse", "HEAD")
        version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
        core = Path("docs/CORE_REVISION").read_text().strip()
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            source = dist / f"hyper-java-lsp-v{version}-source.tar.gz"
            source.write_bytes(source_archive(sha, version))
            for target in TARGETS:
                stem = f"hyper-java-lsp-v{version}-{target}"
                cli = "hyper-java-lsp" + (".exe" if "windows" in target else "")
                identity = dict(commit=sha, version=version, target=target, core=core)
                data = archive({cli: b"abc", "NOTICE": b"notice", "LICENSE": b"license",
                                "build.json": json.dumps(dict(**identity, profile="compact")).encode()})
                path = dist / (stem + ".tar.xz")
                path.write_bytes(data)
                report = dict(**identity, asset=path.name, bytes=len(data), sha256=digest(data),
                              selected="compact", profiles={"compact": dict(cliBytes=3, cliSha256=digest(b"abc"))})
                (dist / (stem + ".json")).write_text(json.dumps(report))
            with patch("manifest.Path", side_effect=lambda x: dist if x == "dist" else Path(x)):
                manifest(f"v{version}")
                assets = json.loads((dist / "manifest.json").read_text())["assets"]
                self.assertEqual([a["target"] for a in assets], ["x86_64-pc-windows-msvc", "source"])
                with self.assertRaises(ValueError):
                    manifest("v999.0.0")
                source.write_bytes(b"invalid")
                with self.assertRaises(ValueError):
                    manifest(f"v{version}")
                source.write_bytes(source_archive(sha, version))
                path.write_bytes(b"changed")
                with self.assertRaises(ValueError):
                    manifest(f"v{version}")


if __name__ == "__main__":
    unittest.main()
