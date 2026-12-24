use std::time::Duration;

use super::super::replay::{Script, ScriptedExecutables};
use super::*;

const GAME: &str = r"C:\Games\Game.exe";
const OTHER: &str = r"C:\Games\Other.exe";
const HOST: &str = r"C:\Windows\System32\ApplicationFrameHost.exe";
const READY: Duration = Duration::from_secs(2);

fn start(script: &mut Script) -> ScriptedExecutables {
    let mut sampler = script.start_executables(Arc::default()).unwrap();
    // Nothing is published before the hook thread reports its start.
    assert_eq!(sampler.poll().unwrap(), None);
    sampler.wait_ready(READY).unwrap();
    sampler
}

#[test]
fn native_sampler_links_without_starting() {
    type Start = fn(Arc<AtomicBool>) -> io::Result<WindowsForegroundExecutables>;
    std::hint::black_box(WindowsForegroundExecutables::start as Start);
    std::hint::black_box(active_input_session as fn() -> bool);
}

#[test]
fn the_first_poll_samples_the_current_foreground_and_each_notice_once() {
    let mut script = Script::default();
    let game = script.process(1, 41, 1, GAME);
    script.process(2, 42, 1, OTHER);
    script.focus(1);
    let mut sampler = start(&mut script);
    assert_eq!(sampler.poll().unwrap(), Some(Some(GAME.into())));
    // The sampled handle is not retained.
    assert_eq!(game.handles(), 0);
    assert_eq!(sampler.poll().unwrap(), None);
    script.focus(2);
    assert_eq!(sampler.poll().unwrap(), Some(Some(OTHER.into())));
    // The same window announced again is sampled again.
    script.focus(2);
    assert_eq!(sampler.poll().unwrap(), Some(Some(OTHER.into())));
    sampler.shutdown().unwrap();
    assert!(!script.registered());
}

#[test]
fn a_resample_request_resolves_the_current_foreground() {
    let mut script = Script::default();
    script.process(1, 41, 1, GAME);
    script.focus(1);
    let mut sampler = start(&mut script);
    assert_eq!(sampler.poll().unwrap(), Some(Some(GAME.into())));
    let resample = sampler.resample();
    resample.request();
    assert_eq!(sampler.poll().unwrap(), Some(Some(GAME.into())));
    script.desktop_switch();
    assert_eq!(sampler.poll().unwrap(), Some(Some(GAME.into())));
    sampler.shutdown().unwrap();
}

#[test]
fn unresolved_hosted_stale_and_inactive_windows_are_unknown() {
    let mut script = Script::default();
    script.process(1, 41, 1, GAME);
    script.process(3, 43, 1, HOST);
    script.focus(3);
    let mut sampler = start(&mut script);
    // ApplicationFrameHost does not identify the hosted application.
    assert_eq!(sampler.poll().unwrap(), Some(None));
    // A window without a process.
    script.focus(9);
    assert_eq!(sampler.poll().unwrap(), Some(None));
    // A notice for a window that is no longer in the foreground.
    script.focus(1);
    script.transition(3);
    script.announce(1);
    assert_eq!(sampler.poll().unwrap(), Some(None));
    script.focus(1);
    script.active(false);
    script.desktop_switch();
    assert_eq!(sampler.poll().unwrap(), Some(None));
    script.active(true);
    script.deactivate_during_lookup();
    script.focus(1);
    assert_eq!(sampler.poll().unwrap(), Some(None));
    sampler.shutdown().unwrap();
}

#[test]
fn an_overtaken_lookup_publishes_nothing_and_the_newer_notice_follows() {
    let mut script = Script::default();
    script.process(1, 41, 1, GAME);
    script.process(2, 42, 1, OTHER);
    script.focus(1);
    let mut sampler = start(&mut script);
    script.supersede_during_lookup(2);
    assert_eq!(sampler.poll().unwrap(), None);
    assert_eq!(sampler.poll().unwrap(), Some(Some(OTHER.into())));
    sampler.shutdown().unwrap();
}

#[test]
fn a_cancelled_sampler_publishes_nothing_and_joins() {
    let mut script = Script::default();
    script.process(1, 41, 1, GAME);
    script.focus(1);
    let stop = Arc::new(AtomicBool::new(false));
    let mut sampler = script.start_executables(Arc::clone(&stop)).unwrap();
    sampler.wait_ready(READY).unwrap();
    stop.store(true, Ordering::Release);
    assert_eq!(sampler.poll().unwrap(), None);
    sampler.shutdown().unwrap();
    assert!(!script.registered());
}

#[test]
fn a_startup_that_cannot_finish_is_refused() {
    let mut script = Script::default();
    let stop = Arc::new(AtomicBool::new(true));
    let mut sampler = script.start_executables(stop).unwrap();
    assert_eq!(
        sampler.wait_ready(READY).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    sampler.shutdown().unwrap();
}

#[test]
fn a_notice_after_the_published_sample_supersedes_it() {
    let mut script = Script::default();
    script.process(1, 41, 1, GAME);
    script.process(2, 42, 1, OTHER);
    script.focus(1);
    let mut sampler = start(&mut script);
    assert_eq!(sampler.poll().unwrap(), Some(Some(GAME.into())));
    assert!(!sampler.superseded());
    sampler.resample().request();
    assert!(sampler.superseded());
    assert_eq!(sampler.poll().unwrap(), Some(Some(GAME.into())));
    assert!(!sampler.superseded());
    sampler.shutdown().unwrap();
}
