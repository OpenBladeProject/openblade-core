//! A fake NVML and a call a test can hold, shared by the sampler's tests,
//! the Service worker's and the Fan Stop guardian source's. Nothing here
//! loads nvml.dll.
use super::Nvml;
use std::sync::{Arc, Mutex, mpsc};

/// What a fake NVML returns, and the calls it received.
#[derive(Default)]
pub(crate) struct NvmlScript {
    pub(crate) calls: Vec<String>,
    pub(crate) init: i32,
    pub(crate) device: Option<i32>,
    pub(crate) temperature: Option<i32>,
    pub(crate) celsius: u32,
}

/// A fake NVML. `hold`, when set, blocks `init`; `dropped` reports when
/// this copy is dropped.
#[derive(Clone)]
pub(crate) struct FakeNvml {
    script: Arc<Mutex<NvmlScript>>,
    pub(crate) hold: Option<Hold>,
    pub(crate) dropped: Option<mpsc::Sender<()>>,
}

impl FakeNvml {
    pub(crate) fn new(celsius: u32) -> Self {
        Self {
            script: Arc::new(Mutex::new(NvmlScript {
                celsius,
                ..NvmlScript::default()
            })),
            hold: None,
            dropped: None,
        }
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.script.lock().unwrap().calls.clone()
    }

    pub(crate) fn script(&self, change: impl FnOnce(&mut NvmlScript)) {
        change(&mut self.script.lock().unwrap());
    }

    fn call(&self, name: String) {
        self.script.lock().unwrap().calls.push(name);
    }
}

impl Drop for FakeNvml {
    fn drop(&mut self) {
        if let Some(dropped) = &self.dropped {
            let _ = dropped.send(());
        }
    }
}

impl Nvml for FakeNvml {
    fn init(&mut self) -> i32 {
        self.call("init".into());
        if let Some(hold) = &self.hold {
            hold.wait();
        }
        self.script.lock().unwrap().init
    }

    fn device(&mut self, index: u32) -> Result<usize, i32> {
        self.call(format!("device {index}"));
        match self.script.lock().unwrap().device {
            Some(status) => Err(status),
            None => Ok(0x7e57),
        }
    }

    fn temperature(&mut self, device: usize, sensor: u32) -> Result<u32, i32> {
        self.call(format!("temperature {device:x} {sensor}"));
        let script = self.script.lock().unwrap();
        match script.temperature {
            Some(status) => Err(status),
            None => Ok(script.celsius),
        }
    }

    fn shutdown(&mut self) -> i32 {
        self.call("shutdown".into());
        0
    }
}

/// The handle and temperature calls of one read.
pub(crate) const READ: [&str; 2] = ["device 0", "temperature 7e57 0"];

pub(crate) fn calls(groups: &[&[&str]]) -> Vec<String> {
    groups.concat().into_iter().map(str::to_owned).collect()
}

/// A blocked call: entries are reported on the sender, and each waits until
/// the test sends or drops its end.
#[derive(Clone)]
pub(crate) struct Hold(Arc<Mutex<mpsc::Receiver<()>>>, mpsc::Sender<()>);

impl Hold {
    pub(crate) fn new() -> (Self, mpsc::Sender<()>, mpsc::Receiver<()>) {
        let (release, hold) = mpsc::channel();
        let (entered, entries) = mpsc::channel();
        (Self(Arc::new(Mutex::new(hold)), entered), release, entries)
    }

    pub(crate) fn wait(&self) {
        let _ = self.1.send(());
        let _ = self.0.lock().unwrap().recv();
    }
}
