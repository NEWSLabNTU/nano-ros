//! The local backend under a real executor: an image opens it by name, and a
//! talker node's samples reach a listener node in the same process through
//! the executor's own dispatch, with no network at all.
// GitHub #7695.

use std::{cell::RefCell, rc::Rc};

use nros::{CdrReader, CdrWriter, DeserError, RosMessage, SerError};

extern crate nros_platform_cffi as _;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Count(i32);

impl nros::Serialize for Count {
    fn serialize(&self, w: &mut CdrWriter) -> Result<(), SerError> {
        w.write_i32(self.0)
    }
}
impl nros::Deserialize for Count {
    fn deserialize(r: &mut CdrReader) -> Result<Self, DeserError> {
        Ok(Self(r.read_i32()?))
    }
}
impl RosMessage for Count {
    const TYPE_NAME: &'static str = "std_msgs::msg::dds_::Int32_";
    const TYPE_HASH: &'static str = "TypeHashNotSupported";
}

#[test]
fn a_talker_and_a_listener_in_one_image_talk_through_the_executor() {
    nros_rmw_local::register().expect("register the local backend");
    let config = nros::ExecutorConfig::new("").rmw("local");
    let mut exec = nros::Executor::open(&config).expect("the local backend opens by name");

    let got = Rc::new(RefCell::new(Vec::new()));
    let listener = exec
        .node_builder("listener")
        .build()
        .expect("listener node");
    {
        let sink = got.clone();
        exec.node_mut(listener)
            .create_subscription::<Count, _>("/chatter", move |m: &Count| {
                sink.borrow_mut().push(m.0)
            })
            .expect("listener subscription");
    }
    let talker = exec.node_builder("talker").build().expect("talker node");
    let publisher = exec
        .node_mut(talker)
        .create_publisher::<Count>("/chatter")
        .expect("talker publisher");

    for i in 1..=3 {
        publisher.publish(Count(i)).expect("publish");
        exec.spin_some(core::time::Duration::from_millis(10))
            .expect("spin");
    }
    assert_eq!(*got.borrow(), vec![1, 2, 3], "every sample, in order, once");

    // A topic nobody subscribes to: the publish succeeds and nothing arrives.
    let other = exec
        .node_mut(talker)
        .create_publisher::<Count>("/elsewhere")
        .expect("second publisher");
    other.publish(Count(99)).expect("unmatched publish");
    exec.spin_some(core::time::Duration::from_millis(10))
        .expect("spin");
    assert_eq!(
        *got.borrow(),
        vec![1, 2, 3],
        "a different topic is not delivered"
    );
}
