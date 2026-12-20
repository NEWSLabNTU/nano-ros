//! `nros self update`: move this installation's `nros` to the newest release
//! on its channel, and nothing else.
//!
//! It moves the fronted `nros` and never a pin and never a project's
//! toolchain. An update that moved a pin would silently re-emit every
//! project's generated code. A project pinned to an older release keeps
//! dispatching to it after the update.
//!
//! The fetch is the release's own `share/nros/install.sh`, the same one the
//! launcher runs to fetch a pinned version (`dispatch::fetch`). It chooses the
//! asset, verifies its checksum, unpacks it into the store and fronts
//! `$NROS_HOME/bin/nros` at the newest prefix. So there is one implementation
//! of each of those steps.
//!
//! `main` answers `self` BEFORE the pin redispatch. A project pinned to an
//! older release would otherwise hand `self update` to that release, which may
//! predate the command: the launcher must work whether it is older or newer
//! than what it launches.
//!
//! The channel is `--channel`, else the one recorded in
//! `$NROS_HOME/channel` by the last channel install, else `stable`. The
//! installer records a channel only when someone chose it (`--channel`) or on
//! a first install, so an update without `--channel`, or with `--version`,
//! leaves the recorded one as it was.
//!
//! `--check` asks the same installer whether the channel's newest release
//! differs from the one installed, by the checksum each install records, and
//! changes nothing. A GitHub token in `GH_TOKEN` or `GITHUB_TOKEN` reaches the
//! installer through the environment, which sends it to github.com only and
//! never prints it.

// Issue 3073. RFC-0095 D7 (an update moves no pin) and D8 (the launcher
// works older or newer than what it launches); RFC-0148's release channels.

use std::path::{Path, PathBuf};

use clap::{Args as ClapArgs, Subcommand};
use eyre::{Result, bail};

use crate::orchestration::store::{Channel, read_install_channel};

#[derive(Debug, ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Sub,
}

#[derive(Debug, Subcommand)]
pub enum Sub {
    /// Move `nros` to the newest release on its channel. Pins do not move.
    ///
    /// A project's `nros-toolchain.toml` still names the release that builds
    /// it, so its next build uses the same nano-ros as before. Move a pin
    /// with `nros pin`.
    Update(UpdateArgs),
}

// `--version` names the release to install, so the subcommand gives up clap's
// own `--version` flag (the two collide, and clap's debug build refuses that).
#[derive(Debug, ClapArgs)]
#[command(disable_version_flag = true)]
pub struct UpdateArgs {
    /// `stable` (the newest release) or `nightly` (the newest nightly build).
    /// Default: the channel this installation was last updated from, else
    /// `stable`. Choosing one records it for the next update.
    #[arg(long, value_parser = parse_channel())]
    pub channel: Option<Channel>,
    /// Install this release instead of the channel's newest. The recorded
    /// channel does not change.
    #[arg(long)]
    pub version: Option<String>,
    /// Print what would be installed, and change nothing.
    #[arg(long, conflicts_with = "check")]
    pub dry_run: bool,
    /// Say whether the channel's newest release differs from the installed
    /// one, and change nothing.
    #[arg(long)]
    pub check: bool,
}

pub fn run(args: Args) -> Result<()> {
    match args.cmd {
        Sub::Update(a) => update(a),
    }
}

/// `--channel`'s parser: the shared [`Channel`] names, listed in `--help`.
fn parse_channel() -> impl clap::builder::TypedValueParser<Value = Channel> {
    use clap::builder::TypedValueParser as _;
    clap::builder::PossibleValuesParser::new(Channel::ALL.map(Channel::as_str))
        .map(|s| s.parse::<Channel>().expect("a possible value is a channel"))
}

/// The channel an update follows: the flag, else the one recorded under
/// `home`, else `stable`. A recorded value that is not a channel is refused by
/// the shared reader, naming the file, rather than guessed at.
pub fn channel_for(flag: Option<Channel>, home: &Path) -> Result<Channel> {
    match flag {
        Some(c) => Ok(c),
        None => read_install_channel(home),
    }
}

/// The installer to run: the one shipped beside this binary, or `None` for a
/// binary that is not an installed release (a contributor's checkout build).
#[must_use]
pub fn installer_for(exe: &Path) -> Option<PathBuf> {
    crate::orchestration::dispatch::bundled_installer(exe)
}

fn update(a: UpdateArgs) -> Result<()> {
    let exe = std::env::current_exe()?;
    let Some(installer) = installer_for(&exe) else {
        bail!(
            "this `nros` ({}) is not an installed release, so there is nothing to update in place.\n\
             A checkout build updates with `git pull` and `just setup-cli`.\n\
             To install a release:  curl -fsSL https://raw.githubusercontent.com/nano-ros-project/nano-ros/main/scripts/install.sh | sh",
            exe.display()
        );
    };
    let home = crate::orchestration::store::root();
    // Read here first so a bad file is refused with this reader's message,
    // before anything runs.
    channel_for(a.channel, &home)?;
    let mut cmd = installer_command(&installer, &home, &a);
    let status = cmd
        .status()
        .map_err(|e| eyre::eyre!("running {}: {e}", installer.display()))?;
    if !status.success() {
        bail!(
            "the update did not complete ({} exited {status}); `nros` and every pin are as they were.",
            installer.display()
        );
    }
    if !a.dry_run && !a.check {
        println!(
            "nros self update: done. Pinned projects keep their release; move one with `nros pin`."
        );
    }
    Ok(())
}

/// The installer run for `a`. Only an explicit `--channel` is passed on: the
/// installer reads the recorded one itself, and does not write back a channel
/// it read.
fn installer_command(installer: &Path, home: &Path, a: &UpdateArgs) -> std::process::Command {
    let mut cmd = std::process::Command::new("sh");
    cmd.arg(installer).env("NROS_HOME", home);
    match (&a.version, a.channel) {
        (Some(v), _) => {
            cmd.env("NROS_INSTALL_VERSION", v);
            cmd.env_remove("NROS_INSTALL_CHANNEL");
        }
        (None, Some(c)) => {
            cmd.env("NROS_INSTALL_CHANNEL", c.as_str());
            cmd.env_remove("NROS_INSTALL_VERSION");
        }
        (None, None) => {
            cmd.env_remove("NROS_INSTALL_CHANNEL");
            cmd.env_remove("NROS_INSTALL_VERSION");
        }
    }
    // An inherited explicit URL would outrank the channel inside the
    // installer, and this command is about the channel.
    cmd.env_remove("NROS_INSTALL_URL");
    if a.dry_run {
        cmd.arg("--dry-run");
    }
    if a.check {
        cmd.arg("--check");
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_channel_is_the_flag_then_the_recorded_one_then_stable() {
        use crate::orchestration::store::{Channel, write_install_channel};
        let d = tempfile::tempdir().unwrap();
        assert_eq!(channel_for(None, d.path()).unwrap(), Channel::Stable);
        write_install_channel(d.path(), Channel::Nightly).unwrap();
        assert_eq!(channel_for(None, d.path()).unwrap(), Channel::Nightly);
        assert_eq!(
            channel_for(Some(Channel::Stable), d.path()).unwrap(),
            Channel::Stable
        );
        std::fs::write(
            crate::orchestration::store::channel_file(d.path()),
            "beta\n",
        )
        .unwrap();
        let err = format!("{:#}", channel_for(None, d.path()).unwrap_err());
        assert!(err.contains("'beta'"), "{err}");
    }

    fn env_of(cmd: &std::process::Command, key: &str) -> Option<Option<String>> {
        cmd.get_envs()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    fn args(channel: Option<Channel>, version: Option<&str>, check: bool) -> UpdateArgs {
        UpdateArgs {
            channel,
            version: version.map(str::to_string),
            dry_run: false,
            check,
        }
    }

    /// Without `--channel` the installer is told no channel, so the one it
    /// reads from the file is the one it keeps; `--check` reaches it as a flag.
    #[test]
    fn only_a_chosen_channel_reaches_the_installer() {
        use crate::orchestration::store::Channel;
        let i = Path::new("/opt/nros/share/nros/install.sh");
        let h = Path::new("/opt/nros-home");
        let c = installer_command(i, h, &args(None, None, true));
        assert_eq!(env_of(&c, "NROS_INSTALL_CHANNEL"), Some(None));
        assert!(c.get_args().any(|a| a == "--check"));
        let c = installer_command(i, h, &args(Some(Channel::Nightly), None, false));
        assert_eq!(
            env_of(&c, "NROS_INSTALL_CHANNEL"),
            Some(Some("nightly".to_string()))
        );
        assert!(!c.get_args().any(|a| a == "--check"));
        let c = installer_command(
            i,
            h,
            &args(Some(Channel::Nightly), Some("1.0.0-nros1"), false),
        );
        assert_eq!(env_of(&c, "NROS_INSTALL_CHANNEL"), Some(None));
        assert_eq!(
            env_of(&c, "NROS_INSTALL_VERSION"),
            Some(Some("1.0.0-nros1".to_string()))
        );
    }

    #[test]
    fn a_checkout_build_has_no_installer() {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("target/release/nros");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, "").unwrap();
        assert!(installer_for(&bin).is_none());
        let prefix = d.path().join("sdk/nros/1.0.0-nros1");
        std::fs::create_dir_all(prefix.join("bin")).unwrap();
        std::fs::create_dir_all(prefix.join("share/nros")).unwrap();
        std::fs::write(prefix.join("share/nros/install.sh"), "").unwrap();
        assert_eq!(
            installer_for(&prefix.join("bin/nros")).unwrap(),
            prefix.join("share/nros/install.sh")
        );
    }
}
