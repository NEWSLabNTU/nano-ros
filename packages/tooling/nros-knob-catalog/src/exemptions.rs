//! The configuration names that are NOT registry rows, each with its reason
//! (RFC-0140 D7; phase-581 W9, W15, W16).
//!
//! `config-exemptions.toml`, beside this crate's manifest, compiled in. One
//! file and one loader per language: this module, and
//! `scripts/lib/config_exemptions.py` for the buildless gates
//! (`check-hand-kept-config-lists` holds the `kconfig`, `tenant`, `cmake` and
//! `build-env` lists to the tree, `check-config-reads-through-registry` the
//! `read` list). The naming rule ([`crate::naming`]) reads the `kconfig` list:
//! an exempt hand Kconfig symbol is structure, not a setting, so no owner word
//! applies. That list was `config-names.toml`'s `[[framework]]` table until
//! phase-581 W16, and it repeated five of the symbols here.

use std::{collections::BTreeMap, sync::OnceLock};

/// The data file, compiled in.
pub const DATA: &str = include_str!("../config-exemptions.toml");

/// The lists an entry may name.
pub const LISTS: [&str; 5] = ["kconfig", "tenant", "cmake", "build-env", "read"];

/// One entry of `config-exemptions.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exemption {
    /// One of [`LISTS`].
    pub list: String,
    /// The name, as its list spells it (a Kconfig name is `CONFIG_<SYMBOL>`).
    pub name: String,
    /// Why it is not a row.
    pub reason: String,
    /// `[[pending]]` (classified a row, not yet folded) rather than `[[exempt]]`.
    pub pending: bool,
}

/// Parse a data file's text: every entry, or the sentences that say what is
/// wrong (an unknown list, an empty reason, a name listed twice, a
/// `pending_entries` that is not the count, or not zero).
///
/// # Errors
///
/// The problems, one sentence each.
pub fn parse(text: &str) -> Result<Vec<Exemption>, Vec<String>> {
    let doc: toml::Table = toml::from_str(text).map_err(|e| vec![format!("not TOML: {e}")])?;
    let mut problems = Vec::new();
    let mut out: Vec<Exemption> = Vec::new();
    for (kind, pending) in [("exempt", false), ("pending", true)] {
        let rows = doc.get(kind).and_then(toml::Value::as_array);
        for (i, e) in rows.into_iter().flatten().enumerate() {
            let s = |f: &str| e.get(f).and_then(toml::Value::as_str).unwrap_or_default();
            let where_ = format!("[[{kind}]] #{} ({})", i + 1, s("name"));
            if !LISTS.contains(&s("list")) {
                problems.push(format!("{where_}: `list` is one of {LISTS:?}"));
                continue;
            }
            if s("reason").trim().is_empty() {
                problems.push(format!(
                    "{where_}: an entry with an empty reason fails -- say why it is not a \
                     registry row"
                ));
            }
            if out
                .iter()
                .any(|x| x.list == s("list") && x.name == s("name"))
            {
                problems.push(format!(
                    "{where_}: `{}` ({}) is listed twice",
                    s("name"),
                    s("list")
                ));
            }
            out.push(Exemption {
                list: s("list").to_string(),
                name: s("name").to_string(),
                reason: s("reason").to_string(),
                pending,
            });
        }
    }
    let n_pending = out.iter().filter(|e| e.pending).count();
    let stated = doc.get("pending_entries").and_then(toml::Value::as_integer);
    if stated != Some(n_pending as i64) {
        problems.push(format!(
            "`pending_entries = {stated:?}` but the file holds {n_pending} [[pending]] entries"
        ));
    }
    // The count reached zero with phase-581 W9 and stays there.
    if n_pending != 0 {
        problems.push(format!(
            "{n_pending} [[pending]] entries: the count is held at zero -- fold the name \
             into a row or exempt it with a reason"
        ));
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// The compiled-in entries.
///
/// # Panics
///
/// On a data file with problems: this crate's tests and the gate hold it clean.
pub fn get() -> &'static [Exemption] {
    static PARSED: OnceLock<Vec<Exemption>> = OnceLock::new();
    PARSED.get_or_init(|| {
        parse(DATA).unwrap_or_else(|p| panic!("config-exemptions.toml: {}", p.join("; ")))
    })
}

/// `{name: reason}` of one list's `[[exempt]]` entries.
#[must_use]
pub fn reasons(list: &str) -> BTreeMap<String, String> {
    get()
        .iter()
        .filter(|e| e.list == list && !e.pending)
        .map(|e| (e.name.clone(), e.reason.clone()))
        .collect()
}
