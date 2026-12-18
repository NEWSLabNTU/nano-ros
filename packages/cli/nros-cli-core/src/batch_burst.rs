//! A zenoh topic whose publisher batches, against the subscriber's ring.
//!
//! With `zenoh.tx_batch` on, a publishing image queues samples in its
//! transport's write buffer and sends them every `zenoh.tx_batch_flush_ms`.
//! A subscribing image then receives one flush's worth at once, and its
//! receive ring (`zenoh.subscriber_ring_depth`, KEEP_LAST) keeps only the
//! newest of them. So a subscription needs a ring of at least the samples one
//! flush carries, plus one for the sample the executor is taking:
//!
//! ```text
//! depth >= ceil(rate x flush) + 1        100 Hz x 50 ms = 5, so 6
//! ```
//!
//! The knob's help states the same rule. This module checks it where the
//! build knows all three numbers: the topic's rate from a contract, and both
//! images' knobs. It is a warning, never a refusal: an image may accept the
//! loss (a topic only its newest sample matters for), and a publisher the
//! code declares express (`tx_express`) bypasses the batch, which no model
//! states, so every publisher is read as batched.
//!
//! A subscriber in the publisher's own image is not checked: zenoh-pico hands
//! a sample to its own session's subscriptions in the publish call, not
//! through the transport's batch.

// GitHub #6760.

use std::collections::{BTreeMap, BTreeSet};

use crate::queue_depth::RateMilliHz;

/// What one image states for the check. Every knob is `None` when the build
/// cannot resolve it, which skips the pairs it would decide.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageSide {
    pub id: String,
    /// `zenoh.tx_batch`, read only when the image publishes.
    pub tx_batch: Option<bool>,
    /// `zenoh.tx_batch_flush_ms`.
    pub flush_ms: Option<u64>,
    /// `zenoh.subscriber_ring_depth`, read only when the image subscribes.
    pub ring_depth: Option<u64>,
    /// Topics a node of this image publishes.
    pub publishes: BTreeSet<String>,
    /// Topics a node of this image subscribes to.
    pub subscribes: BTreeSet<String>,
    /// A topic's publish rate, as this image's model states it.
    pub rates: BTreeMap<String, RateMilliHz>,
}

/// One subscription that can lose samples to a batched publisher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchBurst {
    pub topic: String,
    pub publisher: String,
    pub subscriber: String,
    pub rate: RateMilliHz,
    pub flush_ms: u64,
    /// Samples one flush carries: `ceil(rate x flush)`.
    pub burst: u64,
    pub ring_depth: u64,
}

impl BatchBurst {
    /// The ring depth that keeps a whole flush.
    #[must_use]
    pub fn needed(&self) -> u64 {
        self.burst.saturating_add(1)
    }

    /// One warning line, naming both images, the numbers and the three fixes.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "topic `{topic}` from image `{p}` reaches image `{s}` in batches: \
             {rate} Hz x {flush} ms flush = up to {burst} sample(s) at once, but `{s}` \
             keeps {depth} (`zenoh.subscriber_ring_depth`), so it can drop samples. \
             Set `[image.{s}.knobs] zenoh.subscriber_ring_depth = {needed}`, shorten \
             `[image.{p}.knobs] zenoh.tx_batch_flush_ms`, or turn `zenoh.tx_batch` off on `{p}`",
            topic = self.topic,
            p = self.publisher,
            s = self.subscriber,
            rate = rate_text(self.rate),
            flush = self.flush_ms,
            burst = self.burst,
            depth = self.ring_depth,
            needed = self.needed(),
        )
    }
}

/// `1000` -> `1`, `12500` -> `12.5`: a rate as a contract would spell it.
fn rate_text(rate: RateMilliHz) -> String {
    let m = rate.milli_hz();
    if m.is_multiple_of(1000) {
        (m / 1000).to_string()
    } else {
        let s = format!("{}.{:03}", m / 1000, m % 1000);
        s.trim_end_matches('0').to_string()
    }
}

/// Samples one flush of `flush_ms` carries at `rate`: `ceil(rate x flush)`,
/// in integers. A zero flush still carries one sample at a time.
#[must_use]
pub fn burst(rate: RateMilliHz, flush_ms: u64) -> u64 {
    // milli_hz x ms / 10^6 samples.
    rate.milli_hz()
        .saturating_mul(flush_ms)
        .div_ceil(1_000_000)
        .max(1)
}

/// Every (topic, publishing image, subscribing image) whose ring is shallower
/// than one flush plus one. `together(a, b)` says whether images `a` and `b`
/// may run at the same time (two alternatives of one group never do). A
/// topic's rate is the highest any image's model states for it; a topic no
/// model rates is not checked.
#[must_use]
pub fn findings(images: &[ImageSide], together: impl Fn(&str, &str) -> bool) -> Vec<BatchBurst> {
    let mut rate_of: BTreeMap<&str, RateMilliHz> = BTreeMap::new();
    for img in images {
        for (topic, r) in &img.rates {
            let e = rate_of.entry(topic.as_str()).or_insert(*r);
            *e = (*e).max(*r);
        }
    }
    let mut out = Vec::new();
    for publisher in images {
        let (Some(true), Some(flush_ms)) = (publisher.tx_batch, publisher.flush_ms) else {
            continue;
        };
        for subscriber in images {
            if subscriber.id == publisher.id || !together(&publisher.id, &subscriber.id) {
                continue;
            }
            let Some(ring_depth) = subscriber.ring_depth else {
                continue;
            };
            for topic in publisher.publishes.intersection(&subscriber.subscribes) {
                let Some(&rate) = rate_of.get(topic.as_str()) else {
                    continue;
                };
                let burst = burst(rate, flush_ms);
                if burst.saturating_add(1) > ring_depth {
                    out.push(BatchBurst {
                        topic: topic.clone(),
                        publisher: publisher.id.clone(),
                        subscriber: subscriber.id.clone(),
                        rate,
                        flush_ms,
                        burst,
                        ring_depth,
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hz(v: f64) -> RateMilliHz {
        RateMilliHz::from_hz(v).unwrap()
    }

    fn publisher(id: &str, topic: &str, rate: f64, batch: bool, flush: u64) -> ImageSide {
        ImageSide {
            id: id.into(),
            tx_batch: Some(batch),
            flush_ms: Some(flush),
            ring_depth: Some(4),
            publishes: [topic.to_string()].into(),
            rates: [(topic.to_string(), hz(rate))].into(),
            ..Default::default()
        }
    }

    fn subscriber(id: &str, topic: &str, depth: u64) -> ImageSide {
        ImageSide {
            id: id.into(),
            tx_batch: Some(false),
            flush_ms: Some(50),
            ring_depth: Some(depth),
            subscribes: [topic.to_string()].into(),
            ..Default::default()
        }
    }

    fn all(_: &str, _: &str) -> bool {
        true
    }

    #[test]
    fn a_flush_carries_rate_times_period_rounded_up() {
        assert_eq!(burst(hz(100.0), 50), 5);
        assert_eq!(burst(hz(101.0), 50), 6);
        assert_eq!(burst(hz(12.5), 50), 1);
        assert_eq!(burst(hz(1000.0), 0), 1);
    }

    #[test]
    fn the_issue_case_warns_and_names_the_depth_that_keeps_a_flush() {
        let got = findings(
            &[
                publisher("talker", "/chatter", 100.0, true, 50),
                subscriber("listener", "/chatter", 4),
            ],
            all,
        );
        assert_eq!(got.len(), 1, "{got:?}");
        let f = &got[0];
        assert_eq!((f.burst, f.ring_depth, f.needed()), (5, 4, 6));
        let m = f.message();
        assert!(m.contains("100 Hz x 50 ms flush = up to 5"), "{m}");
        assert!(
            m.contains("[image.listener.knobs] zenoh.subscriber_ring_depth = 6"),
            "{m}"
        );
        assert!(m.contains("turn `zenoh.tx_batch` off on `talker`"), "{m}");
    }

    #[test]
    fn a_ring_one_deeper_than_the_burst_is_enough() {
        let imgs = [
            publisher("talker", "/chatter", 100.0, true, 50),
            subscriber("listener", "/chatter", 6),
        ];
        assert!(findings(&imgs, all).is_empty());
        let imgs = [
            publisher("talker", "/chatter", 100.0, true, 50),
            subscriber("listener", "/chatter", 5),
        ];
        assert_eq!(findings(&imgs, all).len(), 1);
    }

    #[test]
    fn an_unbatched_publisher_is_not_checked() {
        let imgs = [
            publisher("talker", "/chatter", 1000.0, false, 50),
            subscriber("listener", "/chatter", 1),
        ];
        assert!(findings(&imgs, all).is_empty());
    }

    #[test]
    fn a_subscriber_in_the_publishers_own_image_is_not_checked() {
        let mut both = publisher("solo", "/chatter", 100.0, true, 50);
        both.subscribes.insert("/chatter".into());
        both.ring_depth = Some(1);
        assert!(findings(&[both], all).is_empty());
    }

    #[test]
    fn alternatives_never_run_together_so_are_not_paired() {
        let imgs = [
            publisher("a", "/chatter", 100.0, true, 50),
            subscriber("b", "/chatter", 4),
        ];
        assert!(findings(&imgs, |_, _| false).is_empty());
    }

    #[test]
    fn an_unknown_knob_or_rate_skips_rather_than_guesses() {
        let mut p = publisher("talker", "/chatter", 100.0, true, 50);
        p.tx_batch = None;
        assert!(findings(&[p, subscriber("listener", "/chatter", 4)], all).is_empty());

        let mut p = publisher("talker", "/chatter", 100.0, true, 50);
        p.flush_ms = None;
        assert!(findings(&[p, subscriber("listener", "/chatter", 4)], all).is_empty());

        let mut s = subscriber("listener", "/chatter", 4);
        s.ring_depth = None;
        let p = publisher("talker", "/chatter", 100.0, true, 50);
        assert!(findings(&[p, s], all).is_empty());

        let mut p = publisher("talker", "/chatter", 100.0, true, 50);
        p.rates.clear();
        assert!(findings(&[p, subscriber("listener", "/chatter", 4)], all).is_empty());
    }

    #[test]
    fn the_subscribers_model_may_state_the_rate() {
        let mut p = publisher("talker", "/chatter", 100.0, true, 50);
        p.rates.clear();
        let mut s = subscriber("listener", "/chatter", 4);
        s.rates.insert("/chatter".into(), hz(100.0));
        assert_eq!(findings(&[p, s], all).len(), 1);
    }

    #[test]
    fn a_fractional_rate_reads_as_the_contract_spells_it() {
        assert_eq!(rate_text(hz(12.5)), "12.5");
        assert_eq!(rate_text(hz(100.0)), "100");
        assert_eq!(rate_text(hz(0.25)), "0.25");
    }
}
