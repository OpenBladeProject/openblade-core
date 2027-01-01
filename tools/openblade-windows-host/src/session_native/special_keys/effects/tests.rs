//! The desktop effects over a scripted desktop. No test sends input, opens an
//! audio endpoint or reaches the shell; `apart` runs only inert closures.
use std::{cell::RefCell, collections::VecDeque, sync::mpsc, time::Duration};

use super::*;

/// What a press did to the user's desktop.
pub(in crate::session_native::special_keys) struct Script {
    pub(in crate::session_native::special_keys) receives: bool,
    pub(in crate::session_native::special_keys) done: RefCell<Vec<String>>,
    pub(in crate::session_native::special_keys) sent: RefCell<VecDeque<Sent>>,
    pub(in crate::session_native::special_keys) toggled:
        RefCell<VecDeque<io::Result<Result<(), ToggleFailure>>>>,
    pub(in crate::session_native::special_keys) opened:
        RefCell<VecDeque<io::Result<Result<(), u32>>>>,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            receives: true,
            done: RefCell::default(),
            sent: RefCell::default(),
            toggled: RefCell::default(),
            opened: RefCell::default(),
        }
    }
}

impl Desktop for &Script {
    fn receives_input(&self) -> bool {
        self.receives
    }

    fn send(&mut self, input: &Input<'_>) -> Sent {
        self.done.borrow_mut().push(match input {
            Input::Keys(sequence) => sequence
                .strokes()
                .iter()
                .map(|stroke| {
                    format!(
                        "{}{:02X}",
                        if stroke.up { '-' } else { '+' },
                        stroke.virtual_key
                    )
                })
                .collect(),
            Input::Text(text) => format!("text {text}"),
            Input::Mouse(action) => format!("mouse {action:?}"),
        });
        self.sent.borrow_mut().pop_front().unwrap_or(Sent::All)
    }

    async fn toggle_microphone(&mut self) -> io::Result<Result<(), ToggleFailure>> {
        self.done.borrow_mut().push("microphone".into());
        self.toggled.borrow_mut().pop_front().unwrap_or(Ok(Ok(())))
    }

    async fn open(&mut self, target: &str) -> io::Result<Result<(), u32>> {
        self.done.borrow_mut().push(format!("open {target}"));
        self.opened.borrow_mut().pop_front().unwrap_or(Ok(Ok(())))
    }
}

#[test]
fn a_shortcut_is_parsed_whole_before_anything_is_sent() {
    let script = Script::default();
    assert_eq!(shortcut("Ctrl+Shift+M", &mut &script), Ok(()));
    assert_eq!(*script.done.borrow(), ["+11+10+4D-4D-10-11"]);
    for text in ["", "Ctrl", "Banana+M", "Ctrl+DefinitelyNotAKey"] {
        let script = Script::default();
        assert_eq!(
            shortcut(text, &mut &script),
            Err(ActionFailure::ValueInvalid),
            "{text}"
        );
        assert!(script.done.borrow().is_empty(), "{text}");
    }
}

#[test]
fn input_goes_out_once_and_what_windows_did_not_take_is_reported() {
    for (sent, expected) in [
        (Sent::All, Ok(())),
        (Sent::Nothing(5), Err(ActionFailure::InputRefused(5))),
        (
            Sent::Partly {
                inserted: 3,
                error: 5,
            },
            Err(ActionFailure::InputPartial {
                inserted: 3,
                error: 5,
            }),
        ),
    ] {
        for input in [
            Input::Text("hi"),
            Input::Mouse(MouseAction::Back),
            Input::Keys(Sequence::tap(0xAD)),
        ] {
            let script = Script::default();
            script.sent.borrow_mut().push_back(sent);
            assert_eq!(send(input.clone(), &mut &script), expected, "{input:?}");
            assert_eq!(script.done.borrow().len(), 1, "never sent again");
        }
    }
}

/// While another desktop has the user's input nothing is typed, clicked or
/// started. The microphone is not of any desktop.
#[tokio::test]
async fn nothing_leaves_for_a_desktop_that_does_not_receive_the_input() {
    let script = Script {
        receives: false,
        ..Script::default()
    };
    let elsewhere = Err(ActionFailure::InputElsewhere);
    assert_eq!(send(Input::Text("secret"), &mut &script), elsewhere);
    assert_eq!(shortcut("Ctrl+V", &mut &script), elsewhere);
    assert_eq!(launch("notepad.exe", false, &mut &script).await, elsewhere);
    assert_eq!(
        launch("https://example.com", true, &mut &script).await,
        elsewhere
    );
    assert!(script.done.borrow().is_empty());
    assert_eq!(microphone(&mut &script).await, Ok(()));
}

#[tokio::test]
async fn a_website_must_be_a_web_address_and_an_application_is_opened_as_written() {
    for target in [
        "notepad.exe",
        "file:///C:/Windows/notepad.exe",
        "ftp://example.com",
        "javascript:alert(1)",
        "https:example.com",
    ] {
        let script = Script::default();
        assert_eq!(
            launch(target, true, &mut &script).await,
            Err(ActionFailure::ValueInvalid),
            "{target}"
        );
        assert!(script.done.borrow().is_empty(), "{target}");
    }
    let script = Script::default();
    assert_eq!(
        launch("https://example.com/?a=b&c", true, &mut &script).await,
        Ok(())
    );
    assert_eq!(
        launch(r"C:\a b.exe /x %TEMP%", false, &mut &script).await,
        Ok(())
    );
    assert_eq!(
        *script.done.borrow(),
        [
            "open https://example.com/?a=b&c",
            r"open C:\a b.exe /x %TEMP%"
        ]
    );
}

#[tokio::test]
async fn a_launch_that_fails_is_reported_with_its_error() {
    let script = Script::default();
    script
        .opened
        .borrow_mut()
        .extend([Ok(Err(2)), Err(io::ErrorKind::OutOfMemory.into())]);
    assert_eq!(
        launch("nothere.exe", false, &mut &script).await,
        Err(ActionFailure::LaunchRefused(2))
    );
    assert_eq!(
        launch("notepad.exe", false, &mut &script).await,
        Err(ActionFailure::EffectLost(io::ErrorKind::OutOfMemory))
    );
}

#[tokio::test]
async fn a_microphone_that_does_not_toggle_is_reported_with_its_cause() {
    let script = Script::default();
    script.toggled.borrow_mut().extend([
        Ok(Err(ToggleFailure::NoMicrophone)),
        Ok(Err(ToggleFailure::Failed(0x8889_0004))),
        Ok(Err(ToggleFailure::NotRetained)),
        Err(io::ErrorKind::OutOfMemory.into()),
    ]);
    for expected in [
        ActionFailure::Microphone(MicrophoneFailure::Missing),
        ActionFailure::Microphone(MicrophoneFailure::Failed(0x8889_0004)),
        ActionFailure::Microphone(MicrophoneFailure::NotRetained),
        ActionFailure::EffectLost(io::ErrorKind::OutOfMemory),
    ] {
        assert_eq!(microphone(&mut &script).await, Err(expected));
    }
}

/// The role's stop drops the wait. The thread keeps running alone, and the
/// runtime does not wait for it, as it would for a blocking task.
#[test]
fn an_abandoned_effect_does_not_hold_up_the_role() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let (release, held) = mpsc::channel::<()>();
    let (finished, done) = mpsc::channel();
    runtime.block_on(async {
        let work = apart("stuck", move || {
            let _ = held.recv();
            let _ = finished.send(());
        });
        tokio::time::timeout(Duration::from_millis(20), work)
            .await
            .expect_err("the effect is stuck");
    });
    drop(runtime);
    drop(release);
    done.recv_timeout(Duration::from_secs(30))
        .expect("the thread finished alone");
}

#[tokio::test]
async fn an_effect_answers_from_its_own_thread_or_is_lost() {
    let here = std::thread::current().id();
    let there = apart("answer", || std::thread::current().id())
        .await
        .unwrap();
    assert_ne!(here, there);
    let lost: io::Result<()> = apart("lost", || panic!("expected by this test")).await;
    assert_eq!(lost.unwrap_err().kind(), io::ErrorKind::Other);
}
