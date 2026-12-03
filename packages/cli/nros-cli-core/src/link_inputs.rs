//! The objects and archives a CMake build's link command gave the linker for
//! one image: what `nros image check --no-alloc --tier unified` reads by
//! default (issue 3098).
//!
//! A build directory holds more than the image: objects a build tool made
//! for the HOST (Corrosion's native-library probe builds `std` for the host
//! triple), and the same object again inside each archive that bundles it.
//! The link command names only what reached the linker, once each.
//!
//! Both CMake generators are read: Ninja's `build.ninja` link edge, and the
//! Makefile generator's `CMakeFiles/<target>.dir/link.txt`. A `-l<name>` is
//! resolved against the command's own `-L` directories; one found in none of
//! them is the toolchain's (libc, libstdc++, libgcc) and is reported, not
//! read.

use std::path::{Path, PathBuf};

/// What one image's link command names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInputs {
    /// The file the command was read from.
    pub command: PathBuf,
    /// Every object and archive it names, resolved and deduplicated.
    pub files: Vec<PathBuf>,
    /// The `-l` libraries no `-L` directory of the command holds.
    pub toolchain_libs: Vec<String>,
}

const OBJECT_EXTS: [&str; 4] = ["o", "obj", "a", "lib"];

fn is_object(token: &str) -> bool {
    Path::new(token)
        .extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| OBJECT_EXTS.contains(&x))
}

/// Split a command line the way a POSIX shell would: whitespace separates,
/// single quotes are literal, double quotes and backslashes escape.
fn shell_words(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut any) = (Vec::new(), String::new(), false);
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                any = true;
                for c in it.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                any = true;
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(n) = it.next() {
                                cur.push(n);
                            }
                        }
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                any = true;
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                any = true;
                cur.push(c);
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// The linker inputs of a tokenised command, relative to `cwd`.
#[derive(Default)]
struct Collected {
    files: Vec<PathBuf>,
    libs: Vec<String>,
    lib_dirs: Vec<PathBuf>,
    output: Option<PathBuf>,
}

impl Collected {
    fn take(&mut self, cwd: &Path, tokens: &[String], depth: u8) -> Result<(), String> {
        let mut i = 0;
        while i < tokens.len() {
            let t = tokens[i].as_str();
            let next = tokens.get(i + 1).map(String::as_str);
            match t {
                "-o" => {
                    self.output = next.map(|n| cwd.join(n));
                    i += 1;
                }
                "-L" => {
                    if let Some(n) = next {
                        self.lib_dirs.push(cwd.join(n));
                    }
                    i += 1;
                }
                "-l" => {
                    if let Some(n) = next {
                        self.libs.push(n.to_string());
                    }
                    i += 1;
                }
                "-Xlinker" => {
                    if let Some(n) = next {
                        self.linker_arg(cwd, n);
                    }
                    i += 1;
                }
                _ if t.starts_with("-L") => self.lib_dirs.push(cwd.join(&t[2..])),
                _ if t.starts_with("-l") => self.libs.push(t[2..].to_string()),
                _ if t.starts_with("-Wl,") => {
                    for piece in t[4..].split(',') {
                        self.linker_arg(cwd, piece);
                    }
                }
                _ if t.starts_with('@') && depth == 0 => {
                    let rsp = cwd.join(&t[1..]);
                    let text = std::fs::read_to_string(&rsp)
                        .map_err(|e| format!("cannot read {}: {e}", rsp.display()))?;
                    self.take(cwd, &shell_words(&text), depth + 1)?;
                }
                _ if t.starts_with('-') => {}
                _ if is_object(t) => self.files.push(cwd.join(t)),
                _ => {}
            }
            i += 1;
        }
        Ok(())
    }

    /// One argument handed to the linker itself (`-Wl,` or `-Xlinker`).
    fn linker_arg(&mut self, cwd: &Path, a: &str) {
        if let Some(d) = a.strip_prefix("-L") {
            self.lib_dirs.push(cwd.join(d));
        } else if !a.starts_with('-') && is_object(a) {
            self.files.push(cwd.join(a));
        }
    }

    fn finish(self, command: PathBuf) -> Result<LinkInputs, String> {
        let mut files = Vec::new();
        let mut toolchain_libs = Vec::new();
        for f in self.files {
            if !f.exists() {
                return Err(format!(
                    "{} names {}, which does not exist",
                    command.display(),
                    f.display()
                ));
            }
            files.push(f);
        }
        for l in self.libs {
            let name = match l.strip_prefix(':') {
                Some(exact) => exact.to_string(),
                None => format!("lib{l}.a"),
            };
            match self
                .lib_dirs
                .iter()
                .map(|d| d.join(&name))
                .find(|p| p.is_file())
            {
                Some(p) => files.push(p),
                None => toolchain_libs.push(l),
            }
        }
        let mut files: Vec<PathBuf> = files
            .into_iter()
            .map(|f| f.canonicalize().unwrap_or(f))
            .collect();
        files.sort();
        files.dedup();
        toolchain_libs.sort();
        toolchain_libs.dedup();
        Ok(LinkInputs {
            command,
            files,
            toolchain_libs,
        })
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Ninja's escapes in a path list: `$ ` is a space, `$:` a colon, `$$` a
/// dollar. Splits on unescaped spaces.
fn ninja_paths(s: &str) -> Vec<String> {
    let (mut out, mut cur) = (Vec::new(), String::new());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '$' => {
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            }
            ' ' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A ninja variable value: `$$` is a dollar, the rest is shell text.
fn ninja_value(s: &str) -> String {
    s.replace("$$", "$")
}

/// The link edge for `image` in a CMake-written `build.ninja` at `dir`.
fn from_ninja(dir: &Path, manifest: &Path, image: &Path) -> Result<Option<LinkInputs>, String> {
    let text = std::fs::read_to_string(manifest)
        .map_err(|e| format!("cannot read {}: {e}", manifest.display()))?;
    // A `$` ending a line continues it.
    let joined = text.replace("$\n", "");
    let lines: Vec<&str> = joined.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        let Some(edge) = line.strip_prefix("build ") else {
            continue;
        };
        // The first `:` not escaped by `$` ends the outputs.
        let mut colon = None;
        let b = edge.as_bytes();
        let mut k = 0;
        while k < b.len() {
            if b[k] == b'$' {
                k += 2;
                continue;
            }
            if b[k] == b':' {
                colon = Some(k);
                break;
            }
            k += 1;
        }
        let Some(colon) = colon else { continue };
        let outputs: Vec<String> = ninja_paths(&edge[..colon].replace(" | ", " "))
            .into_iter()
            .filter(|o| o != "|")
            .collect();
        let rest = ninja_paths(&edge[colon + 1..]);
        let Some((rule, inputs)) = rest.split_first() else {
            continue;
        };
        if !rule.contains("_LINKER__") || !outputs.iter().any(|o| same_file(&dir.join(o), image)) {
            continue;
        }
        let explicit: Vec<String> = inputs
            .iter()
            .take_while(|t| *t != "|" && *t != "||")
            .cloned()
            .collect();
        let mut c = Collected::default();
        c.take(dir, &explicit, 0)?;
        while i < lines.len() && lines[i].starts_with(' ') {
            if let Some((k, v)) = lines[i].trim().split_once(" = ") {
                if matches!(k, "LINK_LIBRARIES" | "LINK_PATH" | "LINK_FLAGS") {
                    c.take(dir, &shell_words(&ninja_value(v)), 0)?;
                }
            }
            i += 1;
        }
        return c.finish(manifest.to_path_buf()).map(Some);
    }
    Ok(None)
}

/// The Makefile generator's `link.txt` whose `-o` is `image`. It runs in the
/// target's binary dir, two levels above `CMakeFiles/<target>.dir/`.
fn from_makefiles(dir: &Path, image: &Path) -> Result<Option<LinkInputs>, String> {
    for e in walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(Result::ok)
    {
        let p = e.path();
        if e.file_name() != "link.txt" || !e.file_type().is_file() {
            continue;
        }
        let Some(cwd) = p.parent().and_then(Path::parent).and_then(Path::parent) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(p) else {
            continue;
        };
        // The link is the first line; later lines are post-link steps.
        let Some(first) = text.lines().find(|l| !l.trim().is_empty()) else {
            continue;
        };
        let mut c = Collected::default();
        c.take(cwd, &shell_words(first), 0)?;
        if c.output.as_deref().is_some_and(|o| same_file(o, image)) {
            return c.finish(p.to_path_buf()).map(Some);
        }
    }
    Ok(None)
}

/// The objects and archives the link of `image` named, read from the build
/// directory `dir` that made it.
///
/// # Errors
///
/// When the build directory holds no link command for `image`, or one it
/// names is missing.
pub fn of(dir: &Path, image: &Path) -> Result<LinkInputs, String> {
    let ninja = dir.join("build.ninja");
    let found = if ninja.is_file() {
        from_ninja(dir, &ninja, image)?
    } else {
        from_makefiles(dir, image)?
    };
    found.ok_or_else(|| {
        format!(
            "no link command for {} under {}. Build it first, or name the objects \
             with `--objects`",
            image.display(),
            dir.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"").unwrap();
    }

    #[test]
    fn a_command_line_splits_like_a_shell() {
        assert_eq!(
            shell_words(r#"cc 'a b.o' "c\"d.o" e\ f.o  -o out"#),
            ["cc", "a b.o", "c\"d.o", "e f.o", "-o", "out"]
        );
    }

    #[test]
    fn a_makefile_link_names_its_objects_archives_and_libraries() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        for f in [
            "CMakeFiles/app.dir/main.c.obj",
            "pkg/n/libn.a",
            "lib/libplat.a",
            "whole/libw.a",
            "host/x86_64-unknown-linux-gnu/libstd.a",
        ] {
            touch(&b.join(f));
        }
        touch(&b.join("app"));
        std::fs::write(
            b.join("CMakeFiles/app.dir/link.txt"),
            "gcc -O2 CMakeFiles/app.dir/main.c.obj -o app pkg/n/libn.a pkg/n/libn.a \
             -Llib -lplat -lc -Wl,--whole-archive,whole/libw.a,--no-whole-archive\n\
             objcopy app app.bin\n",
        )
        .unwrap();
        let got = of(b, &b.join("app")).unwrap();
        let rel: Vec<_> = got
            .files
            .iter()
            .map(|f| {
                f.strip_prefix(b.canonicalize().unwrap())
                    .unwrap()
                    .to_path_buf()
            })
            .collect();
        assert_eq!(
            rel,
            [
                "CMakeFiles/app.dir/main.c.obj",
                "lib/libplat.a",
                "pkg/n/libn.a",
                "whole/libw.a"
            ]
            .map(PathBuf::from),
            "the host-triple archive is in the dir and not on the link line"
        );
        assert_eq!(got.toolchain_libs, ["c"]);
        assert!(got.command.ends_with("CMakeFiles/app.dir/link.txt"));
    }

    #[test]
    fn a_ninja_link_edge_is_found_by_its_output() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        for f in ["CMakeFiles/app.dir/a.obj", "sub/libs.a", "other.obj"] {
            touch(&b.join(f));
        }
        touch(&b.join("app"));
        std::fs::write(
            b.join("build.ninja"),
            "build CMakeFiles/app.dir/a.obj: C_COMPILER__app_ a.c\n  FLAGS = -O2\n\n\
             build other: C_EXECUTABLE_LINKER__other_ other.obj\n\n\
             build app | app.map: C_EXECUTABLE_LINKER__app_ CMakeFiles/app.dir/a.obj $\n    \
             | sub/libs.a || sub/all\n  FLAGS = -O2\n  LINK_LIBRARIES = sub/libs.a -lm\n  \
             TARGET_FILE = app\n",
        )
        .unwrap();
        let got = of(b, &b.join("app")).unwrap();
        let names: Vec<_> = got
            .files
            .iter()
            .map(|f| f.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["a.obj", "libs.a"]);
        assert_eq!(got.toolchain_libs, ["m"]);
    }

    /// The shape of west's `zephyr/zephyr.elf` edge (Zephyr 3.7, measured):
    /// implicit outputs spelled through `${cmake_ninja_workdir}`, a linker
    /// script after `-T`, a `-Wl,-Map=` and a whole-archive group.
    #[test]
    fn a_zephyr_link_edge_reads_its_whole_archive_group() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        for f in [
            "zephyr/CMakeFiles/zephyr_pre0.dir/misc/empty_file.c.obj",
            "zephyr/CMakeFiles/offsets.dir/./arch/offsets.c.obj",
            "zephyr/linker_zephyr_pre0.cmd",
            "app/libapp.a",
            "zephyr/libzephyr.a",
            "zephyr/zephyr.elf",
        ] {
            touch(&b.join(f));
        }
        std::fs::write(
            b.join("build.ninja"),
            format!(
                "cmake_ninja_workdir = {d}/\n\n\
                 build zephyr/zephyr.elf zephyr/zephyr.map | ${{cmake_ninja_workdir}}zephyr/zephyr.map: \
                 CXX_EXECUTABLE_LINKER__zephyr_pre0_ zephyr/CMakeFiles/zephyr_pre0.dir/misc/empty_file.c.obj \
                 | zephyr/linker_zephyr_pre0.cmd || zephyr/x\n  \
                 LINK_LIBRARIES = zephyr/CMakeFiles/offsets.dir/./arch/offsets.c.obj  -fuse-ld=bfd  \
                 -T  zephyr/linker_zephyr_pre0.cmd  -Wl,-Map={d}/zephyr/zephyr_pre0.map  \
                 -Wl,--whole-archive  app/libapp.a  zephyr/libzephyr.a  -Wl,--no-whole-archive  -lgcc\n  \
                 TARGET_FILE = zephyr/zephyr.elf\n",
                d = b.display()
            ),
        )
        .unwrap();
        let got = of(b, &b.join("zephyr/zephyr.elf")).unwrap();
        let names: Vec<_> = got
            .files
            .iter()
            .map(|f| f.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                "libapp.a",
                "offsets.c.obj",
                "empty_file.c.obj",
                "libzephyr.a"
            ]
        );
        assert_eq!(got.toolchain_libs, ["gcc"]);
    }

    #[test]
    fn no_link_command_or_a_missing_input_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        touch(&b.join("app"));
        let e = of(b, &b.join("app")).unwrap_err();
        assert!(e.contains("no link command"), "{e}");
        std::fs::create_dir_all(b.join("CMakeFiles/app.dir")).unwrap();
        std::fs::write(b.join("CMakeFiles/app.dir/link.txt"), "gcc gone.o -o app\n").unwrap();
        let e = of(b, &b.join("app")).unwrap_err();
        assert!(e.contains("gone.o, which does not exist"), "{e}");
    }
}
