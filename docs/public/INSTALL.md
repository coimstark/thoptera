# Install

Download from the [Releases page](https://github.com/coimstark/thoptera/releases) of this repository only. The newest version is [0.1.1](https://github.com/coimstark/thoptera/releases/tag/v0.1.1).

| System | File |
|---|---|
| macOS 14 or newer, Apple silicon | `thoptera-VERSION-macos-arm64.dmg` |
| macOS 14 or newer, Intel | `thoptera-VERSION-macos-x86_64.dmg` |
| Debian 12, Ubuntu 22.04 or newer | `thoptera_VERSION_amd64.deb` or `_arm64.deb` |
| Other Linux, x86-64 or ARM64 | `thoptera-VERSION-linux-ARCH.tar.gz` |
| Windows 10 or newer, x64 | `thoptera-VERSION-windows-x86_64-setup.exe`, or the `.zip` to run without installing |

## Verify the download

No package is signed by a certificate that your system knows (see [CODE_SIGNING.md](CODE_SIGNING.md)),
so check it before you open it. With the [GitHub CLI](https://cli.github.com), this proves that the
file was built by this repository's release workflow:

```bash
gh attestation verify FILE --repo coimstark/thoptera
```

`SHA256SUMS` finds a damaged download. It does not prove where the file comes from.

```bash
sha256sum --check --ignore-missing SHA256SUMS
```

On macOS use `shasum -a 256 FILE`, on Windows `Get-FileHash FILE`, and compare the result.

## macOS

Open the disk image and drag Thoptera to Applications. The app is signed ad hoc and Apple has not
checked it, so macOS refuses to open it the first time:

1. Open Thoptera once and close the message.
2. Open System Settings, Privacy & Security, and scroll to Security.
3. Next to the message about Thoptera, choose Open Anyway and confirm.

Do this only for a file you verified. Do not turn Gatekeeper off. Every new version asks again.

After an update, macOS also asks once whether Thoptera may read your saved passwords, because the
signature differs. This happens when you first use a saved password, and Thoptera explains it before.
To avoid it, set a master password in Preferences, Safety & MCP.

## Windows

Run the installer, which needs no administrator, or extract the archive and start `thoptera.exe`.
Neither is signed, so SmartScreen may show
"Windows protected your PC". For a file you verified, choose More info, then Run anyway. An
organization can forbid this.

## Linux

```bash
sudo apt install ./thoptera_VERSION_ARCH.deb
```

Or, without root and on other distributions:

```bash
tar -xzf thoptera-VERSION-linux-ARCH.tar.gz
cp -R thoptera-VERSION-linux-ARCH/bin thoptera-VERSION-linux-ARCH/share ~/.local/
```

It needs glibc 2.35 or newer, a Vulkan driver, and X11 or Wayland.

## Remove

Turn off scheduled backups in the app first. Then delete the app, or on Linux the files above. Your
connections and history stay in the profile; delete it as well if you no longer need them:

| System | Profile |
|---|---|
| macOS | `~/Library/Application Support/thoptera` |
| Linux | `~/.local/share/thoptera` |
| Windows | `%APPDATA%\thoptera` |
