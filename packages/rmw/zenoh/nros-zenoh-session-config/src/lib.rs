//! A zenoh session config, in upstream zenoh's
//! own json5 language, lowered to the zenoh-pico session properties nano-ros
//! hands `zp_config_insert`.
//!
//! The file a user writes for a nano-ros image is the file they would write
//! for `rmw_zenoh` (`ZENOH_SESSION_CONFIG_URI`): the same keys, the same
//! nesting. zenoh-pico has no document format of its own — its config is a
//! numbered map of strings (`Z_CONFIG_*_KEY`), and nano-ros's shim takes it as
//! named properties (`packages/rmw/zenoh/zpico-sys/c/zpico/zpico_config_keys.h`).
//! So the document is parsed HERE, on the host, and never on an embedded
//! target.
//!
//! **A key zenoh-pico cannot take is refused, never dropped.** A dropped line
//! is indistinguishable from one that took effect, so whoever runs the image
//! debugs the transport rather than the file (a lesson already learned). That
//! makes the accepted set deliberately small: the subset of zenoh's session
//! config that zenoh-pico implements. It is not a filter over
//! `DEFAULT_RMW_ZENOH_SESSION_CONFIG.json5` — write the keys you mean.

#![no_std]

extern crate alloc;
#[cfg(any(feature = "std", test))]
extern crate std;

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use serde_json::Value;

pub mod json5;

/// One lowered property: a `zpico_config_keys.h` name and its value.
pub type Property = (String, String);

/// Lower a json5 zenoh session config to zenoh-pico properties, in document
/// order (`connect` endpoints keep theirs: each becomes one `connect`
/// property, which zenoh-pico appends).
///
/// # Errors
///
/// The text is not json5, the top level is not an object, a key is not one
/// zenoh-pico implements (named by its dotted path), or a value has the wrong
/// type.
pub fn lower(src: &str) -> Result<Vec<Property>, String> {
    let doc: Value = json5::parse(src).map_err(|e| format!("not json5: {e}"))?;
    let Value::Object(top) = doc else {
        return Err("a zenoh session config is a json5 object".to_string());
    };
    let mut out = Vec::new();
    walk(&Value::Object(top), "", &mut out)?;
    Ok(out)
}

/// Lower the file at `path` ([`lower`]), naming it in an error.
///
/// # Errors
///
/// The file cannot be read, or [`lower`] refuses it.
#[cfg(feature = "std")]
pub fn lower_file(path: &std::path::Path) -> Result<Vec<Property>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    lower(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// One `key=value` entry of a `ZENOH_CONFIG_OVERRIDE`, lowered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideEntry {
    /// The entry's key as written (`connect/endpoints`).
    pub key: String,
    /// The zenoh-pico property names the entry decides: every property it
    /// lowers to, and the leaf's own name when it lowers to none (an empty
    /// `connect/endpoints` list clears the file's endpoints).
    pub names: Vec<&'static str>,
    /// What it lowers to, in [`lower`]'s terms.
    pub properties: Vec<Property>,
}

/// Lower a `ZENOH_CONFIG_OVERRIDE` value: zenoh's own syntax, `;`-separated
/// `key=value` entries, each key a `/`-separated path into the session config
/// and each value json5 (`mode="client";connect/endpoints=["tcp/10.0.0.1:7447"]`),
/// as `rmw_zenoh` takes it. A `;` inside a quoted string or a bracket does not
/// separate. Each entry lowers exactly as the same key would in a session file
/// ([`lower`]), refusals included.
///
/// # Errors
///
/// An entry without `=`, an empty key, a value that is not json5, or a key
/// [`lower`] refuses; the error names the entry.
// RFC-0140 Decision 4: the stock spelling for key overrides.
pub fn lower_override(src: &str) -> Result<Vec<OverrideEntry>, String> {
    let mut out = Vec::new();
    for entry in split_entries(src) {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((key, value)) = entry.split_once('=') else {
            return Err(format!("`{entry}` is not `key=value`"));
        };
        let key = key.trim();
        let path: Vec<&str> = key.split('/').filter(|s| !s.is_empty()).collect();
        if path.is_empty() {
            return Err(format!("`{entry}` has an empty key"));
        }
        let v = json5::parse(value.trim()).map_err(|e| format!("`{key}`: not json5: {e}"))?;
        let mut doc = v;
        for seg in path.iter().rev() {
            let mut m = serde_json::Map::new();
            m.insert((*seg).to_string(), doc);
            doc = Value::Object(m);
        }
        let mut properties = Vec::new();
        walk(&doc, "", &mut properties).map_err(|e| format!("`{key}`: {e}"))?;
        let dotted = path.join(".");
        let mut names: Vec<&'static str> = Vec::new();
        for (p, leaf) in LEAVES {
            if *p == dotted || p.starts_with(&format!("{dotted}.")) {
                let n = leaf.property();
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        out.push(OverrideEntry {
            key: key.to_string(),
            names,
            properties,
        });
    }
    Ok(out)
}

/// Apply lowered override entries to `base` (the session file's properties):
/// each entry's properties replace every base property of the names it
/// decides, in entry order. Returns the base properties replaced, for the
/// warning that the override changed a key the file states.
pub fn apply_override(base: &mut Vec<Property>, entries: &[OverrideEntry]) -> Vec<Property> {
    let mut replaced = Vec::new();
    for e in entries {
        let mut i = 0;
        while i < base.len() {
            if e.names.contains(&base[i].0.as_str()) {
                replaced.push(base.remove(i));
            } else {
                i += 1;
            }
        }
        base.extend(e.properties.iter().cloned());
    }
    replaced
}

/// `src` split at each `;` outside a quoted string and outside brackets.
fn split_entries(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut quote, mut escaped, mut start) = (0i32, None::<char>, false, 0);
    for (i, c) in src.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            ';' if depth <= 0 => {
                out.push(&src[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&src[start..]);
    out
}

/// The locator keys that state a DEVICE fact rather than wiring, per scheme
/// (the network-config layers, and the CAN link and ISO-TP amendments).
///
/// A CAN controller's rates are layer 1: the OS sets them (`ip link set …
/// bitrate`, Zephyr devicetree `bus-speed`), or the board package where
/// nano-ros is the OS, and whoever starts the controller chose them first. A
/// locator restating one is a second home for the fact, and zenoh-pico applies
/// neither (both ports read the started interface), so writing one changes
/// nothing — which is the failure the refusal exists for. `id` / `match` /
/// `mask` and `tx_id` / `rx_id` stay: they are wiring, and differ per image on
/// one bus.
///
/// The Zephyr Kconfig road (`CONFIG_NROS_LOCATOR`) never reaches this
/// crate, so `zephyr/cmake/nros_rmw_zenoh.cmake` carries the same pattern;
/// change both together.
pub const DEVICE_FACT_KEYS: &[(&str, &[&str])] = &[
    ("can", &["bitrate", "dbitrate"]),
    ("isotp", &["bitrate", "dbitrate"]),
];

/// Refuse a locator that states a device fact ([`DEVICE_FACT_KEYS`]), naming
/// the key and where the fact belongs. Every road that reads a nano-ros
/// locator asks this: an RMW file's endpoints ([`lower`]) and an image's
/// `locator`.
///
/// # Errors
///
/// `locator`'s scheme is in [`DEVICE_FACT_KEYS`] and one of its `#` options
/// is a key listed there.
pub fn refuse_device_facts(locator: &str) -> Result<(), String> {
    let scheme = locator.split('/').next().unwrap_or_default();
    let Some((_, keys)) = DEVICE_FACT_KEYS.iter().find(|(s, _)| *s == scheme) else {
        return Ok(());
    };
    let Some((_, options)) = locator.split_once('#') else {
        return Ok(());
    };
    for opt in options.split(';') {
        let key = opt.split('=').next().unwrap_or_default().trim();
        if keys.contains(&key) {
            return Err(format!(
                // RFC-0109 D10
                "`{locator}` states `{key}`, a fact about the CAN controller rather than \
                 wiring. The controller's rates are set where it is brought \
                 up: `ip link set <dev> type can bitrate …` on Linux, devicetree \
                 `bus-speed` on Zephyr, or the board package's own file. Drop `{key}` from \
                 the locator"
            ));
        }
    }
    Ok(())
}

/// How one leaf path lowers.
enum Leaf {
    /// A string, under this property name.
    Str(&'static str),
    /// A boolean, as `"true"` / `"false"`.
    Bool(&'static str),
    /// A non-negative integer.
    Int(&'static str),
    /// A list of strings, one property each.
    StrList(&'static str),
    /// A list of strings holding at most one: zenoh-pico listens on a single
    /// endpoint.
    One(&'static str),
    /// `scouting.multicast.address`: zenoh's `"224.0.0.224:7446"` is
    /// zenoh-pico's `"udp/224.0.0.224:7446"`.
    MulticastAddress,
}

impl Leaf {
    /// The property this leaf lowers to.
    fn property(&self) -> &'static str {
        match self {
            Leaf::Str(n) | Leaf::Bool(n) | Leaf::Int(n) | Leaf::StrList(n) | Leaf::One(n) => n,
            Leaf::MulticastAddress => "multicast_locator",
        }
    }
}

/// Every json5 path zenoh-pico implements, and the property it lowers to.
/// The names are `zpico_config_keys.h`'s (a test holds them to it).
const LEAVES: &[(&str, Leaf)] = &[
    ("mode", Leaf::Str("mode")),
    ("id", Leaf::Str("session_zid")),
    ("connect.endpoints", Leaf::StrList("connect")),
    ("listen.endpoints", Leaf::One("listen")),
    ("scouting.timeout", Leaf::Int("scouting_timeout")),
    (
        "scouting.multicast.enabled",
        Leaf::Bool("multicast_scouting"),
    ),
    ("scouting.multicast.address", Leaf::MulticastAddress),
    ("transport.auth.usrpwd.user", Leaf::Str("user")),
    ("transport.auth.usrpwd.password", Leaf::Str("password")),
    (
        "transport.link.tls.root_ca_certificate",
        Leaf::Str("tls_root_ca_certificate"),
    ),
    (
        "transport.link.tls.root_ca_certificate_base64",
        Leaf::Str("tls_root_ca_certificate_base64"),
    ),
    (
        "transport.link.tls.listen_private_key",
        Leaf::Str("tls_listen_private_key"),
    ),
    (
        "transport.link.tls.listen_private_key_base64",
        Leaf::Str("tls_listen_private_key_base64"),
    ),
    (
        "transport.link.tls.listen_certificate",
        Leaf::Str("tls_listen_certificate"),
    ),
    (
        "transport.link.tls.listen_certificate_base64",
        Leaf::Str("tls_listen_certificate_base64"),
    ),
    (
        "transport.link.tls.enable_mtls",
        Leaf::Bool("tls_enable_mtls"),
    ),
    (
        "transport.link.tls.connect_private_key",
        Leaf::Str("tls_connect_private_key"),
    ),
    (
        "transport.link.tls.connect_private_key_base64",
        Leaf::Str("tls_connect_private_key_base64"),
    ),
    (
        "transport.link.tls.connect_certificate",
        Leaf::Str("tls_connect_certificate"),
    ),
    (
        "transport.link.tls.connect_certificate_base64",
        Leaf::Str("tls_connect_certificate_base64"),
    ),
    (
        "transport.link.tls.verify_name_on_connect",
        Leaf::Bool("tls_verify_name_on_connect"),
    ),
];

fn walk(v: &Value, path: &str, out: &mut Vec<Property>) -> Result<(), String> {
    if let Some((_, leaf)) = LEAVES.iter().find(|(p, _)| *p == path) {
        return lower_leaf(path, leaf, v, out);
    }
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                walk(child, &p, out)?;
            }
            Ok(())
        }
        _ => Err(format!(
            // RFC-0109 D8
            "`{path}` is not a key zenoh-pico implements, so this image cannot honour it \
             (it is refused, never silently dropped). zenoh-pico takes: {}",
            LEAVES
                .iter()
                .map(|(p, _)| *p)
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn lower_leaf(path: &str, leaf: &Leaf, v: &Value, out: &mut Vec<Property>) -> Result<(), String> {
    let want = |what: &str| format!("`{path}` must be {what}, not {v}");
    let strings = || -> Result<Vec<String>, String> {
        let Value::Array(a) = v else {
            return Err(want("a list of strings"));
        };
        a.iter()
            .map(|e| {
                e.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| want("a list of strings"))
            })
            .collect()
    };
    match leaf {
        Leaf::Str(name) => {
            let s = v.as_str().ok_or_else(|| want("a string"))?;
            out.push(((*name).to_string(), s.to_string()));
        }
        Leaf::Bool(name) => {
            let b = v.as_bool().ok_or_else(|| want("true or false"))?;
            out.push(((*name).to_string(), b.to_string()));
        }
        Leaf::Int(name) => {
            let n = v.as_u64().ok_or_else(|| want("a non-negative integer"))?;
            out.push(((*name).to_string(), n.to_string()));
        }
        Leaf::StrList(name) => {
            for s in strings()? {
                refuse_device_facts(&s).map_err(|e| format!("`{path}`: {e}"))?;
                out.push(((*name).to_string(), s));
            }
        }
        Leaf::One(name) => {
            let list = strings()?;
            if list.len() > 1 {
                return Err(format!(
                    "`{path}` names {} endpoints; zenoh-pico listens on one",
                    list.len()
                ));
            }
            for s in list {
                refuse_device_facts(&s).map_err(|e| format!("`{path}`: {e}"))?;
                out.push(((*name).to_string(), s));
            }
        }
        Leaf::MulticastAddress => {
            let s = v.as_str().ok_or_else(|| want("a string"))?;
            let loc = if s.contains('/') {
                s.to_string()
            } else {
                format!("udp/{s}")
            };
            out.push(("multicast_locator".to_string(), loc));
        }
    }
    Ok(())
}

/// The router config every router nano-ros starts runs with, as
/// `ZENOH_CONFIG_OVERRIDE` entries (`key=value`), in file order.
///
/// `nros run`, the test harness's router fixture and `scripts/dev/zenohd.sh`
/// all read the one file, `router-overrides.txt` beside this crate's
/// manifest, so the router a user starts from `nros_router_hint` and the ones
/// CI starts cannot disagree. The file says why each entry is there.
pub fn router_overrides() -> impl Iterator<Item = &'static str> {
    include_str!("../router-overrides.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// [`router_overrides`] joined into one `ZENOH_CONFIG_OVERRIDE` fragment
/// (`;`-separated), to append to a router's own entries.
#[cfg(any(feature = "std", test))]
pub fn router_overrides_joined() -> String {
    router_overrides().collect::<Vec<_>>().join(";")
}

#[cfg(test)]
mod tests {
    /// GitHub #7143 -- the book prints the router line a user types, so it
    /// must carry every entry the list does.
    #[test]
    fn the_book_router_line_carries_every_router_override() {
        let book = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../book/src/guide/rmw/configure-zenoh.md");
        let text = std::fs::read_to_string(&book).expect("read the zenoh book page");
        for e in router_overrides() {
            assert!(text.contains(e), "{} does not carry `{e}`", book.display());
        }
    }

    /// GitHub #7143 -- the router's drop deadline is stated, and every entry
    /// parses as the override entries `rmw_zenohd` reads.
    #[test]
    fn router_overrides_state_the_drop_deadline() {
        let all: Vec<&str> = router_overrides().collect();
        assert!(
            all.contains(
                &"transport/link/tx/queue/congestion_control/drop/wait_before_drop=200000"
            ),
            "{all:?}"
        );
        for e in &all {
            let (k, v) = e.split_once('=').expect("key=value");
            assert!(!k.is_empty() && !v.is_empty() && !e.contains(';'), "{e}");
        }
        assert_eq!(router_overrides_joined().split(';').count(), all.len());
    }

    use super::*;

    fn props(src: &str) -> Vec<(String, String)> {
        lower(src).unwrap()
    }

    #[test]
    fn the_supported_keys_lower_to_zenoh_pico_properties() {
        let got = props(
            r#"{
              // a peer that listens, and dials two routers
              mode: "peer",
              listen: { endpoints: ["tcp/0.0.0.0:7448"] },
              connect: { endpoints: ["tcp/10.0.2.2:7447", "tcp/10.0.2.3:7447"] },
              scouting: { timeout: 3000, multicast: { enabled: false, address: "224.0.0.224:7446" } },
            }"#,
        );
        let want: Vec<(String, String)> = [
            ("mode", "peer"),
            ("listen", "tcp/0.0.0.0:7448"),
            ("connect", "tcp/10.0.2.2:7447"),
            ("connect", "tcp/10.0.2.3:7447"),
            ("scouting_timeout", "3000"),
            ("multicast_scouting", "false"),
            ("multicast_locator", "udp/224.0.0.224:7446"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        // Object key order is the parser's; compare as sets, but `connect`'s
        // two endpoints must keep theirs.
        let mut a = got.clone();
        a.sort();
        let mut b = want;
        b.sort();
        assert_eq!(a, b);
        let connects: Vec<_> = got.iter().filter(|(k, _)| k == "connect").collect();
        assert_eq!(connects[0].1, "tcp/10.0.2.2:7447");
        assert!(props("{}").is_empty());
    }

    #[test]
    fn a_key_zenoh_pico_cannot_take_is_refused_by_path() {
        for (src, path) in [
            ("{ adminspace: { enabled: true } }", "`adminspace.enabled`"),
            (
                "{ routing: { router: { peers_failover_brokering: true } } }",
                "`routing.router",
            ),
            (
                "{ transport: { unicast: { lowlatency: true } } }",
                "`transport.unicast.lowlatency`",
            ),
        ] {
            let e = lower(src).unwrap_err();
            assert!(e.contains(path) && e.contains("refused"), "{src}\n-> {e}");
        }
        for (src, want) in [
            (
                "{ listen: { endpoints: [\"tcp/a:1\", \"tcp/b:2\"] } }",
                "listens on one",
            ),
            ("{ mode: 3 }", "must be a string"),
            ("{ scouting: { timeout: -1 } }", "non-negative"),
            ("[1]", "json5 object"),
            ("{ mode: ", "not json5"),
        ] {
            let e = lower(src).unwrap_err();
            assert!(e.contains(want), "{src}\n-> {e}");
        }
    }

    /// RFC-0109 D10 — a CAN locator's rates are the controller's, so an
    /// endpoint that restates one is refused, in either list, naming the key;
    /// its wiring keys and every other scheme's options pass.
    #[test]
    fn a_can_locator_stating_a_rate_is_refused_and_its_wiring_is_not() {
        for (src, key) in [
            (
                "{ connect: { endpoints: [\"can/can0#bitrate=500000;id=0x100\"] } }",
                "`bitrate`",
            ),
            (
                "{ listen: { endpoints: [\"isotp/vcan0#tx_id=0x200;rx_id=0x201;dbitrate=2000000\"] } }",
                "`dbitrate`",
            ),
        ] {
            let e = lower(src).unwrap_err();
            assert!(
                e.contains(key)
                    && e.contains("a fact about the CAN controller")
                    && e.contains("endpoints"),
                "{src}\n-> {e}"
            );
        }
        for ok in [
            "can/can0#id=0x100;match=0;mask=0",
            "isotp/vcan0#tx_id=0x200;rx_id=0x201",
            "can/can0",
            // Not a CAN scheme: its options are its own.
            "serial/UART_0#baudrate=115200",
            "tcp/10.0.2.2:7447",
        ] {
            assert_eq!(refuse_device_facts(ok), Ok(()), "{ok}");
        }
    }

    /// `ZENOH_CONFIG_OVERRIDE`'s entries lower as the same keys of a file
    /// would, and replace the file's properties of the names they decide.
    #[test]
    fn an_override_lowers_like_the_file_and_replaces_its_keys() {
        let entries = lower_override(
            "mode=\"client\"; connect/endpoints=[\"tcp/10.0.0.1:7447\", \"tcp/10.0.0.2:7447\"];\
             scouting/multicast={ enabled: false }",
        )
        .unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].names, ["mode"]);
        assert_eq!(entries[1].key, "connect/endpoints");
        assert_eq!(
            entries[1].properties.len(),
            2,
            "a `;` inside brackets does not split"
        );
        assert!(entries[2].names.contains(&"multicast_scouting"));
        let mut base: Vec<Property> = [
            ("mode", "peer"),
            ("connect", "tcp/127.0.0.1:9"),
            ("listen", "tcp/0.0.0.0:1"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let replaced = apply_override(&mut base, &entries);
        assert_eq!(
            replaced,
            [
                ("mode".to_string(), "peer".to_string()),
                ("connect".to_string(), "tcp/127.0.0.1:9".to_string())
            ]
        );
        let got: Vec<(&str, &str)> = base.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            got,
            [
                ("listen", "tcp/0.0.0.0:1"),
                ("mode", "client"),
                ("connect", "tcp/10.0.0.1:7447"),
                ("connect", "tcp/10.0.0.2:7447"),
                ("multicast_scouting", "false"),
            ]
        );
        // An empty list clears the file's endpoints.
        let mut base = alloc::vec![("connect".to_string(), "tcp/127.0.0.1:9".to_string())];
        apply_override(&mut base, &lower_override("connect/endpoints=[]").unwrap());
        assert!(base.is_empty());
    }

    /// The six variables nano-ros invented each have a key here, which is
    /// what their refusal names.
    #[test]
    fn every_retired_variable_has_its_override_key() {
        for (src, prop) in [
            ("listen/endpoints=[\"tcp/0.0.0.0:7447\"]", "listen"),
            ("scouting/multicast/enabled=false", "multicast_scouting"),
            ("scouting/timeout=1000", "scouting_timeout"),
            (
                "transport/link/tls/root_ca_certificate=\"/ca.pem\"",
                "tls_root_ca_certificate",
            ),
            (
                "transport/link/tls/root_ca_certificate_base64=\"AAAA\"",
                "tls_root_ca_certificate_base64",
            ),
            (
                "transport/link/tls/verify_name_on_connect=false",
                "tls_verify_name_on_connect",
            ),
        ] {
            let e = lower_override(src).unwrap();
            assert_eq!(e[0].properties[0].0, prop, "{src}");
        }
    }

    /// An override is refused, never dropped, as a file is.
    #[test]
    fn a_bad_override_is_refused_naming_the_entry() {
        for (src, want) in [
            ("adminspace/enabled=true", "`adminspace/enabled`"),
            ("mode", "is not `key=value`"),
            ("=1", "empty key"),
            ("mode=client", "not json5"),
        ] {
            let e = lower_override(src).unwrap_err();
            assert!(e.contains(want), "{src}\n-> {e}");
        }
        assert!(lower_override("").unwrap().is_empty());
    }

    /// Every property this lowers to is a name the zpico shim accepts, so a
    /// lowered file can never fail at session open on an unknown key.
    #[test]
    fn every_lowered_name_is_a_zpico_config_key() {
        let header = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../zpico-sys/c/zpico/zpico_config_keys.h"),
        )
        .unwrap();
        let mut names: Vec<&str> = LEAVES
            .iter()
            .filter_map(|(_, l)| match l {
                Leaf::Str(n) | Leaf::Bool(n) | Leaf::Int(n) | Leaf::StrList(n) | Leaf::One(n) => {
                    Some(*n)
                }
                Leaf::MulticastAddress => None,
            })
            .collect();
        names.push("multicast_locator");
        for n in names {
            assert!(
                header.contains(&format!("{{\"{n}\",")),
                "`{n}` is not in zpico_config_keys.h"
            );
        }
    }
}
