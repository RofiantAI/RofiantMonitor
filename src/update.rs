use std::process::Command;

// shortcut: only works in the folder Rofiant was built from, compare release versions once
// there are downloads or packages.
const SOURCE: &str = env!("CARGO_MANIFEST_DIR");

#[derive(Clone, PartialEq)]
pub enum Update {
    NotChecked,
    Checking,
    Latest,
    Available,
    Failed(String),
}

pub fn check() -> Update {
    match is_behind(SOURCE, env!("CARGO_PKG_REPOSITORY")) {
        Ok(true) => Update::Available,
        Ok(false) => Update::Latest,
        Err(e) => Update::Failed(e),
    }
}

/// What to run to get the newest version.
pub fn command() -> String {
    format!("cd '{}' && git pull --ff-only && ./run.sh", SOURCE.replace('\'', r"'\''"))
}

fn is_behind(source: &str, remote: &str) -> Result<bool, String> {
    let git = |args: &[&str]| {
        Command::new("timeout")
            .args(["20", "git", "-C", source])
            .args(args)
            // A login prompt would wait forever, since there's no terminal to answer it.
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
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
        assert!(is_behind(&mine, &path("missing")).is_err());
        assert!(is_behind(&path("missing"), &theirs).is_err());
    }
}
