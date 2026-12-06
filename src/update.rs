//! Checking for a newer version, and switching to it.
use std::{path::Path, process::Command};

// shortcut: only works in the folder Rofiant was built from, compare release versions once
// there are downloads or packages.
const SOURCE: &str = env!("CARGO_MANIFEST_DIR");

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
    match is_behind(SOURCE, env!("CARGO_PKG_REPOSITORY")) {
        Ok(true) => Update::Available,
        Ok(false) => Update::Latest,
        Err(e) => Update::Failed(e),
    }
}

/// Downloads and builds the newest version. It's used from the next launch on.
pub fn install() -> Result<(), String> {
    if cfg!(test) {
        // Tests must not change the code they're testing.
        return Err("Not while testing".into());
    }
    download(SOURCE, env!("CARGO_PKG_REPOSITORY"))?;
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

/// Opens the version that was just built.
pub fn launch() -> Result<(), String> {
    Command::new(Path::new(SOURCE).join("target/release/rofiant"))
        .spawn()
        .map(drop)
        .map_err(|e| format!("Updated, but couldn't reopen Rofiant: {e}"))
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
