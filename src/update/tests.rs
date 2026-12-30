//! Updates from a local server, signed with a key made for the test, into invented installations.
use std::fs::{self, File};
use std::io::{self, Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::TimeDelta;
use sha2::{Digest as _, Sha256};

use server::Server;

use super::install::*;
use super::manifest::*;
use super::*;

#[path = "../../tests/support/update_server.rs"]
mod server;

const NEW: &str = "9.9.9";

fn signing() -> (minisign::KeyPair, String) {
    let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let key = pair.pk.to_box().unwrap().to_string();
    (pair, key)
}

fn sum(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn artifact(kind: Kind, name: &str, bytes: &[u8]) -> Artifact {
    Artifact {
        platform: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        kind,
        name: name.into(),
        size: bytes.len() as u64,
        sha256: sum(bytes),
    }
}

fn manifest(version: &str, artifacts: Vec<Artifact>) -> Manifest {
    Manifest {
        schema: 1,
        channel: CHANNEL.into(),
        version: Version::parse(version).unwrap(),
        issued: Utc::now(),
        expires: Utc::now() + TimeDelta::days(30),
        notes: "What is new".into(),
        artifacts,
    }
}

fn envelope(pair: &minisign::KeyPair, text: &str) -> Vec<u8> {
    let signature = minisign::sign(None, &pair.sk, Cursor::new(text), None, None).unwrap().to_string();
    serde_json::to_vec(&serde_json::json!({ "manifest": text, "signature": signature })).unwrap()
}

fn signed(pair: &minisign::KeyPair, manifest: &Manifest) -> Vec<u8> {
    envelope(pair, &serde_json::to_string(manifest).unwrap())
}

fn workplace(dir: &Path) -> Workplace {
    Workplace::for_installation(&dir.join("cache"), &dir.join("app")).unwrap()
}

// ---- What is trusted

#[test]
fn only_what_the_publisher_signed_is_read() {
    let (pair, key) = signing();
    let now = Utc::now();
    let good = manifest(NEW, vec![artifact(Kind::Zip, "thoptera-9.zip", b"x")]);
    let verify = |bytes: &[u8]| Manifest::verified(bytes, &key, now, None);
    assert_eq!(verify(&signed(&pair, &good)).unwrap(), good);

    // Another key, a changed text, a missing signature, no text at all.
    assert_eq!(verify(&signed(&signing().0, &good)).unwrap_err(), Refused::Signature);
    let changed = String::from_utf8(signed(&pair, &good)).unwrap().replace("9.9.9", "9.9.8");
    assert_eq!(verify(changed.as_bytes()).unwrap_err(), Refused::Signature);
    let unsigned = serde_json::json!({ "manifest": serde_json::to_string(&good).unwrap(), "signature": "" });
    assert_eq!(verify(unsigned.to_string().as_bytes()).unwrap_err(), Refused::Signature);
    for text in ["", "<html>not found</html>", "{}", "[]"] {
        assert!(matches!(verify(text.as_bytes()), Err(Refused::Malformed(_))), "{text}");
    }
    // Signed, and still not a manifest.
    assert!(matches!(verify(&envelope(&pair, "{\"schema\":1}")), Err(Refused::Malformed(_))));
    assert!(matches!(verify(&vec![b' '; MAX_METADATA_BYTES + 1]), Err(Refused::Malformed(_))));
}

#[test]
fn old_foreign_and_impossible_information_is_refused() {
    let (pair, key) = signing();
    let now = Utc::now();
    let verify = |m: &Manifest, last| Manifest::verified(&signed(&pair, m), &key, now, last);
    let good = manifest(NEW, vec![artifact(Kind::Zip, "thoptera-9.zip", b"x")]);
    let with = |change: &dyn Fn(&mut Manifest)| {
        let mut m = good.clone();
        change(&mut m);
        m
    };
    assert!(matches!(verify(&with(&|m| m.expires = now), None), Err(Refused::Expired(_))));
    assert_eq!(verify(&good, Some(now + TimeDelta::hours(1))).unwrap_err(), Refused::Replayed);
    assert!(verify(&good, Some(good.issued)).is_ok(), "the same information again is fine");
    assert_eq!(verify(&with(&|m| m.channel = "nightly".into()), None).unwrap_err(), Refused::Channel("nightly".into()));
    let impossible: [&dyn Fn(&mut Manifest); 8] = [
        &|m| m.schema = 2,
        &|m| m.artifacts[0].name = "../thoptera.zip".into(),
        &|m| m.artifacts[0].name = "thoptera/../../x".into(),
        &|m| m.artifacts[0].name = "other.zip".into(),
        &|m| m.artifacts[0].sha256 = "ABC".into(),
        &|m| m.artifacts[0].size = 0,
        &|m| m.artifacts[0].size = MAX_ARTIFACT_BYTES + 1,
        &|m| m.artifacts.push(m.artifacts[0].clone()),
    ];
    for (ix, change) in impossible.iter().enumerate() {
        assert!(matches!(verify(&with(*change), None), Err(Refused::Malformed(_))), "case {ix}");
    }
}

#[test]
fn a_lower_version_is_never_an_update() {
    let current = Version::parse("0.1.6").unwrap();
    for (version, newer) in
        [("0.1.5", false), ("0.1.6", false), ("0.1.6-rc.1", false), ("0.1.7", true), ("0.1.10", true)]
    {
        assert_eq!(manifest(version, vec![]).is_newer_than(&current), newer, "{version}");
    }
}

#[test]
fn the_key_in_the_app_can_be_read() {
    assert!(minisign_verify::PublicKey::decode(PUBLIC_KEY).is_ok());
}

// ---- The download

struct Setting {
    _dir: tempfile::TempDir,
    server: Arc<Server>,
    source: Source,
    pair: minisign::KeyPair,
    work: Workplace,
    installation: Installation,
    client: reqwest::Client,
}

impl Setting {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (server, address) = Server::start().await;
        let (pair, key) = signing();
        let root = portable(dir.path());
        Self {
            work: workplace(dir.path()),
            installation: Installation { kind: Kind::TarGz, program: root.join("bin").join(PROGRAM), root },
            source: Source { metadata_url: format!("{address}/latest.json"), downloads_url: Some(address), key },
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            _dir: dir,
            server,
            pair,
        }
    }

    fn publish(&self, version: &str, package: &[u8]) -> Artifact {
        let artifact = artifact(Kind::TarGz, "thoptera-new.tar.gz", package);
        let text = signed(&self.pair, &manifest(version, vec![artifact.clone()]));
        let mut files = self.server.files.lock().unwrap();
        files.insert("/latest.json".into(), text);
        files.insert("/thoptera-new.tar.gz".into(), package.to_vec());
        artifact
    }

    async fn check(&self, current: &str) -> Result<Option<Offer>, String> {
        let current = Version::parse(current).unwrap();
        check(&self.client, &self.source, &self.work, &current, Ok(self.installation.clone())).await
    }

    async fn download(&self, offer: &Offer) -> (Result<PathBuf, Stopped>, u64) {
        let mut done = 0;
        let (_keep, cancel) = watch::channel(false);
        let result = download(&self.client, &self.source, &self.work, offer, cancel, |n| done = done.max(n)).await;
        (result, done)
    }
}

/// An installed portable copy, with a file that its owner put there.
fn portable(dir: &Path) -> PathBuf {
    let root = dir.join("thoptera-0.1.5");
    for (file, text) in [
        (format!("bin/{PROGRAM}"), "old program"),
        ("notices/LICENSE".into(), "old licence"),
        ("share/removed-later.txt".into(), "only in the old version"),
        ("my notes.txt".into(), "the owner's"),
    ] {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    root
}

fn tar_gz(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (name, kind, bytes) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(*kind);
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        if *kind == tar::EntryType::Symlink {
            header.set_link_name("/etc").unwrap();
        }
        // Written directly: the library itself refuses to write a name with `..`.
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_cksum();
        archive.append(&header, *bytes).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}

fn new_version() -> Vec<u8> {
    let program = format!("thoptera-9/bin/{PROGRAM}");
    tar_gz(&[
        ("thoptera-9/", tar::EntryType::Directory, b""),
        (&program, tar::EntryType::Regular, b"new program"),
        ("thoptera-9/notices/LICENSE", tar::EntryType::Regular, b"new licence"),
        ("thoptera-9/share/added/new.txt", tar::EntryType::Regular, b"new file"),
    ])
}

#[tokio::test]
async fn a_new_version_is_found_and_an_old_one_is_not() {
    let s = Setting::new().await;
    assert!(s.check("0.1.5").await.unwrap_err().contains("404"));
    s.publish(NEW, b"package");
    let offer = s.check("0.1.5").await.unwrap().unwrap();
    assert_eq!(offer.manifest.version.to_string(), NEW);
    assert!(offer.package.is_some());
    assert!(s.check(NEW).await.unwrap().is_none(), "the present version is the newest");

    // A copy that cannot replace itself still learns about the version.
    let why = Err("a package manager".to_string());
    let offer = check(&s.client, &s.source, &s.work, &Version::new(0, 1, 5), why).await.unwrap().unwrap();
    assert!(offer.package.is_none() && offer.why.unwrap().contains("package manager"));

    // An older answer from a cache is noticed, also after a restart.
    let mut old = manifest("9.0.0", vec![]);
    old.issued -= TimeDelta::days(2);
    s.server.files.lock().unwrap().insert("/latest.json".into(), signed(&s.pair, &old));
    assert!(s.check("0.1.5").await.unwrap_err().contains("older"));
}

#[tokio::test]
async fn a_server_that_is_away_is_said() {
    let mut s = Setting::new().await;
    s.source.metadata_url = "http://127.0.0.1:1/latest.json".into();
    assert!(s.check("0.1.5").await.unwrap_err().contains("could not be reached"));
}

#[tokio::test]
async fn a_download_goes_on_where_it_stopped() {
    let s = Setting::new().await;
    // More than one part, and not the same everywhere.
    let package: Vec<u8> = (0..(PART * 2 + 12345) as usize).map(|i| (i / 7 % 251) as u8).collect();
    s.publish(NEW, &package);
    let offer = s.check("0.1.5").await.unwrap().unwrap();

    s.server.broken_after.store(100_000, Ordering::SeqCst);
    let (stopped, before) = s.download(&offer).await;
    assert!(matches!(stopped, Err(Stopped::Failed(_))), "{stopped:?}");
    assert!(before > 0 && before < package.len() as u64);

    s.server.broken_after.store(usize::MAX, Ordering::SeqCst);
    s.server.sent.store(0, Ordering::SeqCst);
    let (path, done) = s.download(&offer).await;
    assert_eq!(fs::read(path.unwrap()).unwrap(), package);
    assert_eq!(done, package.len() as u64);
    let sent = s.server.sent.load(Ordering::SeqCst);
    assert!(sent < package.len(), "{sent} bytes were sent again");

    // It is there now, and is not fetched another time.
    s.server.files.lock().unwrap().remove("/thoptera-new.tar.gz");
    assert!(s.download(&offer).await.0.is_ok());
}

#[tokio::test]
async fn a_download_is_cancelled() {
    let s = Setting::new().await;
    s.publish(NEW, &[7; 100_000]);
    let offer = s.check("0.1.5").await.unwrap().unwrap();
    let (stop, cancel) = watch::channel(false);
    stop.send(true).unwrap();
    let stopped = download(&s.client, &s.source, &s.work, &offer, cancel, |_| {}).await;
    assert_eq!(stopped.unwrap_err(), Stopped::Cancelled);
}

#[tokio::test]
async fn another_file_than_the_signed_one_is_thrown_away() {
    let s = Setting::new().await;
    s.publish(NEW, &[7; 1000]);
    let offer = s.check("0.1.5").await.unwrap().unwrap();
    s.server.files.lock().unwrap().insert("/thoptera-new.tar.gz".into(), vec![8; 1000]);
    let (result, _) = s.download(&offer).await;
    assert!(matches!(&result, Err(Stopped::Failed(e)) if e.contains("checksum")), "{result:?}");
    assert!(!s.work.downloads().join("thoptera-new.tar.gz").exists());
}

#[test]
fn a_full_disk_is_noticed_before_the_download() {
    let artifact = artifact(Kind::Zip, "thoptera.zip", &[0; 1 << 20]);
    assert!(check_space(10 << 30, &artifact).is_ok());
    assert!(check_space(100 << 20, &artifact).unwrap_err().contains("100 MB are free"));
}

// ---- The installation

/// Stands for the system: what the version that is started does.
struct Start {
    launches: Mutex<Vec<String>>,
    /// Which programs come up. The others end at once.
    comes_up: fn(&str) -> bool,
    work: Workplace,
}

impl Start {
    fn new(work: &Workplace, comes_up: fn(&str) -> bool) -> Self {
        Self { launches: Default::default(), comes_up, work: work.clone() }
    }
}

impl Launcher for Start {
    fn launch(&self, plan: &Plan) -> io::Result<()> {
        let program = fs::read_to_string(&plan.installation.program)?;
        if (self.comes_up)(&program) {
            self.work.say_started(&plan.version);
        }
        self.launches.lock().unwrap().push(program);
        Ok(())
    }
    fn patience(&self) -> (Duration, Duration) {
        (Duration::from_millis(400), Duration::from_millis(400))
    }
}

/// A verified and unpacked update, ready for the helper.
fn staged(dir: &Path, package: &[u8]) -> (Workplace, Plan, PathBuf) {
    let root = portable(dir);
    let work = workplace(dir);
    let installation = Installation { kind: Kind::TarGz, program: root.join("bin").join(PROGRAM), root: root.clone() };
    let file = dir.join("thoptera-new.tar.gz");
    fs::write(&file, package).unwrap();
    let artifact = artifact(Kind::TarGz, "thoptera-new.tar.gz", package);
    let version = Version::parse(NEW).unwrap();
    let staged = stage(&work, &installation, &file, &artifact, &version).unwrap();
    let plan = Plan { installation, version, staged, sha256: artifact.sha256, data_dir: dir.join("profile") };
    fs::write(work.dir.join("plan.json"), serde_json::to_vec(&plan).unwrap()).unwrap();
    (work, plan, root)
}

fn tree(root: &Path) -> Vec<(String, String)> {
    fn walk(root: &Path, dir: &Path, all: &mut Vec<(String, String)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, all);
            } else {
                let name = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                all.push((name, fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let mut all = Vec::new();
    walk(root, root, &mut all);
    all.sort();
    all
}

fn left_behind(dir: &Path, root: &Path) -> bool {
    root.join(format!(".thoptera-update-{NEW}")).exists() || workplace(dir).dir.join("previous").exists()
}

#[test]
fn the_new_version_takes_the_place_of_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let (work, _, root) = staged(dir.path(), &new_version());
    let system = Start::new(&work, |_| true);
    run_helper(&work, &system);
    let text = |file: &str| fs::read_to_string(root.join(file)).unwrap();
    assert_eq!(text(&format!("bin/{PROGRAM}")), "new program");
    assert_eq!(text("notices/LICENSE"), "new licence");
    assert_eq!(text("share/added/new.txt"), "new file");
    assert_eq!(text("my notes.txt"), "the owner's");
    assert_eq!(*system.launches.lock().unwrap(), ["new program"]);
    assert_eq!(work.take_outcome(), Some(Outcome { version: Version::parse(NEW).unwrap(), failed: None }));
    assert_eq!(work.take_outcome(), None, "it is told once");
    assert!(!left_behind(dir.path(), &root));
    // Started a second time by mistake, it has nothing to do.
    run_helper(&work, &system);
    assert_eq!(system.launches.lock().unwrap().len(), 1);
}

#[test]
fn a_version_that_does_not_start_is_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let (work, _, root) = staged(dir.path(), &new_version());
    let before: Vec<_> = tree(&root).into_iter().filter(|(name, _)| !name.starts_with(".thoptera-update")).collect();
    let system = Start::new(&work, |program| program == "old program");
    run_helper(&work, &system);
    assert_eq!(tree(&root), before);
    assert_eq!(*system.launches.lock().unwrap(), ["new program", "old program"]);
    assert!(work.take_outcome().unwrap().failed.unwrap().contains("previous version was put back"));
    assert!(!left_behind(dir.path(), &root));
}

#[test]
fn a_slow_start_is_not_taken_for_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let (work, _, root) = staged(dir.path(), &new_version());
    struct Slow(Workplace, Mutex<Option<File>>);
    impl Launcher for Slow {
        fn launch(&self, _: &Plan) -> io::Result<()> {
            *self.1.lock().unwrap() = Some(self.0.enter()?);
            Ok(())
        }
        fn patience(&self) -> (Duration, Duration) {
            (Duration::from_millis(300), Duration::from_millis(300))
        }
    }
    run_helper(&work, &Slow(work.clone(), Mutex::new(None)));
    assert_eq!(fs::read_to_string(root.join("bin").join(PROGRAM)).unwrap(), "new program");
    assert_eq!(work.take_outcome().unwrap().failed, None);
}

#[test]
fn nothing_is_replaced_while_another_window_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let (work, _, root) = staged(dir.path(), &new_version());
    let (one, two) = (work.enter().unwrap(), work.enter().unwrap());
    let system = Start::new(&work, |_| true);
    run_helper(&work, &system);
    assert_eq!(fs::read_to_string(root.join("bin").join(PROGRAM)).unwrap(), "old program");
    assert!(work.take_outcome().unwrap().failed.unwrap().contains("still open"));
    assert!(system.launches.lock().unwrap().is_empty());
    drop((one, two));
}

#[test]
fn an_app_that_is_started_meanwhile_waits() {
    let dir = tempfile::tempdir().unwrap();
    let work = workplace(dir.path());
    let helper = File::options().write(true).create(true).truncate(false).open(work.dir.join("in-use")).unwrap();
    fs2::FileExt::lock_exclusive(&helper).unwrap();
    let (send, entered) = std::sync::mpsc::channel();
    let other = work.clone();
    std::thread::spawn(move || send.send(other.enter().is_ok()).unwrap());
    assert!(entered.recv_timeout(Duration::from_millis(200)).is_err(), "it did not wait");
    drop(helper);
    assert!(entered.recv_timeout(Duration::from_secs(5)).unwrap());
}

/// The last file cannot be replaced: everything before it is taken back.
#[test]
fn a_replacement_that_fails_in_the_middle_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (work, plan, root) = staged(dir.path(), &new_version());
    let before: Vec<_> = tree(&root).into_iter().filter(|(name, _)| !name.starts_with(".thoptera-update")).collect();
    // `share/added` is to be a folder, and a file of the owner has its name.
    fs::write(root.join("share/added"), "in the way").unwrap();
    let system = Start::new(&work, |_| true);
    run_helper(&work, &system);
    assert!(work.take_outcome().unwrap().failed.is_some());
    fs::remove_file(root.join("share/added")).unwrap();
    let _ = fs::remove_dir_all(&plan.staged);
    assert_eq!(tree(&root), before);
    assert_eq!(*system.launches.lock().unwrap(), ["old program"], "the user gets the app back");
}

#[cfg(unix)]
#[test]
fn a_folder_that_may_not_be_changed_is_said_before_the_app_closes() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let root = portable(dir.path());
    let package = new_version();
    let file = dir.path().join("thoptera-new.tar.gz");
    fs::write(&file, &package).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::write(root.join("probe"), "").is_ok() {
        return; // Root may write everywhere.
    }
    let installation = Installation { kind: Kind::TarGz, program: root.join("bin").join(PROGRAM), root: root.clone() };
    let artifact = artifact(Kind::TarGz, "thoptera-new.tar.gz", &package);
    let error = stage(&workplace(dir.path()), &installation, &file, &artifact, &Version::new(9, 9, 9)).unwrap_err();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(error.contains("may not change") && error.contains("by hand"), "{error}");
}

#[test]
fn archives_that_reach_outside_are_refused() {
    let program = format!("thoptera-9/bin/{PROGRAM}");
    let good = (&*program, tar::EntryType::Regular, &b"new"[..]);
    let bad: [(&str, tar::EntryType); 8] = [
        ("../outside", tar::EntryType::Regular),
        ("thoptera-9/../../outside", tar::EntryType::Regular),
        ("/tmp/outside", tar::EntryType::Regular),
        ("other/file", tar::EntryType::Regular),
        ("thoptera-9/C:evil", tar::EntryType::Regular),
        ("thoptera-9/link", tar::EntryType::Symlink),
        ("thoptera-9/hard", tar::EntryType::Link),
        (&program, tar::EntryType::Regular),
    ];
    for (name, kind) in bad {
        refused(&tar_gz(&[good, (name, kind, b"")]), Kind::TarGz, name);
    }
    refused(&tar_gz(&[("thoptera-9/notices/LICENSE", tar::EntryType::Regular, b"x")]), Kind::TarGz, "no program");
    let whole = new_version();
    refused(&whole[..whole.len() / 2], Kind::TarGz, "cut off");
    refused(b"not an archive", Kind::TarGz, "no archive");
    refused(b"not an archive", Kind::Zip, "no archive");
    for name in ["../outside", "thoptera-9\\..\\..\\outside", "/outside", "other/file"] {
        refused(&zip_of(&[(&format!("thoptera-9/{PROGRAM}"), b"new"), (name, b"x")]), Kind::Zip, name);
    }
}

fn refused(package: &[u8], kind: Kind, case: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = portable(dir.path());
    let before = tree(&root);
    let file = dir.path().join("package");
    fs::write(&file, package).unwrap();
    let installation = Installation { kind, program: root.join("bin").join(PROGRAM), root: root.clone() };
    let result = stage(
        &workplace(dir.path()),
        &installation,
        &file,
        &artifact(kind, "thoptera-new", package),
        &Version::new(9, 9, 9),
    );
    assert!(result.is_err(), "{case}: {result:?}");
    assert_eq!(tree(&root), before, "{case}");
    assert!(!dir.path().join("outside").exists() && !dir.path().parent().unwrap().join("outside").exists(), "{case}");
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        archive.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(bytes).unwrap();
    }
    archive.finish().unwrap().into_inner()
}

/// `Compress-Archive` of Windows writes backslashes.
#[test]
fn a_zip_from_windows_is_unpacked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("thoptera");
    fs::create_dir_all(root.join("notices")).unwrap();
    fs::write(root.join(PROGRAM), "old program").unwrap();
    let package =
        zip_of(&[(&format!("thoptera-9\\{PROGRAM}"), b"new program"), ("thoptera-9\\notices\\LICENSE", b"new")]);
    let file = dir.path().join("thoptera.zip");
    fs::write(&file, &package).unwrap();
    let artifact = artifact(Kind::Zip, "thoptera.zip", &package);
    let installation = Installation { kind: Kind::Zip, program: root.join(PROGRAM), root };
    let version = Version::parse(NEW).unwrap();
    let work = workplace(dir.path());
    let staged = stage(&work, &installation, &file, &artifact, &version).unwrap();
    let plan = Plan { installation, version, staged, sha256: artifact.sha256, data_dir: dir.path().into() };
    fs::write(work.dir.join("plan.json"), serde_json::to_vec(&plan).unwrap()).unwrap();
    run_helper(&work, &Start::new(&work, |_| true));
    assert_eq!(fs::read_to_string(&plan.installation.program).unwrap(), "new program");
}

#[cfg(target_os = "macos")]
mod bundle {
    use super::*;
    use std::process::Command;

    fn run(command: &mut Command) {
        let out = command.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// A sealed bundle whose program is a script.
    fn app(dir: &Path, version: &str) -> PathBuf {
        let bundle = dir.join("Thoptera.app");
        fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        let program = bundle.join("Contents/MacOS/thoptera");
        fs::write(&program, format!("#!/bin/sh\necho {version}\n")).unwrap();
        run(Command::new("chmod").arg("755").arg(&program));
        let plist = format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>thoptera</string>\
             <key>CFBundleIdentifier</key><string>uk.coim.thoptera</string>\
             <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
        );
        fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
        run(Command::new("/usr/bin/codesign").args(["--force", "--deep", "--sign", "-"]).arg(&bundle));
        bundle
    }

    /// `hdiutil create` mounts what it makes, and at times waits for ever for its own service,
    /// above all when two run at once.
    fn pack(content: &Path, image: &Path) {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let made = (0..3).find_map(|_| {
            let mut create = Command::new("hdiutil");
            create.args(["create", "-ov", "-format", "UDZO", "-srcfolder"]).arg(content).arg(image);
            tool_within(&mut create, Duration::from_secs(60)).ok()
        });
        assert!(made.is_some(), "hdiutil made no image");
    }

    fn image(dir: &Path, version: &str) -> Vec<u8> {
        let content = dir.join("content");
        fs::create_dir_all(&content).unwrap();
        app(&content, version);
        let image = dir.join("made.dmg");
        pack(&content, &image);
        fs::read(image).unwrap()
    }

    #[test]
    fn the_whole_bundle_is_exchanged_and_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let applications = dir.path().join("Applications");
        let installed = app(&applications, "0.1.5");
        let package = image(dir.path(), NEW);
        let file = dir.path().join("thoptera-new.dmg");
        fs::write(&file, &package).unwrap();
        let artifact = artifact(Kind::Dmg, "thoptera-new.dmg", &package);
        let program = installed.join("Contents/MacOS/thoptera");
        let installation = Installation { kind: Kind::Dmg, root: installed.clone(), program: program.clone() };
        let version = Version::parse(NEW).unwrap();
        let work = workplace(dir.path());

        // An image with another version than the signed information names.
        let wrong = stage(&work, &installation, &file, &artifact, &Version::new(9, 9, 8)).unwrap_err();
        assert!(wrong.contains("not Thoptera 9.9.8"), "{wrong}");

        for comes_up in [false, true] {
            let staged = stage(&work, &installation, &file, &artifact, &version).unwrap();
            let plan = Plan {
                installation: installation.clone(),
                version: version.clone(),
                staged,
                sha256: artifact.sha256.clone(),
                data_dir: dir.path().into(),
            };
            fs::write(work.dir.join("plan.json"), serde_json::to_vec(&plan).unwrap()).unwrap();
            run_helper(&work, &Start::new(&work, if comes_up { |_| true } else { |_| false }));
            let expected = if comes_up { NEW } else { "0.1.5" };
            assert!(fs::read_to_string(&program).unwrap().contains(expected));
            assert_eq!(work.take_outcome().unwrap().failed.is_none(), comes_up);
            run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&installed));
            assert_eq!(fs::read_dir(&applications).unwrap().count(), 1, "nothing is left beside it");
        }
    }

    #[test]
    fn a_broken_seal_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let installed = app(&dir.path().join("Applications"), "0.1.5");
        let content = dir.path().join("content");
        let bundle = app(&content, NEW);
        fs::write(bundle.join("Contents/MacOS/thoptera"), "#!/bin/sh\necho changed\n").unwrap();
        let made = dir.path().join("made.dmg");
        pack(&content, &made);
        let package = fs::read(&made).unwrap();
        let artifact = artifact(Kind::Dmg, "thoptera-new.dmg", &package);
        let program = installed.join("Contents/MacOS/thoptera");
        let installation = Installation { kind: Kind::Dmg, root: installed, program };
        let error = stage(&workplace(dir.path()), &installation, &made, &artifact, &Version::new(9, 9, 9)).unwrap_err();
        assert!(error.contains("codesign"), "{error}");
    }

    #[test]
    fn copies_that_cannot_be_replaced_say_why() {
        let why = |path: &str| Installation::detect(Path::new(path)).unwrap_err();
        assert!(why("/Volumes/Thoptera/Thoptera.app/Contents/MacOS/thoptera").contains("Applications"));
        assert!(why("/private/var/AppTranslocation/X/d/Thoptera.app/Contents/MacOS/thoptera").contains("Applications"));
        assert!(why("/work/target/debug/thoptera").contains("not installed from a package"));
        let found = Installation::detect(Path::new("/Applications/Thoptera.app/Contents/MacOS/thoptera")).unwrap();
        assert_eq!((found.kind, found.root), (Kind::Dmg, "/Applications/Thoptera.app".into()));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn copies_of_a_package_manager_are_left_to_it() {
    let program = Path::new("/usr/bin/thoptera");
    assert_eq!(Installation::of(program, |_| true).unwrap().kind, Kind::Deb);
    assert!(Installation::of(program, |_| false).unwrap_err().contains("package manager"));
    let dir = tempfile::tempdir().unwrap();
    let root = portable(dir.path());
    let found = Installation::of(&root.join("bin/thoptera"), |_| false).unwrap();
    assert_eq!((found.kind, found.root), (Kind::TarGz, root));
}
