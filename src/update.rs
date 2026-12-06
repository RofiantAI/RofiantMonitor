//! Checking for a newer version, and switching to it.
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

const REPO: &str = env!("CARGO_PKG_REPOSITORY");
/// Where this copy was built. It updates from there, unless it's a download.
const SOURCE: &str = env!("CARGO_MANIFEST_DIR");
/// Set by package/build.sh.
const DOWNLOADED: bool = option_env!("ROFIANT_RELEASE").is_some();
/// What downloads are called, before their ending.
const FILE: &str = "rofiant-monitor-x86_64-linux";

type Version = (u32, u32, u32);

#[derive(Clone, PartialEq)]
pub enum Update {
    NotChecked,
    Checking,
    Latest,
    Available,
    Installing,
    Failed(String),
}

pub fn check() -> Update {
    let behind = if DOWNLOADED {
        newest().map(|v| v.is_some() && v > version(env!("CARGO_PKG_VERSION")))
    } else {
        is_behind(SOURCE, REPO)
    };
    match behind {
        Ok(true) => Update::Available,
        Ok(false) => Update::Latest,
        Err(e) => Update::Failed(e),
    }
}

/// Gets the newest version. It's used from the next launch on.
pub fn install() -> Result<(), String> {
    if cfg!(test) {
        // Tests must not change the code they're testing.
        return Err("Not while testing".into());
    }
    if DOWNLOADED {
        let (major, minor, patch) = newest()?.ok_or("There's no release to update to.")?;
        let version = format!("{major}.{minor}.{patch}");
        let program = program()?;
        let (kind, installer) = match package_manager(&program) {
            Some((kind, installer)) => (kind, Some(installer)),
            None if appimage().is_some() => ("AppImage", None),
            None => ("tar.gz", None),
        };
        let address = format!("{REPO}/releases/download/v{version}/{FILE}.{kind}");
        return match installer {
            Some(installer) => install_package(kind, installer, &address),
            None => replace(&program, &address, &version),
        };
    }
    download(SOURCE, REPO)?;
    let built = Command::new("cargo")
        .args(["build", "--release", "--locked", "--target-dir", "target"])
        .current_dir(SOURCE)
        .output()
        .map_err(|_| "The update downloaded, but building it needs Rust's cargo command.")?;
    if built.status.success() {
        Ok(())
    } else {
        Err("The update downloaded, but didn't build. Run run.sh in a terminal to see why.".into())
    }
}

/// Opens the version that was just installed.
pub fn launch() -> Result<(), String> {
    let program = if DOWNLOADED { program()? } else { Path::new(SOURCE).join("target/release/rofiant") };
    Command::new(program).spawn().map(drop).map_err(|e| format!("Updated, but couldn't reopen Rofiant: {e}"))
}

/// Where this copy is installed.
pub fn program() -> Result<PathBuf, String> {
    if let Some(file) = appimage() {
        return Ok(file);
    }
    let path = env::current_exe().map_err(|e| format!("Couldn't find where Rofiant is installed: {e}"))?;
    // Linux adds this once the file has been replaced, which a second try at updating would see.
    Ok(path.to_str().and_then(|p| p.strip_suffix(" (deleted)")).map_or(path.clone(), PathBuf::from))
}

/// The AppImage file this is running from, if it is.
fn appimage() -> Option<PathBuf> {
    // Apps opened by another AppImage, such as a terminal, get told about that one.
    let mounted = env::var_os("APPDIR").filter(|d| !d.is_empty())?;
    env::current_exe().ok()?.starts_with(mounted).then(|| env::var_os("APPIMAGE").map(PathBuf::from))?
}

/// The kind of package this was installed from and the command that updates it, if it was.
fn package_manager(program: &Path) -> Option<(&'static str, &'static [&'static str])> {
    let has = |command: &str, arg: &str| {
        Command::new(command).arg(arg).arg(program).output().is_ok_and(|o| o.status.success())
    };
    let exists = |command: &str| Path::new("/usr/bin").join(command).exists();
    if !program.starts_with("/usr/bin") {
        None
    } else if has("dpkg", "-S") {
        Some(("deb", &["/usr/bin/apt-get", "install", "-y"]))
    } else if !has("rpm", "-qf") {
        None
    } else if exists("dnf") {
        Some(("rpm", &["/usr/bin/dnf", "install", "-y"]))
    } else if exists("zypper") {
        Some(("rpm", &["/usr/bin/zypper", "--non-interactive", "install", "--allow-unsigned-rpm"]))
    } else {
        None
    }
}

/// Asks for your password, then updates Rofiant for everyone on this PC.
fn install_package(kind: &str, installer: &[&str], address: &str) -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|e| format!("Couldn't save the update: {e}"))?;
    let file = temp.path().join(format!("{FILE}.{kind}"));
    fetch(address, &file)?;
    let done = Command::new("pkexec")
        .args(installer)
        .arg(&file)
        .output()
        .map_err(|_| "Updating needs pkexec. Install polkit, or update from GitHub.")?;
    match done.status.code() {
        Some(0) => Ok(()),
        Some(126 | 127) => Err("The update wasn't allowed, so Rofiant kept this version.".into()),
        _ => Err("The update didn't install. Another update may be running, so try again soon.".into()),
    }
}

fn fetch(address: &str, file: &Path) -> Result<(), String> {
    Command::new("curl")
        .args(["-fsSL", "--max-time", "600", "-o"])
        .arg(file)
        .arg(address)
        .status()
        .ok()
        .filter(|s| s.success())
        .map(drop)
        .ok_or("Couldn't download the update. Check your internet and try again.".into())
}

fn version(text: &str) -> Option<Version> {
    let mut parts = text.split('.').map(|n| n.parse().ok());
    let found = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(found)
}

/// The newest published release, if there is one.
fn newest() -> Result<Option<Version>, String> {
    // This page forwards to the newest release's own page, which has its version in the address.
    let out = Command::new("curl")
        .args(["-fsSIL", "--max-time", "20", "-o", "/dev/null", "-w", "%{url_effective}"])
        .arg(format!("{REPO}/releases/latest"))
        .output()
        .map_err(|_| "Checking for updates needs curl. Install the curl package.")?;
    if !out.status.success() {
        return Err("Couldn't reach GitHub. Check your internet and try again.".into());
    }
    Ok(version_in(&String::from_utf8_lossy(&out.stdout)))
}

fn version_in(address: &str) -> Option<Version> {
    version(address.trim().split_once("/releases/tag/v")?.1)
}

/// Swaps the program for the one in a download, if the new one runs.
fn replace(program: &Path, address: &str, version: &str) -> Result<(), String> {
    let folder = program.parent().ok_or("Couldn't find where Rofiant is installed.")?;
    // Beside the program, because swapping files only works on the same drive.
    let temp = tempfile::tempdir_in(folder)
        .map_err(|_| format!("Rofiant can't change files in {}. Update it from GitHub.", folder.display()))?;
    let run = |command: &mut Command| command.output().ok().filter(|o| o.status.success());
    let file = temp.path().join("download");
    fetch(address, &file)?;
    let new = if address.ends_with(".AppImage") {
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).map_err(|e| format!("Couldn't save the update: {e}"))?;
        file
    } else {
        run(Command::new("tar").arg("-xzf").arg(&file).arg("-C").arg(temp.path()))
            .ok_or("The update didn't download properly. Try again.")?;
        temp.path().join("rofiant-monitor/rofiant-monitor")
    };
    run(Command::new("timeout").arg("10").arg(&new).arg("--version"))
        .filter(|o| String::from_utf8_lossy(&o.stdout).trim() == format!("rofiant-monitor {version}"))
        .ok_or("The new version doesn't run on this PC, so Rofiant kept this one.")?;
    fs::rename(new, program).map_err(|e| format!("Couldn't replace Rofiant: {e}"))
}

fn git(source: &str, seconds: &str, args: &[&str]) -> Option<String> {
    Command::new("timeout")
        .args([seconds, "git", "-C", source])
        .args(args)
        // A login prompt would wait forever, since there's no terminal to answer it.
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn download(source: &str, remote: &str) -> Result<(), String> {
    let branch = git(source, "20", &["symbolic-ref", "--short", "HEAD"]);
    if branch.as_deref().map(str::trim) != Some("main") {
        return Err("Rofiant's code isn't on its main branch, so it can't update itself.".into());
    }
    // Git refuses if this would overwrite anyone's own changes.
    git(source, "300", &["pull", "--ff-only", remote, "main"])
        .map(drop)
        .ok_or("Couldn't update. Check your internet, and that you haven't changed Rofiant's code.".into())
}

fn is_behind(source: &str, remote: &str) -> Result<bool, String> {
    let git = |args: &[&str]| git(source, "20", args);
    git(&["rev-parse", "HEAD"]).ok_or("This copy can't check for updates. Look on GitHub instead.")?;
    let newest = git(&["ls-remote", remote, "refs/heads/main"])
        .and_then(|t| Some(t.split_whitespace().next()?.to_string()))
        .ok_or("Couldn't reach GitHub. Check your internet and try again.")?;
    // Comparing for equality would call your own newer, unpushed work out of date.
    Ok(git(&["merge-base", "--is-ancestor", &newest, "HEAD"]).is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions() {
        assert_eq!(version_in("https://github.com/a/b/releases/tag/v1.20.3\n"), Some((1, 20, 3)));
        assert_eq!(version_in("https://github.com/a/b/releases"), None);
        assert!(version("1.2").is_none() && version("1.2.3.4").is_none() && version("1.2.x").is_none());
        assert!(version("0.10.0") > version("0.9.9"));
        assert!(version(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn keeps_the_old_version_if_the_new_one_is_broken() {
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("installed");
        fs::create_dir(&installed).unwrap();
        let program = installed.join("rofiant-monitor");
        fs::write(&program, "old").unwrap();
        let new = dir.path().join("rofiant-monitor/rofiant-monitor");
        fs::create_dir(new.parent().unwrap()).unwrap();
        let archive = dir.path().join(format!("{FILE}.tar.gz"));
        let address = format!("file://{}", archive.display());
        let release = |script: &str| {
            fs::write(&new, script).unwrap();
            fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
            let mut tar = Command::new("tar");
            tar.arg("-C").arg(dir.path()).arg("-czf").arg(&archive).arg("rofiant-monitor");
            assert!(tar.status().unwrap().success());
        };
        let current = || fs::read_to_string(&program).unwrap();

        assert!(replace(&program, &address, "2.0.0").is_err(), "nothing to download");
        fs::write(&archive, "junk").unwrap();
        assert!(replace(&program, &address, "2.0.0").is_err());
        release("#!/bin/sh\nexit 1\n");
        assert!(replace(&program, &address, "2.0.0").is_err());
        assert_eq!(current(), "old");
        release("#!/bin/sh\necho rofiant-monitor 2.0.0\n");
        assert_eq!(replace(&program, &address, "2.0.0"), Ok(()));
        assert!(current().contains("2.0.0"));
        let image = dir.path().join("new.AppImage");
        fs::write(&image, "#!/bin/sh\necho rofiant-monitor 3.0.0\n").unwrap();
        assert_eq!(replace(&program, &format!("file://{}", image.display()), "3.0.0"), Ok(()));
        assert!(current().contains("3.0.0"));
        assert_eq!(fs::read_dir(&installed).unwrap().count(), 1, "cleans up");
    }

    #[test]
    fn knows_when_it_is_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
        let (theirs, mine) = (path("theirs"), path("mine"));
        let git = |args: &[&str]| {
            let who = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
            assert!(Command::new("git").args(who).args(args).output().unwrap().status.success(), "{args:?}");
        };
        // The folder is in the message so that two commits in the same second still differ.
        let commit = |repo: &str| git(&["-C", repo, "commit", "-q", "--allow-empty", "-m", repo]);
        git(&["init", "-q", "-b", "main", &theirs]);
        commit(&theirs);
        git(&["clone", "-q", &theirs, &mine]);
        assert_eq!(is_behind(&mine, &theirs), Ok(false));
        commit(&mine);
        assert_eq!(is_behind(&mine, &theirs), Ok(false), "unpushed work isn't out of date");
        commit(&theirs);
        assert_eq!(is_behind(&mine, &theirs), Ok(true));
        let before = super::git(&mine, "20", &["rev-parse", "HEAD"]);
        assert!(download(&mine, &theirs).is_err(), "has work of its own");
        assert_eq!(super::git(&mine, "20", &["rev-parse", "HEAD"]), before);
        let fresh = path("fresh");
        git(&["clone", "-q", &theirs, &fresh]);
        std::fs::write(dir.path().join("theirs/code"), "new").unwrap();
        git(&["-C", &theirs, "add", "code"]);
        commit(&theirs);
        let edited = dir.path().join("fresh/code");
        std::fs::write(&edited, "my edit").unwrap();
        assert!(download(&fresh, &theirs).is_err());
        assert_eq!(std::fs::read_to_string(&edited).unwrap(), "my edit");
        std::fs::remove_file(&edited).unwrap();
        assert_eq!(download(&fresh, &theirs), Ok(()));
        assert_eq!(is_behind(&fresh, &theirs), Ok(false));
        git(&["-C", &fresh, "checkout", "-q", "-b", "other"]);
        assert!(download(&fresh, &theirs).is_err(), "only touches main");
        assert!(is_behind(&mine, &path("missing")).is_err());
        assert!(is_behind(&path("missing"), &theirs).is_err());
    }
}
