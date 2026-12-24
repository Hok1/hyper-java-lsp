import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from distribute import archive, digest, output
from manifest import TARGETS, manifest


class ReleaseTest(unittest.TestCase):
    def test_bound_artifacts(self):
        sha = output("git", "rev-parse", "HEAD")
        core = Path("docs/CORE_REVISION").read_text().strip()
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            for target in TARGETS:
                stem = f"hyper-java-lsp-v0.1.0-{target}"
                cli = "hyper-java-lsp" + (".exe" if "windows" in target else "")
                identity = dict(commit=sha, version="0.1.0", target=target, core=core)
                data = archive({cli: b"abc", "NOTICE": b"notice", "LICENSE": b"license",
                                "build.json": json.dumps(dict(**identity, profile="compact")).encode()})
                path = dist / (stem + ".tar.xz")
                path.write_bytes(data)
                report = dict(**identity, asset=path.name, bytes=len(data), sha256=digest(data),
                              selected="compact", profiles={"compact": dict(cliBytes=3, cliSha256=digest(b"abc"))})
                (dist / (stem + ".json")).write_text(json.dumps(report))
            with patch("manifest.Path", side_effect=lambda x: dist if x == "dist" else Path(x)):
                manifest("v0.1.0")
                assets = json.loads((dist / "manifest.json").read_text())["assets"]
                self.assertEqual([a["target"] for a in assets], ["x86_64-pc-windows-msvc"])
                with self.assertRaises(ValueError):
                    manifest("v0.1.1")
                path.write_bytes(b"changed")
                with self.assertRaises(ValueError):
                    manifest("v0.1.0")


if __name__ == "__main__":
    unittest.main()
