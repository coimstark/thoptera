import approved from '../public/downloads/approved.json';

export const VERSION = approved[0].version;
export const REPO = 'https://github.com/coimstark/thoptera';
export const RELEASE = `${REPO}/releases/tag/v${VERSION}`;
export const doc = (path: string) => `${REPO}/blob/main/${path}`;

export interface File {
  label: string;
  note: string;
  name: string;
}

export interface System {
  id: 'macos' | 'windows' | 'linux';
  name: string;
  needs: string;
  files: File[];
  /** What happens at the first start, in order. */
  start: string[];
}

export const systems: System[] = [
  {
    id: 'macos',
    name: 'macOS',
    needs: 'macOS 14 or newer',
    files: [
      { label: 'Apple silicon', note: 'Disk image for M1 and newer', name: `thoptera-${VERSION}-macos-arm64.dmg` },
      { label: 'Intel', note: 'Disk image', name: `thoptera-${VERSION}-macos-x86_64.dmg` },
    ],
    start: [
      'Drag Thoptera to Applications and open it. macOS refuses, because Apple has not checked the app. Close the message.',
      'Open System Settings, then Privacy & Security, and scroll to Security.',
      'Next to the message about Thoptera, choose Open Anyway.',
    ],
  },
  {
    id: 'windows',
    name: 'Windows',
    needs: 'Windows 10 or newer, x64',
    files: [
      { label: 'Installer', note: 'Needs no administrator', name: `thoptera-${VERSION}-windows-x86_64-setup.exe` },
      { label: 'Archive', note: 'Runs without installing', name: `thoptera-${VERSION}-windows-x86_64.zip` },
    ],
    start: [
      'Run the installer, or extract the archive and start thoptera.exe.',
      'SmartScreen may say “Windows protected your PC”, because the file is not signed. Choose More info, then Run anyway.',
      'An organization can forbid this. Then only its administrator can allow the app.',
    ],
  },
  {
    id: 'linux',
    name: 'Linux',
    needs: 'glibc 2.35, a Vulkan driver, X11 or Wayland',
    files: [
      { label: 'x86-64 .deb', note: 'Debian 12, Ubuntu 22.04 or newer', name: `thoptera_${VERSION}_amd64.deb` },
      { label: 'x86-64 archive', note: 'Other distributions', name: `thoptera-${VERSION}-linux-x86_64.tar.gz` },
      { label: 'ARM64 .deb', note: 'Debian 12, Ubuntu 22.04 or newer', name: `thoptera_${VERSION}_arm64.deb` },
      { label: 'ARM64 archive', note: 'Other distributions', name: `thoptera-${VERSION}-linux-aarch64.tar.gz` },
    ],
    start: [
      'Install the package with sudo apt install and the path to the file.',
      'Or extract the archive and copy its bin and share folders to ~/.local. That needs no root.',
      'Start Thoptera from the application menu.',
    ],
  },
];

/** A file that is not mirrored yet comes from GitHub. */
export const fileUrl = (name: string, version = VERSION) => {
  const files: { name: string; held?: string }[] = approved.find((release) => release.version === version)?.files ?? [];
  const file = files.find((file) => file.name === name);
  if (!file) throw new Error(`${name} is not a file of the release ${version}`);
  return file.held ? `${REPO}/releases/download/v${version}/${name}` : `/downloads/v${version}/${name}`;
};
