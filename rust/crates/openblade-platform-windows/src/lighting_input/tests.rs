//! The adapters' own logic, over scripted endpoints and direct calls of the
//! callback objects. No test reaches Core Audio or the display.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc::{Receiver, channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use windows_sys::Win32::Foundation::{E_NOINTERFACE, S_OK};

use super::{
    com::{
        CONSOLE, Code, DeviceNotifier, MULTIMEDIA, RENDER, TEST_IIDS, TEST_UNKNOWN, VolumeCallback,
        VolumeNotification, layout, read_wide,
    },
    mute::{Endpoints, Event, Mailbox, microphone_state, playback_state, serve},
    screen::{self, Region},
};

const WAIT: Duration = Duration::from_secs(5);

// The vtable layouts are the Windows SDK's slot counts.
#[test]
fn the_vtables_have_the_sdk_slot_counts() {
    for (size, slots) in layout::sizes() {
        assert_eq!(size, slots * layout::SLOT);
    }
}

// An endpoint id is read up to its NUL, as `IMMDevice::GetId` returns it.
#[test]
fn an_endpoint_id_is_read_up_to_its_terminator() {
    const ID: &str = "{0.0.1.00000000}.{ab-12}\u{e9}";
    let id: Vec<u16> = ID.encode_utf16().chain([0, u16::from(b'x')]).collect();
    assert_eq!(read_wide(&id), ID);
    assert_eq!(read_wide(&[0_u16]), "");
}

// The callback objects.

#[test]
fn the_volume_callback_reports_the_mute_state_and_an_empty_notification_as_unknown() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let callback = VolumeCallback::new(move |muted| sink.lock().unwrap().push(muted));
    assert_eq!(callback.notify(Some(&VolumeNotification::new(true))), S_OK);
    assert_eq!(callback.notify(Some(&VolumeNotification::new(false))), S_OK);
    assert_eq!(callback.notify(None), S_OK);
    assert_eq!(*seen.lock().unwrap(), [Some(true), Some(false), None]);
}

#[test]
fn a_panicking_sink_never_unwinds_into_windows() {
    let callback = VolumeCallback::new(|_| panic!("sink"));
    assert_eq!(callback.notify(Some(&VolumeNotification::new(true))), S_OK);
    let notifier = DeviceNotifier::new(|_, _| panic!("sink"));
    notifier.default_changed(RENDER, CONSOLE);
}

#[test]
fn the_notifier_reports_default_changes_and_ignores_every_other_notification() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let notifier = DeviceNotifier::new(move |flow, role| sink.lock().unwrap().push((flow, role)));
    // `default_changed` also raises the four notifications the adapter ignores.
    notifier.default_changed(RENDER, MULTIMEDIA);
    assert_eq!(*seen.lock().unwrap(), [(RENDER, MULTIMEDIA)]);
}

#[test]
fn the_callbacks_answer_only_their_own_interface_and_iunknown() {
    let callback = VolumeCallback::new(|_| ());
    let notifier = DeviceNotifier::new(|_, _| ());
    let [volume_iid, notification_iid] = TEST_IIDS;
    assert_eq!(callback.query(volume_iid), (S_OK, true));
    assert_eq!(callback.query(TEST_UNKNOWN), (S_OK, true));
    assert_eq!(callback.query(notification_iid), (E_NOINTERFACE, false));
    assert_eq!(notifier.query(notification_iid), (S_OK, true));
    assert_eq!(notifier.query(TEST_UNKNOWN), (S_OK, true));
    assert_eq!(notifier.query(volume_iid), (E_NOINTERFACE, false));
    // A query that succeeded took a reference the test released.
    assert_eq!(callback.counts(), 1);
}

// The mute worker.

/// What each bind answers: the bound endpoints' states (none: no endpoint) or a failure.
type Script = VecDeque<Result<Vec<bool>, Code>>;

#[derive(Clone)]
struct Fake {
    script: Arc<Mutex<Script>>,
    combine: fn(&[bool]) -> Option<bool>,
    generations: Arc<Mutex<Vec<u64>>>,
    /// The endpoints alive when each bind began.
    live_at_bind: Arc<Mutex<Vec<usize>>>,
    live: Arc<AtomicUsize>,
}

/// The endpoints of one bind, each counted live until the binding is dropped.
struct Held(Vec<Arc<AtomicUsize>>);

impl Drop for Held {
    fn drop(&mut self) {
        for live in &self.0 {
            live.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Endpoints for Fake {
    type Binding = Held;

    fn bind(&mut self, generation: u64) -> Result<Option<(Held, Vec<bool>)>, Code> {
        self.generations.lock().unwrap().push(generation);
        let alive = self.live.load(Ordering::SeqCst);
        self.live_at_bind.lock().unwrap().push(alive);
        let states = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(vec![]))?;
        if states.is_empty() {
            return Ok(None);
        }
        self.live.fetch_add(states.len(), Ordering::SeqCst);
        let held = states.iter().map(|_| Arc::clone(&self.live)).collect();
        Ok(Some((Held(held), states)))
    }

    fn combine(&self, states: &[bool]) -> Option<bool> {
        (self.combine)(states)
    }
}

struct Rig {
    fake: Fake,
    mailbox: Arc<Mailbox>,
    events: Receiver<Event>,
    worker: Option<JoinHandle<()>>,
}

impl Rig {
    /// A playback watch: each bind answers one endpoint's state, or none.
    fn start(script: impl IntoIterator<Item = Result<Option<bool>, Code>>) -> Self {
        Self::start_with(
            playback_state,
            script
                .into_iter()
                .map(|bound| bound.map(|state| state.into_iter().collect())),
        )
    }

    fn start_with(
        combine: fn(&[bool]) -> Option<bool>,
        script: impl IntoIterator<Item = Result<Vec<bool>, Code>>,
    ) -> Self {
        let fake = Fake {
            script: Arc::default(),
            combine,
            generations: Arc::default(),
            live_at_bind: Arc::default(),
            live: Arc::default(),
        };
        fake.script.lock().unwrap().extend(script);
        let (mailbox, woken) = Mailbox::new();
        let (sender, events) = channel();
        let worker = {
            let (fake, mailbox) = (fake.clone(), Arc::clone(&mailbox));
            thread::spawn(move || {
                serve(fake, &mailbox, &woken, Duration::from_millis(30), |event| {
                    let _ = sender.send(event);
                });
            })
        };
        Self {
            fake,
            mailbox,
            events,
            worker: Some(worker),
        }
    }

    fn next(&self) -> Event {
        self.events.recv_timeout(WAIT).expect("an event")
    }

    fn stop(&mut self) -> Vec<Event> {
        self.mailbox_stop();
        self.worker.take().unwrap().join().unwrap();
        self.events.try_iter().collect()
    }

    fn mailbox_stop(&self) {
        // The public stop is `Watch`'s drop; the worker's own signal is the same.
        super::mute::stop_for_test(&self.mailbox);
    }
}

#[test]
fn the_worker_publishes_the_initial_state_and_each_notification_of_the_current_binding() {
    let mut rig = Rig::start([Ok(Some(false))]);
    assert_eq!(rig.next(), Event::State(Some(false)));
    rig.mailbox.volume(1, 0, Some(true));
    assert_eq!(rig.next(), Event::State(Some(true)));
    rig.mailbox.volume(1, 0, None);
    assert_eq!(rig.next(), Event::State(None));
    // A notification of any other binding is dropped.
    rig.mailbox.volume(7, 0, Some(true));
    assert_eq!(rig.stop(), []);
    assert_eq!(rig.fake.live.load(Ordering::SeqCst), 0, "released on stop");
}

#[test]
fn a_default_device_change_binds_the_new_endpoint_and_drops_the_old_ones_late_state() {
    let mut rig = Rig::start([Ok(Some(false)), Ok(Some(true))]);
    assert_eq!(rig.next(), Event::State(Some(false)));
    rig.mailbox.rebind();
    assert_eq!(rig.next(), Event::State(Some(true)));
    // The first binding's late notification is not the new default's state.
    rig.mailbox.volume(1, 0, Some(false));
    rig.mailbox.volume(2, 0, Some(false));
    assert_eq!(rig.next(), Event::State(Some(false)));
    assert_eq!(*rig.fake.generations.lock().unwrap(), [1, 2]);
    // Only the current endpoint stays bound.
    assert_eq!(rig.fake.live.load(Ordering::SeqCst), 1);
    rig.stop();
}

#[test]
fn no_default_endpoint_is_unknown_until_one_appears() {
    let mut rig = Rig::start([Ok(None), Ok(Some(true))]);
    assert_eq!(rig.next(), Event::State(None));
    rig.mailbox.rebind();
    assert_eq!(rig.next(), Event::State(Some(true)));
    rig.stop();
}

#[test]
fn a_failed_bind_is_unknown_and_is_tried_again_after_the_interval() {
    let mut rig = Rig::start([Err(0x8889_0004), Ok(Some(true))]);
    assert_eq!(rig.next(), Event::BindFailed(0x8889_0004));
    assert_eq!(rig.next(), Event::State(None));
    // The retry needs no notification.
    assert_eq!(rig.next(), Event::State(Some(true)));
    assert_eq!(*rig.fake.generations.lock().unwrap(), [1, 2]);
    rig.stop();
}

#[test]
fn a_failed_rebind_releases_the_previous_endpoint() {
    let mut rig = Rig::start([Ok(Some(false)), Err(1)]);
    assert_eq!(rig.next(), Event::State(Some(false)));
    rig.mailbox.rebind();
    assert_eq!(rig.next(), Event::BindFailed(1));
    assert_eq!(rig.next(), Event::State(None));
    assert_eq!(rig.fake.live.load(Ordering::SeqCst), 0);
    rig.stop();
}

#[test]
fn a_burst_of_notifications_is_one_wake_with_the_newest_state() {
    let mut rig = Rig::start([Ok(Some(false))]);
    assert_eq!(rig.next(), Event::State(Some(false)));
    for muted in [true, false, true, false, true] {
        rig.mailbox.volume(1, 0, Some(muted));
    }
    // The newest state is published last, whatever was coalesced.
    let mut last = None;
    while let Ok(event) = rig.events.recv_timeout(Duration::from_millis(200)) {
        last = Some(event);
    }
    assert_eq!(last, Some(Event::State(Some(true))));
    rig.stop();
}

// The microphone watch: managed `WindowsMicrophoneMuteStateSource` over the
// default capture endpoints of every role.

/// Managed `ServiceMicrophoneMuteIndicatorLoopTests.
/// CaptureEndpointStatesRequireEveryEndpointMuted`'s theory, row by row.
#[test]
fn the_microphone_indicator_needs_at_least_one_endpoint_and_every_one_muted() {
    for (states, expected) in [
        (&[true][..], true),
        (&[true, true, true], true),
        (&[false], false),
        (&[true, false], false),
        (&[false, true], false),
        (&[], false),
    ] {
        assert_eq!(microphone_state(states), Some(expected), "{states:?}");
    }
}

#[test]
fn the_playback_state_is_the_one_endpoints_and_none_without_exactly_one() {
    assert_eq!(playback_state(&[true]), Some(true));
    assert_eq!(playback_state(&[false]), Some(false));
    assert_eq!(playback_state(&[]), None);
    assert_eq!(playback_state(&[true, true]), None);
}

#[test]
fn no_capture_endpoint_is_a_known_off_state_not_an_unknown_one() {
    let mut rig = Rig::start_with(microphone_state, [Ok(vec![]), Ok(vec![true])]);
    assert_eq!(rig.next(), Event::State(Some(false)));
    rig.mailbox.rebind();
    assert_eq!(rig.next(), Event::State(Some(true)));
    rig.stop();
}

#[test]
fn the_indicator_follows_each_endpoints_notifications() {
    let mut rig = Rig::start_with(microphone_state, [Ok(vec![true, true, true])]);
    assert_eq!(rig.next(), Event::State(Some(true)));
    // One endpoint unmuting turns the indicator off, and it stays off while
    // any endpoint is unmuted.
    rig.mailbox.volume(1, 1, Some(false));
    assert_eq!(rig.next(), Event::State(Some(false)));
    rig.mailbox.volume(1, 2, Some(false));
    assert_eq!(rig.next(), Event::State(Some(false)));
    rig.mailbox.volume(1, 1, Some(true));
    assert_eq!(rig.next(), Event::State(Some(false)));
    // It is on again once the last unmuted endpoint is muted.
    rig.mailbox.volume(1, 2, Some(true));
    assert_eq!(rig.next(), Event::State(Some(true)));
    // An index the binding does not have is dropped.
    rig.mailbox.volume(1, 3, Some(false));
    rig.mailbox.volume(1, 2, Some(true));
    assert_eq!(rig.next(), Event::State(Some(true)));
    assert_eq!(rig.stop(), []);
}

#[test]
fn a_notification_without_data_is_unknown_and_the_next_one_combines_the_endpoints_again() {
    let mut rig = Rig::start_with(microphone_state, [Ok(vec![false, true])]);
    assert_eq!(rig.next(), Event::State(Some(false)));
    rig.mailbox.volume(1, 1, None);
    assert_eq!(rig.next(), Event::State(None));
    // Endpoint 0 is still unmuted, whatever endpoint 1 reported without data.
    rig.mailbox.volume(1, 1, Some(true));
    assert_eq!(rig.next(), Event::State(Some(false)));
    rig.mailbox.volume(1, 0, Some(true));
    assert_eq!(rig.next(), Event::State(Some(true)));
    rig.stop();
}

#[test]
fn a_late_notification_of_a_replaced_capture_binding_is_dropped_for_every_endpoint() {
    let mut rig = Rig::start_with(
        microphone_state,
        [Ok(vec![true, true]), Ok(vec![false, true])],
    );
    assert_eq!(rig.next(), Event::State(Some(true)));
    rig.mailbox.rebind();
    assert_eq!(rig.next(), Event::State(Some(false)));
    // The first binding's endpoints raise their last notifications.
    rig.mailbox.volume(1, 0, Some(true));
    rig.mailbox.volume(1, 1, Some(true));
    // The current binding's own notification is the next state published.
    rig.mailbox.volume(2, 0, Some(true));
    assert_eq!(rig.next(), Event::State(Some(true)));
    assert_eq!(rig.stop(), []);
}

#[test]
fn a_capture_rebind_releases_every_previous_endpoint_before_it_binds_again() {
    let mut rig = Rig::start_with(
        microphone_state,
        [Ok(vec![true, true, true]), Ok(vec![true, false])],
    );
    assert_eq!(rig.next(), Event::State(Some(true)));
    assert_eq!(rig.fake.live.load(Ordering::SeqCst), 3);
    rig.mailbox.rebind();
    assert_eq!(rig.next(), Event::State(Some(false)));
    assert_eq!(rig.fake.live.load(Ordering::SeqCst), 2);
    // The new bind began with none of the old endpoints alive.
    assert_eq!(*rig.fake.live_at_bind.lock().unwrap(), [0, 0]);
    assert_eq!(*rig.fake.generations.lock().unwrap(), [1, 2]);
    rig.stop();
    assert_eq!(rig.fake.live.load(Ordering::SeqCst), 0, "released on stop");
}

#[test]
fn a_failed_capture_rebind_releases_every_previous_endpoint() {
    let mut rig = Rig::start_with(microphone_state, [Ok(vec![true, true, true]), Err(1)]);
    assert_eq!(rig.next(), Event::State(Some(true)));
    rig.mailbox.rebind();
    assert_eq!(rig.next(), Event::BindFailed(1));
    assert_eq!(rig.next(), Event::State(None));
    assert_eq!(rig.fake.live.load(Ordering::SeqCst), 0);
    rig.stop();
}

// The screen sampler's pure parts.

#[test]
fn only_the_five_managed_regions_are_defined() {
    let defined: Vec<_> = (-1..6).map(Region::from_wire).collect();
    assert_eq!(
        defined,
        [
            None,
            Some(Region::Full),
            Some(Region::Left),
            Some(Region::Top),
            Some(Region::Right),
            Some(Region::Bottom),
            None
        ]
    );
}

// Managed `Crop`, on an even and an odd display and the one-pixel minimum.
#[test]
fn each_region_crops_the_display_as_managed_does() {
    let rect = |region: Region, width, height| {
        let crop = region.crop(width, height);
        (crop.x, crop.y, crop.width, crop.height)
    };
    assert_eq!(rect(Region::Full, 1920, 1080), (0, 0, 1920, 1080));
    assert_eq!(rect(Region::Left, 1920, 1080), (0, 0, 960, 1080));
    assert_eq!(rect(Region::Top, 1920, 1080), (0, 0, 1920, 540));
    assert_eq!(rect(Region::Right, 1920, 1080), (960, 0, 960, 1080));
    assert_eq!(rect(Region::Bottom, 1920, 1080), (0, 540, 1920, 540));
    // The larger half goes right and bottom on an odd display.
    assert_eq!(rect(Region::Right, 1921, 1081), (960, 0, 961, 1081));
    assert_eq!(rect(Region::Bottom, 1921, 1081), (0, 540, 1921, 541));
    assert_eq!(rect(Region::Left, 1921, 1081), (0, 0, 960, 1081));
    // Never empty.
    assert_eq!(rect(Region::Left, 1, 1), (0, 0, 1, 1));
    assert_eq!(rect(Region::Top, 1, 1), (0, 0, 1, 1));
    assert_eq!(rect(Region::Right, 1, 1), (0, 0, 1, 1));
    assert_eq!(rect(Region::Bottom, 1, 1), (0, 0, 1, 1));
}

#[test]
fn bgra_pixels_become_rgb_slots_in_order() {
    let mut bgra = [0_u8; screen::SLOTS * 4];
    bgra[..8].copy_from_slice(&[3, 2, 1, 255, 6, 5, 4, 255]);
    let last = (screen::SLOTS - 1) * 4;
    bgra[last..].copy_from_slice(&[9, 8, 7, 255]);
    let rgb = screen::rgb_from_bgra(&bgra);
    assert_eq!(rgb.len(), screen::RGB_BYTES);
    assert_eq!(rgb[..6], [1, 2, 3, 4, 5, 6]);
    assert_eq!(rgb[screen::RGB_BYTES - 3..], [7, 8, 9]);
    assert_eq!(screen::SLOTS, 102);
    assert_eq!(screen::RGB_BYTES, 306);
}
