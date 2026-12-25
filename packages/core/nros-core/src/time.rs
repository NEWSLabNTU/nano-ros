//! ROS time types.
//!
//! Provides [`Time`] (seconds + nanoseconds) and [`Duration`] with
//! arithmetic, conversions, and CDR serialization. All types are `no_std`
//! compatible and use integer arithmetic only (no `f64::floor`/`f64::abs`).

use core::ops::{Add, Sub};
use nros_serdes::{CdrReader, CdrWriter, DeserError, Deserialize, SerError, Serialize};

/// Nanoseconds per second
const NANOS_PER_SEC: i64 = 1_000_000_000;

/// Split a signed nanosecond count into the ROS `(sec, nanosec)` form:
/// `sec` is the FLOOR of the seconds and `nanosec` is in `[0, 1e9)`, as
/// `builtin_interfaces` normalises, so `-1.5 s` is `(-2, 500_000_000)` and
/// `sec * 1e9 + nanosec` gives the count back.
///
/// A count whose seconds fall outside `i32` saturates to the nearest
/// representable value (`i32::MIN` s + 0 ns, or `i32::MAX` s + 999_999_999 ns)
/// instead of wrapping.
// GitHub #7801 -- `Time::from_nanos` used `%` (a negative remainder cast to
// u32 wrapped past 1e9), and `Duration::from_nanos` took its absolute value
// (-1.5 s came back as -0.5 s). Every signed conversion goes through here.
const fn split_nanos(nanos: i64) -> (i32, u32) {
    let sec = nanos.div_euclid(NANOS_PER_SEC);
    if sec < i32::MIN as i64 {
        return (i32::MIN, 0);
    }
    if sec > i32::MAX as i64 {
        return (i32::MAX, (NANOS_PER_SEC - 1) as u32);
    }
    (sec as i32, nanos.rem_euclid(NANOS_PER_SEC) as u32)
}

/// Split a float seconds value into (sec, nanosec) without using `f64::floor()`/`f64::abs()`
/// which require `std`. Uses integer truncation with correction for negative values.
fn split_secs_f64(secs: f64) -> (i32, u32) {
    let truncated = secs as i32;
    // `as i32` truncates toward zero; floor rounds toward negative infinity.
    // Correct for negative values with a fractional part.
    let sec = if (truncated as f64) > secs {
        truncated - 1
    } else {
        truncated
    };
    let frac = secs - sec as f64;
    // frac should be in [0, 1), but guard against float imprecision
    let frac = if frac < 0.0 { -frac } else { frac };
    let nanosec = (frac * NANOS_PER_SEC as f64) as u32;
    (sec, nanosec)
}

/// A generated message whose field set is `{ sec: i32, nanosec: u32 }` —
/// `builtin_interfaces/msg/Time` and its `Duration` twin.
///
/// **This is the Rust substitute for a C++ template parameter.** `nros-cpp`
/// spells the same conversion as
/// `template <typename TimeMsgT> void Time::to_msg(TimeMsgT&)`
/// (`packages/api/nros-cpp/include/rclcpp/time.hpp`), which binds structurally to
/// anything carrying `sec` / `nanosec`. Rust has no structural bound, so the same
/// trick needs an AUTHORED trait that `rosidl-codegen` implements for every
/// generated message with that exact field set — the same binding set the C++
/// template has, decided by SHAPE rather than by a hard-coded package name.
///
/// Why the trait lives here and the impl does not: `nros-core` can never name a
/// message type. Every generated message crate depends on `nros-core`, so a
/// dependency the other way is a cycle, and message types are generated per USER
/// package — there is no one crate for the client library
/// to name. The trait is the seam that lets the conversion cross that edge
/// without an edge.
///
/// Implemented by codegen; nothing in this crate implements it.
pub trait SecNanosecMsg: Sized {
    /// Build the message from an already-decomposed timestamp.
    ///
    /// Infallible by construction — both components are already the message's
    /// own field types. See [`Time::to_ros_msg`] for why no `Result` appears
    /// here.
    fn from_sec_nanosec(sec: i32, nanosec: u32) -> Self;
}

/// ROS Time representation
///
/// Matches `builtin_interfaces/msg/Time`:
/// - `sec`: Seconds since epoch (signed for pre-epoch times)
/// - `nanosec`: Nanoseconds within the second (0-999999999)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord)]
pub struct Time {
    /// Seconds component
    pub sec: i32,
    /// Nanoseconds component (0-999999999)
    pub nanosec: u32,
}

impl Time {
    /// Create a new Time
    pub const fn new(sec: i32, nanosec: u32) -> Self {
        Self { sec, nanosec }
    }

    /// Create a Time representing zero
    pub const fn zero() -> Self {
        Self { sec: 0, nanosec: 0 }
    }

    /// Check if this time is zero
    pub const fn is_zero(&self) -> bool {
        self.sec == 0 && self.nanosec == 0
    }

    /// Create a Time from nanoseconds since epoch
    ///
    /// A negative count is before the epoch: `sec` is the floor and
    /// `nanosec` stays in `[0, 1e9)`. Seconds outside `i32` saturate.
    pub const fn from_nanos(nanos: i64) -> Self {
        let (sec, nanosec) = split_nanos(nanos);
        Self { sec, nanosec }
    }

    /// Convert to total nanoseconds since epoch
    pub const fn to_nanos(&self) -> i64 {
        (self.sec as i64) * NANOS_PER_SEC + (self.nanosec as i64)
    }

    /// Create a Time from a Duration (treating duration as time since epoch)
    pub const fn from_duration(d: Duration) -> Self {
        Self {
            sec: d.sec,
            nanosec: d.nanosec,
        }
    }

    /// Convert to Duration (treating time as duration since epoch)
    pub const fn as_duration(&self) -> Duration {
        Duration {
            sec: self.sec,
            nanosec: self.nanosec,
        }
    }

    /// Create a Time from seconds (float)
    pub fn from_secs_f64(secs: f64) -> Self {
        let (sec, nanosec) = split_secs_f64(secs);
        Self { sec, nanosec }
    }

    /// Convert to seconds (float)
    pub fn to_secs_f64(&self) -> f64 {
        self.sec as f64 + (self.nanosec as f64 / NANOS_PER_SEC as f64)
    }

    /// Stamp a generated `builtin_interfaces/msg/Time` — the single most common
    /// thing a publisher does.
    ///
    /// ```ignore
    /// msg.header.stamp = node.now().to_ros_msg();
    /// ```
    ///
    /// The return type is inferred from the call site; any generated message
    /// with the `{ sec, nanosec }` field set satisfies [`SecNanosecMsg`], which
    /// is the same binding set the C++ `Time::to_msg` template has.
    ///
    /// **INFALLIBLE, deliberately.** `rclrs::Time::to_ros_msg` returns
    /// `Result<builtin_interfaces::msg::Time, TryFromIntError>` because its
    /// `Time` holds `i64` nanoseconds and narrowing to `sec: i32` can overflow.
    /// Ours ALREADY IS `{ sec: i32, nanosec: u32 }`, so this is two field copies
    /// and cannot fail. Wrapping it in a `Result` so a ported `t.to_ros_msg()?`
    /// keeps compiling would hide a difference instead of making the compiler
    /// point at it — the inverse of the rule that a port fails to compile
    /// rather than compiles and differs. A ported `?` fails to compile,
    /// locally, with one character to fix.
    pub fn to_ros_msg<M: SecNanosecMsg>(&self) -> M {
        M::from_sec_nanosec(self.sec, self.nanosec)
    }
}

impl Add<Duration> for Time {
    type Output = Time;

    fn add(self, rhs: Duration) -> Self::Output {
        let total_nanos = self.to_nanos() + rhs.to_nanos();
        Time::from_nanos(total_nanos)
    }
}

impl Sub<Duration> for Time {
    type Output = Time;

    fn sub(self, rhs: Duration) -> Self::Output {
        let total_nanos = self.to_nanos() - rhs.to_nanos();
        Time::from_nanos(total_nanos)
    }
}

impl Sub<Time> for Time {
    type Output = Duration;

    fn sub(self, rhs: Time) -> Self::Output {
        let diff_nanos = self.to_nanos() - rhs.to_nanos();
        Duration::from_nanos(diff_nanos)
    }
}

impl Serialize for Time {
    fn serialize(&self, writer: &mut CdrWriter) -> Result<(), SerError> {
        writer.write_i32(self.sec)?;
        writer.write_u32(self.nanosec)?;
        Ok(())
    }
}

impl Deserialize for Time {
    fn deserialize(reader: &mut CdrReader) -> Result<Self, DeserError> {
        Ok(Self {
            sec: reader.read_i32()?,
            nanosec: reader.read_u32()?,
        })
    }
}

/// ROS Duration representation
///
/// Matches `builtin_interfaces/msg/Duration`:
/// - `sec`: Seconds (signed for negative durations)
/// - `nanosec`: Nanoseconds (0-999999999)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord)]
pub struct Duration {
    /// Seconds component
    pub sec: i32,
    /// Nanoseconds component (0-999999999)
    pub nanosec: u32,
}

impl Duration {
    /// Create a new Duration
    pub const fn new(sec: i32, nanosec: u32) -> Self {
        Self { sec, nanosec }
    }

    /// Create a Duration representing zero
    pub const fn zero() -> Self {
        Self { sec: 0, nanosec: 0 }
    }

    /// Check if this duration is zero
    pub const fn is_zero(&self) -> bool {
        self.sec == 0 && self.nanosec == 0
    }

    /// Create a Duration from seconds
    pub const fn from_secs(secs: i32) -> Self {
        Self {
            sec: secs,
            nanosec: 0,
        }
    }

    /// Create a Duration from milliseconds
    ///
    /// Normalised as [`Duration::from_nanos`]; seconds outside `i32` saturate.
    pub const fn from_millis(millis: i64) -> Self {
        let (sec, nanosec) = split_nanos(millis.saturating_mul(1_000_000));
        Self { sec, nanosec }
    }

    /// Create a Duration from nanoseconds
    ///
    /// A negative duration keeps `nanosec` in `[0, 1e9)` with `sec` the
    /// floor, as ROS normalises: `-1.5 s` is `sec = -2, nanosec = 500_000_000`.
    /// Seconds outside `i32` saturate.
    pub const fn from_nanos(nanos: i64) -> Self {
        let (sec, nanosec) = split_nanos(nanos);
        Self { sec, nanosec }
    }

    /// Convert to total nanoseconds
    pub const fn to_nanos(&self) -> i64 {
        (self.sec as i64) * NANOS_PER_SEC + (self.nanosec as i64)
    }

    /// Create a Duration from seconds (float)
    pub fn from_secs_f64(secs: f64) -> Self {
        let (sec, nanosec) = split_secs_f64(secs);
        Self { sec, nanosec }
    }

    /// Convert to seconds (float)
    pub fn to_secs_f64(&self) -> f64 {
        self.sec as f64 + (self.nanosec as f64 / NANOS_PER_SEC as f64)
    }
}

impl Add for Duration {
    type Output = Duration;

    fn add(self, rhs: Duration) -> Self::Output {
        let total_nanos = self.to_nanos() + rhs.to_nanos();
        Duration::from_nanos(total_nanos)
    }
}

impl Sub for Duration {
    type Output = Duration;

    fn sub(self, rhs: Duration) -> Self::Output {
        let diff_nanos = self.to_nanos() - rhs.to_nanos();
        Duration::from_nanos(diff_nanos)
    }
}

impl Serialize for Duration {
    fn serialize(&self, writer: &mut CdrWriter) -> Result<(), SerError> {
        writer.write_i32(self.sec)?;
        writer.write_u32(self.nanosec)?;
        Ok(())
    }
}

impl Deserialize for Duration {
    fn deserialize(reader: &mut CdrReader) -> Result<Self, DeserError> {
        Ok(Self {
            sec: reader.read_i32()?,
            nanosec: reader.read_u32()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for a generated `builtin_interfaces/msg/Time`. This crate
    /// cannot name the real one — that edge is the whole reason
    /// [`SecNanosecMsg`] exists — so the trait's contract is checked here and
    /// the CODEGEN side of it is checked where a generated crate is available
    /// (`packages/testing/nros-tests/tests/time_to_ros_msg.rs`).
    #[derive(Debug, PartialEq)]
    struct FakeTimeMsg {
        sec: i32,
        nanosec: u32,
    }

    impl SecNanosecMsg for FakeTimeMsg {
        fn from_sec_nanosec(sec: i32, nanosec: u32) -> Self {
            Self { sec, nanosec }
        }
    }

    #[test]
    fn to_ros_msg_copies_both_fields_and_cannot_fail() {
        let t = Time::new(1_234_567_890, 123_456_789);
        // No `?`, no `.unwrap()`: the return type IS the message. Upstream's
        // `Result` is upstream's `i64` narrowing, which ours does not do.
        let msg: FakeTimeMsg = t.to_ros_msg();
        assert_eq!(
            msg,
            FakeTimeMsg {
                sec: 1_234_567_890,
                nanosec: 123_456_789
            }
        );
    }

    #[test]
    fn to_ros_msg_carries_a_pre_epoch_stamp_unchanged() {
        // `sec` is signed and `nanosec` is not; a pre-epoch stamp is two field
        // copies like any other, with no renormalisation on the way out.
        let t = Time::new(-5, 999_999_999);
        let msg: FakeTimeMsg = t.to_ros_msg();
        assert_eq!(msg.sec, -5);
        assert_eq!(msg.nanosec, 999_999_999);
    }

    #[test]
    fn test_time_roundtrip() {
        let mut buf = [0u8; 16];
        let time = Time::new(1234567890, 123456789);

        let mut writer = CdrWriter::new(&mut buf);
        time.serialize(&mut writer).unwrap();

        let mut reader = CdrReader::new(&buf);
        let result = Time::deserialize(&mut reader).unwrap();
        assert_eq!(result, time);
    }

    #[test]
    fn test_duration_roundtrip() {
        let mut buf = [0u8; 16];
        let duration = Duration::new(-10, 500000000);

        let mut writer = CdrWriter::new(&mut buf);
        duration.serialize(&mut writer).unwrap();

        let mut reader = CdrReader::new(&buf);
        let result = Duration::deserialize(&mut reader).unwrap();
        assert_eq!(result, duration);
    }

    #[test]
    fn test_time_from_nanos() {
        let time = Time::from_nanos(1_500_000_000);
        assert_eq!(time.sec, 1);
        assert_eq!(time.nanosec, 500_000_000);
    }

    #[test]
    fn test_time_to_nanos() {
        let time = Time::new(2, 500_000_000);
        assert_eq!(time.to_nanos(), 2_500_000_000);
    }

    #[test]
    fn test_time_add_duration() {
        let time = Time::new(10, 500_000_000);
        let duration = Duration::new(5, 700_000_000);
        let result = time + duration;
        assert_eq!(result.sec, 16);
        assert_eq!(result.nanosec, 200_000_000);
    }

    #[test]
    fn test_time_sub_duration() {
        let time = Time::new(10, 500_000_000);
        let duration = Duration::new(3, 200_000_000);
        let result = time - duration;
        assert_eq!(result.sec, 7);
        assert_eq!(result.nanosec, 300_000_000);
    }

    #[test]
    fn test_time_sub_time() {
        let t1 = Time::new(10, 500_000_000);
        let t2 = Time::new(7, 200_000_000);
        let result = t1 - t2;
        assert_eq!(result.sec, 3);
        assert_eq!(result.nanosec, 300_000_000);
    }

    #[test]
    fn test_time_from_duration() {
        let duration = Duration::new(5, 123456789);
        let time = Time::from_duration(duration);
        assert_eq!(time.sec, 5);
        assert_eq!(time.nanosec, 123456789);
    }

    #[test]
    fn test_time_as_duration() {
        let time = Time::new(5, 123456789);
        let duration = time.as_duration();
        assert_eq!(duration.sec, 5);
        assert_eq!(duration.nanosec, 123456789);
    }

    #[test]
    fn test_time_ordering() {
        let t1 = Time::new(10, 0);
        let t2 = Time::new(10, 500_000_000);
        let t3 = Time::new(11, 0);
        assert!(t1 < t2);
        assert!(t2 < t3);
    }

    #[test]
    fn test_duration_from_nanos() {
        let duration = Duration::from_nanos(2_500_000_000);
        assert_eq!(duration.sec, 2);
        assert_eq!(duration.nanosec, 500_000_000);
    }

    #[test]
    fn test_duration_to_nanos() {
        let duration = Duration::new(3, 250_000_000);
        assert_eq!(duration.to_nanos(), 3_250_000_000);
    }

    #[test]
    fn test_duration_add() {
        let d1 = Duration::new(2, 500_000_000);
        let d2 = Duration::new(1, 700_000_000);
        let result = d1 + d2;
        assert_eq!(result.sec, 4);
        assert_eq!(result.nanosec, 200_000_000);
    }

    #[test]
    fn test_duration_sub() {
        let d1 = Duration::new(5, 500_000_000);
        let d2 = Duration::new(2, 200_000_000);
        let result = d1 - d2;
        assert_eq!(result.sec, 3);
        assert_eq!(result.nanosec, 300_000_000);
    }

    #[test]
    fn test_duration_ordering() {
        let d1 = Duration::new(1, 0);
        let d2 = Duration::new(1, 500_000_000);
        let d3 = Duration::new(2, 0);
        assert!(d1 < d2);
        assert!(d2 < d3);
    }

    #[test]
    fn test_time_secs_f64() {
        let time = Time::from_secs_f64(1.5);
        assert_eq!(time.sec, 1);
        assert_eq!(time.nanosec, 500_000_000);

        let secs = time.to_secs_f64();
        assert!((secs - 1.5).abs() < 0.000001);
    }

    #[test]
    fn test_duration_secs_f64() {
        let duration = Duration::from_secs_f64(2.25);
        assert_eq!(duration.sec, 2);
        assert_eq!(duration.nanosec, 250_000_000);

        let secs = duration.to_secs_f64();
        assert!((secs - 2.25).abs() < 0.000001);
    }

    /// A negative count splits as ROS normalises it: `sec` the floor,
    /// `nanosec` in `[0, 1e9)`, and the count comes back unchanged.
    #[test]
    fn a_negative_count_splits_with_the_floor_and_round_trips() {
        for n in [
            -1i64,
            -999_999_999,
            -1_000_000_000,
            -1_000_000_001,
            -1_500_000_000,
            1_500_000_000,
            i32::MIN as i64 * 1_000_000_000,
            i32::MAX as i64 * 1_000_000_000 + 999_999_999,
        ] {
            let t = Time::from_nanos(n);
            let d = Duration::from_nanos(n);
            assert!(t.nanosec < 1_000_000_000, "{n}: {t:?}");
            assert_eq!((t.sec, t.nanosec), (d.sec, d.nanosec), "{n}");
            assert_eq!(t.to_nanos(), n, "{n}");
            assert_eq!(d.to_nanos(), n, "{n}");
        }
        assert_eq!(Time::from_nanos(-1), Time::new(-1, 999_999_999));
        assert_eq!(
            Duration::from_nanos(-1_500_000_000),
            Duration::new(-2, 500_000_000)
        );
        assert_eq!(
            Duration::from_millis(-1_500),
            Duration::new(-2, 500_000_000)
        );
        assert_eq!(Duration::from_millis(-1_500).to_nanos(), -1_500_000_000);
    }

    /// The arithmetic that produces negative values (an earlier time minus a
    /// later one, a time minus a longer duration) gives the floor form, and
    /// adding the span back recovers the original exactly.
    #[test]
    fn a_negative_difference_is_in_the_floor_form_and_inverts() {
        let start = Time::new(2, 500_000_000);
        let finish = Time::new(1, 0);
        let span = finish - start;
        assert_eq!((span.sec, span.nanosec), (-2, 500_000_000));
        assert_eq!(span.to_nanos(), -1_500_000_000);
        assert_eq!(start + span, finish);
        let before_epoch = Time::new(0, 250_000_000) - Duration::from_millis(1_000);
        assert_eq!((before_epoch.sec, before_epoch.nanosec), (-1, 250_000_000));
        assert_eq!(before_epoch.to_nanos(), -750_000_000);
        let d = Duration::from_millis(500) - Duration::from_millis(750);
        assert_eq!((d.sec, d.nanosec), (-1, 750_000_000));
    }

    /// Seconds outside `i32` saturate instead of wrapping.
    #[test]
    fn a_count_beyond_the_seconds_range_saturates() {
        let min = (i32::MIN, 0);
        let max = (i32::MAX, 999_999_999);
        for (n, want) in [
            (i64::MIN, min),
            (i32::MIN as i64 * 1_000_000_000 - 1, min),
            (i64::MAX, max),
            ((i32::MAX as i64 + 1) * 1_000_000_000, max),
        ] {
            let t = Time::from_nanos(n);
            assert_eq!((t.sec, t.nanosec), want, "{n}");
            let d = Duration::from_nanos(n);
            assert_eq!((d.sec, d.nanosec), want, "{n}");
        }
        let d = Duration::from_millis(i64::MIN);
        assert_eq!((d.sec, d.nanosec), min);
    }
}

// =============================================================================
// Kani bounded model checking proofs
// =============================================================================

#[cfg(kani)]
mod verification {
    use super::*;

    // ---- Duration ----

    #[kani::proof]
    fn duration_from_nanos_no_panic() {
        let nanos: i64 = kani::any();
        // Constrain to tractable range for CBMC (i64 div/mod is expensive)
        kani::assume(nanos >= -10_000_000_000 && nanos <= 10_000_000_000);
        let dur = Duration::from_nanos(nanos);
        // nanosec must always be in valid range
        assert!(dur.nanosec < NANOS_PER_SEC as u32);
    }

    #[kani::proof]
    fn duration_roundtrip_nanos() {
        let nanos: i64 = kani::any();
        // Constrain to tractable range for CBMC (i64 div/mod is expensive)
        // Still covers multi-second values to exercise the div/mod logic
        kani::assume(nanos >= -10_000_000_000 && nanos <= 10_000_000_000);
        let dur = Duration::from_nanos(nanos);
        assert_eq!(dur.to_nanos(), nanos);
    }

    #[kani::proof]
    fn duration_from_millis_is_normalised() {
        let millis: i64 = kani::any();
        kani::assume(millis >= -10_000_000 && millis <= 10_000_000);
        let dur = Duration::from_millis(millis);
        assert!(dur.nanosec < NANOS_PER_SEC as u32);
        assert_eq!(dur.to_nanos(), millis * 1_000_000);
    }

    /// Outside the `i32` seconds range the split saturates, and `nanosec`
    /// stays in range.
    #[kani::proof]
    fn from_nanos_saturates_outside_the_seconds_range() {
        let nanos: i64 = kani::any();
        // A window either side of each edge of the i32 seconds range keeps
        // CBMC's i64 div/mod tractable while crossing both edges.
        let low = i32::MIN as i64 * NANOS_PER_SEC;
        let high = (i32::MAX as i64 + 1) * NANOS_PER_SEC;
        kani::assume(
            (nanos >= low - 10_000_000_000 && nanos <= low + 10_000_000_000)
                || (nanos >= high - 10_000_000_000 && nanos <= high + 10_000_000_000),
        );
        let (sec, nanosec) = split_nanos(nanos);
        assert!(nanosec < NANOS_PER_SEC as u32);
        if nanos < low {
            assert_eq!((sec, nanosec), (i32::MIN, 0));
        }
        if nanos >= high {
            assert_eq!((sec, nanosec), (i32::MAX, (NANOS_PER_SEC - 1) as u32));
        }
    }

    #[kani::proof]
    fn duration_zero_is_zero() {
        let dur = Duration::zero();
        assert!(dur.is_zero());
        assert_eq!(dur.to_nanos(), 0);
    }

    #[kani::proof]
    fn duration_from_secs() {
        let secs: i32 = kani::any();
        let dur = Duration::from_secs(secs);
        assert_eq!(dur.sec, secs);
        assert_eq!(dur.nanosec, 0);
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn duration_serialize_roundtrip() {
        let sec: i32 = kani::any();
        let nanosec: u32 = kani::any();
        kani::assume(nanosec < NANOS_PER_SEC as u32);
        let dur = Duration::new(sec, nanosec);

        let mut buf = [0u8; 16];
        let len = {
            let mut writer = CdrWriter::new(&mut buf);
            dur.serialize(&mut writer).unwrap();
            writer.position()
        };

        let mut reader = CdrReader::new(&buf[..len]);
        let deserialized = Duration::deserialize(&mut reader).unwrap();
        assert_eq!(dur, deserialized);
    }

    // ---- Time ----

    #[kani::proof]
    fn time_from_nanos_no_panic() {
        let nanos: i64 = kani::any();
        // Constrain to tractable range for CBMC (i64 div/mod is expensive)
        // Negative counts included: before the epoch (GitHub #7801).
        kani::assume(nanos >= -10_000_000_000 && nanos <= 10_000_000_000);
        let time = Time::from_nanos(nanos);
        // nanosec must always be in valid range
        assert!(time.nanosec < NANOS_PER_SEC as u32);
    }

    #[kani::proof]
    fn time_roundtrip_nanos() {
        let nanos: i64 = kani::any();
        // Constrain to tractable range for CBMC (i64 div/mod is expensive)
        kani::assume(nanos >= -10_000_000_000 && nanos <= 10_000_000_000);
        let time = Time::from_nanos(nanos);
        assert_eq!(time.to_nanos(), nanos);
    }

    #[kani::proof]
    fn time_zero_is_zero() {
        let time = Time::zero();
        assert!(time.is_zero());
        assert_eq!(time.to_nanos(), 0);
    }

    #[kani::proof]
    fn time_duration_conversion() {
        let sec: i32 = kani::any();
        let nanosec: u32 = kani::any();
        kani::assume(nanosec < NANOS_PER_SEC as u32);
        let time = Time::new(sec, nanosec);
        let dur = time.as_duration();
        assert_eq!(dur.sec, time.sec);
        assert_eq!(dur.nanosec, time.nanosec);
        let back = Time::from_duration(dur);
        assert_eq!(back, time);
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn time_serialize_roundtrip() {
        let sec: i32 = kani::any();
        let nanosec: u32 = kani::any();
        kani::assume(nanosec < NANOS_PER_SEC as u32);
        let time = Time::new(sec, nanosec);

        let mut buf = [0u8; 16];
        let len = {
            let mut writer = CdrWriter::new(&mut buf);
            time.serialize(&mut writer).unwrap();
            writer.position()
        };

        let mut reader = CdrReader::new(&buf[..len]);
        let deserialized = Time::deserialize(&mut reader).unwrap();
        assert_eq!(time, deserialized);
    }
}
