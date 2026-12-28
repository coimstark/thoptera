# Packaging and distribution

The strategy costs nothing: standard GitHub runners, no Apple Developer membership, no bought certificate. Which packages were built and started is recorded in [`ledger.md`](ledger.md). A configured CI job is not a result.

## Packages

| System | Command | Result |
|---|---|---|
| macOS 14+ | `scripts/package-thoptera-macos.sh [--dmg]` | `dist/Thoptera.app`, `thoptera-VERSION-macos-ARCH.dmg` |
| Linux | `scripts/package-thoptera-linux.sh` | `thoptera-VERSION-linux-ARCH.tar.gz`, and with `dpkg-deb` `thoptera_VERSION_ARCH.deb` |
| Windows | `scripts/package-thoptera-windows.ps1` | `thoptera-VERSION-windows-x86_64.zip`, and with Inno Setup 6 `…-setup.exe` |

Each script builds the release program unless told to use the existing one (`--skip-build`, `-SkipBuild`), and adds `LICENSE`, `NOTICE` and the licences of all linked crates (`scripts/third-party-licenses.py`).

## Workflows

| Workflow | Runs | Does |
|---|---|---|
| [`thoptera-ci.yml`](../.github/workflows/thoptera-ci.yml) | Push and pull request, only for paths the app is built from | Format, then clippy and tests in parallel on Linux, macOS and Windows; real servers on Linux. A newer push cancels the older run |
| [`thoptera-release.yml`](../.github/workflows/thoptera-release.yml), by hand | On one commit | Builds the five packages in parallel, starts each on another computer, writes `SHA256SUMS`, attests everything. The result stays an artifact of the run for 30 days: a release candidate |
| The same workflow, version tag | A push of `v*` | Compiles nothing. Refuses a tag that does not match the version, and a commit without a passed CI run or a successful candidate. Takes all files from that one run, verifies checksums and attestations against the commit, and puts them in a **draft** with [`public/RELEASE_NOTES.md`](public/RELEASE_NOTES.md) |
| [`website.yml`](../.github/workflows/website.yml) | Changes in `website/` or `brand/`, or by hand | Checks that the site builds, tests its server, and checks a new entry on the list of approved files. The old address on GitHub Pages only leads to the new one. Builds nothing of the app |

To release: let the CI pass on the commit, start the candidate, look at its start pictures, push the tag, publish the draft. If GitHub has no macOS runner for a job, "Re-run failed jobs" builds only what is missing.

```bash
gh workflow run thoptera-release.yml --ref main
git push origin COMMIT:refs/tags/vX.Y.Z
gh release edit vX.Y.Z --draft=false
```

## Website and download mirror

<https://thoptera.coim.uk> is one container on the COIM server, built by Dokploy from [`website/Dockerfile`](../website/Dockerfile) after a push to `main` that touches `website/`, `brand/` or the database icons. It serves the site and, under `/downloads/`, the same files as the GitHub release. GitHub Releases stays the source: nothing is compiled on the server.

- [`approved.json`](../website/public/downloads/approved.json) lists the files with size and SHA-256, for the two newest releases that were approved. The server fetches exactly those from GitHub into a volume, checks both, and only then puts them in place with one rename. Until then, or if they never match, it answers 503. Versions that leave the list are removed. `/downloads/status.json` says which files are there.
- Interrupted downloads continue (`Range`), and Cloudflare caches the files.
- After a release was published, approve it. The script checks the digests on GitHub, `SHA256SUMS` and the attestations:

```bash
gh release download vX.Y.Z --dir DIR
node website/scripts/approve.mjs X.Y.Z DIR
```

- A file that a security product blocked or is still checking gets `"held": "reason"` in the list. It is not offered from the mirror until it was cleared, and the page says so. The mirror is not a way around such a verdict.

- What was tested is what is published: nothing is built twice.
- Only dependencies are cached, and only by the default branch. Every build writes its duration, cache use and target size to the run summary.
- Releases do not use a cache. They use thin LTO, because the arm64 macOS runners have 7 GB of memory.

### Measured on the public runners, 2026-12-26

| CI job | Empty cache | With cache, engine changed | With cache, app changed |
|---|---|---|---|
| Format | 20 s | 15 s | 19 s |
| Clippy | 8 min 56 s | 3 min 23 s | 1 min 43 s |
| Linux x64, with containers | 16 min 32 s | 7 min 40 s | 4 min 14 s |
| macOS arm64 | 16 min 48 s | 12 min | no runner |
| Windows x64 | 23 min 47 s | 12 min 2 s | 5 min 33 s |

The caches take 6.6 GB of the 10 GB that are free. Waiting for a runner is not included. It can be long for macOS: GitHub cancels a job that finds no runner in 15 minutes, which is not a failure of the code.

| Package, thin LTO, no cache | Duration | Size |
|---|---|---|
| Linux arm64 | 17 min | 47.5 MB |
| Linux x86_64 | 18 to 21 min | 50.3 MB |
| macOS arm64 | 22 to 27 min | 48.3 MB |
| macOS x86_64 | 59 to 61 min | 53 MB |
| Windows x86_64 | 35 min | 41 MB, archive and installer |

## Packages built on a personal machine

Rust keeps source paths in the program, so a package built locally contains the name of the home folder. Publish only packages built by the release workflow.

## Signing

macOS packages are signed ad hoc, Windows and Linux packages not at all. What a user sees and how to verify a download is in [`public/INSTALL.md`](public/INSTALL.md). SignPath Foundation signs open-source projects for free but accepts only projects that already have a release, so the application comes after the first one: [`public/CODE_SIGNING.md`](public/CODE_SIGNING.md).

## Why not cargo-packager

Version 0.11.8 was read on 2026-12-26. It signs macOS apps with the hardened runtime, which refuses the database client libraries a user installs, adds an obsolete key to `Info.plist`, and gives the Linux desktop file a name that does not match the window. The scripts do the same work in less than a tool that has to be corrected afterwards.
