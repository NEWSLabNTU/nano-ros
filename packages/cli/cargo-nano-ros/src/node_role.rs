//! The node ROLE a scaffold writes — `nros new --template <role>` (phase-517 W12).
//!
//! `ros2 pkg create` has no role flag (it writes one hello-world node behind
//! `--node-name`), so the role names come from the ROS demos a reader already
//! runs: `demo_nodes_cpp`'s `talker` / `listener`, `add_two_ints_server` /
//! `_client`, and the Fibonacci action pair. Each role uses the demo's own
//! interface, so a scaffolded node talks to the demo it is named after.
//!
//! Every template is a FILE under `templates/roles/<lang>/`, copied from the
//! in-tree role example for that language and shape, with the names replaced
//! by tokens:
//!
//! | token | meaning |
//! | --- | --- |
//! | `@NODE@` | the node's ROS name (`--node-name`; default: the package name, or for a component the role's demo node name) |
//! | `@NS@` | the C++ namespace (the package name, sanitised) |
//! | `@HEADER@` | the include path of a C++ component's own header |
//!
//! There are three shapes per language: the Rust declarative node (`lib.rs`,
//! used by every Rust scaffold), the C/C++ executable (`main.c` / `main.cpp`,
//! used by a C/C++ package on every platform but Zephyr — the in-tree role
//! mains are byte-identical across platforms), and the C/C++ typed component
//! (used by `--component` and by a Zephyr app, which the module's carrier
//! boots by identity).

use nros_lang::Language;

/// A node role. The order is the order `--help` lists them in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Talker,
    Listener,
    Server,
    Client,
    ActionServer,
    ActionClient,
}

impl Role {
    pub const ALL: [Role; 6] = [
        Role::Talker,
        Role::Listener,
        Role::Server,
        Role::Client,
        Role::ActionServer,
        Role::ActionClient,
    ];

    /// The `--template` value.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Role::Talker => "talker",
            Role::Listener => "listener",
            Role::Server => "server",
            Role::Client => "client",
            Role::ActionServer => "action-server",
            Role::ActionClient => "action-client",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.name() == s)
    }

    /// The interface package the role's node uses — the `<depend>` its
    /// `package.xml` carries.
    #[must_use]
    pub fn interface_package(self) -> &'static str {
        match self {
            Role::Talker | Role::Listener => "std_msgs",
            _ => "example_interfaces",
        }
    }

    /// The node name the ROS demo of this role runs under — a component's
    /// default `--node-name` (a package's is the package name).
    #[must_use]
    pub fn demo_node_name(self) -> &'static str {
        match self {
            Role::Talker => "talker",
            Role::Listener => "listener",
            Role::Server => "add_two_ints_server",
            Role::Client => "add_two_ints_client",
            Role::ActionServer => "fibonacci_action_server",
            Role::ActionClient => "fibonacci_action_client",
        }
    }

    /// One line on what the node does, for the scaffold's summary.
    #[must_use]
    pub fn summary(self) -> &'static str {
        match self {
            Role::Talker => "publishes std_msgs/String on /chatter at 1 Hz",
            Role::Listener => "subscribes to std_msgs/String on /chatter",
            Role::Server => "serves example_interfaces/srv/AddTwoInts on /add_two_ints",
            Role::Client => "calls example_interfaces/srv/AddTwoInts on /add_two_ints",
            Role::ActionServer => "serves example_interfaces/action/Fibonacci on /fibonacci",
            Role::ActionClient => "sends a Fibonacci goal to /fibonacci",
        }
    }

    /// The node type every template of this role defines (Rust struct, C++
    /// class, and the C component's registered class name).
    #[must_use]
    pub fn class(self) -> &'static str {
        match self {
            Role::Talker => "Talker",
            Role::Listener => "Listener",
            Role::Server => "AddTwoIntsServer",
            Role::Client => "AddTwoIntsClient",
            Role::ActionServer => "FibonacciServer",
            Role::ActionClient => "FibonacciClient",
        }
    }

    /// The Rust declarative node (`src/lib.rs`).
    #[must_use]
    pub fn rust_node(self) -> &'static str {
        match self {
            Role::Talker => include_str!("../templates/roles/rust/talker.rs"),
            Role::Listener => include_str!("../templates/roles/rust/listener.rs"),
            Role::Server => include_str!("../templates/roles/rust/server.rs"),
            Role::Client => include_str!("../templates/roles/rust/client.rs"),
            Role::ActionServer => include_str!("../templates/roles/rust/action-server.rs"),
            Role::ActionClient => include_str!("../templates/roles/rust/action-client.rs"),
        }
    }

    /// The C or C++ executable (`src/main.c` / `src/main.cpp`).
    ///
    /// # Panics
    /// On [`Language::Rust`], which has no executable shape.
    #[must_use]
    pub fn main_source(self, lang: Language) -> &'static str {
        match (lang, self) {
            (Language::C, Role::Talker) => include_str!("../templates/roles/c/talker.main.c"),
            (Language::C, Role::Listener) => include_str!("../templates/roles/c/listener.main.c"),
            (Language::C, Role::Server) => include_str!("../templates/roles/c/server.main.c"),
            (Language::C, Role::Client) => include_str!("../templates/roles/c/client.main.c"),
            (Language::C, Role::ActionServer) => {
                include_str!("../templates/roles/c/action-server.main.c")
            }
            (Language::C, Role::ActionClient) => {
                include_str!("../templates/roles/c/action-client.main.c")
            }
            (Language::Cpp, Role::Talker) => include_str!("../templates/roles/cpp/talker.main.cpp"),
            (Language::Cpp, Role::Listener) => {
                include_str!("../templates/roles/cpp/listener.main.cpp")
            }
            (Language::Cpp, Role::Server) => include_str!("../templates/roles/cpp/server.main.cpp"),
            (Language::Cpp, Role::Client) => include_str!("../templates/roles/cpp/client.main.cpp"),
            (Language::Cpp, Role::ActionServer) => {
                include_str!("../templates/roles/cpp/action-server.main.cpp")
            }
            (Language::Cpp, Role::ActionClient) => {
                include_str!("../templates/roles/cpp/action-client.main.cpp")
            }
            (Language::Rust, _) => panic!("a Rust node has no executable template"),
        }
    }

    /// The C typed component source.
    #[must_use]
    pub fn c_component(self) -> &'static str {
        match self {
            Role::Talker => include_str!("../templates/roles/c/talker.component.c"),
            Role::Listener => include_str!("../templates/roles/c/listener.component.c"),
            Role::Server => include_str!("../templates/roles/c/server.component.c"),
            Role::Client => include_str!("../templates/roles/c/client.component.c"),
            Role::ActionServer => include_str!("../templates/roles/c/action-server.component.c"),
            Role::ActionClient => include_str!("../templates/roles/c/action-client.component.c"),
        }
    }

    /// The C++ typed component: `(header, source)`.
    #[must_use]
    pub fn cpp_component(self) -> (&'static str, &'static str) {
        match self {
            Role::Talker => (
                include_str!("../templates/roles/cpp/talker.component.hpp"),
                include_str!("../templates/roles/cpp/talker.component.cpp"),
            ),
            Role::Listener => (
                include_str!("../templates/roles/cpp/listener.component.hpp"),
                include_str!("../templates/roles/cpp/listener.component.cpp"),
            ),
            Role::Server => (
                include_str!("../templates/roles/cpp/server.component.hpp"),
                include_str!("../templates/roles/cpp/server.component.cpp"),
            ),
            Role::Client => (
                include_str!("../templates/roles/cpp/client.component.hpp"),
                include_str!("../templates/roles/cpp/client.component.cpp"),
            ),
            Role::ActionServer => (
                include_str!("../templates/roles/cpp/action-server.component.hpp"),
                include_str!("../templates/roles/cpp/action-server.component.cpp"),
            ),
            Role::ActionClient => (
                include_str!("../templates/roles/cpp/action-client.component.hpp"),
                include_str!("../templates/roles/cpp/action-client.component.cpp"),
            ),
        }
    }
}

/// The names a template's tokens stand for.
#[derive(Debug, Clone)]
pub struct Names<'a> {
    /// `@NODE@` — the node's ROS name.
    pub node: &'a str,
    /// `@NS@` — the C++ namespace.
    pub ns: &'a str,
    /// `@HEADER@` — the C++ component header's include path.
    pub header: &'a str,
}

/// Replace a template's tokens.
#[must_use]
pub fn render(template: &str, names: &Names<'_>) -> String {
    template
        .replace("@NODE@", names.node)
        .replace("@NS@", names.ns)
        .replace("@HEADER@", names.header)
}

/// A ROS node name (`[A-Za-z_][A-Za-z0-9_]*`). `ros2 pkg create --node-name`
/// takes the same shape, and every template spells it as a C/Rust string, a
/// component id and (for C) part of an identifier.
pub fn validate_node_name(s: &str) -> Result<(), String> {
    let mut chars = s.chars();
    let ok = match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "`{s}` is not a ROS node name: use letters, digits and `_`, not starting with a digit"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every template carries the node-name token exactly where the node is
    /// named, and no shape leaves a token behind after rendering.
    #[test]
    fn every_template_renders_with_no_token_left() {
        let names = Names {
            node: "my_node",
            ns: "my_pkg",
            header: "my_pkg/Talker.hpp",
        };
        for role in Role::ALL {
            let mut sources = vec![role.rust_node(), role.c_component()];
            sources.push(role.main_source(Language::C));
            sources.push(role.main_source(Language::Cpp));
            let (h, c) = role.cpp_component();
            sources.push(h);
            sources.push(c);
            for src in sources {
                let out = render(src, &names);
                for tok in ["@NODE@", "@NS@", "@HEADER@"] {
                    assert!(!out.contains(tok), "{}: {tok} left", role.name());
                }
            }
            assert!(
                role.rust_node().contains("@NODE@"),
                "{}: the Rust node does not take --node-name",
                role.name()
            );
            for lang in [Language::C, Language::Cpp] {
                assert!(
                    role.main_source(lang).contains("\"@NODE@\""),
                    "{} {lang}: the executable does not take --node-name",
                    role.name()
                );
            }
            assert!(
                role.rust_node()
                    .contains(&format!("pub struct {};", role.class())),
                "{}: Rust node type is not {}",
                role.name(),
                role.class()
            );
            let (h, _) = role.cpp_component();
            assert!(
                h.contains(&format!("class {} ", role.class()))
                    || h.contains(&format!("class {} {{", role.class())),
                "{}: C++ component class is not {}",
                role.name(),
                role.class()
            );
        }
    }

    /// Each role's sources name the interface package it depends on.
    #[test]
    fn every_template_uses_its_roles_interface() {
        for role in Role::ALL {
            let pkg = role.interface_package();
            assert!(
                role.rust_node().contains(&format!("use {pkg}::")),
                "{}",
                role.name()
            );
            assert!(
                role.main_source(Language::C).contains(pkg),
                "{}",
                role.name()
            );
            assert!(
                role.main_source(Language::Cpp).contains(pkg),
                "{}",
                role.name()
            );
            assert!(role.c_component().contains(pkg), "{}", role.name());
        }
    }

    // Issue 3054 -- the C/C++ client templates called every 500 ms while the
    // Rust client called once a second, and the C action server ticked at
    // 20 ms against C++'s 500 ms; nothing compared the languages, so a
    // tutorial contract written for one failed the census of the others.
    /// The entity kind a line of template code creates, by the call that
    /// creates it in rclc, nros-cpp or the Rust declarative API. Checked in
    /// this order, so an action client is never read as a service client.
    const KINDS: &[(&str, &[&str])] = &[
        (
            "action_server",
            &[
                "action_server_init",
                "create_action_server",
                "bind_action_server",
            ],
        ),
        (
            "action_client",
            &["action_client_init", "create_action_client"],
        ),
        (
            "client",
            &["client_init", "create_client", "create_service_client"],
        ),
        (
            "service",
            &["service_init(", "create_service", "bind_service"],
        ),
        (
            "subscription",
            &[
                "subscription_init",
                "create_subscription",
                "bind_subscription",
            ],
        ),
        ("publisher", &["publisher_init", "create_publisher"]),
        (
            "timer",
            &[
                "rclc_timer_init_default",
                "create_wall_timer",
                "create_timer",
            ],
        ),
    ];

    /// Code lines only: no comments, no preprocessor lines.
    fn code_lines(src: &str) -> impl Iterator<Item = &str> {
        src.lines()
            .map(|l| l.split("//").next().unwrap_or("").trim())
            .filter(|l| {
                !l.is_empty() && !l.starts_with('*') && !l.starts_with("/*") && !l.starts_with('#')
            })
    }

    /// A timer's period in ms, read from its creating line: rclc's
    /// nanoseconds (`500ULL * 1000000ULL`), nros-cpp's milliseconds (the
    /// first plain number argument) or a Rust `TimerDuration`.
    fn period_ms(line: &str) -> Option<u64> {
        let num = |t: &str| {
            t.trim()
                .trim_end_matches("ULL")
                .trim_end_matches("UL")
                .parse::<u64>()
                .ok()
        };
        for (f, scale) in [("from_secs(", 1000), ("from_millis(", 1)] {
            if let Some(rest) = line.split(f).nth(1) {
                return num(rest.split(')').next()?).map(|n| n * scale);
            }
        }
        let args = line.rsplit('(').next()?.split(')').next()?;
        for a in args.split(',') {
            let factors: Option<Vec<u64>> = a.split('*').map(num).collect();
            if let Some(f) = factors {
                let v: u64 = f.iter().product();
                return Some(if line.contains("rclc_timer_init_default") {
                    v / 1_000_000
                } else {
                    v
                });
            }
        }
        None
    }

    /// `(kinds other than timers, sorted; timer periods in ms, sorted)`.
    fn shape(src: &str) -> (Vec<&'static str>, Vec<u64>) {
        let (mut kinds, mut timers) = (Vec::new(), Vec::new());
        for line in code_lines(src) {
            let Some((k, _)) = KINDS
                .iter()
                .find(|(_, pats)| pats.iter().any(|p| line.contains(p)))
            else {
                continue;
            };
            if *k == "timer" {
                timers.push(period_ms(line).unwrap_or_else(|| panic!("no period in `{line}`")));
            } else {
                kinds.push(*k);
            }
        }
        kinds.sort_unstable();
        timers.sort_unstable();
        (kinds, timers)
    }

    /// The timer a C/C++ COMPONENT of `role` has and the Rust node does not:
    /// rclc and nros-cpp components do their action work from a timer tick
    /// (the executor offers them no other periodic hook), while the Rust
    /// declarative node does it in its tick callback, which creates no
    /// timer entity. One period across both languages, so a contract can
    /// state one row for C and C++.
    fn component_only_timer(role: Role) -> Option<u64> {
        match role {
            Role::ActionServer => Some(500),
            Role::ActionClient => Some(1000),
            _ => None,
        }
    }

    /// For every role, the Rust node, the C and C++ components and the C and
    /// C++ executables create the same entities, and the components and the
    /// Rust node run the same timers, except the stated component-only
    /// action timer. The executables' timers are compared with each other
    /// only: an executable issues its calls from its own loop.
    #[test]
    fn every_language_states_the_same_entities_and_periods() {
        for role in Role::ALL {
            let r = role.name();
            let rust = shape(role.rust_node());
            let c = shape(role.c_component());
            let (h, cc) = role.cpp_component();
            let cpp = shape(&format!("{h}\n{cc}"));
            let c_main = shape(role.main_source(Language::C));
            let cpp_main = shape(role.main_source(Language::Cpp));
            for (lang, s) in [
                ("C component", &c),
                ("C++ component", &cpp),
                ("C main", &c_main),
                ("C++ main", &cpp_main),
            ] {
                assert_eq!(
                    s.0, rust.0,
                    "{r}: the {lang} creates other entities than the Rust node"
                );
            }
            let mut want = rust.1.clone();
            want.extend(component_only_timer(role));
            want.sort_unstable();
            assert_eq!(
                c.1, want,
                "{r}: the C component's timers (ms) differ from the Rust node's"
            );
            assert_eq!(
                cpp.1, want,
                "{r}: the C++ component's timers (ms) differ from the Rust node's"
            );
            assert_eq!(
                c_main.1, cpp_main.1,
                "{r}: the C and C++ executables' timers (ms) differ"
            );
        }
    }

    /// The reader the parity test rests on: each spelling of a period.
    #[test]
    fn a_timer_period_reads_in_every_spelling() {
        assert_eq!(
            period_ms("rclc_timer_init_default(&t, NULL, 500ULL * 1000000ULL, cb);"),
            Some(500)
        );
        assert_eq!(
            period_ms("rclc_timer_init_default(&t, &s, 1000000000ULL, cb),"),
            Some(1000)
        );
        assert_eq!(
            period_ms("node.create_wall_timer<T, &T::f>(timer_, 1000, this);"),
            Some(1000)
        );
        assert_eq!(
            period_ms("create_timer_for_callback_name(\"x\", TimerDuration::from_secs(1))?;"),
            Some(1000)
        );
        assert_eq!(period_ms("TimerDuration::from_millis(250))?;"), Some(250));
    }

    #[test]
    fn node_names_follow_ros() {
        assert!(validate_node_name("talker_1").is_ok());
        assert!(validate_node_name("_x").is_ok());
        assert!(validate_node_name("1x").is_err());
        assert!(validate_node_name("my-node").is_err());
        assert!(validate_node_name("").is_err());
    }
}
