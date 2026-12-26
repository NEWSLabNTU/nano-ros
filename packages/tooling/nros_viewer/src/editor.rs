//! Opening a source line in the user's editor.

use std::{path::Path, process::Stdio};

/// The command that opens `file` at `line`.
///
/// A template with `{file}` or `{line}` is split on whitespace and filled
/// in, with no shell. A bare editor name gets the spelling it understands:
/// VS Code's `-g file:line`, and `+line file` for the editors that take it;
/// any other editor gets the file alone.
pub fn command(template: &str, file: &Path, line: u32) -> Vec<String> {
    let f = file.display().to_string();
    let words: Vec<&str> = template.split_whitespace().collect();
    if template.contains("{file}") || template.contains("{line}") {
        return words
            .iter()
            .map(|w| w.replace("{file}", &f).replace("{line}", &line.to_string()))
            .collect();
    }
    let mut argv: Vec<String> = words.iter().map(|w| w.to_string()).collect();
    let name = Path::new(words.first().copied().unwrap_or(""))
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    match name {
        "code" | "codium" | "code-insiders" | "cursor" => {
            argv.extend(["-g".to_string(), format!("{f}:{line}")]);
        }
        "vi" | "vim" | "nvim" | "gvim" | "emacs" | "emacsclient" | "nano" | "micro" | "kak"
        | "subl" | "hx" => {
            if matches!(name, "subl" | "hx") {
                argv.push(format!("{f}:{line}"));
            } else {
                argv.extend([format!("+{line}"), f]);
            }
        }
        _ => argv.push(f),
    }
    argv
}

/// Start `argv` detached from this server's terminal.
pub fn spawn(argv: &[String]) -> std::io::Result<()> {
    let (prog, rest) = argv
        .split_first()
        .ok_or_else(|| std::io::Error::other("empty editor command"))?;
    std::process::Command::new(prog)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_template_is_filled_without_a_shell() {
        let a = command("code -g {file}:{line}", Path::new("/w/a b.cpp"), 7);
        assert_eq!(a, ["code", "-g", "/w/a b.cpp:7"]);
    }

    #[test]
    fn known_editors_get_their_line_spelling() {
        let f = Path::new("/w/x.rs");
        assert_eq!(command("code", f, 3), ["code", "-g", "/w/x.rs:3"]);
        assert_eq!(
            command("/usr/bin/nvim", f, 3),
            ["/usr/bin/nvim", "+3", "/w/x.rs"]
        );
        assert_eq!(
            command("emacsclient -n", f, 3),
            ["emacsclient", "-n", "+3", "/w/x.rs"]
        );
        assert_eq!(command("hx", f, 3), ["hx", "/w/x.rs:3"]);
        assert_eq!(command("gedit", f, 3), ["gedit", "/w/x.rs"]);
    }
}
