//! The installed release channel — RFC-0148 D1, phase-595 W2.
//!
//! One file, `$NROS_HOME/channel`, holding `stable` or `nightly`. `install.sh`
//! writes it (#5207 adds the variable it reads), `nros setup --channel`
//! rewrites it, and `nros self update` (RFC-0148 D7) reads it to choose where the next
//! launcher comes from. This module is the ONE reader and writer in Rust, in
//! the launcher crate so the launcher and the toolchain parse it identically
//! and `nros self` can answer before any toolchain is resolved.
//!
//! A missing file means [`Channel::Stable`] (RFC-0148 D5: stable is the
//! default). Any other content is refused, naming the file and the two valid
//! values: a channel we cannot read is never guessed.

use std::{
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    str::FromStr,
};

use eyre::{Result, WrapErr, bail};

/// The file name under the store root.
pub const CHANNEL_FILE: &str = "channel";

/// A release channel of the `nros` CLI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    /// The latest stable release (`releases/latest/download/`).
    #[default]
    Stable,
    /// The rolling `nros-nightly` prerelease.
    Nightly,
}

impl Channel {
    /// Every channel, in the order they are named to a user.
    pub const ALL: [Channel; 2] = [Channel::Stable, Channel::Nightly];

    /// The spelling in `$NROS_HOME/channel`, install.sh's channel variable and
    /// `--channel`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Nightly => "nightly",
        }
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Channel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Channel::ALL
            .into_iter()
            .find(|c| c.as_str() == s)
            .ok_or_else(|| format!("unknown channel '{s}': expected 'stable' or 'nightly'"))
    }
}

/// `<home>/channel`.
#[must_use]
pub fn channel_file(home: &Path) -> PathBuf {
    home.join(CHANNEL_FILE)
}

/// The channel recorded under the store root `home`.
///
/// A missing file is [`Channel::Stable`]. The content is one word, with at
/// most a trailing newline; anything else is refused with the file's path.
pub fn read_install_channel(home: &Path) -> Result<Channel> {
    let path = channel_file(home);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Channel::Stable),
        Err(e) => return Err(e).wrap_err_with(|| format!("could not read {}", path.display())),
    };
    let word = text.strip_suffix('\n').unwrap_or(&text);
    match word.parse() {
        Ok(c) => Ok(c),
        Err(_) => bail!(
            "{} holds '{}', which is not a channel: expected 'stable' or 'nightly'",
            path.display(),
            word.escape_debug()
        ),
    }
}

/// Record `channel` under the store root `home`, atomically: written to
/// `channel.tmp` and renamed over the file, as `install.sh` does, so a reader
/// never sees a half-written channel.
pub fn write_install_channel(home: &Path, channel: Channel) -> Result<()> {
    fs::create_dir_all(home).wrap_err_with(|| format!("could not create {}", home.display()))?;
    let path = channel_file(home);
    let tmp = home.join(format!("{CHANNEL_FILE}.tmp"));
    let write = || -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        writeln!(f, "{}", channel.as_str())?;
        f.sync_all()?;
        fs::rename(&tmp, &path)
    };
    write().wrap_err_with(|| format!("could not write {}", path.display()))
}

/// The version-name prefix of a nightly toolchain (`nightly-YYYY-MM-DD`, or
/// `nightly-YYYY-MM-DD.N` for a later one of the same UTC date, GitHub #7258;
/// RFC-0148 D1). Its tag is `nros-<version>`, so `install.sh --version
/// nightly-<date>[.N]` installs it at `sdk/nros/nightly-<date>[.N]`.
pub const NIGHTLY_PREFIX: &str = "nightly-";

/// The channel an installed toolchain version belongs to.
#[must_use]
pub fn channel_of(version: &str) -> Channel {
    if version.starts_with(NIGHTLY_PREFIX) {
        Channel::Nightly
    } else {
        Channel::Stable
    }
}

/// The unpinned default among installed versions (`versions` oldest first, as
/// the store listings return them), for the recorded `channel`.
///
/// A nightly NEVER wins on the stable channel: as text it sorts above every
/// numeric version, so without this rule the first nightly a user tried would
/// silently become every unpinned project's toolchain (the `git-<rev>` hazard
/// of issue 2645, one prefix over). On the nightly channel the newest nightly
/// wins, and with none installed the newest stable does, so opting in never
/// leaves a store that used to resolve with nothing to run.
#[must_use]
pub fn default_version(versions: &[String], channel: Channel) -> Option<String> {
    let newest_of = |c: Channel| versions.iter().rev().find(|v| channel_of(v) == c).cloned();
    match channel {
        Channel::Stable => newest_of(Channel::Stable),
        Channel::Nightly => newest_of(Channel::Nightly).or_else(|| newest_of(Channel::Stable)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_is_stable() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(read_install_channel(home.path()).unwrap(), Channel::Stable);
    }

    #[test]
    fn each_channel_round_trips_and_the_file_is_one_line() {
        let home = tempfile::tempdir().unwrap();
        for c in Channel::ALL {
            write_install_channel(home.path(), c).unwrap();
            assert_eq!(read_install_channel(home.path()).unwrap(), c);
            assert_eq!(
                fs::read_to_string(channel_file(home.path())).unwrap(),
                format!("{c}\n")
            );
            assert!(!home.path().join("channel.tmp").exists());
        }
    }

    #[test]
    fn no_trailing_newline_is_accepted() {
        let home = tempfile::tempdir().unwrap();
        fs::write(channel_file(home.path()), "nightly").unwrap();
        assert_eq!(read_install_channel(home.path()).unwrap(), Channel::Nightly);
    }

    #[test]
    fn anything_else_is_refused_naming_the_file_and_both_values() {
        let home = tempfile::tempdir().unwrap();
        for bad in [
            "beta\n",
            "Nightly\n",
            " stable\n",
            "stable\n\n",
            "stable\r\n",
            "",
        ] {
            fs::write(channel_file(home.path()), bad).unwrap();
            let e = read_install_channel(home.path()).unwrap_err().to_string();
            assert!(
                e.contains(&channel_file(home.path()).display().to_string()),
                "{e}"
            );
            assert!(e.contains("'stable' or 'nightly'"), "{e}");
        }
    }

    fn v(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn a_nightly_never_wins_on_the_stable_channel() {
        let installed = v(&["0.6.0-nros11", "0.6.0-nros12", "nightly-2026-12-03"]);
        assert_eq!(
            default_version(&installed, Channel::Stable).as_deref(),
            Some("0.6.0-nros12")
        );
        assert_eq!(
            default_version(&v(&["nightly-2026-12-03"]), Channel::Stable),
            None
        );
    }

    #[test]
    fn the_nightly_channel_takes_the_newest_nightly_else_stable() {
        let installed = v(&["0.6.0-nros12", "nightly-2026-12-02", "nightly-2026-12-03"]);
        assert_eq!(
            default_version(&installed, Channel::Nightly).as_deref(),
            Some("nightly-2026-12-03")
        );
        assert_eq!(
            default_version(&v(&["0.6.0-nros12"]), Channel::Nightly).as_deref(),
            Some("0.6.0-nros12")
        );
        assert_eq!(default_version(&[], Channel::Nightly), None);
    }

    #[test]
    fn the_cli_spelling_parses_and_others_do_not() {
        assert_eq!("stable".parse::<Channel>(), Ok(Channel::Stable));
        assert_eq!("nightly".parse::<Channel>(), Ok(Channel::Nightly));
        assert!("latest".parse::<Channel>().is_err());
    }
}
