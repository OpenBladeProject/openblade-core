//! The Core Audio COM boundary of the lighting input and microphone mute
//! adapters, of the special keys' microphone toggle, and of the default render
//! output the THX audio helper reads.
//!
//! Only the calls the adapters make are declared, with every earlier vtable
//! slot present so the offsets match `mmdeviceapi.h` and `endpointvolume.h`.
//! Wrappers own exactly one reference and release it on drop. They are neither
//! `Send` nor `Sync`: an interface belongs to the apartment of the thread that
//! created it, and [`Apartment`] is declared after every wrapper that depends
//! on it so the final `Release` precedes the final `CoUninitialize`.
//!
//! The two callback objects Core Audio calls back into are implemented here.
//! Core Audio may call them from any thread at any time, including while the
//! owner unregisters them, so each holds its own reference count, never
//! unwinds into Windows, and does no more than call its sink. The sink never
//! blocks: it hands the observation to the adapter's mailbox.
#![allow(unsafe_code)]

use std::{
    ffi::c_void,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering, fence},
};

use windows_sys::{
    Win32::{
        Foundation::{E_NOINTERFACE, E_POINTER, S_FALSE, S_OK},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
    },
    core::GUID,
};

#[cfg(feature = "default-render-output")]
use windows_sys::Win32::System::{
    Com::StructuredStorage::{PROPVARIANT, PropVariantClear},
    Variant::{VT_CLSID, VT_LPWSTR, VT_UI4},
};

pub(super) type Raw = *mut c_void;
type Slot = *const c_void;

/// A failed `HRESULT`.
pub(super) type Code = u32;

/// `EDataFlow::eRender`.
pub(super) const RENDER: i32 = 0;
/// `EDataFlow::eCapture`.
pub(super) const CAPTURE: i32 = 1;
/// `ERole::eConsole`.
pub(super) const CONSOLE: i32 = 0;
/// `ERole::eMultimedia`.
pub(super) const MULTIMEDIA: i32 = 1;
/// `ERole::eCommunications`.
pub(super) const COMMUNICATIONS: i32 = 2;
/// `CLSCTX_ALL`, the context managed activates the endpoint volume in.
const CLSCTX_ALL: u32 = 23;
/// `HRESULT_FROM_WIN32(ERROR_NOT_FOUND)`: no default endpoint of that role.
const ELEMENT_NOT_FOUND: i32 = 0x8007_0490_u32 as i32;

const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);
const IID_AUDIO_ENDPOINT_VOLUME: GUID = GUID::from_u128(0x5cdf2c82_841e_4546_9722_0cf74078229a);
const IID_AUDIO_METER_INFORMATION: GUID = GUID::from_u128(0xc02216f6_8c67_4b5b_9d00_d008e73e0064);
const IID_MM_NOTIFICATION_CLIENT: GUID = GUID::from_u128(0x7991eec9_7e89_4d85_8390_6c703cec60c0);
const IID_AUDIO_ENDPOINT_VOLUME_CALLBACK: GUID =
    GUID::from_u128(0x657804fa_d6ad_4496_8a60_352752af4f89);
const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);

/// `PROPERTYKEY`, passed by value to `OnPropertyValueChanged`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct PropertyKey {
    format_id: GUID,
    property_id: u32,
}

#[cfg(feature = "default-render-output")]
impl PropertyKey {
    pub(super) const fn new(format_id: u128, property_id: u32) -> Self {
        Self {
            format_id: GUID::from_u128(format_id),
            property_id,
        }
    }
}

/// The leading members of `AUDIO_VOLUME_NOTIFICATION_DATA`; the channel
/// volumes that follow are never read.
#[repr(C)]
pub(super) struct VolumeNotification {
    event_context: GUID,
    pub(super) muted: i32,
    master_volume: f32,
    channels: u32,
}

#[repr(C)]
pub(super) struct UnknownVtable {
    query_interface: unsafe extern "system" fn(Raw, *const GUID, *mut Raw) -> i32,
    add_ref: unsafe extern "system" fn(Raw) -> u32,
    release: unsafe extern "system" fn(Raw) -> u32,
}

#[repr(C)]
pub(super) struct EnumeratorVtable {
    unknown: UnknownVtable,
    enum_audio_endpoints: Slot,
    get_default_audio_endpoint: unsafe extern "system" fn(Raw, i32, i32, *mut Raw) -> i32,
    get_device: Slot,
    register_endpoint_notification_callback: unsafe extern "system" fn(Raw, Raw) -> i32,
    unregister_endpoint_notification_callback: unsafe extern "system" fn(Raw, Raw) -> i32,
}

#[repr(C)]
pub(super) struct DeviceVtable {
    unknown: UnknownVtable,
    activate: unsafe extern "system" fn(Raw, *const GUID, u32, *const c_void, *mut Raw) -> i32,
    open_property_store: unsafe extern "system" fn(Raw, u32, *mut Raw) -> i32,
    get_id: unsafe extern "system" fn(Raw, *mut *mut u16) -> i32,
    get_state: unsafe extern "system" fn(Raw, *mut u32) -> i32,
}

/// `IPropertyStore` (`propsys.h`), read through `GetValue` only.
#[cfg(feature = "default-render-output")]
#[repr(C)]
pub(super) struct PropertyStoreVtable {
    unknown: UnknownVtable,
    get_count: Slot,
    get_at: Slot,
    get_value: unsafe extern "system" fn(Raw, *const PropertyKey, *mut PROPVARIANT) -> i32,
    set_value: Slot,
    commit: Slot,
}

#[repr(C)]
pub(super) struct VolumeVtable {
    unknown: UnknownVtable,
    register_control_change_notify: unsafe extern "system" fn(Raw, Raw) -> i32,
    unregister_control_change_notify: unsafe extern "system" fn(Raw, Raw) -> i32,
    /// `GetChannelCount` through `GetChannelVolumeLevelScalar`.
    unused: [Slot; 9],
    set_mute: unsafe extern "system" fn(Raw, i32, *const GUID) -> i32,
    get_mute: unsafe extern "system" fn(Raw, *mut i32) -> i32,
}

#[repr(C)]
pub(super) struct MeterVtable {
    unknown: UnknownVtable,
    get_peak_value: unsafe extern "system" fn(Raw, *mut f32) -> i32,
    get_metering_channel_count: Slot,
    get_channels_peak_values: Slot,
    query_hardware_support: Slot,
}

#[repr(C)]
struct VolumeCallbackVtable {
    unknown: UnknownVtable,
    on_notify: unsafe extern "system" fn(Raw, *const VolumeNotification) -> i32,
}

#[repr(C)]
struct NotificationClientVtable {
    unknown: UnknownVtable,
    on_device_state_changed: unsafe extern "system" fn(Raw, *const u16, u32) -> i32,
    on_device_added: unsafe extern "system" fn(Raw, *const u16) -> i32,
    on_device_removed: unsafe extern "system" fn(Raw, *const u16) -> i32,
    on_default_device_changed: unsafe extern "system" fn(Raw, i32, i32, *const u16) -> i32,
    on_property_value_changed: unsafe extern "system" fn(Raw, *const u16, PropertyKey) -> i32,
}

fn same(left: &GUID, right: &GUID) -> bool {
    left.data1 == right.data1
        && left.data2 == right.data2
        && left.data3 == right.data3
        && left.data4 == right.data4
}

fn check(status: i32) -> Result<(), Code> {
    if status >= 0 {
        Ok(())
    } else {
        Err(status as Code)
    }
}

/// One `CoInitializeEx(COINIT_MULTITHREADED)` of this thread, balanced on drop.
pub(super) struct Apartment {
    _thread: PhantomData<*const ()>,
}

impl Apartment {
    pub(super) fn enter() -> Result<Self, Code> {
        // SAFETY: the caller owns this thread's reference and balances it on drop.
        let status = unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) };
        if status != S_OK && status != S_FALSE {
            return Err(status as Code);
        }
        Ok(Self {
            _thread: PhantomData,
        })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: the one balancing call for the successful initialization.
        unsafe { CoUninitialize() };
    }
}

/// One owned reference to a COM interface whose vtable has the layout `T`.
pub(super) struct Com<T> {
    raw: Raw,
    marker: PhantomData<*mut T>,
}

impl<T> Com<T> {
    fn table(&self) -> &T {
        // SAFETY: only `adopt` builds a `Com<T>`, from an interface pointer
        // whose vtable has the layout `T`; the reference outlives the borrow.
        unsafe { &**self.raw.cast::<*const T>() }
    }

    fn raw(&self) -> Raw {
        self.raw
    }
}

impl<T> Drop for Com<T> {
    fn drop(&mut self) {
        // SAFETY: every interface begins with IUnknown, and this is the one
        // reference this wrapper owns.
        unsafe { ((**self.raw.cast::<*const UnknownVtable>()).release)(self.raw) };
    }
}

/// Own an out parameter at once, so a failed call that still returned an
/// object releases it.
fn adopt<T>(status: i32, raw: Raw) -> Result<Com<T>, Code> {
    let owned = (!raw.is_null()).then(|| Com {
        raw,
        marker: PhantomData,
    });
    check(status)?;
    owned.ok_or(E_POINTER as Code)
}

pub(super) struct Enumerator(Com<EnumeratorVtable>);

impl Enumerator {
    pub(super) fn create() -> Result<Self, Code> {
        let mut raw = null_mut();
        // SAFETY: fixed system CLSID and IID; the output owns one reference.
        let status = unsafe {
            CoCreateInstance(
                &CLSID_MM_DEVICE_ENUMERATOR,
                null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_MM_DEVICE_ENUMERATOR,
                &mut raw,
            )
        };
        adopt(status, raw).map(Self)
    }

    /// The default endpoint of `flow` and `role`, or `None` when there is none.
    pub(super) fn default_endpoint(&self, flow: i32, role: i32) -> Result<Option<Device>, Code> {
        let mut raw = null_mut();
        // SAFETY: a live enumerator and an output the wrapper takes over.
        let status = unsafe {
            (self.0.table().get_default_audio_endpoint)(self.0.raw(), flow, role, &mut raw)
        };
        match adopt(status, raw) {
            Err(code) if code as i32 == ELEMENT_NOT_FOUND => Ok(None),
            other => other.map(|device| Some(Device(device))),
        }
    }

    pub(super) fn register(&self, client: &DeviceNotifier) -> Result<(), Code> {
        // SAFETY: both objects are live; Core Audio takes its own reference.
        check(unsafe {
            (self.0.table().register_endpoint_notification_callback)(self.0.raw(), client.raw())
        })
    }

    pub(super) fn unregister(&self, client: &DeviceNotifier) {
        // SAFETY: as `register`. A refusal leaves nothing to undo, and the
        // object stays alive through its own reference count either way.
        let _ = unsafe {
            (self.0.table().unregister_endpoint_notification_callback)(self.0.raw(), client.raw())
        };
    }
}

pub(super) struct Device(Com<DeviceVtable>);

impl Device {
    fn activate<T>(&self, iid: &GUID, context: u32) -> Result<Com<T>, Code> {
        let mut raw = null_mut();
        // SAFETY: a live device, a fixed IID and an output the wrapper takes over.
        let status =
            unsafe { (self.0.table().activate)(self.0.raw(), iid, context, null(), &mut raw) };
        adopt(status, raw)
    }

    /// The endpoint's id string (`IMMDevice::GetId`), which tells two roles'
    /// default endpoints apart when they are the same device.
    pub(super) fn id(&self) -> Result<String, Code> {
        let mut raw = null_mut();
        // SAFETY: a live device and an output pointer the wrapper takes over.
        let status = unsafe { (self.0.table().get_id)(self.0.raw(), &mut raw) };
        // Own the string at once, so a failed call that returned one frees it.
        let owned = CoString(raw);
        check(status)?;
        if raw.is_null() {
            return Err(E_POINTER as Code);
        }
        // SAFETY: `GetId` returned a NUL-terminated string that `owned` frees.
        let id = unsafe { wide_string(raw) };
        drop(owned);
        Ok(id)
    }

    pub(super) fn volume(&self) -> Result<EndpointVolume, Code> {
        self.activate(&IID_AUDIO_ENDPOINT_VOLUME, CLSCTX_ALL)
            .map(EndpointVolume)
    }

    pub(super) fn meter(&self) -> Result<MeterInformation, Code> {
        self.activate(&IID_AUDIO_METER_INFORMATION, CLSCTX_INPROC_SERVER)
            .map(MeterInformation)
    }

    /// `IMMDevice::GetState`: a `DEVICE_STATE_*` value.
    #[cfg(feature = "default-render-output")]
    pub(super) fn state(&self) -> Result<u32, Code> {
        let mut state = 0;
        // SAFETY: a live device and an owned output.
        check(unsafe { (self.0.table().get_state)(self.0.raw(), &mut state) })?;
        Ok(state)
    }

    /// `IMMDevice::OpenPropertyStore(STGM_READ)`.
    #[cfg(feature = "default-render-output")]
    pub(super) fn properties(&self) -> Result<PropertyStore, Code> {
        let mut raw = null_mut();
        // SAFETY: a live device, read access and an output the wrapper takes over.
        let status = unsafe { (self.0.table().open_property_store)(self.0.raw(), 0, &mut raw) };
        adopt(status, raw).map(PropertyStore)
    }
}

/// A read-only endpoint property store.
#[cfg(feature = "default-render-output")]
pub(super) struct PropertyStore(Com<PropertyStoreVtable>);

#[cfg(feature = "default-render-output")]
impl PropertyStore {
    /// `IPropertyStore::GetValue`, owned until dropped.
    pub(super) fn value(&self, key: &PropertyKey) -> Result<PropertyValue, Code> {
        let mut value = PropertyValue(PROPVARIANT::default());
        // SAFETY: a live store, a key that outlives the call and an owned,
        // empty PROPVARIANT that `value` clears on drop, also after a failure.
        check(unsafe { (self.0.table().get_value)(self.0.raw(), key, &mut value.0) })?;
        Ok(value)
    }
}

/// A `PROPVARIANT` a property store filled, cleared with `PropVariantClear`.
#[cfg(feature = "default-render-output")]
pub(super) struct PropertyValue(PROPVARIANT);

#[cfg(feature = "default-render-output")]
impl PropertyValue {
    fn kind(&self) -> u16 {
        // SAFETY: every PROPVARIANT begins with its `vt` tag.
        unsafe { self.0.Anonymous.Anonymous.vt }
    }

    /// A `VT_LPWSTR` of at most `limit` code units; `None` for any other
    /// type, a null string or a longer one (managed `ReadString`).
    pub(super) fn text(&self, limit: usize) -> Option<String> {
        if self.kind() != VT_LPWSTR {
            return None;
        }
        // SAFETY: a VT_LPWSTR holds a string pointer.
        let text = unsafe { self.0.Anonymous.Anonymous.Anonymous.pwszVal };
        if text.is_null() {
            return None;
        }
        // SAFETY: the store's NUL-terminated string, read no further than
        // its terminator or `limit` units.
        let length = (0..=limit).find(|index| unsafe { *text.add(*index) } == 0)?;
        // SAFETY: the `length` units just read.
        Some(String::from_utf16_lossy(unsafe {
            std::slice::from_raw_parts(text, length)
        }))
    }

    /// A `VT_CLSID` as its `u128` value (managed `ReadGuid`).
    pub(super) fn guid(&self) -> Option<u128> {
        if self.kind() != VT_CLSID {
            return None;
        }
        // SAFETY: a VT_CLSID holds a GUID pointer.
        let guid = unsafe { self.0.Anonymous.Anonymous.Anonymous.puuid };
        // SAFETY: a non-null pointer to the store's GUID.
        let guid = unsafe { guid.as_ref() }?;
        Some(guid_value(guid))
    }

    /// A `VT_UI4` (managed `ReadOptionalUInt`).
    pub(super) fn unsigned(&self) -> Option<u32> {
        if self.kind() != VT_UI4 {
            return None;
        }
        // SAFETY: a VT_UI4 holds a ULONG.
        Some(unsafe { self.0.Anonymous.Anonymous.Anonymous.ulVal })
    }
}

/// The inverse of `GUID::from_u128`.
#[cfg(feature = "default-render-output")]
fn guid_value(guid: &GUID) -> u128 {
    (u128::from(guid.data1) << 96)
        | (u128::from(guid.data2) << 80)
        | (u128::from(guid.data3) << 64)
        | u128::from(u64::from_be_bytes(guid.data4))
}

#[cfg(feature = "default-render-output")]
impl Drop for PropertyValue {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the value; clearing an empty one is a no-op.
        unsafe { PropVariantClear(&mut self.0) };
    }
}

/// A string Core Audio allocated with `CoTaskMemAlloc`, freed on drop.
struct CoString(*mut u16);

impl Drop for CoString {
    fn drop(&mut self) {
        // SAFETY: the pointer is null or the allocation `GetId` returned, and
        // this wrapper is its one owner.
        unsafe { CoTaskMemFree(self.0.cast()) };
    }
}

/// The text of a NUL-terminated UTF-16 string.
///
/// # Safety
/// `text` points to a readable, NUL-terminated UTF-16 string.
pub(super) unsafe fn wide_string(text: *const u16) -> String {
    let mut length = 0;
    // SAFETY: the caller's string is readable up to and including its NUL.
    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: the `length` code units just read.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
}

pub(super) struct EndpointVolume(Com<VolumeVtable>);

impl EndpointVolume {
    pub(super) fn register(&self, callback: &VolumeCallback) -> Result<(), Code> {
        // SAFETY: both objects are live; Core Audio takes its own reference.
        check(unsafe {
            (self.0.table().register_control_change_notify)(self.0.raw(), callback.raw())
        })
    }

    pub(super) fn unregister(&self, callback: &VolumeCallback) {
        // SAFETY: as `register`; a refusal leaves nothing to undo.
        let _ = unsafe {
            (self.0.table().unregister_control_change_notify)(self.0.raw(), callback.raw())
        };
    }

    pub(super) fn muted(&self) -> Result<bool, Code> {
        let mut muted = 0;
        // SAFETY: a live endpoint volume and an owned BOOL.
        check(unsafe { (self.0.table().get_mute)(self.0.raw(), &mut muted) })?;
        Ok(muted != 0)
    }

    /// `SetMute` with managed's empty event context.
    #[cfg(feature = "special-key-actions")]
    pub(super) fn set_muted(&self, muted: bool) -> Result<(), Code> {
        let context = GUID::from_u128(0);
        // SAFETY: a live endpoint volume, and a context that outlives the call.
        check(unsafe {
            (self.0.table().set_mute)(self.0.raw(), i32::from(muted), &raw const context)
        })
    }
}

pub(super) struct MeterInformation(Com<MeterVtable>);

impl MeterInformation {
    pub(super) fn peak(&self) -> Result<f32, Code> {
        let mut peak = 0.0;
        // SAFETY: a live meter and an owned float.
        check(unsafe { (self.0.table().get_peak_value)(self.0.raw(), &mut peak) })?;
        Ok(peak)
    }
}

/// The layout of a callback object Core Audio holds: the vtable pointer first,
/// as every COM object, then the reference count.
#[repr(C)]
struct Object<S> {
    vtable: *const c_void,
    refs: AtomicU32,
    iid: GUID,
    sink: S,
}

fn new_object<S>(vtable: *const c_void, iid: GUID, sink: S) -> Raw {
    Box::into_raw(Box::new(Object {
        vtable,
        refs: AtomicU32::new(1),
        iid,
        sink,
    }))
    .cast()
}

unsafe extern "system" fn query_interface<S>(this: Raw, iid: *const GUID, out: *mut Raw) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: a non-null output pointer from the caller.
    unsafe { *out = null_mut() };
    if iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is an `Object<S>` kept alive by the caller's reference.
    let object = unsafe { &*this.cast::<Object<S>>() };
    // SAFETY: a non-null IID pointer from the caller.
    let iid = unsafe { *iid };
    if same(&iid, &IID_UNKNOWN) || same(&iid, &object.iid) {
        object.refs.fetch_add(1, Ordering::Relaxed);
        // SAFETY: as above.
        unsafe { *out = this };
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn add_ref<S>(this: Raw) -> u32 {
    // SAFETY: `this` is an `Object<S>` kept alive by the caller's reference.
    let object = unsafe { &*this.cast::<Object<S>>() };
    object.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn release<S>(this: Raw) -> u32 {
    // SAFETY: as `add_ref`.
    let object = unsafe { &*this.cast::<Object<S>>() };
    let remaining = object.refs.fetch_sub(1, Ordering::Release) - 1;
    if remaining == 0 {
        fence(Ordering::Acquire);
        // SAFETY: the last reference; `Box::into_raw` made the object.
        drop(unsafe { Box::from_raw(this.cast::<Object<S>>()) });
    }
    remaining
}

const fn unknown<S>() -> UnknownVtable {
    UnknownVtable {
        query_interface: query_interface::<S>,
        add_ref: add_ref::<S>,
        release: release::<S>,
    }
}

type VolumeSink = Box<dyn Fn(Option<bool>) + Send + Sync>;
type NotifySink = Box<dyn Fn(i32, i32) + Send + Sync>;

unsafe extern "system" fn on_notify(this: Raw, data: *const VolumeNotification) -> i32 {
    // SAFETY: `this` is an `Object<VolumeSink>` kept alive by Core Audio's reference.
    let object = unsafe { &*this.cast::<Object<VolumeSink>>() };
    // A missing notification is an unknown state, as managed publishes it.
    // SAFETY: a non-null notification is valid for this call.
    let muted = (!data.is_null()).then(|| unsafe { (*data).muted != 0 });
    // Never unwind into Windows.
    let _ = catch_unwind(AssertUnwindSafe(|| (object.sink)(muted)));
    S_OK
}

unsafe extern "system" fn on_default_device_changed(
    this: Raw,
    flow: i32,
    role: i32,
    _device: *const u16,
) -> i32 {
    // SAFETY: `this` is an `Object<NotifySink>` kept alive by Core Audio's reference.
    let object = unsafe { &*this.cast::<Object<NotifySink>>() };
    let _ = catch_unwind(AssertUnwindSafe(|| (object.sink)(flow, role)));
    S_OK
}

unsafe extern "system" fn ignore_device_state(_: Raw, _: *const u16, _: u32) -> i32 {
    S_OK
}

unsafe extern "system" fn ignore_device(_: Raw, _: *const u16) -> i32 {
    S_OK
}

unsafe extern "system" fn ignore_property(_: Raw, _: *const u16, _: PropertyKey) -> i32 {
    S_OK
}

/// The flow and role an `every` notifier's sink receives for a state, addition,
/// removal or property change of any endpoint.
#[cfg(feature = "default-render-output")]
pub(super) const ENDPOINT_CHANGE: (i32, i32) = (-1, -1);

#[cfg(feature = "default-render-output")]
fn endpoint_changed(this: Raw) -> i32 {
    // SAFETY: `this` is an `Object<NotifySink>` kept alive by Core Audio's reference.
    let object = unsafe { &*this.cast::<Object<NotifySink>>() };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        (object.sink)(ENDPOINT_CHANGE.0, ENDPOINT_CHANGE.1);
    }));
    S_OK
}

#[cfg(feature = "default-render-output")]
unsafe extern "system" fn on_device_state_changed(this: Raw, _: *const u16, _: u32) -> i32 {
    endpoint_changed(this)
}

#[cfg(feature = "default-render-output")]
unsafe extern "system" fn on_device(this: Raw, _: *const u16) -> i32 {
    endpoint_changed(this)
}

#[cfg(feature = "default-render-output")]
unsafe extern "system" fn on_property_value_changed(
    this: Raw,
    _: *const u16,
    _: PropertyKey,
) -> i32 {
    endpoint_changed(this)
}

static VOLUME_CALLBACK: VolumeCallbackVtable = VolumeCallbackVtable {
    unknown: unknown::<VolumeSink>(),
    on_notify,
};

static NOTIFICATION_CLIENT: NotificationClientVtable = NotificationClientVtable {
    unknown: unknown::<NotifySink>(),
    on_device_state_changed: ignore_device_state,
    on_device_added: ignore_device,
    on_device_removed: ignore_device,
    on_default_device_changed,
    on_property_value_changed: ignore_property,
};

#[cfg(feature = "default-render-output")]
static EVERY_NOTIFICATION_CLIENT: NotificationClientVtable = NotificationClientVtable {
    unknown: unknown::<NotifySink>(),
    on_device_state_changed,
    on_device_added: on_device,
    on_device_removed: on_device,
    on_default_device_changed,
    on_property_value_changed,
};

/// The `IAudioEndpointVolumeCallback` Core Audio calls with each volume or
/// mute change. The sink gets the mute state, or `None` for a notification
/// without data.
pub(super) struct VolumeCallback(Raw);

impl VolumeCallback {
    pub(super) fn new(sink: impl Fn(Option<bool>) + Send + Sync + 'static) -> Self {
        let sink: VolumeSink = Box::new(sink);
        Self(new_object(
            (&raw const VOLUME_CALLBACK).cast(),
            IID_AUDIO_ENDPOINT_VOLUME_CALLBACK,
            sink,
        ))
    }

    fn raw(&self) -> Raw {
        self.0
    }
}

impl Drop for VolumeCallback {
    fn drop(&mut self) {
        // SAFETY: the one reference `new` returned.
        unsafe { release::<VolumeSink>(self.0) };
    }
}

/// The `IMMNotificationClient` Core Audio calls when a default endpoint
/// changes. The sink gets the data flow and role; every other notification is
/// ignored.
pub(super) struct DeviceNotifier(Raw);

impl DeviceNotifier {
    pub(super) fn new(sink: impl Fn(i32, i32) + Send + Sync + 'static) -> Self {
        let sink: NotifySink = Box::new(sink);
        Self(new_object(
            (&raw const NOTIFICATION_CLIENT).cast(),
            IID_MM_NOTIFICATION_CLIENT,
            sink,
        ))
    }

    /// A notifier whose sink also receives [`ENDPOINT_CHANGE`] for every
    /// endpoint state, addition, removal and property change.
    #[cfg(feature = "default-render-output")]
    pub(super) fn every(sink: impl Fn(i32, i32) + Send + Sync + 'static) -> Self {
        let sink: NotifySink = Box::new(sink);
        Self(new_object(
            (&raw const EVERY_NOTIFICATION_CLIENT).cast(),
            IID_MM_NOTIFICATION_CLIENT,
            sink,
        ))
    }

    fn raw(&self) -> Raw {
        self.0
    }
}

impl Drop for DeviceNotifier {
    fn drop(&mut self) {
        // SAFETY: the one reference `new` returned.
        unsafe { release::<NotifySink>(self.0) };
    }
}

/// Read a NUL-terminated wide string held in a slice, as a test does.
#[cfg(test)]
pub(super) fn read_wide(text: &[u16]) -> String {
    assert!(text.contains(&0), "the string is not terminated");
    // SAFETY: the slice holds a terminator, so the read stops inside it.
    unsafe { wide_string(text.as_ptr()) }
}

#[cfg(test)]
impl VolumeCallback {
    /// Call the callback as Core Audio does.
    pub(super) fn notify(&self, data: Option<&VolumeNotification>) -> i32 {
        // SAFETY: a live object whose vtable is `VOLUME_CALLBACK`.
        unsafe {
            let table = &**self.0.cast::<*const VolumeCallbackVtable>();
            (table.on_notify)(self.0, data.map_or(null(), std::ptr::from_ref))
        }
    }

    pub(super) fn query(&self, iid: GUID) -> (i32, bool) {
        query(self.0, iid)
    }

    pub(super) fn counts(&self) -> u32 {
        // SAFETY: a live object.
        unsafe {
            (*self.0.cast::<Object<VolumeSink>>())
                .refs
                .load(Ordering::Relaxed)
        }
    }
}

#[cfg(test)]
impl DeviceNotifier {
    pub(super) fn default_changed(&self, flow: i32, role: i32) {
        // SAFETY: a live object whose vtable is `NOTIFICATION_CLIENT`.
        unsafe {
            let table = &**self.0.cast::<*const NotificationClientVtable>();
            (table.on_default_device_changed)(self.0, flow, role, null());
            (table.on_device_added)(self.0, null());
            (table.on_device_removed)(self.0, null());
            (table.on_device_state_changed)(self.0, null(), 1);
            (table.on_property_value_changed)(
                self.0,
                null(),
                PropertyKey {
                    format_id: GUID::from_u128(0),
                    property_id: 0,
                },
            );
        }
    }

    pub(super) fn query(&self, iid: GUID) -> (i32, bool) {
        query(self.0, iid)
    }
}

/// `QueryInterface` through the vtable; whether it returned the object.
#[cfg(test)]
fn query(raw: Raw, iid: GUID) -> (i32, bool) {
    let mut out = null_mut();
    // SAFETY: a live object; a successful query takes a reference this releases.
    unsafe {
        let table = &**raw.cast::<*const UnknownVtable>();
        let status = (table.query_interface)(raw, &iid, &mut out);
        let same = out == raw;
        if !out.is_null() {
            (table.release)(out);
        }
        (status, same)
    }
}

#[cfg(test)]
pub(super) const TEST_IIDS: [GUID; 2] = [
    IID_AUDIO_ENDPOINT_VOLUME_CALLBACK,
    IID_MM_NOTIFICATION_CLIENT,
];

#[cfg(test)]
pub(super) const TEST_UNKNOWN: GUID = IID_UNKNOWN;

#[cfg(test)]
impl VolumeNotification {
    pub(super) fn new(muted: bool) -> Self {
        Self {
            event_context: GUID::from_u128(0),
            muted: i32::from(muted),
            master_volume: 0.5,
            channels: 2,
        }
    }
}

#[cfg(test)]
pub(super) mod layout {
    //! The slot counts of the vtables, as the Windows SDK declares them.
    use super::*;
    use std::mem::size_of;

    pub(in super::super) const SLOT: usize = size_of::<usize>();

    pub(in super::super) fn sizes() -> [(usize, usize); 7] {
        [
            (size_of::<UnknownVtable>(), 3),
            // IMMDeviceEnumerator: 5 methods.
            (size_of::<EnumeratorVtable>(), 3 + 5),
            // IMMDevice: 4 methods.
            (size_of::<DeviceVtable>(), 3 + 4),
            // IAudioEndpointVolume: 13 methods through GetMute.
            (size_of::<VolumeVtable>(), 3 + 13),
            // IAudioMeterInformation: 4 methods.
            (size_of::<MeterVtable>(), 3 + 4),
            // IAudioEndpointVolumeCallback: 1 method.
            (size_of::<VolumeCallbackVtable>(), 3 + 1),
            // IMMNotificationClient: 5 methods.
            (size_of::<NotificationClientVtable>(), 3 + 5),
        ]
    }
}

#[cfg(all(test, feature = "default-render-output"))]
mod property_tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn the_property_store_has_its_sdk_slots() {
        // IPropertyStore: 5 methods.
        assert_eq!(
            size_of::<PropertyStoreVtable>(),
            (3 + 5) * size_of::<usize>()
        );
        // IMMDevice: 4 methods.
        assert_eq!(size_of::<DeviceVtable>(), (3 + 4) * size_of::<usize>());
    }

    #[test]
    fn a_guid_round_trips_through_its_value() {
        let value = 0x00000000_0000_0000_ffff_ffffffffffff_u128;
        assert_eq!(guid_value(&GUID::from_u128(value)), value);
        let value = 0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c_u128;
        assert_eq!(guid_value(&GUID::from_u128(value)), value);
    }

    #[test]
    fn a_value_reads_only_its_own_type() {
        let empty = PropertyValue(PROPVARIANT::default());
        assert_eq!(
            (empty.text(4), empty.guid(), empty.unsigned()),
            (None, None, None)
        );
        let mut number = PROPVARIANT::default();
        number.Anonymous.Anonymous.vt = VT_UI4;
        number.Anonymous.Anonymous.Anonymous.ulVal = 3;
        let number = PropertyValue(number);
        assert_eq!(
            (number.text(4), number.guid(), number.unsigned()),
            (None, None, Some(3))
        );
    }
}
