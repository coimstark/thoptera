//! A new version of the app: from the notice to the restart, against a server on this computer.
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use prism_ui::prelude::ColorMode;
use sha2::{Digest as _, Sha256};
use thoptera_desktop::tasks::DbRuntime;
use thoptera_desktop::update::install::{Installation, Launcher, Plan, Workplace, run_helper};
use thoptera_desktop::update::manifest::Kind;
use thoptera_desktop::update::{Source, current_version};
use thoptera_desktop::workspace::ThopteraWorkspace;
use thoptera_desktop::workspace::updates::Updater;

use crate::Scenario;
use crate::queries::write;
use crate::screen::{Screen, expect};
use crate::shop::Shop;
use crate::update_server::Server;

const FEATURE: &str = "In-app updates";

pub const SCENARIOS: &[Scenario] = &[
    Scenario { name: "updates::a_new_version_is_installed_and_work_goes_on", feature: FEATURE, run: installed },
    Scenario { name: "updates::what_is_not_signed_is_not_offered", feature: FEATURE, run: not_signed },
    Scenario { name: "updates::a_version_is_skipped", feature: FEATURE, run: skipped },
];

const PROGRAM: &str = if cfg!(windows) { "thoptera.exe" } else { "thoptera" };

/// The publisher, the server and a portable copy of the app.
struct Release {
    runtime: DbRuntime,
    server: Arc<Server>,
    address: String,
    keys: minisign::KeyPair,
    root: PathBuf,
    work: Workplace,
}

impl Release {
    fn new(folder: &Path) -> Self {
        let runtime = DbRuntime::new().expect("runtime");
        let (server, address) = runtime.block_on(Server::start());
        let root = folder.join("Thoptera portable");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(root.join("notices")).unwrap();
        // The app starts it as the helper. Here that only leaves a note.
        let program = root.join("bin").join(PROGRAM);
        std::fs::write(&program, "#!/bin/sh\necho \"$1\" > \"$2/helper-was-started\"\n").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let work = Workplace::for_installation(&folder.join("cache"), &program).unwrap();
        Self { runtime, server, address, keys: minisign::KeyPair::generate_unencrypted_keypair().unwrap(), root, work }
    }

    fn publish(&self, version: &str, package: &[u8]) {
        let sum: String = Sha256::digest(package).iter().map(|b| format!("{b:02x}")).collect();
        let now = chrono::Utc::now();
        let manifest = serde_json::json!({
            "schema": 1, "channel": "preview", "version": version, "issued": now,
            "expires": now + chrono::TimeDelta::days(9), "notes": "**Faster** reports.",
            "artifacts": [{ "platform": std::env::consts::OS, "arch": std::env::consts::ARCH, "kind": "tar-gz",
                "name": "thoptera-new.tar.gz", "size": package.len(), "sha256": sum }],
        })
        .to_string();
        let signature = minisign::sign(None, &self.keys.sk, Cursor::new(&manifest), None, None).unwrap().to_string();
        let answer = serde_json::json!({ "manifest": manifest, "signature": signature }).to_string();
        let mut files = self.server.files.lock().unwrap();
        files.insert("/latest.json".into(), answer.into_bytes());
        files.insert("/thoptera-new.tar.gz".into(), package.to_vec());
    }

    fn package(&self) -> Vec<u8> {
        let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none()));
        // Large enough that its download can be interrupted.
        let filler: Vec<u8> = (0..3_000_000u32).map(|i| (i / 3 % 251) as u8).collect();
        for (name, content) in
            [(format!("bin/{PROGRAM}"), &b"the new program"[..]), ("notices/LICENSE".into(), &filler)]
        {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o755);
            archive.append_data(&mut header, format!("thoptera-9.9.9/{name}"), content).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    fn updater(&self) -> Updater {
        let key = self.keys.pk.to_box().unwrap().to_string();
        let program = self.root.join("bin").join(PROGRAM);
        Updater {
            source: Source {
                metadata_url: format!("{}/latest.json", self.address),
                downloads_url: Some(self.address.clone()),
                key,
            },
            work: self.work.clone(),
            installation: Ok(Installation { kind: Kind::TarGz, root: self.root.clone(), program }),
            in_use: Some(self.work.enter().unwrap()),
            automatic: false,
        }
    }

    fn start(&self) -> Screen {
        let updater = self.updater();
        Screen::show(ColorMode::Light, move |window, cx| {
            cx.set_global(updater);
            ThopteraWorkspace::new(window, cx)
        })
    }
}

fn look(app: &mut Screen) {
    app.run(thoptera_desktop::commands::CheckForUpdates);
}

fn installed(folder: &Path) {
    let release = Release::new(folder);
    let mut app = release.start();
    // The newest already.
    release.publish(&current_version().to_string(), b"the same");
    look(&mut app);
    app.wait_for(&format!("Thoptera {} is the newest version.", current_version()));
    app.click("Close");

    // An hour of work, and then a notice.
    app.press("main-n");
    write(&mut app, "select 'my report'");
    release.publish("9.9.9", &release.package());
    look(&mut app);
    app.wait_for("Thoptera 9.9.9 is available");
    app.wait_for_part("reports.");
    app.click("Later");
    app.wait_until_gone("Software Update");

    // The line breaks in the middle of the download, and it goes on from there.
    app.click("Thoptera 9.9.9 is available");
    release.server.broken_after.store(400_000, Ordering::SeqCst);
    app.click("Download");
    app.wait_for_part("The download stopped");
    release.server.broken_after.store(usize::MAX, Ordering::SeqCst);
    app.click("Try Again");
    app.wait_for("Restart to Update");
    app.click("Later");
    app.wait_until_gone("Software Update");
    expect("the text while the update waits", app.sql(), "select 'my report'");
    assert!(release.root.join("bin").join(PROGRAM).metadata().unwrap().len() > 20, "nothing was replaced yet");

    app.click("Restart to update to 9.9.9");
    app.click("Restart to Update");
    if cfg!(windows) {
        // The program of this test cannot be started there. What follows is the helper's part.
        app.wait_for_part("The update could not be started");
        return;
    }
    let note = release.work.dir.join("helper-was-started");
    app.until("the helper", |_| std::fs::read_to_string(&note).ok().filter(|text| !text.is_empty()));
    drop(app);

    // What the helper does, and then the new version starts with the same profile.
    struct Starts(Workplace);
    impl Launcher for Starts {
        fn launch(&self, plan: &Plan) -> std::io::Result<()> {
            self.0.say_started(&plan.version);
            Ok(())
        }
    }
    run_helper(&release.work, &Starts(release.work.clone()));
    expect("the program", std::fs::read(release.root.join("bin").join(PROGRAM)).unwrap(), b"the new program");
    let mut app = release.start();
    app.wait_for_message("Thoptera was updated to 9.9.9");
    app.click("Query 1.sql");
    expect("the text after the update", app.sql(), "select 'my report'");
    let _ = &release.runtime;
}

fn not_signed(folder: &Path) {
    let release = Release::new(folder);
    release.publish("9.9.9", &release.package());
    let changed = {
        let mut files = release.server.files.lock().unwrap();
        let text = String::from_utf8(files["/latest.json"].clone()).unwrap();
        files.insert("/latest.json".into(), text.replace("9.9.9", "9.9.8").into_bytes());
        text
    };
    let mut app = release.start();
    look(&mut app);
    app.wait_for_part("is not signed by the publisher");
    expect("offers", app.sees("Download"), false);
    // The real one is there again.
    release.server.files.lock().unwrap().insert("/latest.json".into(), changed.into_bytes());
    app.click("Try Again");
    app.wait_for("Thoptera 9.9.9 is available");
}

fn skipped(folder: &Path) {
    let _shop = Shop::new(folder);
    let release = Release::new(folder);
    release.publish("9.9.9", &release.package());
    let mut app = release.start();
    look(&mut app);
    app.wait_for("Thoptera 9.9.9 is available");
    app.click("Skip This Version");
    app.wait_until_gone("Software Update");
    expect("the notice", app.sees("Thoptera 9.9.9 is available"), false);
    // Who asks is told all the same.
    look(&mut app);
    app.wait_for("Thoptera 9.9.9 is available");
}
