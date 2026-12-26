//! The caller-side fallback for a streamed publish.
//!
//! A backend with a native stream ([`Publisher::publish_streamed`]) takes the
//! message straight into its outbound buffer. One without (the trait default,
//! and a C backend whose vtable leaves the slot empty) answers `Unsupported`
//! before either callback runs, and the message is staged here instead: in a
//! frame of the image's PUBLISH stage (`PUBLISH_STAGE_BYTES`, the largest
//! type the image publishes), chosen by the message's size and kept out of
//! the native path's frame. Never the subscription buffer: an image whose
//! large data is inbound would stage a receive-buffer-sized frame on every
//! publish.

use nros_rmw::{Publisher, TransportError, publish_staged_stream};

use core::sync::atomic::{AtomicBool, Ordering};

use crate::config::PUBLISH_STAGE_BYTES;

/// The small staging class: a message this short never needs a frame of the
/// whole image buffer.
const SMALL_STAGE: usize = 256;

/// The size callback a streamed publish hands its backend.
pub type StreamSizeCb =
    unsafe extern "C" fn(out_total_len: *mut usize, user_ctx: *mut core::ffi::c_void);
/// The chunk callback a streamed publish hands its backend.
pub type StreamChunkCb = unsafe extern "C" fn(
    out_buf: *mut u8,
    cap: usize,
    out_written: *mut usize,
    user_ctx: *mut core::ffi::c_void,
);

/// Publish a streamed message: natively when the backend streams, otherwise
/// staged in this image's publish stage.
///
/// The staged form carries a message up to `PUBLISH_STAGE_BYTES`: the largest
/// wire bound among the types the image publishes, 1024 B when a published
/// type states none (an unbounded sequence), and a stated
/// `executor.publish_stage_bytes` knob wins. A longer one is refused with
/// `MessageTooLarge` before `chunk_cb` runs, logged once naming that knob,
/// and never truncated. A backend with a native stream sets its own limit.
///
/// # Safety
///
/// As [`Publisher::publish_streamed`]: `user_ctx` must be valid for every
/// callback invocation during this call, and both callbacks must obey their
/// out-pointer contracts.
pub unsafe fn publish_streamed_or_stage<P>(
    publisher: &P,
    size_cb: StreamSizeCb,
    chunk_cb: StreamChunkCb,
    user_ctx: *mut core::ffi::c_void,
) -> Result<(), TransportError>
where
    P: Publisher<Error = TransportError> + ?Sized,
{
    // SAFETY: the caller's contract is this function's.
    unsafe { stream_or_stage::<P, PUBLISH_STAGE_BYTES>(publisher, size_cb, chunk_cb, user_ctx) }
}

/// [`publish_streamed_or_stage`] with the stage `BUF` named: the build
/// answers it (`PUBLISH_STAGE_BYTES`); a test names a size of its own.
///
/// # Safety
///
/// As [`publish_streamed_or_stage`].
unsafe fn stream_or_stage<P, const BUF: usize>(
    publisher: &P,
    size_cb: StreamSizeCb,
    chunk_cb: StreamChunkCb,
    user_ctx: *mut core::ffi::c_void,
) -> Result<(), TransportError>
where
    P: Publisher<Error = TransportError> + ?Sized,
{
    // SAFETY: the caller's contract is the trait method's.
    match unsafe { publisher.publish_streamed(size_cb, chunk_cb, user_ctx) } {
        Err(TransportError::Unsupported) => {}
        done => return done,
    }
    // The backend refused before invoking either callback, so this is the
    // size callback's one invocation.
    let mut total = 0usize;
    // SAFETY: the caller's contract on `size_cb` and `user_ctx`.
    unsafe { size_cb(&mut total, user_ctx) };
    if total > BUF {
        report_past_stage(total, BUF);
        return Err(TransportError::MessageTooLarge);
    }
    // SAFETY: as above, for `chunk_cb`.
    unsafe {
        if total <= SMALL_STAGE && SMALL_STAGE < BUF {
            stage::<P, SMALL_STAGE>(publisher, total, chunk_cb, user_ctx)
        } else {
            stage::<P, BUF>(publisher, total, chunk_cb, user_ctx)
        }
    }
}

/// Say once, naming the knob to raise, that a streamed publish was refused
/// for not fitting the publish stage. The refusal itself reaches the caller
/// as `MessageTooLarge` every time.
fn report_past_stage(total: usize, stage: usize) {
    // A load and a store, not a `swap`: a target with no compare-and-swap
    // has no `swap` either, and two threads racing here only log twice.
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.load(Ordering::Relaxed) {
        SAID.store(true, Ordering::Relaxed);
        nros_log::log_error!(
            nros_log::get_logger("nros"),
            "a streamed publish of {} B was refused: this backend does not stream, and the \
             image's publish stage is {} B. Raise knobs.executor.publish_stage_bytes \
             (NROS_EXECUTOR_PUBLISH_STAGE_BYTES), or give the published type a bound.",
            total,
            stage
        );
    }
}

/// Stage `total` bytes in an `N`-byte frame of its own and publish them. Out
/// of line, so only the chosen class's buffer is ever on the stack, and none
/// is on a native stream's path.
///
/// # Safety
///
/// As [`publish_staged_stream`].
#[inline(never)]
unsafe fn stage<P, const N: usize>(
    publisher: &P,
    total: usize,
    chunk_cb: StreamChunkCb,
    user_ctx: *mut core::ffi::c_void,
) -> Result<(), TransportError>
where
    P: Publisher<Error = TransportError> + ?Sized,
{
    let mut buf = [0u8; N];
    // SAFETY: the caller's contract on `chunk_cb` and `user_ctx`.
    unsafe { publish_staged_stream(publisher, &mut buf, total, chunk_cb, user_ctx) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::{Cell, RefCell};
    use std::vec::Vec;

    /// A backend with no native stream that records what reaches
    /// `publish_raw`.
    struct Staged {
        sent: RefCell<Vec<u8>>,
        raw_calls: Cell<usize>,
    }

    impl Publisher for Staged {
        type Error = TransportError;
        fn publish_raw(&self, data: &[u8]) -> Result<(), TransportError> {
            self.raw_calls.set(self.raw_calls.get() + 1);
            self.sent.borrow_mut().extend_from_slice(data);
            Ok(())
        }
        fn buffer_error(&self) -> TransportError {
            TransportError::BufferTooSmall
        }
        fn serialization_error(&self) -> TransportError {
            TransportError::SerializationError
        }
    }

    fn staged() -> Staged {
        Staged {
            sent: RefCell::new(Vec::new()),
            raw_calls: Cell::new(0),
        }
    }

    struct Src {
        bytes: Vec<u8>,
        cursor: usize,
        size_calls: usize,
        chunk_calls: usize,
    }

    fn src(len: usize) -> Src {
        Src {
            bytes: (0..len).map(|i| (i % 251) as u8).collect(),
            cursor: 0,
            size_calls: 0,
            chunk_calls: 0,
        }
    }

    unsafe extern "C" fn size(out: *mut usize, ctx: *mut core::ffi::c_void) {
        let s = unsafe { &mut *ctx.cast::<Src>() };
        s.size_calls += 1;
        unsafe { *out = s.bytes.len() };
    }

    /// Hands out at most 100 bytes a call, so staging takes several chunks.
    unsafe extern "C" fn chunk(
        out: *mut u8,
        cap: usize,
        written: *mut usize,
        ctx: *mut core::ffi::c_void,
    ) {
        let s = unsafe { &mut *ctx.cast::<Src>() };
        s.chunk_calls += 1;
        let n = cap.min(s.bytes.len() - s.cursor).min(100);
        unsafe { core::ptr::copy_nonoverlapping(s.bytes.as_ptr().add(s.cursor), out, n) };
        s.cursor += n;
        unsafe { *written = n };
    }

    fn publish(p: &Staged, s: &mut Src) -> Result<(), TransportError> {
        let ctx = core::ptr::from_mut(s).cast();
        unsafe { publish_streamed_or_stage(p, size, chunk, ctx) }
    }

    #[test]
    fn the_trait_default_refuses_before_either_callback() {
        let p = staged();
        let mut s = src(10);
        let ctx = core::ptr::from_mut(&mut s).cast();
        let r = unsafe { Publisher::publish_streamed(&p, size, chunk, ctx) };
        assert_eq!(r, Err(TransportError::Unsupported));
        assert_eq!((s.size_calls, s.chunk_calls), (0, 0));
        assert_eq!(p.raw_calls.get(), 0);
    }

    #[test]
    fn a_small_message_is_staged_and_published_whole() {
        let p = staged();
        let mut s = src(200);
        publish(&p, &mut s).unwrap();
        assert_eq!(*p.sent.borrow(), s.bytes);
        assert_eq!(p.raw_calls.get(), 1);
        assert_eq!(s.size_calls, 1, "the size callback is invoked once");
    }

    #[test]
    fn a_message_of_the_whole_publish_stage_is_staged() {
        let p = staged();
        let mut s = src(PUBLISH_STAGE_BYTES);
        publish(&p, &mut s).unwrap();
        assert_eq!(*p.sent.borrow(), s.bytes);
        assert_eq!(s.size_calls, 1);
    }

    #[test]
    fn a_message_past_the_publish_stage_is_refused_not_truncated() {
        let p = staged();
        let mut s = src(PUBLISH_STAGE_BYTES + 1);
        assert_eq!(publish(&p, &mut s), Err(TransportError::MessageTooLarge));
        assert_eq!(p.raw_calls.get(), 0, "nothing is published");
        assert_eq!(s.chunk_calls, 0, "refused before any chunk is asked for");
    }

    #[test]
    fn a_stream_that_stops_early_publishes_nothing() {
        unsafe extern "C" fn stingy(
            _out: *mut u8,
            _cap: usize,
            written: *mut usize,
            _ctx: *mut core::ffi::c_void,
        ) {
            unsafe { *written = 0 };
        }
        let p = staged();
        let mut s = src(50);
        let ctx = core::ptr::from_mut(&mut s).cast();
        let r = unsafe { publish_streamed_or_stage(&p, size, stingy, ctx) };
        assert_eq!(r, Err(TransportError::BufferTooSmall));
        assert_eq!(p.raw_calls.get(), 0);
    }

    /// An image that publishes a type past the old fixed 4096 B stage (an
    /// 8 KiB stage here, as `PUBLISH_STAGE_BYTES` is derived from the largest
    /// published type) sends a 6000 B message whole, and refuses one past its
    /// stage.
    #[test]
    fn a_declared_message_past_4_kib_is_staged_whole() {
        const DECLARED: usize = 8192;
        let p = staged();
        let mut s = src(6000);
        let ctx = core::ptr::from_mut(&mut s).cast();
        unsafe { stream_or_stage::<_, DECLARED>(&p, size, chunk, ctx) }.unwrap();
        assert_eq!(*p.sent.borrow(), s.bytes);
        assert_eq!(p.raw_calls.get(), 1);

        let p = staged();
        let mut s = src(DECLARED + 1);
        let ctx = core::ptr::from_mut(&mut s).cast();
        let r = unsafe { stream_or_stage::<_, DECLARED>(&p, size, chunk, ctx) };
        assert_eq!(r, Err(TransportError::MessageTooLarge));
        assert_eq!(p.raw_calls.get(), 0);
    }

    /// A backend that streams natively is never staged.
    #[test]
    fn a_native_stream_is_not_staged() {
        struct Native(Cell<usize>);
        impl Publisher for Native {
            type Error = TransportError;
            fn publish_raw(&self, _: &[u8]) -> Result<(), TransportError> {
                panic!("a native stream must not fall back to publish_raw")
            }
            fn buffer_error(&self) -> TransportError {
                TransportError::BufferTooSmall
            }
            fn serialization_error(&self) -> TransportError {
                TransportError::SerializationError
            }
            unsafe fn publish_streamed(
                &self,
                _size_cb: StreamSizeCb,
                _chunk_cb: StreamChunkCb,
                _user_ctx: *mut core::ffi::c_void,
            ) -> Result<(), TransportError> {
                self.0.set(self.0.get() + 1);
                Ok(())
            }
        }
        let p = Native(Cell::new(0));
        let mut s = src(PUBLISH_STAGE_BYTES + 1);
        let ctx = core::ptr::from_mut(&mut s).cast();
        unsafe { publish_streamed_or_stage(&p, size, chunk, ctx) }.unwrap();
        assert_eq!(p.0.get(), 1);
        assert_eq!(s.size_calls, 0);
    }
}
