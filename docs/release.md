# Independent Java releases

Cargo.toml is the version authority. GitHub Releases distributes the Windows x64 CLI.
Use the same tagged checkout as a Rust path dependency, or pin its full Git SHA.
The library and CLI share the same default features. The optional sources-jar
library API remains available. No crates.io upload is performed.

On Windows x64 with Rust stable, a C compiler and Python 3.12, check out the
candidate commit, set GITHUB_SHA to the full commit and TARGET to the host triple
from rustc -vV. Run:

~~~sh
cargo fetch --locked
python scripts/test_release.py
python scripts/distribute.py
~~~

The script builds release and compact (size optimization, fat LTO, one codegen
unit), both stripped. It fetches license notices missing from two Cargo archives
at their recorded upstream Git revisions during packaging only. It picks the
smaller tar.xz for x86_64-pc-windows-msvc, extracts it, checks --version, index, query and
stdio against tests/sample, then uploads the archive and size report in Actions.
The CLI uses no server or network for these tests.

The two examples exercise the same in-memory input and Hosted calls with Core
alone and with Java attached. hostedDelta is the signed difference in linked
executable bytes for that probe. It does not measure Desktop or process memory.
The size goal applies to each compressed CLI archive including its notices and
build identity, strictly below 1,000,000 bytes. The report also includes raw
stripped bytes. This is an optimization goal, not a correctness gate.

After Core coordination and both successful push runs on the same main SHA,
dispatch Publish Java on main with the unused Cargo version tag and the numeric
Java release candidates run ID. It verifies GitHub signed build provenance for the Windows x64 archive and size report, including the source commit and workflow, then creates a new
tag at the tested SHA. Existing refs are never moved. If uploading fails after
tag creation, inspect the tag and draft before recovery. Do not overwrite assets.

~~~sh
gh workflow run publish.yml --ref main -f tag=v0.1.2 -f run_id=RUN_ID
gh release download v0.1.2 -R Hok1/hyper-java-lsp
sha256sum -c SHA256SUMS
gh attestation verify hyper-java-lsp-v0.1.2-x86_64-pc-windows-msvc.tar.xz -R Hok1/hyper-java-lsp
~~~

The GitHub provenance covers the archive. No Windows Authenticode signature is claimed.
Extract the Windows archive with tar -xJf and run hyper-java-lsp --version.
The manifest lists targets, SDK revision, commit, digests and per-profile sizes.
