//! Scheduled backups while Thoptera is closed.
//!
//! The user opts in per profile. The operating system then starts this same executable
//! with `--backup-worker` at login: a LaunchAgent on macOS, a systemd user service on
//! Linux, a scheduled task on Windows. The worker runs DBX's `BackupService`; its lease in
//! the profile keeps it and an open window from running the same job twice.
//!
//! Follows upstream's `src-tauri/src/background_backup.rs`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use dbx_core::connection::AppState;
use dbx_core::persistence::secret_codec::SecretKeyPolicy;
use dbx_core::persistence::storage::Storage;
use dbx_core::scheduled_backup::{BackupService, worker_runtime};
use tokio_util::sync::CancellationToken;

const WORKER_FLAG: &str = "--backup-worker";

/// Exists while background backups are on. The worker stops when it disappears.
fn marker(data_dir: &Path) -> PathBuf {
    data_dir.join("database-backups").join("background-enabled")
}

pub fn is_enabled(data_dir: &Path) -> bool {
    marker(data_dir).exists()
}

/// Turns the system job on or off. The switch only stays on if registration succeeded.
pub fn set_enabled(data_dir: &Path, enabled: bool) -> Result<(), String> {
    if enabled {
        let marker = marker(data_dir);
        std::fs::create_dir_all(marker.parent().expect("the marker has a folder")).map_err(|e| e.to_string())?;
        std::fs::write(&marker, b"1").map_err(|e| e.to_string())?;
        let executable = std::env::current_exe().map_err(|e| e.to_string())?;
        return register(data_dir, &executable).inspect_err(|_| {
            let _ = std::fs::remove_file(&marker);
        });
    }
    match std::fs::remove_file(marker(data_dir)) {
        Ok(()) => unregister(data_dir),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

/// Runs the worker if the command line asks for it. Called before any window is created.
pub fn run_if_requested() -> bool {
    let args: Vec<_> = std::env::args_os().collect();
    if !args.iter().any(|arg| arg == WORKER_FLAG) {
        return false;
    }
    let data_dir = args.iter().position(|arg| arg == "--data-dir").and_then(|at| args.get(at + 1)).map(PathBuf::from);
    if let Err(error) = data_dir.ok_or_else(|| "--data-dir is required".to_string()).and_then(run_worker) {
        eprintln!("Thoptera backup worker: {error}");
        std::process::exit(1);
    }
    true
}

fn run_worker(data_dir: PathBuf) -> Result<(), String> {
    let database = data_dir.join("dbx.db");
    if !data_dir.is_absolute() || !database.is_file() {
        return Err("The data directory must be an absolute path to an existing profile".into());
    }
    if !is_enabled(&data_dir) {
        return Ok(());
    }
    let runtime = worker_runtime().map_err(|e| e.to_string())?;
    let result = runtime.block_on(async {
        crate::app::ensure_dialects_registered();
        // The window owns migrations; a background process must not change the schema.
        let storage =
            Storage::open_unmigrated(&database).await?.with_secret_key_policy(SecretKeyPolicy::PlatformDefault);
        // Nobody can answer a question here. Access that the window obtained earlier still works.
        storage.install_secret_access_gateway(tokio::sync::mpsc::channel(1).0);
        if let Some(reason) = crate::app::backups_blocked(&storage).await {
            return Err(reason);
        }
        let state = Arc::new(AppState::new_with_plugin_dir(storage, data_dir.join("plugins")));
        let stop = CancellationToken::new();
        let worker = BackupService::new(state.clone(), &data_dir, None).start(stop.clone());
        let mut terminated = std::pin::pin!(terminated());
        while is_enabled(&data_dir) && !worker.is_finished() {
            tokio::select! {
                () = &mut terminated => break,
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
        stop.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(60), worker).await;
        state.shutdown(Duration::from_secs(3)).await;
        Ok(())
    });
    runtime.shutdown_timeout(Duration::from_secs(3));
    result
}

async fn terminated() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// Stable per profile, so two profiles never share a job. FNV-1a, because the standard
/// library does not promise that its hash stays the same between versions.
fn job_name(data_dir: &Path) -> String {
    let hash = data_dir
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    format!("thoptera-backup-{hash:016x}")
}

fn run(command: &mut Command) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let message = [output.stderr, output.stdout].concat();
    Err(format!("The background job was not changed: {}", String::from_utf8_lossy(&message).trim()))
}

#[cfg(any(windows, target_os = "macos", test))]
fn xml(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

#[cfg(any(target_os = "macos", test))]
fn launch_agent(label: &str, executable: &Path, data_dir: &Path) -> String {
    let (label, executable) = (xml(label), xml(&executable.to_string_lossy()));
    let (data_dir, bundle) = (xml(&data_dir.to_string_lossy()), super::APP_ID);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>AssociatedBundleIdentifiers</key><array><string>{bundle}</string></array>
<key>ProgramArguments</key><array><string>{executable}</string><string>{WORKER_FLAG}</string><string>--data-dir</string><string>{data_dir}</string></array>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>ThrottleInterval</key><integer>30</integer>
</dict></plist>
"#
    )
}

#[cfg(target_os = "macos")]
fn agent_location(data_dir: &Path) -> Result<(String, PathBuf, String), String> {
    let label = format!("{}.{}", super::APP_ID, job_name(data_dir));
    let home = dirs::home_dir().ok_or("The home folder is unavailable")?;
    let output = Command::new("/usr/bin/id").arg("-u").output().map_err(|e| e.to_string())?;
    let uid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if uid.is_empty() || !uid.bytes().all(|b| b.is_ascii_digit()) {
        return Err("The login user cannot be determined".into());
    }
    let path = home.join("Library/LaunchAgents").join(format!("{label}.plist"));
    Ok((label, path, format!("gui/{uid}")))
}

#[cfg(target_os = "macos")]
fn register(data_dir: &Path, executable: &Path) -> Result<(), String> {
    let (label, path, domain) = agent_location(data_dir)?;
    std::fs::create_dir_all(path.parent().expect("the agent has a folder")).map_err(|e| e.to_string())?;
    std::fs::write(&path, launch_agent(&label, executable, data_dir)).map_err(|e| e.to_string())?;
    // Reload, so that a moved or updated app replaces the old registration.
    let _ = run(Command::new("/bin/launchctl").args(["bootout", &format!("{domain}/{label}")]));
    run(Command::new("/bin/launchctl").args(["bootstrap", &domain]).arg(&path))
}

#[cfg(target_os = "macos")]
fn unregister(data_dir: &Path) -> Result<(), String> {
    let (label, path, domain) = agent_location(data_dir)?;
    let _ = run(Command::new("/bin/launchctl").args(["bootout", &format!("{domain}/{label}")]));
    std::fs::remove_file(path).map_err(|e| e.to_string())
}

#[cfg(any(target_os = "linux", test))]
fn systemd_unit(executable: &Path, data_dir: &Path) -> Result<String, String> {
    let argument = |path: &Path| {
        let text = path.to_string_lossy();
        if text.chars().any(char::is_control) {
            return Err("The path contains control characters".to_string());
        }
        let text = text.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('$', "$$");
        Ok(format!("\"{text}\""))
    };
    let (executable, data_dir) = (argument(executable)?, argument(data_dir)?);
    Ok(format!(
        "[Unit]\nDescription=Thoptera scheduled backups\nAfter=network-online.target\n\n\
         [Service]\nExecStart={executable} {WORKER_FLAG} --data-dir {data_dir}\nRestart=on-failure\nRestartSec=30\n\
         TimeoutStopSec=90\n\n[Install]\nWantedBy=default.target\n"
    ))
}

#[cfg(target_os = "linux")]
fn unit_path(data_dir: &Path) -> Result<PathBuf, String> {
    let config = dirs::config_dir().ok_or("The configuration folder is unavailable")?;
    Ok(config.join("systemd/user").join(format!("{}.service", job_name(data_dir))))
}

#[cfg(target_os = "linux")]
fn register(data_dir: &Path, executable: &Path) -> Result<(), String> {
    // Inside an AppImage the running file lives in a mount that disappears on exit.
    let executable = std::env::var_os("APPIMAGE").map_or_else(|| executable.to_path_buf(), PathBuf::from);
    let path = unit_path(data_dir)?;
    std::fs::create_dir_all(path.parent().expect("the unit has a folder")).map_err(|e| e.to_string())?;
    std::fs::write(&path, systemd_unit(&executable, data_dir)?).map_err(|e| e.to_string())?;
    let unit = format!("{}.service", job_name(data_dir));
    run(Command::new("systemctl").args(["--user", "daemon-reload"]))
        .and_then(|()| run(Command::new("systemctl").args(["--user", "enable", "--now", &unit])))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&path);
        })
}

#[cfg(target_os = "linux")]
fn unregister(data_dir: &Path) -> Result<(), String> {
    let unit = format!("{}.service", job_name(data_dir));
    run(Command::new("systemctl").args(["--user", "disable", "--now", &unit]))?;
    std::fs::remove_file(unit_path(data_dir)?).map_err(|e| e.to_string())?;
    run(Command::new("systemctl").args(["--user", "daemon-reload"]))
}

#[cfg(any(windows, test))]
fn scheduled_task(executable: &Path, data_dir: &Path) -> String {
    let data_dir = data_dir.to_string_lossy();
    // A trailing backslash would escape the closing quote of the argument.
    let slashes = data_dir.chars().rev().take_while(|c| *c == '\\').count();
    let arguments = xml(&format!("{WORKER_FLAG} --data-dir \"{data_dir}{}\"", "\\".repeat(slashes)));
    let executable = xml(&executable.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers>
<Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure></Settings>
<Actions Context="Author"><Exec><Command>{executable}</Command><Arguments>{arguments}</Arguments></Exec></Actions>
</Task>"#
    )
}

#[cfg(windows)]
fn register(data_dir: &Path, executable: &Path) -> Result<(), String> {
    let path = data_dir.join("database-backups").join("task.xml");
    // schtasks reads UTF-16 with a byte order mark reliably, including non-ASCII paths.
    let encoded: Vec<u8> = std::iter::once(0xfeff_u16)
        .chain(scheduled_task(executable, data_dir).encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    std::fs::write(&path, encoded).map_err(|e| e.to_string())?;
    let task = job_name(data_dir);
    run(Command::new("schtasks.exe").args(["/Create", "/F", "/TN", &task, "/XML"]).arg(&path))?;
    run(Command::new("schtasks.exe").args(["/Run", "/TN", &task]))
}

#[cfg(windows)]
fn unregister(data_dir: &Path) -> Result<(), String> {
    run(Command::new("schtasks.exe").args(["/Delete", "/F", "/TN", &job_name(data_dir)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_definitions_escape_the_paths_they_embed() {
        let (exe, dir) = (Path::new("/opt/A & B/thoptera"), Path::new("/home/u/$x%y"));
        let unit = systemd_unit(exe, dir).expect("unit");
        assert!(unit.contains("ExecStart=\"/opt/A & B/thoptera\" --backup-worker --data-dir \"/home/u/$$x%%y\""));
        assert!(systemd_unit(exe, Path::new("/a\nExecStart=/bin/evil")).is_err());
        let agent = launch_agent("label", exe, dir);
        assert!(agent.contains("<string>/opt/A &amp; B/thoptera</string><string>--backup-worker</string>"));
        let task = scheduled_task(Path::new(r"C:\Program Files\thoptera.exe"), Path::new(r"D:\data\"));
        assert!(task.contains(r"--data-dir &quot;D:\data\\&quot;"), "{task}");
    }

    #[test]
    fn every_profile_has_its_own_stable_job() {
        assert_eq!(job_name(Path::new("/a")), job_name(Path::new("/a")));
        assert_ne!(job_name(Path::new("/a")), job_name(Path::new("/b")));
        assert_eq!(job_name(Path::new("/a")), "thoptera-backup-07d66707b49cd92d", "the name must survive updates");
    }

    #[test]
    fn the_worker_refuses_a_missing_profile_and_exits_when_switched_off() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert!(run_worker(dir.path().to_path_buf()).is_err());
        std::fs::write(dir.path().join("dbx.db"), b"").expect("touch");
        assert_eq!(run_worker(dir.path().to_path_buf()), Ok(()), "without the marker there is nothing to do");
    }
}
