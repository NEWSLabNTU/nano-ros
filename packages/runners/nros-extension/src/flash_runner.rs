//! What a flash runner is, as nros needs to know it to order a flash and
//! its console.
//!
//! `nros flash --monitor` opens the console before the flash when the flash
//! cannot need the console's device, so the target's boot lines are seen.
//! Whether it can is a property of the tool that programs the target: a
//! debug-probe runner programs over SWD or JTAG and leaves a
//! serial console alone, while a serial bootloader runner (Zephyr's
//! `bossac`, `esp32`) programs over the console's own port. This module
//! holds that table, and the reader of the west build's `runners.yaml` that
//! names a build's default runner (shared with the west runner).

/// What a finished west build's `zephyr/runners.yaml` says about flashing:
/// the runners the board's `board.cmake` configured, and the one `west flash`
/// uses when `--runner` is not given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlashRunners {
    /// `runners:`, in file order.
    pub runners: Vec<String>,
    /// `flash-runner:`.
    pub default: Option<String>,
}

/// Read the top-level `runners:` list and `flash-runner:` key of a
/// `runners.yaml`. Zephyr writes this file itself (`runners_yaml.py`) in a
/// fixed, flat shape, so only those two top-level keys are read; everything
/// nested (`config:`, `args:`) is skipped.
#[must_use]
pub fn parse_runners_yaml(text: &str) -> FlashRunners {
    let mut out = FlashRunners::default();
    let mut in_runners = false;
    for line in text.lines() {
        let l = line.split('#').next().unwrap_or("").trim_end();
        if l.trim().is_empty() {
            continue;
        }
        let top = !l.starts_with([' ', '\t', '-']);
        if top {
            in_runners = false;
            if let Some((k, v)) = l.split_once(':') {
                let v = v.trim().trim_matches(['"', '\'']);
                match k.trim() {
                    "runners" => in_runners = true,
                    "flash-runner" if !v.is_empty() => out.default = Some(v.to_string()),
                    _ => {}
                }
            }
        } else if in_runners {
            if let Some(item) = l.trim_start().strip_prefix('-') {
                let item = item.trim().trim_matches(['"', '\'']);
                if !item.is_empty() {
                    out.runners.push(item.to_string());
                }
            }
        }
    }
    out
}

// Issue 3047 -- the tools that program a target through a debug probe (SWD
// or JTAG), never over a serial console port, by the names Zephyr's
// `west flash --runner` and nros's own `[board.flash] method` give them.
// A runner missing here is treated as one that may use the console's port,
// which only costs the boot lines, never a flash.
const PROBE_RUNNERS: &[&str] = &[
    "jlink",
    "pyocd",
    "openocd",
    "linkserver",
    "probe-rs",
    "nrfjprog",
    "nrfutil",
    "stm32cubeprogrammer",
    "nxp_s32dbg",
];

/// Whether `runner` programs the target through a debug probe, never over a
/// serial console port, so the console can be open while it flashes.
#[must_use]
pub fn leaves_the_console_port_alone(runner: &str) -> bool {
    PROBE_RUNNERS.contains(&runner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_runner_leaves_the_console_alone_and_a_serial_one_does_not() {
        for r in ["jlink", "pyocd", "openocd", "linkserver", "probe-rs"] {
            assert!(leaves_the_console_port_alone(r), "{r}");
        }
        for r in ["bossac", "esp32", "dfu-util", "command", "teensy", ""] {
            assert!(!leaves_the_console_port_alone(r), "{r}");
        }
    }

    #[test]
    fn runners_yaml_names_its_runners_and_its_default() {
        let y = parse_runners_yaml(
            "# comment\nrunners:\n- jlink\n- pyocd\nflash-runner: jlink\nconfig:\n  elf_file: z.elf\n",
        );
        assert_eq!(y.runners, ["jlink", "pyocd"]);
        assert_eq!(y.default.as_deref(), Some("jlink"));
    }
}
