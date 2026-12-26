//! `ModelSpec`: a small, generator-friendly description of an image, built
//! into the REAL model types (`SystemModel`, `WcetProfile`) the derivation
//! reads. Plain data with public fields, so a property-test generator can
//! fill it as easily as the builder methods below.

use std::collections::{BTreeMap, BTreeSet};

use nros_orchestration_ir::{
    CallbackGroupDecl, DEFAULT_SCHED_TASK,
    dispatch::{CodeGroups, DeclaredGroup, DispatchTarget},
    rtos_realizer::sched_caps_for,
    wcet::{BoundaryWcet, WcetProfile},
};
use ros_launch_manifest_model::{
    NodeInstance, PathContract, ServiceWiring, SrvContract, SubContract, SuperviseContract,
    SuperviseMechanism, SyncContract, SyncPolicy, SystemModel, TopicContract, TopicWiring,
};
use ros_launch_manifest_sched::{EffectiveTrigger, TaskDef, TaskPlatformSpec};

/// A path's trigger.
#[derive(Clone, Debug)]
pub enum Trigger {
    Timer {
        hz: f64,
        jitter_ms: Option<f64>,
    },
    /// The local names of the node's input endpoints.
    Input(Vec<String>),
    Once,
    Aperiodic,
    /// Released by an E2E verdict on every protected topic (ros-contract
    /// v0.3.70).
    E2eVerdict,
    Unclassified,
}

#[derive(Clone, Debug)]
pub struct PathSpec {
    pub name: String,
    pub trigger: Trigger,
    /// Local endpoint names.
    pub outputs: Vec<String>,
    pub max_latency_ms: Option<f64>,
    pub sync: bool,
    /// `supervise:` with this route deadline, ms.
    pub supervise: Option<f64>,
}

#[derive(Clone, Debug)]
pub enum InputKind {
    Subscription { topic: String },
    ServiceServer { service: String },
}

#[derive(Clone, Debug)]
pub struct InputSpec {
    pub name: String,
    pub kind: InputKind,
    pub min_interarrival_ms: Option<f64>,
    pub max_rate_hz: Option<f64>,
    /// The subscribed topic's `rate` (subscriptions only).
    pub topic_rate_hz: Option<f64>,
    /// `(Q, P)`, ms.
    pub reservation: Option<(f64, f64)>,
    /// A server's `max_response`, ms.
    pub max_response_ms: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct ClientSpec {
    pub name: String,
    pub service: String,
}

#[derive(Clone, Debug)]
pub struct ActionSpec {
    pub name: String,
    pub action: String,
    pub server: bool,
}

#[derive(Clone, Debug)]
pub struct GroupSpec {
    pub id: String,
    pub reentrant: bool,
    /// Bound to this sched task by the model (`execution.bindings`).
    pub task: Option<String>,
    /// Local names of the member callbacks (endpoints or paths).
    pub members: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct NodeSpec {
    /// The node FQN, `/name`.
    pub fqn: String,
    pub paths: Vec<PathSpec>,
    pub inputs: Vec<InputSpec>,
    pub clients: Vec<ClientSpec>,
    pub actions: Vec<ActionSpec>,
    pub groups: Vec<GroupSpec>,
}

#[derive(Clone, Debug)]
pub struct TaskSpec {
    pub name: String,
    pub core: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct ModelSpec {
    pub nodes: Vec<NodeSpec>,
    pub tasks: Vec<TaskSpec>,
    /// `"<node>/<path>"` -> execution-time bound, microseconds.
    pub wcet_us: BTreeMap<String, u64>,
    /// The target's sched-task key.
    pub target: String,
    /// Overrides the target's affinity capability.
    pub affinity: bool,
}

impl Default for ModelSpec {
    fn default() -> Self {
        ModelSpec {
            nodes: Vec::new(),
            tasks: Vec::new(),
            wcet_us: BTreeMap::new(),
            target: "zephyr".to_string(),
            affinity: true,
        }
    }
}

impl InputSpec {
    pub fn sub(name: &str, topic: &str) -> Self {
        InputSpec {
            name: name.to_string(),
            kind: InputKind::Subscription {
                topic: topic.to_string(),
            },
            min_interarrival_ms: None,
            max_rate_hz: None,
            topic_rate_hz: None,
            reservation: None,
            max_response_ms: None,
        }
    }

    pub fn server(name: &str, service: &str) -> Self {
        InputSpec {
            kind: InputKind::ServiceServer {
                service: service.to_string(),
            },
            ..InputSpec::sub(name, "")
        }
    }

    pub fn min_interarrival(mut self, ms: f64) -> Self {
        self.min_interarrival_ms = Some(ms);
        self
    }

    pub fn max_rate(mut self, hz: f64) -> Self {
        self.max_rate_hz = Some(hz);
        self
    }

    pub fn topic_rate(mut self, hz: f64) -> Self {
        self.topic_rate_hz = Some(hz);
        self
    }

    pub fn reservation(mut self, q_ms: f64, p_ms: f64) -> Self {
        self.reservation = Some((q_ms, p_ms));
        self
    }

    pub fn max_response(mut self, ms: f64) -> Self {
        self.max_response_ms = Some(ms);
        self
    }
}

impl PathSpec {
    pub fn new(name: &str, trigger: Trigger) -> Self {
        PathSpec {
            name: name.to_string(),
            trigger,
            outputs: Vec::new(),
            max_latency_ms: None,
            sync: false,
            supervise: None,
        }
    }

    pub fn timer(name: &str, hz: f64) -> Self {
        PathSpec::new(
            name,
            Trigger::Timer {
                hz,
                jitter_ms: None,
            },
        )
    }

    pub fn on(name: &str, inputs: &[&str]) -> Self {
        PathSpec::new(
            name,
            Trigger::Input(inputs.iter().map(|s| s.to_string()).collect()),
        )
    }

    pub fn outputs(mut self, outs: &[&str]) -> Self {
        self.outputs = outs.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn max_latency(mut self, ms: f64) -> Self {
        self.max_latency_ms = Some(ms);
        self
    }

    pub fn jitter(mut self, ms: f64) -> Self {
        if let Trigger::Timer { jitter_ms, .. } = &mut self.trigger {
            *jitter_ms = Some(ms);
        }
        self
    }

    pub fn sync(mut self) -> Self {
        self.sync = true;
        self
    }

    pub fn supervise(mut self, deadline_ms: f64) -> Self {
        self.supervise = Some(deadline_ms);
        self
    }
}

impl NodeSpec {
    pub fn new(fqn: &str) -> Self {
        NodeSpec {
            fqn: fqn.to_string(),
            paths: Vec::new(),
            inputs: Vec::new(),
            clients: Vec::new(),
            actions: Vec::new(),
            groups: Vec::new(),
        }
    }

    pub fn path(mut self, p: PathSpec) -> Self {
        self.paths.push(p);
        self
    }

    pub fn input(mut self, i: InputSpec) -> Self {
        self.inputs.push(i);
        self
    }

    pub fn client(mut self, name: &str, service: &str) -> Self {
        self.clients.push(ClientSpec {
            name: name.to_string(),
            service: service.to_string(),
        });
        self
    }

    pub fn action(mut self, name: &str, action: &str, server: bool) -> Self {
        self.actions.push(ActionSpec {
            name: name.to_string(),
            action: action.to_string(),
            server,
        });
        self
    }

    pub fn group(
        mut self,
        id: &str,
        reentrant: bool,
        task: Option<&str>,
        members: &[&str],
    ) -> Self {
        self.groups.push(GroupSpec {
            id: id.to_string(),
            reentrant,
            task: task.map(str::to_string),
            members: members.iter().map(|s| s.to_string()).collect(),
        });
        self
    }

    fn r(&self, local: &str) -> String {
        format!("{}/{local}", self.fqn)
    }
}

impl ModelSpec {
    pub fn new() -> Self {
        ModelSpec::default()
    }

    pub fn node(mut self, n: NodeSpec) -> Self {
        self.nodes.push(n);
        self
    }

    pub fn task(mut self, name: &str, core: Option<u32>) -> Self {
        self.tasks.push(TaskSpec {
            name: name.to_string(),
            core,
        });
        self
    }

    pub fn exec(mut self, boundary: &str, us: u64) -> Self {
        self.wcet_us.insert(boundary.to_string(), us);
        self
    }

    pub fn target(mut self, rtos: &str, affinity: bool) -> Self {
        self.target = rtos.to_string();
        self.affinity = affinity;
        self
    }

    /// The SystemModel this spec describes.
    pub fn model(&self) -> SystemModel {
        let mut m = SystemModel::default();
        for n in &self.nodes {
            m.structure
                .nodes
                .insert(n.fqn.clone(), NodeInstance::default());
            for i in &n.inputs {
                let ep = n.r(&i.name);
                match &i.kind {
                    InputKind::Subscription { topic } => {
                        m.structure
                            .topics
                            .entry(topic.clone())
                            .or_insert_with(|| TopicWiring {
                                msg_type: "std_msgs/msg/Empty".to_string(),
                                ..Default::default()
                            })
                            .subscribers
                            .push(ep.clone());
                        if let Some(hz) = i.topic_rate_hz {
                            m.contracts.topics.insert(
                                topic.clone(),
                                TopicContract {
                                    rate_hz: Some(hz),
                                    ..Default::default()
                                },
                            );
                        }
                        m.contracts.sub_endpoints.insert(
                            ep,
                            SubContract {
                                min_interarrival_ms: i.min_interarrival_ms,
                                max_rate_hz: i.max_rate_hz,
                                budget_ms: i.reservation.map(|(q, _)| q),
                                budget_period_ms: i.reservation.map(|(_, p)| p),
                                ..Default::default()
                            },
                        );
                    }
                    InputKind::ServiceServer { service } => {
                        service_wiring(&mut m, service).server.push(ep.clone());
                        m.contracts.srv_endpoints.insert(
                            ep,
                            SrvContract {
                                max_response_ms: i.max_response_ms,
                                min_interarrival_ms: i.min_interarrival_ms,
                                budget_ms: i.reservation.map(|(q, _)| q),
                                budget_period_ms: i.reservation.map(|(_, p)| p),
                                ..Default::default()
                            },
                        );
                    }
                }
            }
            for c in &n.clients {
                service_wiring(&mut m, &c.service).client.push(n.r(&c.name));
            }
            for a in &n.actions {
                let w = m
                    .structure
                    .actions
                    .entry(a.action.clone())
                    .or_insert_with(|| ServiceWiring {
                        srv_type: "example_interfaces/action/Fibonacci".to_string(),
                        ..Default::default()
                    });
                if a.server {
                    w.server.push(n.r(&a.name));
                } else {
                    w.client.push(n.r(&a.name));
                }
            }
            for p in &n.paths {
                let key = n.r(&p.name);
                let (trigger, jitter, input) = match &p.trigger {
                    Trigger::Timer { hz, jitter_ms } => (
                        EffectiveTrigger::Timer { rate_hz: *hz },
                        *jitter_ms,
                        Vec::new(),
                    ),
                    Trigger::Input(eps) => (
                        EffectiveTrigger::Input(eps.clone()),
                        None,
                        eps.iter().map(|e| n.r(e)).collect(),
                    ),
                    Trigger::Once => (EffectiveTrigger::Once, None, Vec::new()),
                    Trigger::Aperiodic => (EffectiveTrigger::Aperiodic, None, Vec::new()),
                    Trigger::E2eVerdict => (
                        EffectiveTrigger::E2eVerdict(
                            ros_launch_manifest_types::E2eVerdictTrigger {
                                topics: ros_launch_manifest_types::VerdictTopics::All,
                                depth: 1,
                            },
                        ),
                        None,
                        Vec::new(),
                    ),
                    Trigger::Unclassified => (EffectiveTrigger::Unclassified, None, Vec::new()),
                };
                m.contracts.node_paths.insert(
                    key.clone(),
                    PathContract {
                        input,
                        output: p.outputs.iter().map(|o| n.r(o)).collect(),
                        trigger: Some(trigger),
                        timer_jitter_ms: jitter,
                        sync: p.sync.then_some(SyncContract {
                            policy: SyncPolicy::Exact,
                            max_interval_ms: Some(10.0),
                            timeout_ms: None,
                        }),
                        max_latency_ms: p.max_latency_ms,
                        supervise: p.supervise.map(|d| SuperviseContract {
                            route_deadline_ms: d,
                            reaction: key.clone(),
                            mechanism: SuperviseMechanism::Timer,
                        }),
                        ..Default::default()
                    },
                );
            }
            for g in &n.groups {
                if let Some(t) = &g.task {
                    m.execution
                        .bindings
                        .insert(format!("{}/{}", n.fqn, g.id), t.clone());
                }
            }
        }
        for t in &self.tasks {
            let spec = TaskPlatformSpec {
                priority: ros_launch_manifest_sched::types::Priority::Level(1),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: None,
                core: t.core,
                sched_class: None,
                preempt_threshold: None,
                deadline: None,
                budget: None,
                period: None,
                time_slice: None,
            };
            let mut def = TaskDef::default();
            match self.target.as_str() {
                "zephyr" => def.zephyr = Some(spec),
                "freertos" => def.freertos = Some(spec),
                "threadx" => def.threadx = Some(spec),
                "nuttx" => def.nuttx = Some(spec),
                _ => def.posix = Some(spec),
            }
            m.execution.tasks.insert(t.name.clone(), def);
        }
        m
    }

    /// The execution-time profile: a 1 MHz clock, so a cycle is a
    /// microsecond, each bound explicit.
    pub fn wcet(&self) -> WcetProfile {
        WcetProfile {
            cpu: "test".to_string(),
            clock_hz: Some(1_000_000),
            profile: "rtf".to_string(),
            measured_at_commit: "0000000".to_string(),
            counter_valid: true,
            source: "rtf".to_string(),
            margin_percent: None,
            coverage: None,
            pieces: Default::default(),
            hooks: Default::default(),
            boundaries: self
                .wcet_us
                .iter()
                .map(|(k, us)| {
                    (
                        k.clone(),
                        BoundaryWcet {
                            suspension: None,
                            min_observed_cycles: *us,
                            max_observed_cycles: *us,
                            iterations: 1,
                            bound_cycles: Some(*us),
                            bound_method: None,
                        },
                    )
                })
                .collect(),
        }
    }

    /// The groups the nodes' code declares.
    pub fn groups(&self) -> CodeGroups {
        let mut out = CodeGroups::default();
        for n in &self.nodes {
            if n.groups.is_empty() {
                continue;
            }
            out.nodes.insert(
                n.fqn.clone(),
                n.groups
                    .iter()
                    .map(|g| DeclaredGroup {
                        decl: CallbackGroupDecl {
                            id: g.id.clone(),
                            r#type: if g.reentrant {
                                "Reentrant"
                            } else {
                                "MutuallyExclusive"
                            }
                            .to_string(),
                            sched_task: DEFAULT_SCHED_TASK.to_string(),
                        },
                        members: g.members.iter().cloned().collect::<BTreeSet<_>>(),
                    })
                    .collect(),
            );
        }
        out
    }

    /// The target, its affinity as the spec states.
    pub fn dispatch_target(&self) -> DispatchTarget {
        let mut caps = sched_caps_for(&self.target);
        caps.affinity = self.affinity;
        DispatchTarget {
            rtos: self.target.clone(),
            caps,
        }
    }
}

fn service_wiring<'a>(m: &'a mut SystemModel, service: &str) -> &'a mut ServiceWiring {
    m.structure
        .services
        .entry(service.to_string())
        .or_insert_with(|| ServiceWiring {
            srv_type: "std_srvs/srv/Trigger".to_string(),
            ..Default::default()
        })
}
