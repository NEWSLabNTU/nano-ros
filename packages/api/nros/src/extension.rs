//! The one seam for companion packages.
//!
//! A companion package is a crate that builds on `nros` and that `nros` cannot
//! name, because the dependency runs the other way (`nros-device` is the one in
//! tree). It reaches a component through free functions that take the
//! component's context; those functions use this module, through the single
//! hidden accessor `__extension()` that [`NodeContext`](crate::NodeContext),
//! [`CallbackCtx`](crate::CallbackCtx) and [`TickCtx`](crate::TickCtx) expose.
//!
//! It is not a general escape hatch. Everything it serves is type-erased, so
//! `nros` names no companion type:
//!
//! - at registration ([`Registrar`]): the executor, to open the companion's
//!   own event sources; a `Copy` [`Dispatcher`] that runs the component's
//!   `on_callback` under a callback name with an opaque [`Payload`]; the
//!   entity's declaration in the node's metadata
//!   ([`Registrar::declare_device_callback`]); and the name checks all three
//!   make against the component's other entities;
//! - a small per-component table of named, fixed-size entries
//!   ([`Registrar::file`], [`Call::entry`]), sized by
//!   [`EntityBounds::extensions`](crate::EntityBounds::extensions);
//! - in a callback or a tick ([`Call`]): the payload being dispatched, if
//!   any, whether a component stands behind the context, and the unread
//!   count.
//!
//! A payload the component never reads is reported, not dropped: logged once
//! per entity, naming it, and counted on every dispatch. So is one that never
//! reached `on_callback` because the component was busy: both are counted by
//! the same unread count, and each of the two faults has its own one line per
//! entity.

use core::ffi::c_void;

use crate::{
    node::{ComponentFrame, NodeDeclError, NodeResult},
    node_metadata::{EntityId, EntityKind, NodeMetadataError, TimerKind},
};

/// Bytes in one filed entry. A companion asserts its record fits.
pub const ENTRY_BYTES: usize = 48;

/// The kind tag of a device stage result. Reserved for `nros-device`: a
/// payload of this kind points at `nros-device`'s own stage delivery, and
/// `nros_device::result` reads it as one.
pub const KIND_DEVICE_RESULT: u32 = 1;

/// The longest callback or entity name, the bound every entity id has.
const NAME_CAP: usize = nros_node::names::MAX_RESOLVED_NAME_LEN;

/// An opaque value a dispatch carries into `on_callback`: a pointer and a kind
/// tag saying what it points at. Valid only for the dispatch.
///
/// The kind is a promise the dispatching companion makes (see
/// [`Dispatcher::dispatch`]): the reader dereferences `ptr` as the type its
/// kind names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Payload {
    /// What `ptr` points at ([`KIND_DEVICE_RESULT`], ...).
    pub kind: u32,
    /// The value, owned by the dispatching companion.
    pub ptr: *const c_void,
}

/// What one [`Dispatcher::dispatch`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatched {
    /// `on_callback` ran and read the payload.
    Read,
    /// `on_callback` ran and never read the payload: reported and counted.
    Unread,
    /// The component was already running a callback (a re-entrant dispatch),
    /// so `on_callback` did not run: the payload is dropped, reported and
    /// counted as unread.
    SlotBusy,
}

/// The component cell, as the extension seam sees it. Implemented by the
/// component runtime's cell.
pub(crate) trait ExtensionView {
    /// Run `on_callback` under `callback` with `payload`.
    fn run(&self, callback: &str, payload: Payload) -> Dispatched;
    /// Make sure a row exists for `key`. Refused `Full` or `Busy`, never
    /// `Duplicate`.
    fn claim(&self, key: u64) -> Result<(), FileRefusal>;
    /// File `entry` under `key`.
    fn file(&self, key: u64, entry: [u8; ENTRY_BYTES]) -> Result<(), FileRefusal>;
    /// The entry filed under `key`.
    fn entry(&self, key: u64) -> Option<[u8; ENTRY_BYTES]>;
    /// Count one unread result for `key`: one `on_callback` did not read, or,
    /// when `busy`, one dropped because the component was running another
    /// callback. `true` the first time for that key and that fault.
    fn note_unread(&self, key: u64, busy: bool) -> bool;
    /// Unread results so far, all entities.
    fn unread(&self) -> usize;
}

/// Why [`ExtensionView::file`] refused.
pub(crate) enum FileRefusal {
    /// The entity already has an entry.
    Duplicate,
    /// The table is full.
    Full,
    /// The table is borrowed already (a registration reached from inside a
    /// dispatch): nothing to file into, so a typed error, never a panic.
    Busy,
}

impl FileRefusal {
    fn into_error(self) -> NodeDeclError {
        match self {
            Self::Duplicate => NodeDeclError::Metadata(NodeMetadataError::DuplicateId),
            Self::Full => crate::node_runtime::extensions_full(),
            Self::Busy => NodeDeclError::Runtime,
        }
    }
}

/// A component cell reached from a callback context's resolver.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct CellRef<'a>(pub(crate) &'a dyn ExtensionView);

/// A name held inline, so a [`Dispatcher`] is `Copy` and owns no storage.
#[derive(Clone, Copy)]
struct Name {
    len: usize,
    bytes: [u8; NAME_CAP],
}

impl Name {
    fn new(s: &str) -> NodeResult<Self> {
        if s.len() > NAME_CAP {
            return Err(NodeDeclError::Metadata(NodeMetadataError::NameTooLong));
        }
        let mut bytes = [0; NAME_CAP];
        bytes[..s.len()].copy_from_slice(s.as_bytes());
        Ok(Self {
            len: s.len(),
            bytes,
        })
    }

    fn as_str(&self) -> &str {
        // Copied from a `&str` whole, so always UTF-8.
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

/// The key an entity name is filed under (FNV-1a 64), as declared timers are.
pub(crate) fn name_key(name: &str) -> u64 {
    crate::node_runtime::timer_key(name)
}

/// Runs a component's `on_callback` under one callback name, with a
/// [`Payload`]. `Copy` and `'static`, so a companion moves it into the
/// closure of an event source it registers on the component's executor.
///
/// Valid while the component's cell has not been dropped, that is while the
/// executor that enrolled it lives: the cell is dropped with that executor,
/// and so is every closure registered on it. Which is why
/// [`dispatch`](Self::dispatch) is `unsafe`: a `Copy` value can be kept past
/// that, and the type cannot stop it. Served only for a component installed
/// through `nros::node!` (its cell is placed in static storage); the dynamic
/// runtime's `Arc`'d cells refuse a dispatcher.
#[derive(Clone, Copy)]
pub struct Dispatcher {
    cell: &'static dyn ExtensionView,
    key: u64,
    entity: Name,
    callback: Name,
}

// A dispatcher is copied into every event source a companion registers: it
// may not grow unnoticed (296 B on a 64-bit target today).
const _: () = assert!(core::mem::size_of::<Dispatcher>() <= 320);

impl Dispatcher {
    /// Run `on_callback` with `payload`. A payload the component does not
    /// read, and one dropped because the component was busy, is counted every
    /// time in [`unread`](Self::unread); the first of each is logged, once
    /// for this entity, naming it.
    ///
    /// # Safety
    ///
    /// - The component's cell must not have been dropped: call it only while
    ///   the executor that enrolled the cell lives, which holds inside a
    ///   closure registered on the executor [`Registrar::executor`] returned
    ///   while this dispatcher was made. A dispatcher kept past that names a
    ///   dropped cell.
    /// - `payload.ptr` must point at a value of the type `payload.kind`
    ///   names, valid for the whole dispatch: the component's code (through a
    ///   companion's reader) dereferences it as that type.
    ///   [`KIND_DEVICE_RESULT`] is reserved for `nros-device`'s stage
    ///   delivery; no other code may dispatch a payload of that kind.
    pub unsafe fn dispatch(&self, payload: Payload) -> Dispatched {
        let out = self.cell.run(self.callback.as_str(), payload);
        match out {
            Dispatched::Read => {}
            Dispatched::Unread => {
                if self.cell.note_unread(self.key, false) {
                    nros_log::log_warn!(
                        nros_log::get_logger("nros"),
                        "a result for `{}` reached on_callback as `{}` and was not read: no \
                         callback read it. Check that on_callback matches that name and reads \
                         the result as the stage's class.",
                        self.entity.as_str(),
                        self.callback.as_str()
                    );
                }
            }
            Dispatched::SlotBusy => {
                if self.cell.note_unread(self.key, true) {
                    nros_log::log_error!(
                        nros_log::get_logger("nros"),
                        "a result for `{}` was dropped: the component was running another \
                         callback when it arrived (a spin from inside a callback).",
                        self.entity.as_str()
                    );
                }
            }
        }
        out
    }

    /// Results the component has left unread so far, over all its entities:
    /// those `on_callback` did not read and those dropped because the
    /// component was busy.
    pub fn unread(&self) -> usize {
        self.cell.unread()
    }
}

/// The registration side of the seam: what a companion reaches from
/// [`NodeContext`](crate::NodeContext) while the component's `register` runs.
pub struct Registrar<'a> {
    executor: Option<&'a mut crate::Executor<'static>>,
    frame: Option<&'a mut ComponentFrame<'static>>,
}

impl<'a> Registrar<'a> {
    /// A registrar over `frame` and, when there is one, the executor.
    pub(crate) fn from_frame<'f: 'a>(
        executor: Option<&'a mut crate::Executor<'static>>,
        frame: &'a mut ComponentFrame<'f>,
    ) -> Self {
        let frame = core::ptr::from_mut(frame).cast::<ComponentFrame<'static>>();
        // SAFETY: only the frame's lifetime parameter changes. The sink it
        // borrows lives for `'f`, which outlives `'a`, and this registrar
        // holds the frame for `'a` only and hands out nothing that outlives
        // `'a`; `frame_mut` makes the same erasure for the installed frame.
        let frame = unsafe { &mut *frame };
        Self {
            executor,
            frame: Some(frame),
        }
    }

    /// A registrar with no registration in progress: every call refuses.
    pub(crate) fn none(executor: Option<&'a mut crate::Executor<'static>>) -> Self {
        Self {
            executor,
            frame: None,
        }
    }

    fn frame(&mut self) -> NodeResult<&mut ComponentFrame<'static>> {
        self.frame.as_deref_mut().ok_or(NodeDeclError::Runtime)
    }

    fn cell(&self) -> Option<&dyn ExtensionView> {
        self.frame.as_deref().and_then(|f| f.sink.extension_cell())
    }

    /// The executor the component registers on, to open a companion's event
    /// sources. `None` under the metadata probe, which records the
    /// declarations and runs nothing.
    pub fn executor(&mut self) -> Option<&mut crate::Executor<'static>> {
        self.cell()?;
        self.executor.as_deref_mut()
    }

    /// Refuse `callback` (and `entity`) unless both are usable names that no
    /// other entity of this component already uses, and both fit in the
    /// component's name table.
    fn check_names(&mut self, entity: &str, callback: &str) -> NodeResult<()> {
        if entity.is_empty() {
            return Err(NodeDeclError::Metadata(NodeMetadataError::UnknownEntity));
        }
        if callback.is_empty() {
            return Err(NodeDeclError::InvalidCallbackName);
        }
        Name::new(entity)?;
        Name::new(callback)?;
        let frame = self.frame()?;
        if frame.entity_declared(entity)? || frame.name_used_by_other(entity, entity)? {
            return Err(NodeDeclError::Metadata(NodeMetadataError::DuplicateId));
        }
        if frame.name_used_by_other(entity, callback)? {
            return Err(NodeDeclError::InvalidCallbackName);
        }
        // Both names must fit in the frame's table before anything is
        // declared or noted.
        frame.extension_fits(entity, callback)
    }

    /// A dispatcher that runs `on_callback` under `callback` for the entity
    /// `entity`. Refuses an empty callback name, one longer than the entity-id
    /// bound, one another entity of this component already uses, and an
    /// entity that already has a filed entry (an entity opened twice).
    pub fn dispatcher(&mut self, entity: &str, callback: &str) -> NodeResult<Dispatcher> {
        self.check_names(entity, callback)?;
        let cell = self.frame()?.sink.extension_dispatch_cell()?;
        let key = name_key(entity);
        // An entity that already has an entry is open: refuse a second one
        // here, before the companion registers anything for it.
        if cell.entry(key).is_some() {
            return Err(NodeDeclError::Metadata(NodeMetadataError::DuplicateId));
        }
        cell.claim(key).map_err(FileRefusal::into_error)?;
        self.frame()?.note_extension(entity, callback)?;
        Ok(Dispatcher {
            cell,
            key,
            entity: Name::new(entity)?,
            callback: Name::new(callback)?,
        })
    }

    /// File `entry` under `entity`, to be found again from a callback with
    /// [`Call::entry`]. Refuses a second entry for the same entity, and one
    /// past the class's
    /// [`EntityBounds::extensions`](crate::EntityBounds::extensions).
    pub fn file(&mut self, entity: &str, entry: [u8; ENTRY_BYTES]) -> NodeResult<()> {
        let cell = self.cell().ok_or(NodeDeclError::Runtime)?;
        cell.file(name_key(entity), entry)
            .map_err(FileRefusal::into_error)
    }

    /// Declare `entity` as a device callback slot whose results arrive under
    /// `callback`, in the node's metadata (`TimerKind::Device`).
    ///
    /// The metadata probe records it. The live runtime records nothing here:
    /// the executor counts the slot where the companion registers it, so the
    /// census holds one row per slot. Both check the names as
    /// [`dispatcher`](Self::dispatcher) does.
    ///
    /// An entity that already has a filed entry is open: declaring it again is
    /// refused before anything is noted, as the probe refuses a second row of
    /// the same id.
    pub fn declare_device_callback(&mut self, entity: &str, callback: &str) -> NodeResult<()> {
        if self
            .cell()
            .is_some_and(|cell| cell.entry(name_key(entity)).is_some())
        {
            return Err(NodeDeclError::Metadata(NodeMetadataError::DuplicateId));
        }
        self.check_names(entity, callback)?;
        let frame = self.frame()?;
        let node = frame.last_node_id()?;
        let mut metadata =
            crate::node_metadata::entity_metadata(crate::node_metadata::EntityMetadataSpec {
                id: EntityId::new(entity),
                node_id: crate::node_metadata::NodeId::new(node.as_str()),
                kind: EntityKind::Timer,
                source_name: "",
                type_name: "",
                type_hash: "",
                qos: crate::QoSProfile::default(),
            })?;
        metadata.callback_id = Some(
            crate::node_metadata::MetadataString::try_from(callback)
                .map_err(|()| NodeDeclError::Metadata(NodeMetadataError::NameTooLong))?,
        );
        metadata.timer_kind = TimerKind::Device;
        frame.sink.declare_extension_entity(&mut metadata)?;
        frame.note_extension(entity, callback)?;
        Ok(())
    }
}

/// The callback side of the seam: what a companion reaches from a
/// [`CallbackCtx`](crate::CallbackCtx) or a [`TickCtx`](crate::TickCtx).
pub struct Call<'a> {
    cell: Option<&'a dyn ExtensionView>,
    payload: Option<Payload>,
    read: Option<&'a core::cell::Cell<bool>>,
}

impl<'a> Call<'a> {
    pub(crate) fn new(
        cell: Option<CellRef<'a>>,
        payload: Option<Payload>,
        read: Option<&'a core::cell::Cell<bool>>,
    ) -> Self {
        Self {
            cell: cell.map(|c| c.0),
            payload,
            read,
        }
    }

    /// The payload the running dispatch carries, marking it read. `None`
    /// outside an extension dispatch, and in a context with no cell.
    pub fn payload(&mut self) -> Option<Payload> {
        let payload = self.peek()?;
        self.mark_read();
        Some(payload)
    }

    /// The payload the running dispatch carries, without marking it read: a
    /// reader that may still refuse it (another kind, another class) marks
    /// it with [`mark_read`](Self::mark_read) once it accepts it, so a
    /// refused read stays reported as unread.
    #[doc(hidden)]
    pub fn peek(&self) -> Option<Payload> {
        self.payload
    }

    /// Mark the running dispatch's payload read. No-op outside one.
    #[doc(hidden)]
    pub fn mark_read(&mut self) {
        if self.payload.is_some()
            && let Some(read) = self.read
        {
            read.set(true);
        }
    }

    /// The entry filed under `entity` at registration. `None` when none is,
    /// and in a context with no cell.
    pub fn entry(&self, entity: &str) -> Option<[u8; ENTRY_BYTES]> {
        self.cell?.entry(name_key(entity))
    }

    /// Whether a component cell stands behind this context. `false` for a
    /// context built over a resolver that is not one, which serves nothing.
    pub fn has_component(&self) -> bool {
        self.cell.is_some()
    }

    /// Results the component has left unread so far, over all its entities;
    /// `0` in a context with no cell.
    pub fn unread(&self) -> usize {
        self.cell.map_or(0, |c| c.unread())
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for crate::CallbackCtx<'_> {}
    impl Sealed for crate::TickCtx<'_> {}
}

/// A context a companion can serve a call from: a
/// [`CallbackCtx`](crate::CallbackCtx) or a [`TickCtx`](crate::TickCtx).
/// Sealed.
pub trait HasCall: sealed::Sealed {
    /// The callback side of the seam.
    fn __extension(&mut self) -> Call<'_>;
}

impl HasCall for crate::CallbackCtx<'_> {
    fn __extension(&mut self) -> Call<'_> {
        crate::CallbackCtx::__extension(self)
    }
}

impl HasCall for crate::TickCtx<'_> {
    fn __extension(&mut self) -> Call<'_> {
        crate::TickCtx::__extension(self)
    }
}
