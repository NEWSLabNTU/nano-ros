//! Build-script helper: resolves repo-relative paths used by every
//! `build.rs` and board crate, without depending on `just`/`.envrc`.
//!
//! Phase 208.B Track A — every panic site of the form
//! `env::var("NROS_PLATFORM_<X>").expect("... direnv allow, or build via just")`
//! becomes a call to a resolver here. The env var stays valid as a
//! user-supplied override (out-of-tree consumers, custom layouts);
//! the in-tree case stops requiring it.
//!
//! The repo root is found by walking up from `CARGO_MANIFEST_DIR`
//! until `nros-sdk-index.toml` is seen (the Phase 195 sentinel). All
//! sub-paths mirror `just/sdk-env.just` — that file is the SSoT for
//! the relative-path values; if a path moves, fix it there AND here.

#![forbid(unsafe_code)]

use std::path::PathBuf;

/// The nano-ros tree this build script builds against: the checkout above
/// `CARGO_MANIFEST_DIR`, else the tree [`SOURCE_DIR_ENV`] names (see
/// [`try_repo_root`]). Panics when there is neither.
pub fn repo_root() -> PathBuf {
    let start = std::env::var("CARGO_MANIFEST_DIR").expect(
        "nros-build-paths: CARGO_MANIFEST_DIR not set (must be called from a build script)",
    );
    try_repo_root().unwrap_or_else(|| {
        panic!(
            "nros-build-paths: could not locate a nano-ros root ({CHECKOUT_MARKER}) walking up from {start}, \
             and ${SOURCE_DIR_ENV} names none. A crate outside the nano-ros tree (an out-of-tree board \
             crate) is built through `nros build`, whose cargo settings set ${SOURCE_DIR_ENV}; a bare \
             `cargo build` must set it to a nano-ros tree: a directory holding {CHECKOUT_MARKER}, which \
             a checkout and an installed SDK root (`share/nano-ros`, staged with `packages/` whole) both do."
        )
    })
}

/// [`repo_root`] for callers that have a legitimate out-of-tree fallback.
///
/// phase-343 I1 — the sizes probe needs the repo root to place its SHARED
/// cache, but must still work for an out-of-tree consumer that has no nano-ros
/// checkout to find. Panicking there would be wrong, and re-implementing the
/// walk in the caller would be a second spelling of "where is the repo" — the
/// R3 drift this repo keeps paying for (a private `project_root()` in
/// `qemu.rs` was deleted for exactly this reason).
///
/// #6202 — a crate outside the nano-ros tree has no checkout above it: an
/// out-of-tree board crate (RFC-0135 D2) sits in the user's repository, like a
/// colcon package. Its build script still needs the tree (the FreeRTOS
/// family's config dir, the C API's headers), so when the walk finds nothing
/// the tree comes from [`SOURCE_DIR_ENV`], which `nros build` writes into
/// every entry's cargo settings. The walk goes first, so a crate inside a
/// checkout keeps resolving to its own checkout whatever the variable says.
pub fn try_repo_root() -> Option<PathBuf> {
    let start = std::env::var("CARGO_MANIFEST_DIR").ok()?;
    let source_dir = std::env::var_os(SOURCE_DIR_ENV).filter(|v| !v.is_empty());
    root_from(
        std::path::Path::new(&start),
        source_dir.as_deref().map(std::path::Path::new),
    )
}

/// The variable naming the nano-ros tree for a crate outside it (#6202).
/// The same name, with the same meaning, as the CMake road's `NROS_SOURCE_DIR`.
pub const SOURCE_DIR_ENV: &str = "NROS_SOURCE_DIR";

/// [`try_repo_root`]'s rule, without the environment: the checkout above
/// `start`, else `source_dir` when it holds the [`CHECKOUT_MARKER`].
fn root_from(start: &std::path::Path, source_dir: Option<&std::path::Path>) -> Option<PathBuf> {
    let mut dir = start.to_path_buf();
    loop {
        // The ONE marker (RFC-0103 D6) — the same predicate
        // `checkout_root_of`, the launcher and the shell/cmake walks use.
        if dir.join(CHECKOUT_MARKER).is_file() {
            return Some(dir);
        }
        if !dir.pop() {
            break;
        }
    }
    let root = source_dir?;
    root.join(CHECKOUT_MARKER)
        .is_file()
        .then(|| root.to_path_buf())
}

/// The file whose presence marks a nano-ros source tree.
///
/// ONE marker for "a nano-ros root" (RFC-0103 D6, phase-484 W1): a checkout and
/// an installed SDK root (`stage-sdk-root.sh` ships `packages/` whole) both
/// carry it, and [`repo_root`], [`checkout_root_of`] and the launcher's
/// `MONOREPO_MARKER` (a re-export of this constant) all walk for it. Until
/// phase-484 `repo_root` walked for `nros-sdk-index.toml` instead — the same
/// directory today, by coincidence rather than by rule.
///
/// The non-Rust twins are `NROS_CHECKOUT_MARKER` in
/// `scripts/lib/checkout-paths.sh` and `_nros_find_root` in
/// `cmake/NanoRosWorkspace.cmake`; `check-inherited-checkout-paths.py` pins
/// them to this one.
pub const CHECKOUT_MARKER: &str = "packages/core/nros-core/Cargo.toml";

/// Which nano-ros checkout does `path` belong to? `None` when it belongs to
/// none — which is the answer that keeps a real out-of-tree SDK working.
///
/// Purely LEXICAL: the path need not exist (an unprovisioned SDK dir is still
/// attributable to a checkout) and may name a file rather than a directory. A
/// relative path answers `None` on purpose — it is resolved against the
/// caller's own cwd, so it cannot have been inherited from another checkout.
///
/// Not `.git`: a linked worktree's `.git` is a FILE, not a directory (issue
/// 1336), and `git rev-parse` answers about the caller's repository rather than
/// about an arbitrary path.
#[must_use]
pub fn checkout_root_of(path: &std::path::Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut cur = Some(path);
    while let Some(dir) = cur {
        if dir.join(CHECKOUT_MARKER).is_file() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

/// Issues 1904/1921 — the name checkout `here` carries under a build root it
/// shares with other checkouts: `<basename>-<sha256(realpath)[:12]>`.
///
/// The Rust twin of `nros_checkout_scope_name` in
/// `scripts/lib/checkout-paths.sh` (cmake: `_nros_checkout_scope_name` in
/// `cmake/NanoRosCheckoutRoot.cmake`). Hashed over the RESOLVED path, so a
/// checkout reached through a symlinked parent is one tree, not two; a `here`
/// that cannot be resolved is hashed as spelled.
#[must_use]
pub fn checkout_scope_name(here: &std::path::Path) -> String {
    let real = here.canonicalize().unwrap_or_else(|_| here.to_path_buf());
    let name = real
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "checkout".to_string());
    let digest = sha256::digest(real.as_os_str().as_encoded_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("{name}-{}", &hex[..12])
}

/// Issue 1921 — the ONE checkout-ownership rule for a build root (RFC-0070 R1).
///
/// `root` when checkout `here` owns it, else `<root>/checkouts/<name>-<hash>`
/// ([`checkout_scope_name`]). "Owned" is either of:
///
/// - the DEEPEST checkout above `root` ([`checkout_root_of`]) is `here`,
///   compared after resolving symlinks — the issue-1280/1391 rule, never a
///   lexical prefix. This is the default `<checkout>/build`, so it is unchanged
///   and no warm cache moves;
/// - `root` already lies inside `here`'s own `checkouts/<name>` scope, which
///   makes the rule IDEMPOTENT: a consumer handed an already-scoped path asks
///   the same question and gets the same path back.
///
/// A root outside every checkout (the "move the cache to a faster volume" case)
/// and a root inside ANOTHER checkout are both scoped. The shell spelling is
/// `nros_checkout_scoped_root` in `scripts/lib/checkout-paths.sh`; the
/// `checkout_scope_tests` below RUN it against this one.
#[must_use]
pub fn checkout_scoped_root(root: &std::path::Path, here: &std::path::Path) -> PathBuf {
    let canon = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let here_real = canon(here);
    let name = checkout_scope_name(here);
    let owned_tree = checkout_root_of(root).is_some_and(|o| canon(&o) == here_real);
    let owned_scope =
        format!("{}/", root.to_string_lossy()).contains(&format!("/checkouts/{name}/"));
    if owned_tree || owned_scope {
        return root.to_path_buf();
    }
    root.join("checkouts").join(name)
}

/// RFC-0070 R1 — the ONE build-cache root of checkout `here`, with the
/// `NROS_BUILD_ROOT` override passed in: `here/build` when it is unset or
/// empty, else the override (trailing `/` dropped) through
/// [`checkout_scoped_root`]. The Rust twin of `nros_build_root` in
/// `scripts/build/build-root.sh`.
#[must_use]
pub fn build_root_in(here: &std::path::Path, override_root: Option<&std::ffi::OsStr>) -> PathBuf {
    match override_root.filter(|v| !v.is_empty()) {
        Some(v) => {
            let s = v.to_string_lossy();
            checkout_scoped_root(std::path::Path::new(s.trim_end_matches('/')), here)
        }
        None => here.join("build"),
    }
}

/// [`build_root_in`] reading `NROS_BUILD_ROOT` from the environment — what
/// `nros_tests::build_root` and the metadata probe ask. Every Rust reader of
/// that variable goes through here (`build_root_derivation.sh` refuses a
/// second read).
#[must_use]
pub fn build_root(here: &std::path::Path) -> PathBuf {
    build_root_in(here, std::env::var_os("NROS_BUILD_ROOT").as_deref())
}

/// Issue 2445 — the build root a SHARED build cache under nano-ros root `here`
/// may use, or `None` when there is none and the caller keeps its cache with
/// the project.
///
/// `NROS_BUILD_ROOT` set: [`build_root`], wherever `here` is. Unset: `here/build`
/// for a CHECKOUT only. An installed SDK root (`share/nano-ros` of a release,
/// told apart from a checkout by having no `.git`, the rule
/// `nano_ros_root::is_checkout` and `stage-sdk-root.sh` state) is never written
/// into: it is read-only for a system-wide or container install, and shared by
/// every user of it otherwise. Before this the metadata, Corrosion and sizes
/// probes all wrote `<install>/build/...` whenever the install happened to be
/// writable, measured at 4.3 GB after two first-project builds.
///
/// A `.git` that is a FILE (a linked worktree) counts: `exists()`, never
/// `is_dir()` (issue 1336).
#[must_use]
pub fn shared_build_root(here: &std::path::Path) -> Option<PathBuf> {
    shared_build_root_in(here, std::env::var_os("NROS_BUILD_ROOT").as_deref())
}

/// [`shared_build_root`] with the `NROS_BUILD_ROOT` override passed in.
#[must_use]
pub fn shared_build_root_in(
    here: &std::path::Path,
    override_root: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    let overridden = override_root.is_some_and(|v| !v.is_empty());
    (overridden || here.join(".git").exists()).then(|| build_root_in(here, override_root))
}

/// A dependency-free SHA-256 (FIPS 180-4), for [`checkout_scope_name`] only.
///
/// This crate is a build-script helper reached by every leaf's `build.rs`, and
/// a new dependency here would move every tracked leaf `Cargo.lock`
/// (`--locked` is project-wide), so the digest is written out rather than
/// imported. SHA-256 rather than a cheaper hash because the shell
/// (`sha256sum`) and cmake (`string(SHA256)`) halves already have it and must
/// produce the same name. Pinned to the FIPS test vectors below.
mod sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    pub(crate) fn digest(data: &[u8]) -> [u8; 32] {
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let mut msg = data.to_vec();
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_be_bytes());
        for block in msg.chunks_exact(64) {
            let mut w = [0u32; 64];
            for (i, word) in block.chunks_exact(4).enumerate() {
                w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ (!e & g);
                let t1 = hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let t2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(t1);
                d = c;
                c = b;
                b = a;
                a = t1.wrapping_add(t2);
            }
            for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
                *slot = slot.wrapping_add(v);
            }
        }
        let mut out = [0u8; 32];
        for (i, v) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
        }
        out
    }
}

#[cfg(test)]
mod checkout_scope_tests {
    use super::*;
    use std::path::Path;

    fn hex(d: [u8; 32]) -> String {
        d.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// FIPS 180-4 vectors: empty, one block, and a message that spills into a
    /// second padding block.
    #[test]
    fn sha256_matches_the_fips_vectors() {
        assert_eq!(
            hex(sha256::digest(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(sha256::digest(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "nros-1921-{tag}-{}-{:?}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir.canonicalize().unwrap())
        }

        fn checkout(&self, name: &str) -> PathBuf {
            let root = self.0.join(name);
            let marker = root.join(CHECKOUT_MARKER);
            std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
            std::fs::write(&marker, "[package]\nname = \"nros-core\"\n").unwrap();
            root
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The SHELL half, run for real: `nros_checkout_scoped_root` from this
    /// checkout's `scripts/lib/checkout-paths.sh`. Never skipped: these tests
    /// run only from a checkout, and one without the script is a failure.
    fn shell_scoped(root: &Path, here: &Path) -> String {
        let checkout = checkout_root_of(Path::new(env!("CARGO_MANIFEST_DIR")))
            .expect("nros-build-paths tests run inside a nano-ros checkout");
        let lib = checkout.join("scripts/lib/checkout-paths.sh");
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(r#". "$1" && nros_checkout_scoped_root "$2" "$3""#)
            .arg("bash")
            .arg(&lib)
            .arg(root)
            .arg(here)
            .output()
            .expect("bash runs");
        assert!(out.status.success(), "shell half failed: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// Issue 1921 — the cases the rule exists for, each asserted on the Rust
    /// half AND compared to the shell half byte for byte. A drift in either
    /// (dropping the scope on one side only) fails here.
    #[test]
    fn rust_and_shell_scope_a_build_root_identically() {
        let s = Scratch::new("scope");
        let a = s.checkout("a");
        let b = s.checkout("b");
        let name_a = checkout_scope_name(&a);
        assert!(
            name_a.starts_with("a-") && name_a.len() == "a-".len() + 12,
            "{name_a}"
        );
        assert_ne!(name_a, checkout_scope_name(&b));

        let outside = s.0.join("fast-volume");
        let in_b = b.join("build");
        let in_a = a.join("build");
        let scoped_outside = outside.join("checkouts").join(&name_a);
        let cases: [(&Path, PathBuf, &str); 4] = [
            (
                &outside,
                scoped_outside.clone(),
                "a root outside every checkout is scoped",
            ),
            (
                &in_b,
                in_b.join("checkouts").join(&name_a),
                "a root another checkout owns is scoped",
            ),
            (
                &in_a,
                in_a.clone(),
                "a root this checkout owns is unchanged",
            ),
            (
                &scoped_outside.join("corrosion-cargo"),
                scoped_outside.join("corrosion-cargo"),
                "an already-scoped root is not scoped twice",
            ),
        ];
        for (root, want, what) in &cases {
            let got = checkout_scoped_root(root, &a);
            assert_eq!(&got, want, "rust: {what}");
            assert_eq!(
                shell_scoped(root, &a),
                want.display().to_string(),
                "shell: {what}"
            );
        }
    }

    /// Issue 2445: an installed root (no `.git`) gets no shared build root
    /// unless the operator names one; a checkout, or a linked worktree whose
    /// `.git` is a file, keeps `<here>/build`.
    #[test]
    fn shared_build_root_never_names_an_installed_root() {
        let s = Scratch::new("2445");
        let installed = s.checkout("installed");
        assert_eq!(shared_build_root_in(&installed, None), None);
        assert_eq!(shared_build_root_in(&installed, Some("".as_ref())), None);
        let outside = s.0.join("cache");
        assert_eq!(
            shared_build_root_in(&installed, Some(outside.as_os_str())),
            Some(build_root_in(&installed, Some(outside.as_os_str())))
        );
        let checkout = s.checkout("checkout");
        std::fs::create_dir(checkout.join(".git")).unwrap();
        assert_eq!(
            shared_build_root_in(&checkout, None),
            Some(checkout.join("build"))
        );
        let worktree = s.checkout("worktree");
        std::fs::write(worktree.join(".git"), "gitdir: elsewhere\n").unwrap();
        assert_eq!(
            shared_build_root_in(&worktree, None),
            Some(worktree.join("build"))
        );
    }

    /// The environment rung: unset/empty is `<here>/build`, a trailing `/` is
    /// dropped before the rule applies.
    #[test]
    fn build_root_in_follows_the_override_through_the_rule() {
        let s = Scratch::new("env");
        let a = s.checkout("a");
        assert_eq!(build_root_in(&a, None), a.join("build"));
        assert_eq!(build_root_in(&a, Some("".as_ref())), a.join("build"));
        let outside = s.0.join("fast");
        let want = outside.join("checkouts").join(checkout_scope_name(&a));
        let with_slash = format!("{}/", outside.display());
        assert_eq!(build_root_in(&a, Some(with_slash.as_ref())), want);
    }
}

/// Where `just setup-cli` puts the `nros` CLI inside checkout `root` — the ONE
/// Rust spelling of that build output (issue 1850's follow-up).
///
/// A pure function of `root`; it says nothing about whether the file exists.
/// This is the PRODUCER's path, the answer to "what did THIS checkout build",
/// asked by a check that fingerprints or stamps the tree itself (a fixture's
/// `tool:nros=` hash, the CLI's source stamp). A caller that just needs a CLI
/// to run asks a resolver ladder instead (`nros_cli_bin` in
/// `scripts/build/cargo.sh`; in Rust tests `nros_tests::nros_cli_bin_path`,
/// which has this as its checkout rung). The `nros-launch-resolve` twin is
/// `nros_orchestration_ir::model_location::launch_resolver_in_checkout`.
#[must_use]
pub fn nros_cli_in_checkout(root: &std::path::Path) -> PathBuf {
    // host-tool-path-ok: this IS the definition (`setup-cli` writes here).
    root.join("packages/cli/target/release/nros")
}

/// The issue-1280 rule, as a pure function: an inherited absolute path that
/// belongs to a nano-ros checkout OTHER than `here` is re-rooted onto `here`;
/// everything else is returned unchanged.
///
/// ## Why this outranks "the environment said so"
///
/// Every resolver here is ENV-FIRST, and that order is what makes an
/// out-of-tree SDK usable. It is also how a build in a LINKED GIT WORKTREE
/// compiles the other checkout's sources: a worktree inherits its parent
/// shell's environment, and every SDK path in it is an ABSOLUTE path rooted at
/// the checkout that shell activated. A worktree exists to test a change, so an
/// edit to `packages/platform/nros-platform-freertos/src` here was not what got
/// compiled — the build read the main checkout's copy, linked, passed, and
/// reported the change as verified. CLAUDE.md prescribes worktrees for parallel
/// sessions, so that is the default shape of agent work.
///
/// Both trees are nano-ros checkouts, so the relative sub-path is identical by
/// construction and re-rooting is exact. The three outcomes are the whole rule:
///
/// * outside any checkout → KEEP (a real out-of-tree SDK — what env-first is for)
/// * inside `here` → KEEP (nothing to decide)
/// * inside a different checkout → RE-ROOT, and say so with `cargo::warning`
///
/// Emits no rerun directive and changes no fingerprint (issue 0491): what a
/// build script depends on is the CONTENT it reads, and the caller declares
/// that with [`watch_path`].
#[must_use]
pub fn reroot_foreign(value: &std::path::Path, here: &std::path::Path) -> PathBuf {
    let Some(owner) = checkout_root_of(value) else {
        return value.to_path_buf();
    };
    // Resolve both sides: a checkout reached through a symlinked parent is the
    // same tree under a second name, and comparing spellings would call it
    // foreign (issue 0375's two-names-for-one-tree).
    let owner_real = owner.canonicalize().unwrap_or_else(|_| owner.clone());
    let here_real = here.canonicalize().unwrap_or_else(|_| here.to_path_buf());
    if owner_real == here_real {
        return value.to_path_buf();
    }
    let Ok(rel) = value.strip_prefix(&owner) else {
        return value.to_path_buf();
    };
    here_real.join(rel)
}

/// [`reroot_foreign`] against `try_repo_root()`, announcing any rewrite.
///
/// The announcement is a `cargo::warning` and it fires ONLY in the broken case,
/// so it costs a correct build nothing — and the alternative is the silence
/// that let a worktree certify the wrong tree for a whole phase.
fn reroot_env_value(env_name: &str, value: PathBuf) -> PathBuf {
    // No repo root to re-root ONTO — an out-of-tree consumer with no nano-ros
    // checkout above their crate. Keep whatever they supplied.
    let Some(here) = try_repo_root() else {
        return value;
    };
    let rerooted = reroot_foreign(&value, &here);
    if rerooted != value {
        println!(
            "cargo::warning=nano-ros: ${env_name} named another nano-ros checkout \
             ({}); building this one instead ({}). A linked worktree inherits the \
             parent shell's absolute SDK paths.",
            value.display(),
            rerooted.display()
        );
    }
    rerooted
}

/// Resolve an env-overridable path: if `env_name` is set, use it,
/// otherwise return `repo_root().join(rel)`. The returned path is
/// CANONICAL (see [`canonical`]).
///
/// An env value naming a DIFFERENT nano-ros checkout is re-rooted onto this one
/// — see [`reroot_foreign`] for why that outranks env-first, and why a path
/// outside any checkout still wins.
///
/// Emits NO rerun directive. `rerun-if-env-changed` on a path variable is
/// forbidden (issue 0491 — read [`canonical`] for why); what the build script
/// depends on is the CONTENT it reads, so the caller declares that with
/// [`watch_path`] (a whole first-party dir) or a per-file
/// `cargo:rerun-if-changed`. Watching is the caller's call because the paths
/// behind these variables differ in kind: `packages/platform/…/src` is a small
/// first-party tree that should be watched wholesale, while `NUTTX_DIR` names
/// a vendored SDK that its own build writes INTO — watching that would leave
/// every dependent build script permanently dirty.
pub fn env_or_repo_path(env_name: &str, rel: &str) -> PathBuf {
    let raw = match std::env::var(env_name) {
        Ok(v) if !v.is_empty() => reroot_env_value(env_name, PathBuf::from(v)),
        _ => repo_root().join(rel),
    };
    canonical(&raw)
}

/// Canonicalise a path-valued build input. Emits no directive.
///
/// **Path-valued build inputs are fingerprinted by their CONTENT, never by
/// their env spelling — `cargo:rerun-if-env-changed` on one is a bug**
/// (issue 0491). Gate: `scripts/check-path-env-fingerprints.py`.
///
/// Cargo compares an env var's value as TEXT. One directory has many
/// spellings, and this repo produces at least three for the same first-party
/// source dir:
///
/// * `just` exports it absolute (`just/sdk-env.just`, rooted at
///   `justfile_directory()`);
/// * a leaf `.cargo/config.toml` writes `{ value = "../../../../packages/…",
///   relative = true }`, which cargo resolves against THAT LEAF —
///   `…/rust/talker/../../../../packages/…` vs `…/rust/listener/../…`;
/// * a bare `cargo build` with neither leaves it unset.
///
/// While every leaf had its own `target/` those spellings never met. Sharing
/// one `--target-dir` per identity group (phase-340) put them in one
/// fingerprint namespace, and each sibling then re-ran the board / zpico build
/// scripts and cascaded `UnitDependencyInfoChanged` up to the leaf bin — six
/// FreeRTOS rows that could never all be fresh. Canonicalising cannot fix it
/// from this side: the string cargo compares is the one the CONFIG produced,
/// not the one the build script resolved.
///
/// Watching the directory says what the build script actually depends on — its
/// CONTENTS — and says it identically from every leaf.
///
/// The cost, stated plainly: cargo no longer notices that the variable now
/// names a DIFFERENT directory. Nothing re-runs the script, so it keeps
/// watching the old path (contents of the old dir still trigger correctly).
/// In-tree that cannot happen — the paths are fixed by the checkout. An
/// out-of-tree consumer who repoints one of these vars at another tree must
/// `cargo clean` (or touch a source) for that build dir, the same as changing
/// any other build input cargo cannot see.
pub fn canonical(path: &std::path::Path) -> PathBuf {
    // A path that does not exist yet (an SDK not provisioned, an optional
    // overlay dir) keeps its spelling — the caller's own diagnostic is the one
    // that should fire, not a canonicalisation error.
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// [`canonical`] plus `cargo:rerun-if-changed=<canonical path>` — the rerun
/// trigger a path-valued build input is allowed to have.
///
/// Use it for a first-party tree the build script READS
/// (`packages/platform/…/src`, an `include/` dir, a board `config/`). Do NOT
/// point it at a vendored SDK that its own build writes into, or at a build
/// output dir: cargo takes the newest mtime under the path, so watching such a
/// tree leaves every dependent script dirty after each unrelated build of it.
pub fn watch_path(path: &std::path::Path) -> PathBuf {
    let canonical = canonical(path);
    // A trigger on a path that does NOT exist makes the unit permanently dirty
    // (issue 0490 + `scripts/check-build-rs-rerun-paths.py`), which is the same
    // never-fresh outcome this function exists to remove. An absent path is
    // therefore skipped, not declared.
    if canonical.exists() {
        println!("cargo:rerun-if-changed={}", canonical.display());
    }
    canonical
}

/// Declare the input whose ABSENCE made a build script skip its compile
/// (issue 1586). Returns whether an edge could be declared.
///
/// A script that probes for an SDK, finds it missing and `return`s before any
/// `cargo:rerun-if-changed` leaves cargo with no input to watch but the
/// package's own files. Initialising the submodule its warning names then
/// changes nothing cargo looks at: the script stays `Fresh`, cargo replays the
/// CACHED "sources are absent" warning, and the link fails on symbols the skip
/// never compiled. Measured on `nros-board-freertos` — the only cure was a
/// `touch` of `build.rs`, the missing-edge shape.
///
/// Pass the SDK ROOT the probe looked under, not the probed file: an
/// uninitialised submodule is an EMPTY DIRECTORY (git creates it), and
/// populating it moves that directory's mtime, which cargo reads because it
/// scans a watched directory recursively. Watching the absent file itself
/// would be issue 0490's permanently-dirty unit. When the root does not exist
/// at all nothing is declared — watching an ancestor could mean scanning a
/// whole filesystem — and the caller's warning is the only signal.
///
/// The caller must still declare `rerun-if-changed=build.rs`: once a script
/// emits ANY rerun line, cargo stops watching the package by default.
pub fn watch_skip_cause(sdk_root: &std::path::Path) -> bool {
    let canonical = canonical(sdk_root);
    if canonical.is_dir() {
        println!("cargo:rerun-if-changed={}", canonical.display());
        true
    } else {
        false
    }
}

/// An env var that names a path, [`canonical`]ised — for the vars with no
/// in-repo default (`THREADX_DIR`, a board's `*_CONFIG_DIR`, …). Emits no
/// directive; `None` when unset or empty, so the caller keeps its own
/// diagnostic.
///
/// Re-rooted like [`env_or_repo_path`]: having no in-repo DEFAULT does not make
/// an inherited foreign-checkout value any more correct. `NUTTX_EXPORT_DIR`
/// reaches here, and it picks which kernel snapshot an image's headers come
/// from — the 0135/0460 class if it names another tree's.
pub fn env_path(env_name: &str) -> Option<PathBuf> {
    match std::env::var(env_name) {
        Ok(v) if !v.is_empty() => Some(resolve_path_value(env_name, &v)),
        _ => None,
    }
}

/// [`env_path`] plus the content watch — use it when the variable names a
/// FIRST-PARTY tree (see [`watch_path`] for which paths must not be watched).
pub fn env_path_watched(env_name: &str) -> Option<PathBuf> {
    let p = env_path(env_name)?;
    println!("cargo:rerun-if-changed={}", p.display());
    Some(p)
}

/// A COLON-SEPARATED list of paths, every element resolved like [`env_path`].
/// Empty (or unset) yields an empty vector; emits no directive.
///
/// phase-471 W6 — the two sites issue 1527 left open.
/// `nros-board-threadx`'s `THREADX_EXTRA_INCLUDES` / `NETX_EXTRA_INCLUDES`
/// canonicalised each element and re-rooted none, in a build script whose
/// `THREADX_DIR` two screens up already went through [`env_path`]. A list is
/// not exempt from issue 1280: an element is a path, and the producers of these
/// two put a whole checkout's prefix in front of it —
/// `cmake/board/nano-ros-board-rv-virt-threadx.cmake` writes
/// `set(ENV{THREADX_EXTRA_INCLUDES} "${THREADX_DIR}/ports/…/qemu_virt")` from a
/// bare `$ENV{THREADX_DIR}`, so in a linked worktree the kernel SOURCES came
/// from here and `csr.h` / `plic.h` / `uart.h` / `hwtimer.h` came from the
/// checkout the parent shell had activated. Two trees in one `cc::Build`, which
/// is the 0135/0460 class rather than a tidiness question.
///
/// The three questions a list form has to answer, answered here rather than at
/// whichever call site is edited next:
///
/// * **An empty element means nothing, and is dropped.** `FOO=""` (a board with
///   no extra dir), `"a:"` and `"a::b"` all have to mean "no directory there".
///   The alternative is `PathBuf::from("")`, which as a `-I` argument names the
///   build script's own CWD — the board crate's manifest dir — and would put a
///   whole crate on the include path for a stray colon. This is the one place
///   where a list differs from [`env_path`] in kind, and it is why the list form
///   is a function rather than a `split` at each caller.
/// * **A relative element is KEPT, not re-rooted**, because
///   [`checkout_root_of`] answers `None` for one BY DESIGN: it resolves against
///   the caller's own cwd, so it cannot have been inherited from another
///   checkout and there is no owner to re-root off. It is still
///   [`canonical`]ised, which is exactly what these two sites did before.
/// * **`:` is the separator on every host this builds for.** The producers are
///   `just`, a cmake `set(ENV{…})` and a cargo `[env]` row, all of which write
///   `:`, and `nros-sdk-index.toml` has linux and macos host keys and no
///   windows one — where the separator would be `;` AND a drive letter would
///   make `:` ambiguous. Stated rather than assumed, so that the day a windows
///   host appears this reads as a thing to fix rather than a thing that works.
///
/// No `rerun-if-env-changed`, for [`canonical`]'s reason (issue 0491): the
/// value is a path. A caller that wants the contents watched passes each
/// element to [`watch_path`] — which `nros-board-threadx` already does.
#[must_use]
pub fn env_path_list(env_name: &str) -> Vec<PathBuf> {
    env_path_list_sep(env_name, ':')
}

/// [`env_path_list`] over an explicit separator — for a list whose PRODUCER
/// chose the separator, so the reader may not.
///
/// issue 1588 — the NuttX apps channel (`APP_EXTRA_SOURCES`,
/// `APP_INTERFACE_SOURCES`, `APP_INCLUDE_DIRS`) is written by
/// `packages/api/nros-c/cmake/nros-nuttx.cmake` as a cmake LIST, i.e. joined
/// with `;`, so `:` cannot be the separator there. Same element rule as
/// [`env_path_list`] — empty dropped, relative kept, each element re-rooted on
/// its own — so a second separator is a parameter rather than a second
/// spelling of the rule.
#[must_use]
pub fn env_path_list_sep(env_name: &str, sep: char) -> Vec<PathBuf> {
    let Ok(raw) = std::env::var(env_name) else {
        return Vec::new();
    };
    split_list(&raw, sep)
        .map(|s| resolve_path_value(env_name, s))
        .collect()
}

/// A `sep`-separated list of `<path><kv><key>` pairs; the PATH half resolved
/// like [`env_path`], the key half returned verbatim.
///
/// issue 1588 — `APP_EXTRA_SOURCE_PKGS="<abs-src>=<pkg>;…"`. The left half is a
/// source file the build compiles, so it is a path input under issue 1280 like
/// any other; the right half is a ROS package name, which is not a path and is
/// never touched. The caller looks the left half up against a list it resolved
/// through [`env_path_list_sep`], and that lookup only matches because both
/// sides went through the SAME [`resolve_path_value`] — resolving one side and
/// not the other would silently drop every per-component `NROS_PKG_NAME`.
///
/// The pair splits on the LAST `kv`: a package name cannot contain `=`, a path
/// can. A pair with an empty half is dropped, as before.
#[must_use]
pub fn env_path_pairs(env_name: &str, sep: char, kv: char) -> Vec<(PathBuf, String)> {
    let Ok(raw) = std::env::var(env_name) else {
        return Vec::new();
    };
    split_pairs(&raw, sep, kv)
        .map(|(path, key)| (resolve_path_value(env_name, path), key.to_string()))
        .collect()
}

/// An env var naming a FILE whose lines are paths: the file itself and every
/// non-blank line, each resolved like [`env_path`]. `None` when the variable
/// is unset or empty. Panics, naming both, when the file cannot be read — a
/// build script told to read a list it cannot open has no correct way on.
///
/// issue 1588 — `APP_INCLUDE_DIRS_FILE` and `APP_FFI_LIBS_FILE`. **The lines
/// get the rule too, and that is a decision, not a reflex.** The file is
/// written by the same cmake configure that sets the variable, so in every
/// consistent build its lines already belong to this checkout or to none, and
/// re-rooting them is a no-op (measured on four NuttX images: byte-identical
/// before and after). The only build where it is NOT a no-op is the one 1280
/// is about — a value that came from another checkout — and there, re-rooting
/// the FILE but not what it names would put two trees into one `cc::Build`
/// (the 0135/0460 class) while the warning claimed this one was built. Every
/// rewrite is announced, line by line.
///
/// Emits no directive. The caller watches the resolved file, and whatever of
/// its contents it consumes (issue 0491: the CONTENT, never the spelling).
#[must_use]
pub fn env_path_list_file(env_name: &str) -> Option<(PathBuf, Vec<PathBuf>)> {
    let file = env_path(env_name)?;
    let contents = std::fs::read_to_string(&file)
        .unwrap_or_else(|e| panic!("{env_name}={} not readable: {e}", file.display()));
    let origin = format!("{env_name} (a line of {})", file.display());
    let entries = split_lines(&contents)
        .map(|line| resolve_path_value(&origin, line))
        .collect();
    Some((file, entries))
}

/// One path VALUE that arrived from outside this checkout's own resolution —
/// an env value, an element of an env list, a line of a file an env var names
/// — resolved under issue 1280's rule and [`canonical`]ised. `origin` is what
/// the re-root warning names. Every `env_path*` form ends here, so there is
/// one answer to "what does an inherited path resolve to".
#[must_use]
pub fn resolve_path_value(origin: &str, value: &str) -> PathBuf {
    canonical(&reroot_env_value(origin, PathBuf::from(value)))
}

/// The separator and the empty-element rule, in ONE place — a caller that
/// re-spells `split(':')` is free to forget the filter, which is the drift the
/// list form exists to remove.
fn split_list(raw: &str, sep: char) -> impl Iterator<Item = &str> {
    raw.split(sep).filter(|s| !s.is_empty())
}

/// [`split_list`] whose elements are `<path><kv><key>` pairs. Splits on the
/// LAST `kv` (a key is a package name and cannot hold one; a path can), and
/// drops a pair with no `kv` or with an empty half.
fn split_pairs(raw: &str, sep: char, kv: char) -> impl Iterator<Item = (&str, &str)> {
    split_list(raw, sep).filter_map(move |pair| {
        let (path, key) = pair.rsplit_once(kv)?;
        (!path.is_empty() && !key.is_empty()).then_some((path, key))
    })
}

/// The lines of a path-list FILE: trimmed, blank ones dropped. A line is one
/// path, so surrounding whitespace is never part of it (cmake's `file(WRITE)`
/// leaves a trailing newline; an editor may leave a `\r`).
fn split_lines(contents: &str) -> impl Iterator<Item = &str> {
    contents.lines().map(str::trim).filter(|l| !l.is_empty())
}

// Named resolvers for every var in `just/sdk-env.just`. Use these
// instead of hand-rolling `env::var("NROS_PLATFORM_*")` in every
// build script.

/// Canonical platform-header include dir. RFC-0042 D1 / phase-241 B.2 — the
/// canonical `<nros/platform.h>` (and its `platform_{net,timer,zephyr}.h`
/// siblings) moved from `nros-platform-cffi` to `nros-platform-api` (the lowest
/// crate). The name + the `NROS_PLATFORM_CFFI_INCLUDE` env var are kept for
/// caller/cmake compatibility; both now resolve to `nros-platform-api/include`.
pub fn nros_platform_cffi_include() -> PathBuf {
    env_or_repo_path(
        "NROS_PLATFORM_CFFI_INCLUDE",
        "packages/platform/nros-platform-api/include",
    )
}

pub fn nros_platform_posix_src() -> PathBuf {
    env_or_repo_path(
        "NROS_PLATFORM_POSIX_SRC",
        "packages/platform/nros-platform-posix/src",
    )
}

pub fn nros_platform_freertos_src() -> PathBuf {
    env_or_repo_path(
        "NROS_PLATFORM_FREERTOS_SRC",
        "packages/platform/nros-platform-freertos/src",
    )
}

pub fn nros_platform_threadx_src() -> PathBuf {
    env_or_repo_path(
        "NROS_PLATFORM_THREADX_SRC",
        "packages/platform/nros-platform-threadx/src",
    )
}

pub fn nros_lan9118_lwip_dir() -> PathBuf {
    env_or_repo_path("NROS_LAN9118_LWIP_DIR", "packages/drivers/net/lan9118-lwip")
}

pub fn nros_virtio_net_netx_dir() -> PathBuf {
    env_or_repo_path(
        "NROS_VIRTIO_NET_NETX_DIR",
        "packages/drivers/net/virtio-net-netx",
    )
}

pub fn nros_c_include() -> PathBuf {
    env_or_repo_path("NROS_C_INCLUDE", "packages/api/nros-c/include")
}

pub fn nros_cpp_include() -> PathBuf {
    env_or_repo_path("NROS_CPP_INCLUDE", "packages/api/nros-cpp/include")
}

/// A vendored source tree through the one ladder (RFC-0103 D4, phase-484
/// W2c), falling back to this checkout's copy so a caller that probes for the
/// tree itself (an uninitialised submodule is a normal state) keeps doing so.
fn located_or_checkout(name: &str, rel: &str) -> PathBuf {
    locate::try_source(name).unwrap_or_else(|_| repo_root().join(rel))
}

/// The FreeRTOS family's configuration directory, on the include path of every
/// FreeRTOS C build after the board's own `FREERTOS_CONFIG_DIR`.
///
/// Issue 2687 — a board's `FreeRTOSConfig.h`, `lwipopts.h` and `arch/cc.h`
/// state its facts and include the family's by NAME
/// (`nros_freertos_family_config.h`, `nros_freertos_family_lwipopts.h`,
/// `nros_freertos_family_cc.h`). A relative path to the family could not be
/// spelled by a board package outside nano-ros, which therefore had to copy
/// all three files. Every cargo-road compile that reads `FREERTOS_CONFIG_DIR`
/// adds this too (`add_freertos_includes`, the descriptor token
/// `{freertos_family_config_dir}`, the POSIX board, the zpico size probe); the
/// CMake road's twin is `nros_freertos_family_config_dir()`. The headers here
/// carry names no board file has, so the directory can never shadow one.
pub fn freertos_family_config_dir() -> PathBuf {
    repo_root().join(FREERTOS_FAMILY_CONFIG_DIR)
}

/// [`freertos_family_config_dir`] relative to the checkout root.
pub const FREERTOS_FAMILY_CONFIG_DIR: &str = "packages/boards/nros-board-freertos/config";

pub fn freertos_dir() -> PathBuf {
    located_or_checkout("freertos-kernel", "third-party/freertos/kernel")
}

pub fn lwip_dir() -> PathBuf {
    located_or_checkout("lwip", "third-party/freertos/lwip")
}

// phase-484 W2b — `freertos_config_dir()` is gone: it defaulted to the mps2
// board's config for every caller (a board fact, now in each board's
// descriptor), and nothing called it. `nuttx_apps_dir()`, `threadx_dir()` and
// `netx_dir()` went with it — no callers; the trees are `locate::source`.

pub fn nuttx_dir() -> PathBuf {
    located_or_checkout("nuttx-kernel", "third-party/nuttx/nuttx")
}

/// The Tonbandgeraet trace library's `tband/` directory.
///
/// phase-484 W2 — located as `[source.tonbandgeraet]` like every other source
/// tree; this used to read a ~~`TBAND_DIR`~~ that `just/sdk-env.just` exported.
pub fn tband_dir() -> PathBuf {
    located_or_checkout("tonbandgeraet", "third-party/tracing/Tonbandgeraet").join("tband")
}

/// The NuttX include root whose `nuttx/config.h` describes THIS build's arch.
///
/// Issue 0525 — NuttX is built IN PLACE, so `$NUTTX_DIR/include/nuttx/config.h`
/// belongs to whichever arch the shared checkout was configured for LAST, and
/// one checkout serves both in-tree arches. Anything deriving a compile input
/// from it silently takes the other arch's values when two arches share a tree,
/// which `lane=tier2` does (it builds nuttx-riscv after nuttx).
///
/// That is issue 0511: the ARM image was linked with the RISC-V memory map,
/// whose `CONFIG_FLASH_SIZE` is 0, so ROM had LENGTH 0 and every byte placed in
/// it "overflowed" — read as a 400-500 KB size regression that survived clean
/// rebuilds, because the stale `.config` lives in the submodule rather than in
/// any target dir.
///
/// Lives HERE rather than in `nros-board-common` so every consumer shares ONE
/// spelling; a second copy of this resolution is exactly the drift that produced
/// 0511 in the first place. The crate that forced the split was `nuttx-sys`,
/// which could not depend on the board helpers — phase-400 deleted it as
/// unreferenced, but the rule outlived it: any standalone build script with the
/// same constraint resolves through here rather than respelling it.
///
/// Prefers `nros-nuttx-export-<arch>/include` when it carries a
/// `nuttx/config.h`, else the live tree's `include/` so a pre-phase-339 checkout
/// keeps working.
///
/// Watches every PREFERRED spelling whether or not it exists (issue 0477's
/// rule): a snapshot that appears later must invalidate an artifact built from
/// the fallback. The shared tree's `config.h` is watched only when it IS the
/// answer (issue 2227). The shared tree is configured for whichever arch built
/// last, so watching it on the branch that lost made every riscv reconfigure
/// invalidate every arm artifact compiled against the arm snapshot — the arm
/// fixtures `just nuttx build-fixtures` had just built read STALE at once,
/// over a header they never included.
/// Issue 2622 — the suffix of the directory nano-ros keeps its own state for
/// a NuttX tree in: [`nuttx_state_dir`]. Spelled once per language, and
/// `check-nuttx-state-outside-tree` holds the other spellings to this one.
pub const NUTTX_STATE_SUFFIX: &str = ".nros-build";

/// Issue 2622 — where nano-ros keeps ITS OWN state for the NuttX tree
/// `nuttx_dir`: `build-nuttx.sh`'s lock, its `HEAD:sha256(defconfig)` markers
/// and the per-config export snapshots. A SIBLING of the tree,
/// `<tree>.nros-build/`, never inside it: the tree is a vendored submodule
/// (or a store copy), and files nano-ros wrote there read as unsaved work in
/// every checkout that built NuttX. Beside the tree rather than under a
/// checkout's build root because what it describes is that tree's in-tree
/// kernel build, which every checkout sharing the tree shares.
pub fn nuttx_state_dir(nuttx_dir: &std::path::Path) -> PathBuf {
    let name = nuttx_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "nuttx".to_string());
    nuttx_dir
        .parent()
        .unwrap_or(nuttx_dir)
        .join(format!("{name}{NUTTX_STATE_SUFFIX}"))
}

/// Issue 2622 — the export snapshot `build-nuttx.sh` writes for config `id`
/// (the defconfig's directory name: `arm`, `riscv`, `arm-smp`).
pub fn nuttx_export_snapshot(nuttx_dir: &std::path::Path, id: &str) -> PathBuf {
    nuttx_state_dir(nuttx_dir).join(format!("nros-nuttx-export-{id}"))
}

pub fn nuttx_include_root(nuttx_dir: &std::path::Path) -> PathBuf {
    let shared = nuttx_dir.join("include");
    // issue 0750 (B) — `$NUTTX_EXPORT_DIR` FIRST, matching
    // `nros_board_common::nuttx_export::snapshot_root`'s resolution order.
    //
    // These two functions answer halves of one question: that one picks the
    // `libs/` a kernel image links, this one picks the `include/` its code
    // compiles against. `snapshot_root` honoured the override and this did not,
    // so a caller that pointed at one snapshot for libs still compiled headers
    // from whichever snapshot the TARGET ARCH named — and with two configs of
    // one arch (`arm` and `arm-smp`) that is a silent headers-from-A,
    // libs-from-B split. That is the 0135/0460 class: a config-dependent
    // struct layout differing across two TUs of one image, which does not fail
    // to link, it fails at runtime with garbage.
    //
    // Watched by CONTENT, not fingerprinted as a string (issue 0491): it is a
    // PATH, and cargo compares env values textually.
    if let Some(explicit) = env_path("NUTTX_EXPORT_DIR") {
        let inc = explicit.join("include");
        println!(
            "cargo:rerun-if-changed={}",
            inc.join("nuttx/config.h").display()
        );
        if inc.join("nuttx/config.h").is_file() {
            return inc;
        }
    }
    // Otherwise the snapshot is named for the ARCH being compiled for, which is
    // all a target triple can tell us. A second config of the same arch must
    // therefore pass `NUTTX_EXPORT_DIR` — the triple cannot distinguish them.
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let snapshot_arch = match arch.as_str() {
        "arm" => Some("arm"),
        "riscv32" | "riscv64" => Some("riscv"),
        _ => None,
    };
    if let Some(a) = snapshot_arch {
        let inc = nuttx_export_snapshot(nuttx_dir, a).join("include");
        println!(
            "cargo:rerun-if-changed={}",
            inc.join("nuttx/config.h").display()
        );
        if inc.join("nuttx/config.h").is_file() {
            return inc;
        }
    }
    println!(
        "cargo:rerun-if-changed={}",
        shared.join("nuttx/config.h").display()
    );
    shared
}

/// The version `nros-sdk-index.toml` PINS for `[tool.<tool>]` — issue 1546.
///
/// A provisioned tool lives at `<store>/<tool>/<version>` because `nros setup`
/// read `<version>` from the index; a consumer CONSTRUCTS that path from the
/// same two inputs and never lists the store to pick one. The store is shared
/// between checkouts and accumulates (issue 0500), while the pin is
/// per-checkout, so "the newest version present" is as often a sibling
/// checkout's answer as ours.
///
/// `None` when there is no index to read (an out-of-tree consumer with no
/// checkout above it) or no such section — a caller then has no store rung.
///
/// Twins, because the build systems cannot call each other:
/// `nros_sdk_pin()` in `cmake/NanoRosSdkPin.cmake` and
/// `nros_sdk_pinned_version` in `scripts/lib/sdk-pin.sh`.
pub fn sdk_pinned_version(tool: &str) -> Option<String> {
    let index = try_repo_root()?.join("nros-sdk-index.toml");
    let text = std::fs::read_to_string(index).ok()?;
    pinned_version_in(&text, tool)
}

/// Issue 2659 — `[tool.<tool>.source] configure` from this checkout's index:
/// the line the store's copy is built with, so a caller can read what it
/// BUILDS (a QEMU's `--target-list`, through
/// `nros_qemu_ladder::targets_of_configure`). `None` when there is no index,
/// no such section, or no `configure` key.
///
/// Twin: `nros_sdk_tool_source_configure` in `scripts/lib/sdk-pin.sh`.
pub fn sdk_tool_source_configure(tool: &str) -> Option<String> {
    let index = try_repo_root()?.join("nros-sdk-index.toml");
    let text = std::fs::read_to_string(index).ok()?;
    index_string_in(&text, &format!("tool.{tool}.source"), "configure")
}

/// [`sdk_pinned_version`]'s parser, over index TEXT so it is testable without
/// a checkout. The section runs from `[tool.<tool>]` to the next line that
/// STARTS a table — the bound the cmake and shell twins use, so an inline
/// array such as `smoke = [` does not end it. No `toml` dependency: this crate
/// has none, and adding one moves `Cargo.lock` for a single key.
fn pinned_version_in(text: &str, tool: &str) -> Option<String> {
    index_string_in(text, &format!("tool.{tool}"), "version")
}

/// A `key = "<string>"` in the index table `[section]`, by the bound
/// [`pinned_version_in`] documents.
fn index_string_in(text: &str, section: &str, key: &str) -> Option<String> {
    let header = format!("[{section}]");
    let mut inside = false;
    for line in text.lines() {
        if line == header {
            inside = true;
            continue;
        }
        if line.starts_with('[') {
            inside = false;
            continue;
        }
        if !inside {
            continue;
        }
        let Some(rest) = line.strip_prefix(key) else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start().strip_prefix('"')?;
        let v = &rest[..rest.find('"')?];
        return (!v.is_empty()).then(|| v.to_string());
    }
    None
}

#[cfg(test)]
mod pinned_version_tests {
    use super::pinned_version_in;

    const INDEX: &str = "\
[tool.corrosion]
version = \"0.6.1-nros1\"

[tool.riscv-none-elf-gcc]
smoke = [
    { run = \"bin/riscv-none-elf-gcc --version\" },
]
version = \"14.2-nros1\"

[tool.riscv-none-elf-gcc.dist.linux-x86_64]
version = \"not-this-one\"
";

    #[test]
    fn reads_the_named_section_only() {
        assert_eq!(
            pinned_version_in(INDEX, "riscv-none-elf-gcc").as_deref(),
            Some("14.2-nros1")
        );
        assert_eq!(
            pinned_version_in(INDEX, "corrosion").as_deref(),
            Some("0.6.1-nros1")
        );
    }

    #[test]
    fn reads_a_source_tables_configure_line() {
        const Q: &str = "\
[tool.qemu]
version = \"11.0.0-nros8\"

[tool.qemu.source]
git = \"https://example.invalid/qemu\"
configure = \"./configure --prefix={prefix} --target-list=arm-softmmu,riscv64-softmmu\"
";
        assert_eq!(
            super::index_string_in(Q, "tool.qemu.source", "configure").as_deref(),
            Some("./configure --prefix={prefix} --target-list=arm-softmmu,riscv64-softmmu")
        );
        assert_eq!(super::index_string_in(Q, "tool.qemu", "configure"), None);
    }

    #[test]
    fn a_missing_section_is_none_not_a_neighbours_version() {
        assert_eq!(pinned_version_in(INDEX, "arm-none-eabi-gcc"), None);
        // A subtable header is not the section it extends.
        assert_eq!(pinned_version_in(INDEX, "riscv-none-elf-gcc.dist"), None);
    }
}

/// One variable of a NuttX kernel export's `scripts/Make.defs` — phase-550
/// W3b, the ONE reader of what NuttX says about a CPU.
///
/// `make export` writes that file with every variable already expanded
/// (`ARCHCPUFLAGS     = -mcpu=cortex-a7 -mfloat-abi=hard …`), so a value is
/// the text after the first `=` of the line naming it, trimmed. The CPU flags a
/// nano-ros build passes to gcc, cc-rs, rustc's link driver or CMake are
/// NuttX's (`ARCHCPUFLAGS`), read here and never restated, so a kernel
/// reconfigured for another CPU cannot leave nano-ros compiling for the old
/// one.
///
/// `None` when the file or the variable is absent. Pure: a build script adds
/// its own `cargo:rerun-if-changed` on [`nuttx_export_make_defs`].
///
/// Twins, because the build systems cannot call each other:
/// `nros_nuttx_write_cargo_cpu_config` in `scripts/nuttx/build-nuttx.sh`
/// (which hands cargo the same value as `nros-cargo.toml`), and
/// `$(ARCHCPUFLAGS)` itself on the make road.
pub fn nuttx_export_make_var(export_root: &std::path::Path, var: &str) -> Option<String> {
    let text = std::fs::read_to_string(nuttx_export_make_defs(export_root)).ok()?;
    make_defs_var(&text, var)
}

/// The export's `scripts/Make.defs`.
pub fn nuttx_export_make_defs(export_root: &std::path::Path) -> PathBuf {
    export_root.join("scripts").join("Make.defs")
}

fn make_defs_var(text: &str, var: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        // `VAR = v`, never `VAR += v` / `VAR := v` (the export writes none).
        (name.trim() == var && !name.ends_with(['+', ':', '?'])).then(|| value.trim().to_string())
    })
}

#[cfg(test)]
mod make_defs_tests {
    use super::make_defs_var;

    const DEFS: &str = "ARCHCFLAGS       = -Wstrict-prototypes\n\
ARCHCPUFLAGS     = -mcpu=cortex-a7 -mfloat-abi=hard -mfpu=neon-vfpv4 -mlittle-endian   \n\
ARCHCPUFLAGSX    = wrong\n\
CROSSDEV         = arm-none-eabi-\n\
EMPTY            = \n";

    #[test]
    fn reads_the_named_variable_trimmed() {
        assert_eq!(
            make_defs_var(DEFS, "ARCHCPUFLAGS").as_deref(),
            Some("-mcpu=cortex-a7 -mfloat-abi=hard -mfpu=neon-vfpv4 -mlittle-endian")
        );
        assert_eq!(
            make_defs_var(DEFS, "CROSSDEV").as_deref(),
            Some("arm-none-eabi-")
        );
    }

    #[test]
    fn a_prefix_is_not_the_variable_and_absence_is_none() {
        assert_eq!(make_defs_var(DEFS, "ARCHCPU"), None);
        assert_eq!(make_defs_var(DEFS, "NOPE"), None);
        assert_eq!(make_defs_var(DEFS, "EMPTY").as_deref(), Some(""));
    }
}

/// Where a cargo-built artifact (staticlib, per-build config header) lands —
/// phase-484 W6b, RFC-0103 D7.
pub mod artifact;

/// Which `make` a build script's nested CMake build runs, so it can join an
/// inherited FIFO jobserver — issue 2058.
pub mod jobserver;

/// Which `portable/` directory a FreeRTOS port name means — phase-349 W3.
/// `FREERTOS_PORT` is upstream's enum; the pairing is read from upstream.
pub mod freertos_port;

/// Where the nano-ros store is — RFC-0103 D6, phase-484 W1.
///
/// ONE variable names the store root: `$NROS_HOME`, else `$HOME/.nros`. Its
/// categories (`sdk/`, `sources/`, `workspaces/`, `toolchains/`, `bin/`) are
/// constructed under it, never named by a variable of their own. Two more
/// names used to answer the same question in different orders — the CLI read
/// `NROS_STORE` first, cmake and the riscv64 helpers read `NROS_SDK_STORE`
/// (which meant `<root>/sdk`), and the latter ignored `NROS_HOME` entirely, so
/// one host could resolve two stores (issue 1767). Both are RETIRED: a set one
/// is refused with its replacement named, because silently ignoring it would
/// build against a store the user did not choose.
///
/// The launcher (`nros_launcher::store_root`) delegates here; the shell twin is
/// `scripts/lib/store-root.sh`, the cmake twin `nros_store_root()` in
/// `cmake/NanoRosStoreRoot.cmake`. `check-retired-store-vars` keeps every other
/// reader of the retired names out.
pub mod store {
    use std::path::PathBuf;

    /// Retired store-root variables and the sentence that replaces each.
    pub const RETIRED: &[(&str, &str)] = &[
        ("NROS_STORE", "set NROS_HOME to the same directory"),
        (
            "NROS_SDK_STORE",
            "set NROS_HOME to its PARENT (NROS_SDK_STORE named <store>/sdk)",
        ),
    ];

    /// The refusal for a set retired variable, if any — for callers that
    /// report an error instead of panicking (the CLI, the launcher).
    #[must_use]
    pub fn retired_in_env() -> Option<String> {
        retired_in(|k| std::env::var_os(k).is_some())
    }

    fn retired_in(is_set: impl Fn(&str) -> bool) -> Option<String> {
        let hits: Vec<String> = RETIRED
            .iter()
            .filter(|(k, _)| is_set(k))
            .map(|(k, fix)| format!("  ${k} is retired: {fix}"))
            .collect();
        (!hits.is_empty()).then(|| {
            // RFC-0103 D6.
            format!(
                "the nano-ros store root has one variable, NROS_HOME:\n{}",
                hits.join("\n")
            )
        })
    }

    /// The store root, refusing a retired variable. For callers that can
    /// report an error.
    pub fn try_root() -> Result<PathBuf, String> {
        if let Some(e) = retired_in_env() {
            return Err(e);
        }
        Ok(root_unchecked())
    }

    /// The store root WITHOUT the retired-variable check — for a library
    /// whose entry point has already refused (the CLI checks once at
    /// startup, not in every verb).
    #[must_use]
    pub fn root_unchecked() -> PathBuf {
        root_from(
            std::env::var_os("NROS_HOME").map(PathBuf::from),
            std::env::var_os("HOME").map(PathBuf::from),
        )
    }

    /// The store root. Panics on a retired variable — the right failure in a
    /// build script, where a warning scrolls past.
    #[must_use]
    pub fn root() -> PathBuf {
        try_root().unwrap_or_else(|e| panic!("{e}"))
    }

    /// Which input answered [`root`], for a header line.
    #[must_use]
    pub fn root_origin() -> &'static str {
        if std::env::var_os("NROS_HOME").is_some() {
            "$NROS_HOME"
        } else if std::env::var_os("HOME").is_some() {
            "$HOME/.nros"
        } else {
            "./.nros (no $HOME)"
        }
    }

    fn root_from(nros_home: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
        match (nros_home, home) {
            (Some(h), _) => h,
            (None, Some(h)) => h.join(".nros"),
            (None, None) => PathBuf::from(".nros"),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn nros_home_wins_then_home() {
            let h = |s: &str| Some(PathBuf::from(s));
            assert_eq!(root_from(h("/s"), h("/u")), PathBuf::from("/s"));
            assert_eq!(root_from(None, h("/u")), PathBuf::from("/u/.nros"));
            assert_eq!(root_from(None, None), PathBuf::from(".nros"));
        }

        #[test]
        fn a_retired_variable_is_refused_with_its_replacement() {
            let e = retired_in(|k| k == "NROS_SDK_STORE").expect("refused");
            assert!(e.contains("$NROS_SDK_STORE is retired"), "{e}");
            assert!(e.contains("PARENT"), "{e}");
            assert!(!e.contains("$NROS_STORE is"), "{e}");
            assert!(retired_in(|_| false).is_none());
        }
    }
}

/// Where a resource is — RFC-0103 D3/D4, phase-484 W1.
///
/// ONE implementation of the location ladder. Build scripts call it directly;
/// `nros locate` (cmake, `just`, shell) wraps it; the CLI builds the [`locate::Row`]
/// from its full index model and hands it here rather than walking the ladder
/// itself. Parsing the index has two readers (this crate's dependency-free
/// [`locate::row_from_index`] and the CLI's serde model); walking it has one.
///
/// Rungs, first match wins:
///
/// 1. an explicit argument;
/// 2. the row's `env` variable, re-rooted onto this checkout when it names
///    another one (issue 1280);
/// 3. the store, `<store>/sources/<name>/<version>` for a `location = "store"`
///    row;
/// 4. this checkout's copy at the row's `dest`.
///
/// Phase-484 W3 adds the project `[sources]` rung and the local-edit rung, and
/// keys the store path by `+<sha8>`. A miss is an [`locate::Refusal`] naming
/// `nros setup --source <name>`, never a guess.
#[doc(hidden)]
pub mod git_env;

pub mod locate {
    use std::path::{Path, PathBuf};

    /// One `[source.<name>]` row, as much of it as locating needs.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Row {
        pub name: String,
        pub version: String,
        pub env: Option<String>,
        /// Checkout-relative destination (`location = "workspace"`).
        pub dest: Option<String>,
        /// `location = "store"`.
        pub in_store: bool,
        /// The pinned commit (`ref`), when the row states one. A submodule
        /// row always does (RFC-0103 D5, gated by `check-source-refs`).
        pub git_ref: Option<String>,
        /// The row is a committed submodule (`submodule = "<path>"`): its
        /// store copy is keyed by `<version>+<sha8>` because a patched fork
        /// keeps upstream's version, and its checkout `dest` is where a
        /// contributor's EDIT lives (the local-edit rung).
        pub submodule: bool,
        /// `builds_in_place = true` (issue 1834): the tree's own build writes
        /// into it, so [`try_source`] does not watch the whole tree.
        pub builds_in_place: bool,
        /// A `[provided.<name>]` row (RFC-0144 D3): a resource nobody can
        /// provision, such as a vendor SDK's sysroot. Only the user states
        /// it, so the ladder stops after the project rung and its refusal
        /// names the ways to state it, never `nros setup`.
        pub provided: bool,
        /// `interop = "<why>"` (issue 2533): the pin is an INTEROP decision,
        /// not a convenience, so an override that replaces it is announced
        /// ([`interop_override`]) rather than taken silently.
        pub interop: Option<String>,
    }

    /// Which rung answered.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Rung {
        Arg,
        Env,
        /// The project's `[sources]` row (`system.toml`, project-relative).
        Project,
        /// A checkout submodule moved off its pin, or dirty — a contributor's
        /// edit in progress, which outranks the store (RFC-0103 D5).
        LocalEdit,
        Store,
        Checkout,
    }

    impl Rung {
        #[must_use]
        pub fn label(self) -> &'static str {
            match self {
                Rung::Arg => "arg",
                Rung::Env => "env",
                Rung::Project => "project",
                Rung::LocalEdit => "local-edit",
                Rung::Store => "store",
                Rung::Checkout => "checkout",
            }
        }
    }

    /// Everything outside the row that the ladder reads, gathered by the
    /// caller so the walk itself is a pure function (and testable as one).
    #[derive(Clone, Debug, Default)]
    pub struct Ctx {
        pub arg: Option<PathBuf>,
        /// The value of the row's `env` variable, if set and non-empty.
        pub env_value: Option<PathBuf>,
        /// The project's `[sources]` row for this source, already resolved
        /// against the project directory ([`project_source`]).
        pub project: Option<PathBuf>,
        /// The checkout this resolution runs in, if any.
        pub checkout: Option<PathBuf>,
        /// The store root (`crate::store::root()`).
        pub store: PathBuf,
        /// Why the checkout copy of a store row is a LOCAL EDIT (HEAD off the
        /// pin, or uncommitted changes), if it is — from [`checkout_edit`].
        /// `None` means "at the pin", "absent", or "not asked".
        pub checkout_edit: Option<String>,
    }

    /// One line of `--why`: the rung, and what it saw.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Step {
        pub rung: &'static str,
        pub saw: String,
        pub chosen: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Answer {
        pub path: PathBuf,
        pub rung: Rung,
        pub trace: Vec<Step>,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Refusal {
        pub name: String,
        pub trace: Vec<Step>,
        /// The row's `env`, for a provided row's remedy.
        pub env: Option<String>,
        /// The row is a provided one ([`Row::provided`]).
        pub provided: bool,
    }

    impl std::fmt::Display for Refusal {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            if self.provided {
                writeln!(
                    f,
                    "{}: not stated anywhere this build looks, and nros cannot provision it:",
                    self.name
                )?;
                for s in &self.trace {
                    writeln!(f, "  {:<10} {}", s.rung, s.saw)?;
                }
                write!(
                    f,
                    "state it in the project's system.toml (`[sources] {} = \"<dir>\"`)",
                    self.name
                )?;
                if let Some(env) = &self.env {
                    write!(f, ", or set ${env}")?;
                }
                return Ok(());
            }
            writeln!(
                f,
                "{}: not provisioned anywhere this build looks:",
                self.name
            )?;
            for s in &self.trace {
                writeln!(f, "  {:<10} {}", s.rung, s.saw)?;
            }
            write!(f, "run: nros setup --source {}", self.name)
        }
    }

    /// The store path of a `location = "store"` row — the derivation
    /// `nros setup` writes to (`sdk_store::source_dir`).
    ///
    /// A SUBMODULE row is keyed `<version>+<sha8>` (RFC-0103 D5): a patched
    /// fork keeps upstream's version, so the version alone would let two
    /// different trees share a directory. A clone row's `ref` is the upstream
    /// release its version names, so it keeps `<version>`.
    #[must_use]
    pub fn store_path(row: &Row, store: &Path) -> PathBuf {
        store.join("sources").join(&row.name).join(store_key(row))
    }

    /// The directory NAME under `sources/<name>/` — see [`store_path`].
    #[must_use]
    pub fn store_key(row: &Row) -> String {
        match (&row.git_ref, row.submodule) {
            (Some(r), true) => format!("{}+{}", row.version, &r[..r.len().min(8)]),
            _ => row.version.clone(),
        }
    }

    /// The pin a row states, for a person: `<version>` and, when the row
    /// names a commit, its first eight hex digits.
    #[must_use]
    pub fn pin_label(row: &Row) -> String {
        match &row.git_ref {
            Some(r) => format!("{} ({})", row.version, &r[..r.len().min(8)]),
            None => row.version.clone(),
        }
    }

    /// The trees that ARE the pin: the store copy of a store row, and the
    /// checkout copy unless [`checkout_edit`] says it moved off the pin.
    /// Canonical, so a caller compares them with a canonical answer.
    #[must_use]
    pub fn pinned_trees(row: &Row, ctx: &Ctx) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if row.in_store {
            out.push(crate::canonical(&store_path(row, &ctx.store)));
        }
        if let (Some(d), Some(c), None) = (&row.dest, &ctx.checkout, &ctx.checkout_edit) {
            out.push(crate::canonical(&c.join(d)));
        }
        out
    }

    /// Issue 2533 -- the line a build prints when an override replaces a
    /// tree pinned for INTEROP (`interop = "<why>"` on the row): the tree,
    /// the rung that answered with its path, and the pin it displaced. Issue
    /// 0500's rule: what a build used is read off a printed line, never
    /// inferred.
    ///
    /// `None` for a row with no `interop`, for the store and checkout rungs
    /// (they ARE the pin), and for an override that canonicalizes to one of
    /// the [`pinned_trees`] (a `-D` naming the checkout copy displaces
    /// nothing). A local edit is always announced: same path, other content.
    #[must_use]
    pub fn interop_override(row: &Row, ctx: &Ctx, answer: &Answer) -> Option<String> {
        let why = row.interop.as_deref()?;
        let at = crate::canonical(&answer.path);
        match answer.rung {
            Rung::Store | Rung::Checkout => return None,
            Rung::LocalEdit => {}
            Rung::Arg | Rung::Env | Rung::Project => {
                if pinned_trees(row, ctx).contains(&at) {
                    return None;
                }
            }
        }
        Some(format!(
            "{} source {} via {} (overrides the interop pin {}: {})",
            row.name,
            at.display(),
            answer.rung.label(),
            pin_label(row),
            why
        ))
    }

    /// Is the checkout copy of `row` a contributor's edit in progress?
    ///
    /// Asked only of a store-first submodule row whose checkout `dest` is
    /// populated. `Some(reason)` when its HEAD is not the row's `ref`, or it
    /// has uncommitted changes to tracked files; `None` when it is at the
    /// pin (then it is the same content as the store, which is preferred),
    /// absent, or not a git checkout. Uses git itself — never a model of
    /// git's on-disk layout (issue 1336).
    #[must_use]
    pub fn checkout_edit(row: &Row, checkout: Option<&Path>) -> Option<String> {
        if !(row.in_store && row.submodule) {
            return None;
        }
        let pin = row.git_ref.as_deref()?;
        let dir = checkout?.join(row.dest.as_deref()?);
        if !present(&dir) || !dir.join(".git").exists() {
            return None;
        }
        let git = |args: &[&str]| {
            crate::git_env::nros_git_command("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        let head = git(&["rev-parse", "HEAD"])?;
        if head != pin {
            return Some(format!(
                "{} is at {} (pin {})",
                dir.display(),
                &head[..head.len().min(8)],
                &pin[..pin.len().min(8)]
            ));
        }
        match git(&["status", "--porcelain", "--untracked-files=no"]) {
            Some(s) if !s.is_empty() => Some(format!("{} has uncommitted edits", dir.display())),
            _ => None,
        }
    }

    fn present(p: &Path) -> bool {
        // A checked-out tree, not an uninitialised submodule's empty dir.
        std::fs::read_dir(p).is_ok_and(|mut d| d.next().is_some())
    }

    /// The files whose change can move [`resolve`]'s answer for `row`, for a
    /// build system that resolved once and must know when to resolve again.
    ///
    /// Every path returned exists, so a build system can depend on it
    /// without re-running forever over a missing one. What a file cannot
    /// state is not here: the row's environment variable, and a checkout's
    /// UNCOMMITTED edits (which flip [`checkout_edit`] without moving any
    /// file git owns). A caller that must see those re-asks the ladder and
    /// compares the answer, as `nros build` does.
    ///
    /// - `project_dir`'s `system.toml` (the `[sources]` rung);
    /// - the store row directory `<store>/sources/<name>`, or its nearest
    ///   existing ancestor under the store, whose entries change when a store
    ///   copy is provisioned or removed;
    /// - for a submodule row, the checkout `dest` directory (initialised or
    ///   not) and git's own `HEAD` for it, plus the ref `HEAD` names and
    ///   `packed-refs`, so a commit on a checked-out branch counts too. Those
    ///   paths come from `git rev-parse --git-path`, never from a model of
    ///   git's layout.
    #[must_use]
    pub fn watch_inputs(row: &Row, ctx: &Ctx, project_dir: Option<&Path>) -> Vec<PathBuf> {
        // Issue 3019: a cmake configure registered only the index, so a store
        // copy appearing or a submodule moving off its pin changed the answer
        // and the build kept compiling the tree it located first.
        let mut out = Vec::new();
        let mut push = |p: PathBuf| {
            if p.exists() && !out.contains(&p) {
                out.push(p);
            }
        };
        if let Some(d) = project_dir {
            push(d.join("system.toml"));
        }
        if row.in_store {
            let mut p = ctx.store.join("sources").join(&row.name);
            while !p.exists() {
                match p.parent() {
                    Some(parent) if parent.starts_with(&ctx.store) => p = parent.to_path_buf(),
                    _ => break,
                }
            }
            push(p);
        }
        if let (true, Some(d), Some(c)) =
            (row.submodule, row.dest.as_deref(), ctx.checkout.as_ref())
        {
            let dir = c.join(d);
            // A tree whose own build writes into it would move its own
            // directory's entries on every build.
            if !row.builds_in_place {
                push(dir.clone());
            }
            if present(&dir) && dir.join(".git").exists() {
                let git = |args: &[&str]| {
                    crate::git_env::nros_git_command("git")
                        .arg("-C")
                        .arg(&dir)
                        .args(args)
                        .output()
                        .ok()
                        .filter(|o| o.status.success())
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                        .filter(|s| !s.is_empty())
                };
                let mut names = vec!["HEAD".to_string(), "packed-refs".to_string()];
                if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
                    names.push(r);
                }
                for n in &names {
                    if let Some(p) = git(&["rev-parse", "--path-format=absolute", "--git-path", n])
                    {
                        push(PathBuf::from(p));
                    }
                }
            }
        }
        out
    }

    /// Walk the ladder.
    pub fn resolve(row: &Row, ctx: &Ctx) -> Result<Answer, Refusal> {
        let mut trace = Vec::new();
        let take = |rung: Rung, path: PathBuf, saw: String, trace: &mut Vec<Step>| {
            trace.push(Step {
                rung: rung.label(),
                saw,
                chosen: true,
            });
            Answer {
                path,
                rung,
                trace: std::mem::take(trace),
            }
        };

        if let Some(a) = &ctx.arg {
            return Ok(take(
                Rung::Arg,
                a.clone(),
                a.display().to_string(),
                &mut trace,
            ));
        }
        trace.push(Step {
            rung: "arg",
            saw: "-".into(),
            chosen: false,
        });

        match (&row.env, &ctx.env_value) {
            (Some(var), Some(v)) => {
                let here = ctx.checkout.as_deref();
                let p = match here {
                    Some(h) => crate::reroot_foreign(v, h),
                    None => v.clone(),
                };
                let note = if &p == v {
                    format!("${var} = {}", v.display())
                } else {
                    format!("${var} = {} (re-rooted onto this checkout)", v.display())
                };
                return Ok(take(Rung::Env, p, note, &mut trace));
            }
            (Some(var), None) => trace.push(Step {
                rung: "env",
                saw: format!("${var} unset"),
                chosen: false,
            }),
            (None, _) => trace.push(Step {
                rung: "env",
                saw: "no env override declared for this row".into(),
                chosen: false,
            }),
        }

        match &ctx.project {
            Some(p) => {
                let saw = format!("[sources] {} = {}", row.name, p.display());
                return Ok(take(Rung::Project, p.clone(), saw, &mut trace));
            }
            None => trace.push(Step {
                rung: "project",
                saw: "no [sources] row in the project's system.toml".into(),
                chosen: false,
            }),
        }

        if row.provided {
            return Err(Refusal {
                name: row.name.clone(),
                trace,
                env: row.env.clone(),
                provided: true,
            });
        }

        if let (Some(why), Some(d), Some(c)) = (&ctx.checkout_edit, &row.dest, &ctx.checkout) {
            return Ok(take(Rung::LocalEdit, c.join(d), why.clone(), &mut trace));
        }
        if row.in_store && row.submodule {
            trace.push(Step {
                rung: "local-edit",
                saw: "checkout copy absent or at the pin".into(),
                chosen: false,
            });
        }

        if row.in_store {
            let p = store_path(row, &ctx.store);
            if present(&p) {
                let saw = format!("{} (pin {})", p.display(), store_key(row));
                return Ok(take(Rung::Store, p, saw, &mut trace));
            }
            trace.push(Step {
                rung: "store",
                saw: format!("{} absent", p.display()),
                chosen: false,
            });
        } else {
            trace.push(Step {
                rung: "store",
                saw: "row is a checkout source (location = \"workspace\")".into(),
                chosen: false,
            });
        }

        match (&row.dest, &ctx.checkout) {
            (Some(d), Some(c)) => {
                let p = c.join(d);
                if present(&p) {
                    let saw = p.display().to_string();
                    return Ok(take(Rung::Checkout, p, saw, &mut trace));
                }
                trace.push(Step {
                    rung: "checkout",
                    saw: format!("{} not initialised", p.display()),
                    chosen: false,
                });
            }
            (Some(_), None) => trace.push(Step {
                rung: "checkout",
                saw: "not inside a nano-ros checkout".into(),
                chosen: false,
            }),
            (None, _) => trace.push(Step {
                rung: "checkout",
                saw: "row has no checkout dest".into(),
                chosen: false,
            }),
        }
        Err(Refusal {
            name: row.name.clone(),
            trace,
            env: row.env.clone(),
            provided: false,
        })
    }

    /// The project's `[sources] <name> = "<path>"`, resolved against the
    /// directory holding `system.toml` (RFC-0103 D3 rung 3). `None` when the
    /// project has no such row. Same dependency-free `key = "value"` reader as
    /// [`row_from_index`]; a quoted key (`"zenoh-pico" = …`) is accepted too.
    #[must_use]
    pub fn project_source(project_dir: &Path, name: &str) -> Option<PathBuf> {
        project_entry(project_dir, "sources", name)
    }

    /// `[<table>] <name> = "<path>"` from the project's `system.toml`,
    /// resolved against its directory — the reader behind [`project_source`]
    /// and the `[tools]` rung `nros sdk-path` asks.
    #[must_use]
    pub fn project_entry(project_dir: &Path, table: &str, name: &str) -> Option<PathBuf> {
        // Issue 2587 -- the file's OWN text, deliberately: `[sources]` and
        // `[tools]` are this machine's paths, which an included fragment may
        // not set (`nros_system_include` refuses it), so the expansion could
        // add nothing here, and this crate stays free of a TOML parser.
        let text = std::fs::read_to_string(project_dir.join("system.toml")).ok()?;
        let header = format!("[{table}]");
        let mut inside = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                inside = line == header;
                continue;
            }
            if !inside {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            if k.trim().trim_matches('"') != name {
                continue;
            }
            let v = v.trim().strip_prefix('"')?.split('"').next()?;
            let p = Path::new(v);
            return Some(if p.is_absolute() {
                p.to_path_buf()
            } else {
                project_dir.join(p)
            });
        }
        None
    }

    /// `[source.<name>]` read from index text — the dependency-free reader
    /// build scripts use (simple `key = "value"` lines only, which is every
    /// field locating needs).
    #[must_use]
    pub fn row_from_index(text: &str, name: &str) -> Option<Row> {
        let header = format!("[source.{name}]");
        let mut inside = false;
        let mut row = Row {
            name: name.to_string(),
            ..Row::default()
        };
        let mut found = false;
        for line in text.lines() {
            let line = line.trim();
            if line == header {
                inside = true;
                found = true;
                continue;
            }
            if line.starts_with('[') {
                if inside {
                    break;
                }
                continue;
            }
            if !inside {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim();
            if k.trim() == "builds_in_place" {
                row.builds_in_place = v.split('#').next().map(str::trim) == Some("true");
                continue;
            }
            let Some(v) = v.strip_prefix('"').and_then(|v| v.split('"').next()) else {
                continue;
            };
            match k.trim() {
                "version" => row.version = v.to_string(),
                "env" => row.env = Some(v.to_string()),
                "dest" => row.dest = Some(v.to_string()),
                "location" => row.in_store = v == "store",
                "ref" => row.git_ref = Some(v.to_string()),
                "submodule" => row.submodule = true,
                "interop" => row.interop = Some(v.to_string()),
                _ => {}
            }
        }
        found.then_some(row)
    }

    /// Locate `name` from a build script: the index beside the crate being
    /// compiled (RFC-0103 D6-M), the environment, this checkout, the store.
    /// `Err` carries the refusal text (every rung and what it saw) — for a
    /// caller that skips or reports rather than panics.
    pub fn try_source(name: &str) -> Result<PathBuf, String> {
        let root = crate::try_repo_root()
            .ok_or_else(|| format!("{name}: no nano-ros root above CARGO_MANIFEST_DIR"))?;
        let index = root.join("nros-sdk-index.toml");
        println!("cargo:rerun-if-changed={}", index.display());
        let text = std::fs::read_to_string(&index)
            .map_err(|e| format!("nros-build-paths: read {}: {e}", index.display()))?;
        let row = row_from_index(&text, name).ok_or_else(|| {
            format!(
                "nros-build-paths: no [source.{name}] in {}",
                index.display()
            )
        })?;
        // The env value goes through `env_path` (re-root + canonical spelling),
        // and the build script watches the ANSWER's content, never the
        // variable as text — issue 0491: one directory has three spellings
        // here, and `rerun-if-env-changed` on a path fingerprints the spelling.
        let checkout_edit = checkout_edit(&row, Some(&root));
        // Rung 3: the project the generated cargo config names
        // (`NROS_WORKSPACE_ROOT`, a `relative = true` row). Its `system.toml`
        // is watched by CONTENT, never the variable (issue 0491).
        let project = crate::env_path("NROS_WORKSPACE_ROOT").and_then(|dir| {
            let toml = dir.join("system.toml");
            if toml.is_file() {
                println!("cargo:rerun-if-changed={}", toml.display());
            }
            project_source(&dir, name)
        });
        let ctx = Ctx {
            arg: None,
            env_value: row.env.as_deref().and_then(crate::env_path),
            project,
            checkout: Some(root),
            store: crate::store::root(),
            checkout_edit,
        };
        match resolve(&row, &ctx) {
            Ok(a) => {
                // Issue 2533 -- an override of an interop pin names itself,
                // the rung and the pin it displaced.
                let interop = interop_override(&row, &ctx, &a);
                if let Some(line) = &interop {
                    println!("cargo:warning=nano-ros: {line}");
                }
                // A contributor's edit outranks the store, and the build says
                // so: building the edit is right, building it unannounced
                // makes "why does my image differ" unanswerable.
                // GitHub #6100 -- and so does a project's `[sources]` row: the
                // project rung is how an installed SDK's user patches a
                // vendored tree, and that build must say whose tree it is.
                if matches!(a.rung, Rung::LocalEdit | Rung::Project) && interop.is_none() {
                    if let Some(s) = a.trace.last() {
                        println!("cargo:warning={name}: {} — {}", s.rung, s.saw);
                    }
                }
                // Issue 1834 — a tree its own build writes into is not watched
                // whole (see `watch_path`: cargo takes the newest mtime under
                // the path); its callers watch the files they read.
                let path = crate::canonical(&a.path);
                if row.builds_in_place {
                    Ok(path)
                } else {
                    Ok(crate::watch_path(&path))
                }
            }
            Err(r) => {
                // Watch what an absent copy would become, so provisioning it
                // re-runs the script (issue 1586's shape).
                if let (Some(d), Some(c)) = (&row.dest, &ctx.checkout) {
                    crate::watch_skip_cause(&c.join(d));
                }
                Err(r.to_string())
            }
        }
    }

    /// [`try_source`], panicking with the refusal — the right failure in a
    /// build script that cannot proceed without the tree.
    #[must_use]
    pub fn source(name: &str) -> PathBuf {
        try_source(name).unwrap_or_else(|e| panic!("{e}"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const INDEX: &str = "\
[source.zenoh-pico]
env = \"ZENOH_PICO_DIR\"
version = \"1.7.2\"
dest = \"packages/rmw/zenoh/zpico-sys/zenoh-pico\"

[source.rosidl]
version = \"humble-5621b26\"
location = \"store\"
";

        fn tmp(tag: &str) -> PathBuf {
            let d = std::env::temp_dir().join(format!("nros-locate-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            d
        }

        fn fill(p: &Path) {
            std::fs::create_dir_all(p).unwrap();
            std::fs::write(p.join("x"), "").unwrap();
        }

        #[test]
        fn rows_parse_with_and_without_env() {
            let z = row_from_index(INDEX, "zenoh-pico").unwrap();
            assert_eq!(z.env.as_deref(), Some("ZENOH_PICO_DIR"));
            assert!(!z.in_store);
            let r = row_from_index(INDEX, "rosidl").unwrap();
            assert!(r.in_store && r.env.is_none());
            assert!(row_from_index(INDEX, "nope").is_none());
        }

        // Issue 2533.
        #[test]
        fn an_override_of_an_interop_pin_is_announced_and_the_pin_itself_is_not() {
            let t = tmp("interop");
            let checkout = t.join("co");
            let pinned = checkout.join("third-party/dds/cyclonedds");
            fill(&pinned);
            let other = t.join("my-cyclone");
            fill(&other);
            let idx = "[source.cyclonedds-src]\nenv = \"CYCLONEDDS_SOURCE_DIR\"\nversion = \"0.10.5-nros1\"\ndest = \"third-party/dds/cyclonedds\"\nref = \"05b3c9eda50a389c\"\ninterop = \"follows the Cyclone ROS ships\"\n";
            let row = row_from_index(idx, "cyclonedds-src").unwrap();
            assert_eq!(
                row.interop.as_deref(),
                Some("follows the Cyclone ROS ships")
            );
            let ctx = |env: Option<&Path>, arg: Option<&Path>| Ctx {
                arg: arg.map(Path::to_path_buf),
                env_value: env.map(Path::to_path_buf),
                checkout: Some(checkout.clone()),
                store: t.join("s"),
                ..Ctx::default()
            };
            let note = |c: &Ctx| interop_override(&row, c, &resolve(&row, c).unwrap());

            // Another tree through the env rung or an argument: announced,
            // naming the tree, the rung and the pin.
            let c = ctx(Some(&other), None);
            let line = note(&c).expect("an env override is announced");
            assert_eq!(
                line,
                format!(
                    "cyclonedds-src source {} via env (overrides the interop pin \
                     0.10.5-nros1 (05b3c9ed): follows the Cyclone ROS ships)",
                    crate::canonical(&other).display()
                )
            );
            assert!(
                note(&ctx(None, Some(&other)))
                    .unwrap()
                    .contains(" via arg ")
            );

            // The pinned tree itself, by any spelling: silent.
            assert_eq!(note(&ctx(None, None)), None, "the checkout rung is the pin");
            assert_eq!(note(&ctx(Some(&pinned), None)), None);
            let dotted = checkout.join("third-party/dds/../dds/cyclonedds");
            assert_eq!(note(&ctx(None, Some(&dotted))), None);

            // A row whose pin is not an interop decision: silent.
            let plain = Row {
                interop: None,
                ..row.clone()
            };
            let c = ctx(Some(&other), None);
            assert_eq!(
                interop_override(&plain, &c, &resolve(&plain, &c).unwrap()),
                None
            );
            let _ = std::fs::remove_dir_all(&t);
        }

        #[test]
        fn builds_in_place_is_a_bare_bool() {
            let idx = "[source.nuttx-kernel]\nversion = \"12\"\nbuilds_in_place = true # in place\n\n[source.lwip]\nversion = \"2\"\nbuilds_in_place = false\n";
            assert!(row_from_index(idx, "nuttx-kernel").unwrap().builds_in_place);
            assert!(!row_from_index(idx, "lwip").unwrap().builds_in_place);
            assert!(!row_from_index(INDEX, "zenoh-pico").unwrap().builds_in_place);
        }

        #[test]
        fn env_beats_checkout_and_the_trace_says_why() {
            let t = tmp("env");
            let checkout = t.join("co");
            fill(&checkout.join("packages/rmw/zenoh/zpico-sys/zenoh-pico"));
            let row = row_from_index(INDEX, "zenoh-pico").unwrap();
            let ctx = Ctx {
                env_value: Some(t.join("vendor")),
                checkout: Some(checkout),
                store: t.join("store"),
                ..Ctx::default()
            };
            let a = resolve(&row, &ctx).unwrap();
            assert_eq!(a.rung, Rung::Env);
            assert_eq!(a.trace.last().unwrap().rung, "env");
        }

        #[test]
        fn a_workspace_row_falls_to_the_checkout() {
            let t = tmp("co");
            let checkout = t.join("co");
            let d = checkout.join("packages/rmw/zenoh/zpico-sys/zenoh-pico");
            fill(&d);
            let row = row_from_index(INDEX, "zenoh-pico").unwrap();
            let ctx = Ctx {
                checkout: Some(checkout),
                store: t.join("s"),
                ..Ctx::default()
            };
            let a = resolve(&row, &ctx).unwrap();
            assert_eq!((a.rung, a.path), (Rung::Checkout, d));
        }

        #[test]
        fn a_store_row_is_found_in_the_store_and_refused_when_absent() {
            let t = tmp("store");
            let row = row_from_index(INDEX, "rosidl").unwrap();
            let ctx = Ctx {
                store: t.join("s"),
                ..Ctx::default()
            };
            let r = resolve(&row, &ctx).unwrap_err();
            assert!(r.to_string().contains("nros setup --source rosidl"), "{r}");
            fill(&store_path(&row, &ctx.store));
            assert_eq!(resolve(&row, &ctx).unwrap().rung, Rung::Store);
        }

        // RFC-0144 D3.
        #[test]
        fn a_provided_row_stops_at_the_project_and_names_how_to_state_it() {
            let t = tmp("provided");
            let checkout = t.join("co");
            fill(&checkout.join("vendor/sysroot"));
            let row = Row {
                name: "sysroot-x".into(),
                env: Some("NROS_SYSROOT_X".into()),
                dest: Some("vendor/sysroot".into()),
                provided: true,
                ..Row::default()
            };
            let ctx = Ctx {
                checkout: Some(checkout),
                store: t.join("s"),
                ..Ctx::default()
            };
            // Neither the store nor a checkout copy is a rung for it.
            let r = resolve(&row, &ctx).unwrap_err();
            let text = r.to_string();
            assert!(
                text.contains("[sources] sysroot-x") && text.contains("$NROS_SYSROOT_X"),
                "{text}"
            );
            assert!(!text.contains("nros setup"), "{text}");
            assert!(
                r.trace
                    .iter()
                    .all(|s| s.rung != "store" && s.rung != "checkout"),
                "{r:?}"
            );
            // The user's statement answers, env or project.
            let ctx = Ctx {
                project: Some(t.join("mine")),
                ..ctx
            };
            assert_eq!(resolve(&row, &ctx).unwrap().rung, Rung::Project);
            let ctx = Ctx {
                env_value: Some(t.join("env")),
                ..ctx
            };
            assert_eq!(resolve(&row, &ctx).unwrap().rung, Rung::Env);
        }

        const SUB: &str = "\
[source.zp]
version = \"1.7.2\"
location = \"store\"
dest = \"third-party/zp\"
submodule = \"third-party/zp\"
ref = \"0123456789abcdef0123456789abcdef01234567\"
";

        #[test]
        fn a_submodule_store_row_is_keyed_by_version_and_sha8() {
            let row = row_from_index(SUB, "zp").unwrap();
            assert!(row.submodule && row.in_store);
            assert_eq!(store_key(&row), "1.7.2+01234567");
            // A clone row keeps the bare version.
            assert_eq!(
                store_key(&row_from_index(INDEX, "rosidl").unwrap()),
                "humble-5621b26"
            );
        }

        #[test]
        fn watch_inputs_name_what_can_move_the_answer() {
            // Issue 3019.
            let t = tmp("watch");
            let checkout = t.join("co");
            let d = checkout.join("third-party/zp");
            fill(&d);
            let git = |args: &[&str]| {
                let ok = crate::git_env::nros_git_command("git")
                    .arg("-C")
                    .arg(&d)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success();
                assert!(ok, "git {args:?}");
            };
            git(&["init", "-q", "-b", "nano-ros"]);
            git(&["-c", "user.name=t", "-c", "user.email=t@t", "add", "x"]);
            git(&[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-m",
                "x",
            ]);
            let project = t.join("proj");
            std::fs::create_dir_all(&project).unwrap();
            std::fs::write(project.join("system.toml"), "").unwrap();
            let row = row_from_index(SUB, "zp").unwrap();
            let ctx = Ctx {
                checkout: Some(checkout),
                store: t.join("s"),
                ..Ctx::default()
            };
            std::fs::create_dir_all(&ctx.store).unwrap();

            let w = watch_inputs(&row, &ctx, Some(&project));
            assert!(w.contains(&project.join("system.toml")), "{w:?}");
            // No `sources/zp` yet: the nearest existing ancestor under the
            // store, whose entries change when the row's directory appears.
            assert!(w.contains(&ctx.store), "{w:?}");
            assert!(w.contains(&d), "{w:?}");
            let gd = d.join(".git");
            assert!(w.contains(&gd.join("HEAD")), "{w:?}");
            assert!(w.contains(&gd.join("refs/heads/nano-ros")), "{w:?}");
            assert!(w.iter().all(|p| p.exists()), "{w:?}");

            let row_dir = ctx.store.join("sources/zp");
            std::fs::create_dir_all(&row_dir).unwrap();
            let w = watch_inputs(&row, &ctx, None);
            assert!(w.contains(&row_dir) && !w.contains(&ctx.store), "{w:?}");

            // A tree whose build writes into it is not watched as a directory.
            let inplace = Row {
                builds_in_place: true,
                ..row.clone()
            };
            assert!(!watch_inputs(&inplace, &ctx, None).contains(&d));
            let _ = std::fs::remove_dir_all(&t);
        }

        #[test]
        fn the_store_beats_a_checkout_at_the_pin_and_a_local_edit_beats_the_store() {
            let t = tmp("edit");
            let checkout = t.join("co");
            let d = checkout.join("third-party/zp");
            fill(&d);
            let row = row_from_index(SUB, "zp").unwrap();
            let mut ctx = Ctx {
                checkout: Some(checkout),
                store: t.join("s"),
                ..Ctx::default()
            };
            // No store copy yet: the checkout answers, as today.
            assert_eq!(resolve(&row, &ctx).unwrap().rung, Rung::Checkout);
            fill(&store_path(&row, &ctx.store));
            assert_eq!(resolve(&row, &ctx).unwrap().rung, Rung::Store);
            ctx.checkout_edit = Some("edited".into());
            let a = resolve(&row, &ctx).unwrap();
            assert_eq!((a.rung, a.path), (Rung::LocalEdit, d));
        }

        #[test]
        fn a_project_sources_row_beats_a_local_edit_and_the_store_but_not_env() {
            let t = tmp("project");
            let proj = t.join("proj");
            std::fs::create_dir_all(&proj).unwrap();
            std::fs::write(
                proj.join("system.toml"),
                "[system]\nname = \"x\"\n\n[sources]\n\"zp\" = \"vendor/zp\"\nother = \"/abs/o\"\n",
            )
            .unwrap();
            assert_eq!(project_source(&proj, "zp"), Some(proj.join("vendor/zp")));
            assert_eq!(
                project_source(&proj, "other"),
                Some(PathBuf::from("/abs/o"))
            );
            assert_eq!(project_source(&proj, "nope"), None);

            let row = row_from_index(SUB, "zp").unwrap();
            let mut ctx = Ctx {
                project: project_source(&proj, "zp"),
                checkout_edit: Some("edited".into()),
                store: t.join("s"),
                ..Ctx::default()
            };
            fill(&store_path(&row, &ctx.store));
            assert_eq!(resolve(&row, &ctx).unwrap().rung, Rung::Project);
            ctx.env_value = Some(t.join("envtree"));
            let mut with_env = row.clone();
            with_env.env = Some("ZP_DIR".into());
            assert_eq!(resolve(&with_env, &ctx).unwrap().rung, Rung::Env);
        }

        #[test]
        fn checkout_edit_asks_git_for_head_and_dirt() {
            let t = tmp("git");
            let co = t.join("co");
            let d = co.join("third-party/zp");
            std::fs::create_dir_all(&d).unwrap();
            let sh = |cmd: &str| {
                let mut c = std::process::Command::new("sh");
                crate::git_env::nros_clear_inherited_git_env(&mut c);
                let ok = c
                    .args(["-c", cmd])
                    .current_dir(&d)
                    .status()
                    .unwrap()
                    .success();
                assert!(ok, "{cmd}");
            };
            sh("git init -q . && echo a > f && git add f && \
                git -c user.name=t -c user.email=t@t commit -qm one");
            let head = String::from_utf8(
                crate::git_env::nros_git_command("git")
                    .args(["-C", d.to_str().unwrap(), "rev-parse", "HEAD"])
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
            .trim()
            .to_string();
            let mut row = row_from_index(SUB, "zp").unwrap();
            // Off the pin.
            assert!(
                checkout_edit(&row, Some(&co))
                    .unwrap()
                    .contains("pin 01234567")
            );
            // At the pin, clean: not an edit.
            row.git_ref = Some(head);
            assert_eq!(checkout_edit(&row, Some(&co)), None);
            // At the pin, dirty: an edit.
            sh("echo b > f");
            assert!(
                checkout_edit(&row, Some(&co))
                    .unwrap()
                    .contains("uncommitted")
            );
            // A workspace row is never asked.
            row.in_store = false;
            assert_eq!(checkout_edit(&row, Some(&co)), None);
        }

        #[test]
        fn an_uninitialised_submodule_dir_is_not_a_copy() {
            let t = tmp("empty");
            let checkout = t.join("co");
            std::fs::create_dir_all(checkout.join("packages/rmw/zenoh/zpico-sys/zenoh-pico"))
                .unwrap();
            let row = row_from_index(INDEX, "zenoh-pico").unwrap();
            let ctx = Ctx {
                checkout: Some(checkout),
                store: t.join("s"),
                ..Ctx::default()
            };
            let r = resolve(&row, &ctx).unwrap_err();
            assert!(r.to_string().contains("not initialised"), "{r}");
        }
    }
}

/// The riscv64 bare-metal toolchain, resolved rather than spelled — issue 0657.
///
/// `[board.rv-virt-threadx]` provisions xPack's `riscv-none-elf-gcc`, and
/// it is what `nros setup` installs on every supported host. The build scripts
/// spelled the compiler `riscv64-unknown-elf-*` (Ubuntu's package), so a host
/// provisioned entirely by `nros setup` could not build this platform at all.
///
/// The shell twin is `scripts/build/riscv64-toolchain.sh` and the cmake twin is
/// in `cmake/toolchain/NanoRosCrossToolchain.cmake`; all three read the same
/// order, and so does `nros locate tool riscv-none-elf-gcc`. First is the
/// index row's `env`, `RISCV_NONE_ELF_GCC_DIR`: an install ROOT searched as
/// `<root>/bin/<triple>-gcc` over the four triples (phase-581 W17). The retired
/// `NROS_RISCV64_PREFIX` is refused naming it. Three spellings exist because
/// the three build systems cannot call each other — not because the rule
/// differs.
pub mod riscv64 {
    use std::path::PathBuf;

    /// Candidate prefixes, most portable first. `riscv-none-elf` leads because
    /// it is the one the SDK index pins and provisioning installs.
    const CANDIDATES: &[&str] = &[
        "riscv-none-elf",
        "riscv64-unknown-elf",
        "riscv64-none-elf",
        "riscv64-elf",
    ];

    fn sdk_store() -> PathBuf {
        crate::store::root().join("sdk")
    }

    /// The `[tool.riscv-none-elf-gcc]` row's `env` (phase-581 W17).
    pub const ROOT_ENV: &str = "RISCV_NONE_ELF_GCC_DIR";
    /// Its retired override, a PREFIX only the build side read.
    pub const RETIRED_ENV: &str = "NROS_RISCV64_PREFIX";

    /// The refusal of [`RETIRED_ENV`], naming [`ROOT_ENV`] and how a prefix
    /// converts. Pure, so it is unit-tested.
    pub fn retired_message(prefix: &str) -> String {
        let root = std::path::Path::new(prefix)
            .parent()
            .and_then(|bin| bin.parent())
            .map(|r| r.display().to_string())
            .unwrap_or_else(|| "<the directory holding bin/>".into());
        format!(
            "{RETIRED_ENV} is retired: set {ROOT_ENV} to the install ROOT, the \
             directory holding bin/. For {RETIRED_ENV}={prefix} that is {ROOT_ENV}={root}"
        )
    }

    /// `<root>/bin/<triple>-<suffix>` for the first candidate triple whose
    /// `gcc` is there. Pure over the filesystem, so it is unit-tested.
    pub fn in_root(root: &std::path::Path, suffix: &str) -> Option<PathBuf> {
        let bin = root.join("bin");
        CANDIDATES
            .iter()
            .find(|t| bin.join(format!("{t}-gcc")).is_file())
            .map(|t| bin.join(format!("{t}-{suffix}")))
    }

    /// The env rung: refuses the retired override, then answers [`ROOT_ENV`].
    /// A root that holds no candidate is refused too, never fallen through: the
    /// user named a toolchain, and building with another would hide that.
    fn env_rung(suffix: &str) -> Option<String> {
        // Literal names at the read, so the config-reads gate sees them.
        if let Ok(prefix) = std::env::var("NROS_RISCV64_PREFIX")
            && !prefix.is_empty()
        {
            panic!("{}", retired_message(&prefix));
        }
        let root = std::env::var("RISCV_NONE_ELF_GCC_DIR")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)?;
        match in_root(&root, suffix) {
            Some(p) => Some(p.to_string_lossy().into_owned()),
            None => panic!(
                "{ROOT_ENV}={} holds none of {} under bin/",
                root.display(),
                CANDIDATES
                    .iter()
                    .map(|t| format!("{t}-gcc"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// The store's `riscv-none-elf-gcc` at the PINNED version, if provisioned.
    ///
    /// CONSTRUCTED as `<store>/riscv-none-elf-gcc/<pin>/bin`, never found by
    /// listing the store (issue 1546). This used to take the newest version
    /// present, citing issue 0500 — but the store is shared between checkouts,
    /// so "newest" let a sibling checkout's newer install shadow this tree's
    /// pin, which is 0500 with the sign flipped. Other versions are never used;
    /// when only others are present, a `cargo:warning` names them.
    fn store_bin() -> Option<PathBuf> {
        const TOOL: &str = "riscv-none-elf-gcc";
        let dir = sdk_store().join(TOOL);
        let pin = super::sdk_pinned_version(TOOL)?;
        let bin = dir.join(&pin).join("bin");
        if bin.join(TOOL).is_file() {
            return Some(bin);
        }
        // Name what IS there, for a human — nothing is chosen from it, which is
        // why it is not sorted.
        let others: Vec<String> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()) && *v != pin)
            .collect();
        if !others.is_empty() {
            println!(
                "cargo:warning=the SDK store has {TOOL} {} but NOT the pinned {pin} — not used \
                 (only <store>/{TOOL}/<pin> counts). Provision the pin: \
                 nros setup --tool {TOOL}",
                others.join(", ")
            );
        }
        None
    }

    /// `<prefix>-<suffix>` as an absolute path when the toolchain came from the
    /// SDK store, a bare name when it came from `PATH`, `None` when there is no
    /// toolchain at all — the caller decides whether that is a skip or an error,
    /// and this function never guesses on its behalf.
    pub fn tool(suffix: &str) -> Option<String> {
        if let Some(p) = env_rung(suffix) {
            return Some(p);
        }
        if let Some(bin) = store_bin() {
            let p = bin.join(format!("riscv-none-elf-{suffix}"));
            if p.is_file() {
                return Some(p.to_string_lossy().into_owned());
            }
        }
        CANDIDATES
            .iter()
            .map(|p| format!("{p}-{suffix}"))
            .find(|name| which_on_path(name))
    }

    /// `tool()`, or the historical spelling so a caller that cannot skip still
    /// produces the old error message rather than a confusing empty one.
    pub fn tool_or_legacy(suffix: &str) -> String {
        tool(suffix).unwrap_or_else(|| format!("riscv64-unknown-elf-{suffix}"))
    }

    fn which_on_path(name: &str) -> bool {
        std::env::var_os("PATH")
            .map(|paths| {
                std::env::split_paths(&paths).any(|dir| {
                    let p = dir.join(name);
                    p.is_file()
                })
            })
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod riscv64_tests {
    use super::riscv64::*;

    #[test]
    fn a_retired_prefix_converts_to_its_install_root() {
        let m = retired_message("/opt/x/bin/riscv64-unknown-elf");
        assert!(m.contains("RISCV_NONE_ELF_GCC_DIR=/opt/x"), "{m}");
        assert!(m.contains("NROS_RISCV64_PREFIX is retired"), "{m}");
    }

    #[test]
    fn an_install_root_is_searched_over_every_triple() {
        let root = std::env::temp_dir().join(format!("nros-w17-rv-{}", std::process::id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        assert_eq!(in_root(&root, "gcc"), None);
        std::fs::write(bin.join("riscv64-unknown-elf-gcc"), "").unwrap();
        assert_eq!(
            in_root(&root, "ar"),
            Some(bin.join("riscv64-unknown-elf-ar"))
        );
        // The pinned triple wins when both are there.
        std::fs::write(bin.join("riscv-none-elf-gcc"), "").unwrap();
        assert_eq!(in_root(&root, "gcc"), Some(bin.join("riscv-none-elf-gcc")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// Issue 1280 — the rule, exercised on real directories.
///
/// Real directories because the rule is a filesystem question: the marker file
/// has to be *there* for a path to be attributed to a checkout, and a test that
/// stubs that away would pass against an implementation that never looks.
///
/// No `tempfile`: this crate has no dev-dependencies and adding one would move
/// `Cargo.lock` for a test helper (issues 0359/0378 — a lock moves when a dev
/// means it). The scratch tree is a few lines.
#[cfg(test)]
mod reroot_tests {
    use super::*;
    use std::path::Path;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "nros-1280-{tag}-{}-{:?}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// A directory that answers "yes" to [`checkout_root_of`].
        fn checkout(&self, name: &str) -> PathBuf {
            let root = self.0.join(name);
            let marker = root.join(CHECKOUT_MARKER);
            std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
            std::fs::write(&marker, "[package]\nname = \"nros-core\"\n").unwrap();
            root
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// #6202 — a board crate in the user's repository finds the nano-ros
    /// tree through the variable `nros build` sets, not by walking up.
    #[test]
    fn a_crate_outside_any_checkout_takes_the_named_tree() {
        let s = Scratch::new("oot");
        let sdk = s.checkout("sdk");
        let board = s.0.join("user/boards/nros-board-x");
        std::fs::create_dir_all(&board).unwrap();
        assert_eq!(root_from(&board, Some(&sdk)), Some(sdk));
        assert_eq!(root_from(&board, None), None);
    }

    /// The walk goes first: a crate inside a checkout keeps its own checkout
    /// even when the variable names another tree.
    #[test]
    fn a_crate_inside_a_checkout_keeps_its_own_checkout() {
        let s = Scratch::new("inside");
        let here = s.checkout("here");
        let other = s.checkout("other");
        let krate = here.join("packages/boards/nros-board-x");
        std::fs::create_dir_all(&krate).unwrap();
        assert_eq!(root_from(&krate, Some(&other)), Some(here));
    }

    /// A variable naming something that is not a nano-ros tree is no answer.
    #[test]
    fn a_named_dir_without_the_marker_is_refused() {
        let s = Scratch::new("nomarker");
        let board = s.0.join("user/boards/nros-board-x");
        std::fs::create_dir_all(&board).unwrap();
        assert_eq!(root_from(&board, Some(&s.0.join("user"))), None);
    }

    /// The bug: an inherited SDK path from ANOTHER checkout is re-rooted here,
    /// sub-path intact. This is the FreeRTOS-source case from the issue's
    /// acceptance — the edit in the worktree is what must get compiled.
    #[test]
    fn a_path_in_another_checkout_is_rerooted_onto_this_one() {
        let s = Scratch::new("foreign");
        let main = s.checkout("main");
        let worktree = s.checkout("worktree");

        let inherited = main.join("packages/platform/nros-platform-freertos/src");
        assert_eq!(
            reroot_foreign(&inherited, &worktree),
            worktree.join("packages/platform/nros-platform-freertos/src")
        );

        // It does not need to EXIST to be attributed — an unprovisioned SDK
        // directory is still that checkout's.
        let sdk = main.join("third-party/nuttx/nuttx");
        assert!(!sdk.exists());
        assert_eq!(
            reroot_foreign(&sdk, &worktree),
            worktree.join("third-party/nuttx/nuttx")
        );

        // The checkout ROOT itself (`NROS_REPO_DIR`), with an empty sub-path.
        assert_eq!(reroot_foreign(&main, &worktree), worktree);
    }

    /// The reason env-first exists, and the row the fix must not regress: a
    /// path OUTSIDE any nano-ros checkout is a real out-of-tree SDK. Kept.
    #[test]
    fn a_path_outside_any_checkout_is_kept() {
        let s = Scratch::new("outside");
        let worktree = s.checkout("worktree");
        let vendor = s.0.join("opt/vendor/nuttx");
        std::fs::create_dir_all(&vendor).unwrap();

        assert_eq!(reroot_foreign(&vendor, &worktree), vendor);
        assert_eq!(checkout_root_of(&vendor), None);
    }

    /// Our own checkout is not foreign to itself — including when it is reached
    /// through a symlinked parent, which is two names for one tree (issue 0375)
    /// rather than two trees.
    #[test]
    fn this_checkout_is_never_foreign_to_itself() {
        let s = Scratch::new("self");
        let here = s.checkout("here");
        let inside = here.join("third-party/freertos/kernel");
        assert_eq!(reroot_foreign(&inside, &here), inside);

        #[cfg(unix)]
        {
            let alias = s.0.join("alias");
            std::os::unix::fs::symlink(&here, &alias).unwrap();
            // Same tree, second spelling: comparing the strings would call it
            // foreign and re-root a path onto itself through the alias.
            assert_eq!(reroot_foreign(&alias.join("third-party"), &here), {
                alias.join("third-party")
            });
        }
    }

    /// A relative value cannot have been inherited from another checkout — it
    /// resolves against the caller's own cwd — so it is never attributed.
    #[test]
    fn a_relative_path_is_not_attributed_to_any_checkout() {
        assert_eq!(checkout_root_of(Path::new("third-party/nuttx")), None);
    }

    /// phase-471 W6 — the list form's own question: an empty element is not a
    /// path. `PathBuf::from("")` as a `-I` argument names the build script's
    /// CWD, so a trailing or doubled `:` would put the board crate's manifest
    /// dir on the include path.
    #[test]
    fn an_empty_list_element_is_dropped_not_turned_into_the_cwd() {
        assert_eq!(split_list("", ':').collect::<Vec<_>>(), Vec::<&str>::new());
        assert_eq!(split_list(":", ':').collect::<Vec<_>>(), Vec::<&str>::new());
        assert_eq!(split_list("a::b:", ':').collect::<Vec<_>>(), vec!["a", "b"]);
    }

    /// Every element gets the rule, and gets it INDEPENDENTLY: one list can
    /// legitimately mix a foreign-checkout element (re-rooted), a real
    /// out-of-tree SDK dir (kept) and a relative one (kept, no owner to re-root
    /// off). A list form that applied one verdict to the whole string would be
    /// wrong for two of those three.
    #[test]
    fn each_list_element_gets_the_rule_on_its_own() {
        let s = Scratch::new("list");
        let main = s.checkout("main");
        let worktree = s.checkout("worktree");
        let vendor = s.0.join("opt/vendor/threadx");
        std::fs::create_dir_all(&vendor).unwrap();

        let raw = format!(
            "{}:{}:{}",
            main.join("third-party/threadx/kernel/ports/risc-v64/gnu/example_build/qemu_virt")
                .display(),
            vendor.display(),
            "ports/linux/gnu/inc",
        );
        let got: Vec<PathBuf> = split_list(&raw, ':')
            .map(|e| reroot_foreign(Path::new(e), &worktree))
            .collect();

        assert_eq!(
            got,
            vec![
                worktree
                    .join("third-party/threadx/kernel/ports/risc-v64/gnu/example_build/qemu_virt"),
                vendor,
                PathBuf::from("ports/linux/gnu/inc"),
            ]
        );
    }

    /// issue 1588 — the NuttX apps channel is a cmake LIST, joined with `;`.
    /// The separator is the producer's, and the element rule must not change
    /// with it: a `:` inside a `;` list is part of a path, not a boundary.
    #[test]
    fn a_semicolon_list_splits_on_semicolons_only() {
        assert_eq!(split_list("", ';').collect::<Vec<_>>(), Vec::<&str>::new());
        assert_eq!(
            split_list(";;", ';').collect::<Vec<_>>(),
            Vec::<&str>::new()
        );
        assert_eq!(
            split_list("/a/x.c;;/b/y.cpp;", ';').collect::<Vec<_>>(),
            vec!["/a/x.c", "/b/y.cpp"]
        );
        assert_eq!(
            split_list("/odd:dir/x.c;/b/y.c", ';').collect::<Vec<_>>(),
            vec!["/odd:dir/x.c", "/b/y.c"]
        );
    }

    /// `APP_EXTRA_SOURCE_PKGS` — `<path>=<pkg>` pairs. The PACKAGE half cannot
    /// hold `=`, the path half can, so the split is on the LAST one; a pair
    /// missing either half is dropped exactly as the pre-1588 reader dropped it.
    #[test]
    fn a_pair_splits_on_its_last_equals_and_drops_incomplete_pairs() {
        let got: Vec<_> = split_pairs(
            "/ws/src/talker_pkg/src/Talker.c=talker_pkg;;/odd=dir/L.c=listener_pkg;\
             /no/pkg.c=;=orphan;/no/equals.c",
            ';',
            '=',
        )
        .collect();
        assert_eq!(
            got,
            vec![
                ("/ws/src/talker_pkg/src/Talker.c", "talker_pkg"),
                ("/odd=dir/L.c", "listener_pkg"),
            ]
        );
    }

    /// A path-list FILE: one path a line, whitespace is never part of it, and
    /// a blank line is not a path (`PathBuf::from("")` as `-I` is the CWD).
    #[test]
    fn a_list_file_yields_trimmed_non_blank_lines() {
        assert_eq!(
            split_lines("/a/include\n\n  /b/include  \r\n\n").collect::<Vec<_>>(),
            vec!["/a/include", "/b/include"]
        );
        assert_eq!(split_lines("").collect::<Vec<_>>(), Vec::<&str>::new());
    }

    /// The pair form's lookup contract: a pair's path half and a list element
    /// naming the same file must resolve to the SAME `PathBuf`, or the
    /// per-component `NROS_PKG_NAME` lookup in `nuttx_ffi_build` silently
    /// misses. Driven through `reroot_foreign`, the pure half of
    /// `resolve_path_value`.
    #[test]
    fn a_pair_path_and_a_list_element_resolve_identically() {
        let s = Scratch::new("pairs");
        let main = s.checkout("main");
        let worktree = s.checkout("worktree");
        let src = main.join("examples/workspaces/c/src/talker_pkg/src/Talker.c");
        let list = format!("{};{}", src.display(), worktree.join("x.c").display());
        let pairs = format!("{}=talker_pkg", src.display());

        let from_list: Vec<PathBuf> = split_list(&list, ';')
            .map(|e| reroot_foreign(Path::new(e), &worktree))
            .collect();
        let from_pair: Vec<PathBuf> = split_pairs(&pairs, ';', '=')
            .map(|(p, _)| reroot_foreign(Path::new(p), &worktree))
            .collect();
        assert_eq!(
            from_list[0],
            worktree.join("examples/workspaces/c/src/talker_pkg/src/Talker.c")
        );
        assert_eq!(from_pair, vec![from_list[0].clone()]);
        // …and an element already in this checkout is kept, not doubled.
        assert_eq!(from_list[1], worktree.join("x.c"));
    }

    /// The walk stops at the INNERMOST checkout. Agent worktrees live under
    /// `.claude/worktrees/` INSIDE the main checkout here, so a nested tree is
    /// the normal shape and the outer marker must not win.
    #[test]
    fn the_innermost_checkout_owns_a_nested_path() {
        let s = Scratch::new("nested");
        let outer = s.checkout("outer");
        let inner = s.checkout("outer/.claude/worktrees/agent-x");

        assert_eq!(
            checkout_root_of(&inner.join("third-party/nuttx")).as_deref(),
            Some(inner.as_path())
        );
        // …and a path in the OUTER tree is still foreign to the inner one,
        // even though the outer root is a prefix of it.
        assert_eq!(
            reroot_foreign(&outer.join("third-party/nuttx"), &inner),
            inner.join("third-party/nuttx")
        );
    }
}

/// phase-471 W4 — the one job eleven build scripts were each doing by hand:
/// put a linker script where the linker will look for it.
///
/// `cortex-m-rt`'s `link.x` does `INCLUDE memory.x`, and a `svd2rust` PAC's
/// `device.x` is included the same way. Neither is found unless the file sits
/// in a directory on the link search path, so every image crate for a
/// bare-metal board grew the same fourteen lines: read `OUT_DIR`, write the
/// bytes there, print `rustc-link-search`, print two `rerun-if-changed`.
///
/// The census found **11 scripts carrying 6 distinct bodies** — the largest
/// duplication in the tree that no gate had an opinion about. It had produced
/// no defect, which is why phase-471 rates it lowest priority and why the
/// consolidation is a plain deduplication rather than a fix.
///
/// **Two of the eleven are deliberately left alone.**
/// `packages/reference/stm32f4-porting/{polling,rtic}` are copy-out templates
/// for BSP developers, per their own README. Giving a template a dependency on
/// a crate that exists only in this checkout is RFC-0026's hazard, and it is
/// the same reason the twelve Zephyr leaf shims keep their own copies. They
/// keep their twenty lines.
///
/// **Why this crate and not `nros-board-common`.** Only 2 of the 11 are board
/// crates; the other 9 are testing and reference crates, and a testing binary
/// depending on a board helper crate is backwards. The precedent is recorded
/// rather than invented — `nros-build-helpers/Cargo.toml` says of issue 0657
/// that "the riscv64 toolchain resolver lives in the ZERO-DEP crate, not here:
/// this one pulls cbindgen, and putting a directory lookup behind that dragged
/// cbindgen into the `nros` CLI graph (118 lock lines)." Same class, same
/// answer: this crate has no dependencies at all, so each caller pays one edge
/// and no new compile unit beyond it.
pub mod link_script {
    use std::path::PathBuf;

    /// Write `bytes` into `OUT_DIR` as `dest` and put `OUT_DIR` on the link
    /// search path, watching `source` for changes.
    ///
    /// **Prefer the [`link_script!`](macro@crate::link_script) macro.** Calling this
    /// directly lets `source` name one file while `bytes` come from another,
    /// which is the whole hazard of a two-part statement: the watch would be on
    /// a file the image does not contain, so editing the real script would
    /// change nothing and cargo would report everything fresh. The macro takes
    /// ONE literal and derives both uses from it, so the two cannot disagree.
    ///
    /// `dest` is a file NAME. A separator in it would place the file outside
    /// `OUT_DIR`, where the `rustc-link-search` printed here does not point —
    /// so it is refused rather than silently emitted somewhere the linker will
    /// not look.
    pub fn emit(source: &str, dest: &str, bytes: &[u8]) {
        let out = PathBuf::from(std::env::var_os("OUT_DIR").expect(
            "nros-build-paths: OUT_DIR not set (link_script::emit must be called from a build script)",
        ));
        write_into(&out, dest, bytes);

        println!("cargo:rustc-link-search={}", out.display());
        println!("cargo:rerun-if-changed={source}");
        // The caller's own `build.rs`, relative to its CARGO_MANIFEST_DIR.
        // Every one of the nine scripts this replaced printed it, so it is
        // kept rather than reasoned away: a build script that emits any
        // `rerun-if-changed` gets ONLY the watches it names, and whether
        // recompiling the script binary is enough on its own is a property of
        // cargo nobody here has measured.
        println!("cargo:rerun-if-changed=build.rs");
    }

    /// The part of [`emit`] that touches the filesystem, split out so it can be
    /// tested without setting `OUT_DIR` — a process-global the test harness
    /// shares with every other test in this crate.
    fn write_into(out: &std::path::Path, dest: &str, bytes: &[u8]) {
        assert!(
            !dest.is_empty()
                && !dest.contains('/')
                && !dest.contains('\\')
                && dest != "."
                && dest != "..",
            "nros-build-paths: link-script destination {dest:?} must be a bare file name — \
             the link search path printed here is OUT_DIR itself, so a file written outside \
             it would never be found"
        );

        let path = out.join(dest);
        std::fs::write(&path, bytes).unwrap_or_else(|e| {
            panic!(
                "nros-build-paths: could not write linker script to {}: {e}",
                path.display()
            )
        });
    }

    #[cfg(test)]
    mod tests {

        /// Issue 2622 — nano-ros's NuttX state is a SIBLING of the tree, never
        /// inside it, and the snapshot keeps its config id.
        #[test]
        fn nuttx_state_lives_beside_the_tree() {
            let tree = std::path::Path::new("/w/third-party/nuttx/nuttx");
            assert_eq!(
                crate::nuttx_state_dir(tree),
                std::path::Path::new("/w/third-party/nuttx/nuttx.nros-build")
            );
            let snap = crate::nuttx_export_snapshot(tree, "arm-smp");
            assert_eq!(
                snap,
                std::path::Path::new(
                    "/w/third-party/nuttx/nuttx.nros-build/nros-nuttx-export-arm-smp"
                )
            );
            assert!(!snap.starts_with(tree));
            // The shell locator's spelling (`scripts/lib/nuttx-state.sh`), held to
            // this one by `check-nuttx-state-outside-tree` through cmake.
            assert_eq!(crate::NUTTX_STATE_SUFFIX, ".nros-build");
        }

        use super::write_into;

        fn scratch(tag: &str) -> std::path::PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "nros-link-script-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        /// The bytes reach `OUT_DIR` under the name the LINKER wants, which is
        /// not always the name the file has in the tree: `nros-board-mps2-an385`
        /// ships `mps2-an385.x` and `cortex-m-rt`'s `link.x` says
        /// `INCLUDE memory.x`.
        #[test]
        fn the_destination_name_is_the_one_the_linker_looks_for() {
            let out = scratch("rename");
            write_into(&out, "memory.x", b"MEMORY { /* an385 */ }\n");

            assert!(!out.join("mps2-an385.x").exists());
            assert_eq!(
                std::fs::read(out.join("memory.x")).unwrap(),
                b"MEMORY { /* an385 */ }\n"
            );
        }

        /// A destination carrying a separator would land outside `OUT_DIR`,
        /// which is the one directory [`super::emit`] puts on the link search
        /// path — so the file would exist and the linker would still not find
        /// it. Refused rather than written somewhere useless.
        #[test]
        fn a_destination_that_escapes_out_dir_is_refused() {
            let out = scratch("escape");
            for bad in ["../memory.x", "sub/memory.x", "", "..", "."] {
                let r = std::panic::catch_unwind(|| write_into(&out, bad, b"x"));
                assert!(r.is_err(), "destination {bad:?} should have been refused");
            }
            // …and nothing was written on the way to refusing.
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
        }
    }
}

/// Emit a linker script from the calling build script's own directory.
///
/// ```ignore
/// // memory.x, beside build.rs, is what the linker must find:
/// nros_build_paths::link_script!("memory.x");
///
/// // …or when the file in the tree and the name the linker wants differ:
/// nros_build_paths::link_script!("mps2-an385.x" => "memory.x");
/// ```
///
/// The literal is resolved relative to the file that INVOKES the macro, not to
/// this one: `include_bytes!` keys on the span of its string argument, and the
/// argument here comes from the caller. That is what lets one macro in one
/// crate embed nine different files.
///
/// See [`crate::link_script::emit`] for why the one-literal form is the sanctioned
/// way in.
#[macro_export]
macro_rules! link_script {
    ($file:literal) => {
        $crate::link_script::emit($file, $file, include_bytes!($file))
    };
    ($source:literal => $dest:literal) => {
        $crate::link_script::emit($source, $dest, include_bytes!($source))
    };
}

#[cfg(test)]
mod freertos_family_config_tests {
    use super::FREERTOS_FAMILY_CONFIG_DIR;
    use std::path::Path;

    /// Issue 2687 — the family directory is on EVERY FreeRTOS C build's
    /// include path, so it must hold the three family headers by their own
    /// names and none of the names a board's config dir supplies: one of those
    /// here would silently stand in for a board that forgot its own.
    #[test]
    fn the_family_dir_holds_only_names_no_board_has() {
        let root = super::checkout_root_of(Path::new(env!("CARGO_MANIFEST_DIR")))
            .expect("nros-build-paths tests run inside a nano-ros checkout");
        let dir = root.join(FREERTOS_FAMILY_CONFIG_DIR);
        for name in [
            "nros_freertos_family_config.h",
            "nros_freertos_family_lwipopts.h",
            "nros_freertos_family_cc.h",
        ] {
            assert!(dir.join(name).is_file(), "{} lacks {name}", dir.display());
        }
        for name in ["FreeRTOSConfig.h", "lwipopts.h", "arch/cc.h"] {
            assert!(
                !dir.join(name).exists(),
                "{} holds {name}: it is on every FreeRTOS build's include path, so it would \
                 shadow a board that has none (issue 2687)",
                dir.display()
            );
        }
    }
}
