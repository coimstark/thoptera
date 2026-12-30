//! Replaces the installed app with a verified package.
//!
//! The app only prepares: it unpacks and checks the new version beside the old one. After it
//! closed, a copy of the program without a window ([`run_helper`]) replaces it, starts the new
//! version, and puts the old one back when that does not come up.
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use fs2::FileExt;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::manifest::{Artifact, Kind};

pub const HELPER_ARGUMENT: &str = "--install-update";
pub(super) const PROGRAM: &str = if cfg!(windows) { "thoptera.exe" } else { "thoptera" };
/// What an unpacked package may need at most, against archives made to fill the disk.
const MAX_UNPACKED: u64 = 2 << 30;
const MAX_ENTRIES: usize = 20_000;
/// Left free on the disk after an update.
const RESERVE: u64 = 200 << 20;
const CLOSING: Duration = Duration::from_secs(90);
const STARTING: Duration = Duration::from_secs(90);

/// An installation that can be updated: what it is and where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installation {
    pub kind: Kind,
    /// The bundle on macOS, the folder of the program elsewhere.
    pub root: PathBuf,
    pub program: PathBuf,
}

/// Why this copy cannot replace itself. The user then gets the page with the downloads.
pub type NotUpdatable = &'static str;

impl Installation {
    pub fn detect(program: &Path) -> Result<Self, NotUpdatable> {
        Self::of(program, owned_by_dpkg)
    }

    pub(super) fn of(program: &Path, packaged: impl Fn(&Path) -> bool) -> Result<Self, NotUpdatable> {
        const UNKNOWN: NotUpdatable = "This copy was not installed from a package of Thoptera.";
        let folder = program.parent().ok_or(UNKNOWN)?;
        let new = |kind, root: &Path| Ok(Self { kind, root: root.into(), program: program.into() });
        if cfg!(target_os = "macos") {
            let bundle = dbx_platform::relaunch::app_bundle_path(program).ok_or(UNKNOWN)?;
            if program.components().any(|part| part.as_os_str() == "AppTranslocation") || bundle.starts_with("/Volumes")
            {
                return Err("Move Thoptera to the Applications folder first. It runs from a disk image.");
            }
            return new(Kind::Dmg, &bundle);
        }
        if program.file_name().is_none_or(|name| name != PROGRAM) {
            return Err(UNKNOWN);
        }
        if cfg!(windows) {
            if folder.join("unins000.exe").exists() {
                return new(Kind::Installer, folder);
            }
            return if folder.join("notices").is_dir() { new(Kind::Zip, folder) } else { Err(UNKNOWN) };
        }
        if packaged(program) {
            return new(Kind::Deb, folder);
        }
        // A package manager owns these places, whichever it is.
        if program.starts_with("/usr") && !program.starts_with("/usr/local") {
            return Err("A package manager installed this copy. Update it there.");
        }
        match folder.parent() {
            Some(root) if folder.ends_with("bin") && root.join("notices").is_dir() => new(Kind::TarGz, root),
            _ => Err(UNKNOWN),
        }
    }
}

fn owned_by_dpkg(program: &Path) -> bool {
    cfg!(target_os = "linux")
        && Command::new("dpkg-query")
            .arg("-S")
            .arg(program)
            .output()
            .is_ok_and(|out| out.status.success() && out.stdout.starts_with(b"thoptera:"))
}

/// The files of the updater for one installation. Not in the profile: two profiles may use one
/// installation, and the tests have their own.
#[derive(Clone, Debug)]
pub struct Workplace {
    pub dir: PathBuf,
}

impl Workplace {
    pub fn for_installation(caches: &Path, program: &Path) -> io::Result<Self> {
        let id = hex(&Sha256::digest(program.as_os_str().as_encoded_bytes()));
        let dir = caches.join("uk.coim.thoptera").join("updates").join(&id[..16]);
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn downloads(&self) -> PathBuf {
        self.dir.join("download")
    }
    fn plan(&self) -> PathBuf {
        self.dir.join("plan.json")
    }
    fn started(&self) -> PathBuf {
        self.dir.join("started")
    }
    fn outcome(&self) -> PathBuf {
        self.dir.join("outcome.json")
    }

    /// Held by every running app of this installation. The helper needs it alone, so it waits for
    /// all of them, and an app that is started meanwhile waits for the helper.
    pub fn enter(&self) -> io::Result<File> {
        let file = self.lock_file()?;
        FileExt::lock_shared(&file)?;
        Ok(file)
    }

    fn alone(&self, patience: Duration) -> io::Result<Option<File>> {
        let file = self.lock_file()?;
        let until = Instant::now() + patience;
        loop {
            match FileExt::try_lock_exclusive(&file) {
                Ok(()) => return Ok(Some(file)),
                Err(error) if error.kind() != fs2::lock_contended_error().kind() => return Err(error),
                Err(_) if Instant::now() >= until => return Ok(None),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }

    fn lock_file(&self) -> io::Result<File> {
        File::options().create(true).truncate(false).read(true).write(true).open(self.dir.join("in-use"))
    }

    /// Tells a waiting helper that this version came up.
    pub fn say_started(&self, version: &Version) {
        if self.plan().exists() {
            let _ = fs::write(self.started(), version.to_string());
        }
    }

    /// How the last update went, once.
    pub fn take_outcome(&self) -> Option<Outcome> {
        let text = fs::read(self.outcome()).ok()?;
        let _ = fs::remove_file(self.outcome());
        serde_json::from_slice(&text).ok()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub version: Version,
    /// Why the previous version is still there.
    pub failed: Option<String>,
}

/// Everything the helper has to know.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub installation: Installation,
    pub version: Version,
    /// The unpacked new version, or the package itself for an installer or a package manager.
    pub staged: PathBuf,
    pub sha256: String,
    /// The profile, which a program started by the system does not inherit.
    pub data_dir: PathBuf,
}

pub fn verify_file(path: &Path, artifact: &Artifact) -> Result<(), String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size != artifact.size {
        return Err(format!("{} has {size} bytes, not the published {}", artifact.name, artifact.size));
    }
    if digest(path).map_err(|e| e.to_string())? != artifact.sha256 {
        return Err(format!("{} is not the published file: its checksum differs", artifact.name));
    }
    Ok(())
}

fn digest(path: &Path) -> io::Result<String> {
    let mut sum = Sha256::new();
    let mut file = File::open(path)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(hex(&sum.finalize())),
            n => sum.update(&buffer[..n]),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Refuses early when the disk has no room for the package, its content and the old version.
pub fn check_space(free: u64, artifact: &Artifact) -> Result<(), String> {
    let needed = artifact.size * 5 + RESERVE;
    if free < needed {
        return Err(format!("The update needs {} MB on the disk, and {} MB are free.", needed >> 20, free >> 20));
    }
    Ok(())
}

pub fn free_space(path: &Path) -> io::Result<u64> {
    fs2::available_space(path)
}

/// Unpacks and checks the new version without touching the installed one.
pub fn stage(
    work: &Workplace,
    installation: &Installation,
    package: &Path,
    artifact: &Artifact,
    version: &Version,
) -> Result<PathBuf, String> {
    verify_file(package, artifact)?;
    match installation.kind {
        Kind::Installer | Kind::Deb => Ok(package.to_path_buf()),
        kind => {
            // On the volume of the installation, so that it is put in place by renaming.
            let parent = if kind == Kind::Dmg { installation.root.parent() } else { Some(&*installation.root) }
                .ok_or("The installation has no folder.")?;
            let staged = parent.join(format!(".thoptera-update-{version}"));
            let _ = fs::remove_dir_all(&staged);
            fs::create_dir(&staged).map_err(|error| {
                format!("Thoptera may not change {}: {error}. Install the new version by hand.", parent.display())
            })?;
            let unpacked = match kind {
                Kind::Dmg => unpack_dmg(work, package, &staged, version),
                Kind::Zip => unpack_zip(package, &staged),
                _ => unpack_tar_gz(package, &staged),
            };
            match unpacked {
                Ok(root) => Ok(root),
                Err(error) => {
                    let _ = fs::remove_dir_all(&staged);
                    Err(error)
                }
            }
        }
    }
}

/// The path of an entry below the one folder that our archives hold, or why it is refused.
fn entry_path(raw: &str) -> Result<Option<PathBuf>, String> {
    // Windows' own `Compress-Archive` writes backslashes.
    let path = PathBuf::from(raw.replace('\\', "/"));
    let mut parts = path.components();
    let plain = !raw.contains('\0')
        && !raw.contains(':')
        && parts.clone().all(|part| matches!(part, Component::Normal(_)))
        && matches!(parts.next(), Some(Component::Normal(first)) if first.to_string_lossy().starts_with("thoptera-"));
    if !plain {
        return Err(format!("The package holds an entry that is not allowed: {raw:?}"));
    }
    let rest: PathBuf = parts.collect();
    Ok((!rest.as_os_str().is_empty()).then_some(rest))
}

/// Counts what is written, so that a small archive cannot fill the disk.
struct Budget {
    bytes: u64,
    entries: usize,
}

impl Budget {
    fn new() -> Self {
        Self { bytes: MAX_UNPACKED, entries: MAX_ENTRIES }
    }

    fn write(&mut self, from: &mut dyn Read, to: &Path) -> Result<(), String> {
        let io = |e: io::Error| format!("{}: {e}", to.display());
        self.entries = self.entries.checked_sub(1).ok_or("The package holds too many files.")?;
        fs::create_dir_all(to.parent().expect("inside the staging folder")).map_err(io)?;
        // `create_new`: two entries of one name are refused.
        let mut file = File::options().write(true).create_new(true).open(to).map_err(io)?;
        let copied = io::copy(&mut from.take(self.bytes + 1), &mut file).map_err(io)?;
        self.bytes = self.bytes.checked_sub(copied).ok_or("The unpacked package is too large.")?;
        file.sync_all().map_err(io)
    }
}

fn unpack_tar_gz(package: &Path, staged: &Path) -> Result<PathBuf, String> {
    let damaged = |e: io::Error| format!("The package is damaged: {e}");
    let file = File::open(package).map_err(damaged)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(io::BufReader::new(file)));
    let mut budget = Budget::new();
    for entry in archive.entries().map_err(damaged)? {
        let mut entry = entry.map_err(damaged)?;
        let raw =
            String::from_utf8(entry.path_bytes().into_owned()).map_err(|_| "The package holds an unreadable name.")?;
        let path = entry_path(&raw)?;
        match (entry.header().entry_type(), path) {
            (tar::EntryType::Directory, _) => {}
            (tar::EntryType::Regular, Some(path)) => {
                let to = staged.join(path);
                let mode = entry.header().mode().map_err(damaged)?;
                budget.write(&mut entry, &to)?;
                set_mode(&to, mode).map_err(damaged)?;
            }
            // Links could lead out of the folder, and ours hold none.
            _ => return Err(format!("The package holds an entry that is not allowed: {raw:?}")),
        }
    }
    complete(staged, &staged.join("bin").join(PROGRAM))
}

fn unpack_zip(package: &Path, staged: &Path) -> Result<PathBuf, String> {
    let damaged = |e: &dyn std::fmt::Display| format!("The package is damaged: {e}");
    let file = File::open(package).map_err(|e| damaged(&e))?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file)).map_err(|e| damaged(&e))?;
    let mut budget = Budget::new();
    for ix in 0..archive.len() {
        let mut entry = archive.by_index(ix).map_err(|e| damaged(&e))?;
        let raw = entry.name().to_string();
        let path = entry_path(&raw)?;
        if entry.is_symlink() {
            return Err(format!("The package holds an entry that is not allowed: {raw:?}"));
        }
        if let Some(path) = path.filter(|_| !entry.is_dir() && !raw.ends_with('\\')) {
            budget.write(&mut entry, &staged.join(path))?;
        }
    }
    complete(staged, &staged.join(PROGRAM))
}

fn complete(root: &Path, program: &Path) -> Result<PathBuf, String> {
    if !program.is_file() {
        return Err("The package does not hold the program.".into());
    }
    Ok(root.to_path_buf())
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(if mode & 0o100 != 0 { 0o755 } else { 0o644 }))
}

#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}

/// How long a tool of the system may take. `hdiutil` can wait for ever for its own service.
const TOOL_LIMIT: Duration = Duration::from_secs(300);

/// Installers ask the user, and security products check them first.
const INSTALLER_LIMIT: Duration = Duration::from_secs(3600);

fn tool(command: &mut Command) -> Result<String, String> {
    tool_within(command, TOOL_LIMIT)
}

pub(super) fn tool_within(command: &mut Command, limit: Duration) -> Result<String, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let failed = |e: io::Error| format!("{name}: {e}");
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(failed)?;
    // Read while it runs: a full pipe would stop it.
    fn collect(mut from: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = from.read_to_end(&mut all);
            all
        })
    }
    let stdout = child.stdout.take().map(collect);
    let stderr = child.stderr.take().map(collect);
    let text = |from: Option<std::thread::JoinHandle<Vec<u8>>>| {
        let all = from.and_then(|reader| reader.join().ok()).unwrap_or_default();
        String::from_utf8_lossy(&all).trim().to_string()
    };
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(failed)? {
            break status;
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{name} did not finish within {} seconds.", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if status.success() { Ok(text(stdout)) } else { Err(format!("{name}: {}", text(stderr))) }
}

/// Copies the bundle out of the disk image, and lets macOS check its seal.
fn unpack_dmg(work: &Workplace, package: &Path, staged: &Path, version: &Version) -> Result<PathBuf, String> {
    let mount = work.dir.join("image");
    let detach = || tool(Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(&mount));
    if mount.exists() {
        // Left by an interrupted attempt.
        let _ = detach();
    }
    fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    tool(
        Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
            .arg(&mount)
            .arg(package),
    )?;
    let bundle = staged.join("Thoptera.app");
    let copied = tool(Command::new("/usr/bin/ditto").arg(mount.join("Thoptera.app")).arg(&bundle));
    let _ = detach();
    let _ = fs::remove_dir(&mount);
    copied?;
    check_bundle(&bundle, version)?;
    Ok(bundle)
}

fn check_bundle(bundle: &Path, version: &Version) -> Result<(), String> {
    tool(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(bundle))?;
    let read = |key: &str| {
        tool(
            Command::new("/usr/bin/plutil")
                .args(["-extract", key, "raw", "-o", "-"])
                .arg(bundle.join("Contents/Info.plist")),
        )
    };
    let (id, found) = (read("CFBundleIdentifier")?, read("CFBundleShortVersionString")?);
    if id != "uk.coim.thoptera" || found != version.to_string() {
        return Err(format!("The package holds {id} {found}, not Thoptera {version}."));
    }
    Ok(())
}

/// Leaves the plan and starts the helper. The app has to quit right after this.
pub fn hand_over(work: &Workplace, plan: &Plan) -> Result<(), String> {
    let failed = |e: io::Error| format!("The update could not be started: {e}");
    let _ = fs::remove_file(work.started());
    let _ = fs::remove_file(work.outcome());
    let mut helper = plan.installation.program.clone();
    if cfg!(windows) {
        // Windows does not replace a program that runs.
        helper = work.dir.join("helper.exe");
        fs::copy(&plan.installation.program, &helper).map_err(failed)?;
    }
    fs::write(work.plan(), serde_json::to_vec(plan).expect("a plan is plain data")).map_err(failed)?;
    let mut command = Command::new(helper);
    command.arg(HELPER_ARGUMENT).arg(&work.dir).current_dir(&work.dir);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    if let Err(error) = command.spawn() {
        let _ = fs::remove_file(work.plan());
        return Err(failed(error));
    }
    Ok(())
}

/// The program without a window. Returns whether it was started as the helper.
pub fn run_helper_if_requested() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|arg| arg != HELPER_ARGUMENT) {
        return false;
    }
    if let Some(dir) = args.next() {
        run_helper(&Workplace { dir: dir.into() }, &System);
    }
    true
}

/// What the helper asks of the system. The tests have another one.
pub trait Launcher {
    fn launch(&self, plan: &Plan) -> io::Result<()>;
    fn patience(&self) -> (Duration, Duration) {
        (CLOSING, STARTING)
    }
}

pub struct System;

impl Launcher for System {
    fn launch(&self, plan: &Plan) -> io::Result<()> {
        let program = &plan.installation;
        let mut command;
        if cfg!(target_os = "macos") {
            // Through the system, or macOS does not recognise the app and its permissions.
            command = Command::new("/usr/bin/open");
            let mut profile = std::ffi::OsString::from("THOPTERA_DATA_DIR=");
            profile.push(&plan.data_dir);
            command.args(["-n", "--env"]).arg(profile).arg(&program.root);
        } else {
            command = Command::new(&program.program);
            command.env("THOPTERA_DATA_DIR", &plan.data_dir);
        }
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop)
    }
}

pub fn run_helper(work: &Workplace, system: &impl Launcher) {
    let Some(plan) = fs::read(work.plan()).ok().and_then(|text| serde_json::from_slice::<Plan>(&text).ok()) else {
        return;
    };
    let (closing, starting) = system.patience();
    let failed = match work.alone(closing) {
        Ok(Some(lock)) => replace(work, &plan, system, lock, starting).err(),
        Ok(None) => Some("Thoptera is still open. Close all its windows and update again.".to_string()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(error) = &failed {
        tracing::error!("the update to {} was not installed: {error}", plan.version);
    }
    let outcome = Outcome { version: plan.version.clone(), failed };
    let _ = fs::write(work.outcome(), serde_json::to_vec(&outcome).expect("an outcome is plain data"));
    let _ = fs::remove_file(work.plan());
    let _ = fs::remove_file(work.started());
}

fn replace(
    work: &Workplace,
    plan: &Plan,
    system: &impl Launcher,
    lock: File,
    starting: Duration,
) -> Result<(), String> {
    let undo = match put_in_place(work, plan) {
        Ok(undo) => undo,
        Err(error) => {
            // The old version is as it was. The user closed it for this, so it comes back.
            drop(lock);
            let _ = system.launch(plan);
            return Err(error);
        }
    };
    drop(lock);
    let mut problem = system.launch(plan).err().map(|e| e.to_string());
    if problem.is_none() && !came_up(work, plan, starting) {
        problem = Some(format!("Thoptera {} did not start.", plan.version));
    }
    let Some(problem) = problem else {
        undo.forget();
        return Ok(());
    };
    // Nobody may be running it while it is taken back.
    let restored = match work.alone(starting) {
        Ok(Some(lock)) => undo.restore().map(|()| drop(lock)).map_err(|e| e.to_string()),
        _ => Err("it is still running".into()),
    };
    match restored {
        Ok(()) => {
            let _ = system.launch(plan);
            Err(format!("{problem} The previous version was put back."))
        }
        Err(error) => Err(format!("{problem} The previous version could not be put back: {error}.")),
    }
}

/// Whether the new version said that it opened its profile. One that is slow but runs is waited for.
fn came_up(work: &Workplace, plan: &Plan, patience: Duration) -> bool {
    let until = Instant::now() + patience;
    loop {
        if fs::read_to_string(work.started()).is_ok_and(|v| v == plan.version.to_string()) {
            return true;
        }
        if Instant::now() >= until {
            // Somebody holds the lock: it runs, and taking it away would lose work.
            return matches!(work.alone(Duration::ZERO), Ok(None));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// How to get the previous version back.
enum Undo {
    /// The old bundle took the place of the staged one.
    Bundle {
        installed: PathBuf,
        previous: PathBuf,
    },
    Files {
        root: PathBuf,
        backup: PathBuf,
        staged: PathBuf,
        replaced: Vec<PathBuf>,
        added: Vec<PathBuf>,
    },
    /// The installer or the package manager keeps its own record.
    Nothing,
}

fn put_in_place(work: &Workplace, plan: &Plan) -> Result<Undo, String> {
    let root = &plan.installation.root;
    match plan.installation.kind {
        Kind::Dmg => {
            check_bundle(&plan.staged, &plan.version)?;
            swap(&plan.staged, root).map_err(|e| format!("{} could not be replaced: {e}", root.display()))?;
            Ok(Undo::Bundle { installed: root.clone(), previous: plan.staged.clone() })
        }
        Kind::Zip | Kind::TarGz => replace_files(root, &plan.staged, &work.dir.join("previous")),
        Kind::Installer | Kind::Deb => {
            // It waited in a folder of the user since it was checked.
            if digest(&plan.staged).map_err(|e| e.to_string())? != plan.sha256 {
                return Err("The package changed after it was checked.".into());
            }
            if plan.installation.kind == Kind::Installer {
                tool_within(
                    Command::new(&plan.staged).args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOCANCEL"]),
                    INSTALLER_LIMIT,
                )?;
            } else {
                // The system asks for the password and the package manager does the rest.
                tool_within(
                    Command::new("pkexec").args(["apt-get", "install", "--yes", "--"]).arg(&plan.staged),
                    INSTALLER_LIMIT,
                )
                .map_err(|e| {
                    format!(
                        "The package manager did not install it. {e}\nBy hand: sudo apt install {}",
                        plan.staged.display()
                    )
                })?;
            }
            Ok(Undo::Nothing)
        }
    }
}

/// Exchanges two folders in one step, so there is never a moment without the app.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn swap(a: &Path, b: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE)?)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn swap(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Replaces the files that the package holds, the program last. Other files stay as they are:
/// the folder of a portable copy belongs to the user.
fn replace_files(root: &Path, staged: &Path, backup: &Path) -> Result<Undo, String> {
    let failed = |path: &Path, e: io::Error| format!("{}: {e}", path.display());
    let mut files = Vec::new();
    list_files(staged, Path::new(""), &mut files).map_err(|e| failed(staged, e))?;
    files.sort_by_key(|file| file.ends_with(PROGRAM));

    // A copy of everything first: from here on each step can be taken back.
    let _ = fs::remove_dir_all(backup);
    let (mut replaced, mut added) = (Vec::new(), Vec::new());
    for file in files {
        let old = root.join(&file);
        match fs::symlink_metadata(&old) {
            Ok(meta) if meta.is_file() => {
                let copy = backup.join(&file);
                fs::create_dir_all(copy.parent().expect("inside the backup"))
                    .and_then(|()| fs::copy(&old, &copy))
                    .map_err(|e| failed(&old, e))?;
                replaced.push(file);
            }
            Ok(_) => return Err(format!("{} is not a file of Thoptera.", old.display())),
            Err(_) => added.push(file),
        }
    }
    let order: Vec<PathBuf> = added.iter().chain(&replaced).cloned().collect();
    let undo = Undo::Files { root: root.into(), backup: backup.into(), staged: staged.into(), replaced, added };
    for file in order {
        let target = root.join(&file);
        let moved = fs::create_dir_all(target.parent().expect("inside the installation"))
            .and_then(|()| dbx_platform::fs_retry::rename_with_transient_lock_retry(&staged.join(&file), &target));
        if let Err(error) = moved {
            let problem = failed(&target, error);
            return Err(match undo.restore() {
                Ok(()) => problem,
                Err(second) => format!("{problem}\nThe previous files are in {}: {second}", backup.display()),
            });
        }
    }
    Ok(undo)
}

fn list_files(root: &Path, below: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(root.join(below))? {
        let entry = entry?;
        let path = below.join(entry.file_name());
        match entry.file_type()? {
            kind if kind.is_dir() => list_files(root, &path, files)?,
            kind if kind.is_file() => files.push(path),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
    Ok(())
}

impl Undo {
    fn restore(&self) -> io::Result<()> {
        match self {
            Self::Nothing => Err(io::Error::other("the package manager has to install it again")),
            Self::Bundle { installed, previous } => {
                swap(previous, installed)?;
                remove_staging(previous)
            }
            Self::Files { root, backup, staged, replaced, added } => {
                for file in replaced {
                    // Beside its place first, so that a full disk leaves the present file alone.
                    let back = staged.join(file);
                    fs::create_dir_all(back.parent().expect("inside the staging folder"))?;
                    fs::copy(backup.join(file), &back)?;
                    dbx_platform::fs_retry::rename_with_transient_lock_retry(&back, &root.join(file))?;
                }
                for file in added {
                    match fs::remove_file(root.join(file)) {
                        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                        _ => {}
                    }
                }
                let _ = fs::remove_dir_all(staged);
                fs::remove_dir_all(backup)
            }
        }
    }

    /// The new version runs, so the old one may go.
    fn forget(self) {
        let removed = match &self {
            Self::Nothing => Ok(()),
            Self::Bundle { previous, .. } => remove_staging(previous),
            Self::Files { staged, backup, .. } => fs::remove_dir_all(staged).and(fs::remove_dir_all(backup)),
        };
        if let Err(error) = removed {
            tracing::warn!("the previous version was not removed: {error}");
        }
    }
}

fn remove_staging(bundle: &Path) -> io::Result<()> {
    fs::remove_dir_all(bundle.parent().expect("a bundle is staged in a folder of its own"))
}
