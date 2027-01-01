//! The relay's frames: a closed set of fixed-layout messages, each carrying
//! the connection's nonce.
//!
//! A frame is its length byte, then the version, the kind, the nonce and the
//! kind's fixed body. A frame of any other length, version, kind or field
//! value is a protocol violation, which ends the connection: nothing is
//! skipped or repaired.
//!
//! - **To the worker:** `Hello` opens a connection and names its nonce;
//!   `Status` carries the Agent's current admission of the function row and
//!   how often it has reset its Fn input;
//!   `Reply` answers one request by its sequence number.
//! - **To the Agent:** `Request` asks for one typed operation for the exact
//!   device it names: a Service request, or one step of the panel through
//!   the Agent's own brightness route. There is no other request.
use std::io;

use openblade_domain::function_row::{Device, PrimaryMode};
use tokio::io::{AsyncRead, AsyncReadExt as _};

/// Version 2 added the panel step, its answer and its status flag. Version 3
/// added the Fn resets and the RZ09-0484's row admission to the status, whose
/// flags became one byte.
pub(crate) const VERSION: u8 = 3;
/// The longest frame, its length byte included.
pub(crate) const FRAME_MAX: usize = 32;
const HEADER: usize = 2 + NONCE;
const NONCE: usize = 16;

/// A connection's nonce, fresh from the Agent for every connection.
pub(crate) type Nonce = [u8; NONCE];

const HELLO: u8 = 1;
const STATUS: u8 = 2;
const REPLY: u8 = 3;
const REQUEST: u8 = 0x81;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Direction {
    Decrease,
    Increase,
}

/// Managed `DisplayBrightnessHidUsage`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Usage {
    Released,
    Held(Direction),
}

/// The typed operations the worker may ask for: managed
/// `StepKeyboardBrightnessAsync` and `SetDisplayBrightnessHidUsageAsync`
/// through the Service, and managed `AdjustDisplayBrightnessAsync` with
/// its OSD, which the Agent performs through its own brightness route.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    KeyboardBrightness(Direction),
    DisplayUsage(Usage),
    /// One step of the panel. `press` marks the first step of a press,
    /// which starts the route's repeats afresh.
    PanelStep {
        direction: Direction,
        press: bool,
    },
}

/// What one panel step did, as the Windows hook's route reports it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Panel {
    /// The panel changed to this level, and the Agent showed the OSD.
    Changed(u8),
    /// Nothing to change: the panel is at the end of its range.
    Unchanged,
    /// No step was applied: the route is unavailable, refused it, left it in
    /// doubt (which the Display endpoint's recovery record holds), or ended
    /// this press's repeats after a failed step.
    NotApplied,
}

/// One request, numbered from 1 on each connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub(crate) sequence: u32,
    pub(crate) device: Device,
    pub(crate) operation: Operation,
}

/// What came of one request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    /// The Service's verified `ControlOperationStatus`.
    Answered(u8),
    /// The Service refused the request instead of answering it, which does
    /// not establish that nothing was applied.
    Refused,
    /// Nothing reached the Service.
    NotSent,
    /// The request reached the Service and no verified reply came back.
    Uncertain,
    /// The Agent sent nothing: the request named another device, or the
    /// Agent's admission does not offer the operation now.
    Denied,
    /// The Agent ran the panel step; only a `PanelStep` gets it.
    Panel(Panel),
}

impl Outcome {
    /// Whether this outcome can answer `operation`: a Service answer only
    /// a Service request, a panel answer only a panel step.
    pub(crate) fn answers(self, operation: Operation) -> bool {
        match self {
            Self::Answered(_) | Self::Refused => !matches!(operation, Operation::PanelStep { .. }),
            Self::Panel(_) => matches!(operation, Operation::PanelStep { .. }),
            Self::NotSent | Self::Uncertain | Self::Denied => true,
        }
    }
}

/// Managed `KeyboardDriverModeKnowledge`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DriverMode {
    Unknown,
    Inactive,
    Active,
}

/// The Agent's verified, fresh status as the function row reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RowStatus {
    pub(crate) device: Device,
    pub(crate) primary: Option<PrimaryMode>,
    pub(crate) driver_mode: DriverMode,
    /// The Service takes `stepKeyboardBrightness`.
    pub(crate) keyboard_brightness: bool,
    /// The Service holds the display-brightness HID usage.
    pub(crate) display_usage: bool,
    /// The Agent steps the panel through its own brightness route.
    pub(crate) panel_step: bool,
    /// Managed `IsBlade18DriverFunctionRowAdmitted`: the RZ09-0484's Fn
    /// input is admitted and its Service leaves `FunctionKeyPrimary` to the
    /// host. Never set for another device, whose Driver mode decides.
    pub(crate) host_row: bool,
}

/// What the Agent publishes at one moment.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Published {
    /// How often the Agent has reset its Fn input (managed
    /// `ResetFunctionPInput`) up to `status`. A count, so a status that was
    /// never sent hides no reset from the next one.
    pub(crate) resets: u32,
    /// The Agent's admission now; none when it admits nothing.
    pub(crate) status: Option<RowStatus>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ToWorker {
    Hello,
    /// Numbered from 1 on each connection.
    Status {
        sequence: u32,
        published: Published,
    },
    Reply {
        sequence: u32,
        outcome: Outcome,
    },
}

/// A frame that is not one of the closed set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Malformed;

impl From<Malformed> for io::Error {
    fn from(_: Malformed) -> Self {
        io::Error::new(io::ErrorKind::InvalidData, "malformed relay frame")
    }
}

/// One encoded frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Frame {
    bytes: [u8; FRAME_MAX],
    length: usize,
}

impl Frame {
    fn new(kind: u8, nonce: &Nonce, body: &[u8]) -> Self {
        let mut bytes = [0u8; FRAME_MAX];
        let length = 1 + HEADER + body.len();
        bytes[0] = (length - 1) as u8;
        bytes[1] = VERSION;
        bytes[2] = kind;
        bytes[3..3 + NONCE].copy_from_slice(nonce);
        bytes[1 + HEADER..length].copy_from_slice(body);
        Self { bytes, length }
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    /// The kind's nonce and body, after the common checks.
    fn parts(&self) -> Result<(u8, Nonce, &[u8]), Malformed> {
        let bytes = self.as_bytes();
        if bytes.len() < 1 + HEADER || bytes[1] != VERSION {
            return Err(Malformed);
        }
        let mut nonce = [0u8; NONCE];
        nonce.copy_from_slice(&bytes[3..3 + NONCE]);
        Ok((bytes[2], nonce, &bytes[1 + HEADER..]))
    }
}

fn device_code(device: Device) -> u8 {
    match device {
        Device::Rz09_0581 => 1,
        Device::Rz09_0528 => 2,
        Device::Rz09_0484 => 3,
    }
}

fn device_of(code: u8) -> Result<Device, Malformed> {
    match code {
        1 => Ok(Device::Rz09_0581),
        2 => Ok(Device::Rz09_0528),
        3 => Ok(Device::Rz09_0484),
        _ => Err(Malformed),
    }
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn operation_code(operation: Operation) -> [u8; 2] {
    let direction = |direction| match direction {
        Direction::Decrease => 0,
        Direction::Increase => 1,
    };
    match operation {
        Operation::KeyboardBrightness(way) => [1, direction(way)],
        Operation::DisplayUsage(Usage::Released) => [2, 0],
        Operation::DisplayUsage(Usage::Held(way)) => [2, 1 + direction(way)],
        Operation::PanelStep {
            direction: way,
            press,
        } => [3, direction(way) | u8::from(press) << 1],
    }
}

fn operation_of(code: [u8; 2]) -> Result<Operation, Malformed> {
    Ok(match code {
        [1, 0] => Operation::KeyboardBrightness(Direction::Decrease),
        [1, 1] => Operation::KeyboardBrightness(Direction::Increase),
        [2, 0] => Operation::DisplayUsage(Usage::Released),
        [2, 1] => Operation::DisplayUsage(Usage::Held(Direction::Decrease)),
        [2, 2] => Operation::DisplayUsage(Usage::Held(Direction::Increase)),
        [3, code @ 0..=3] => Operation::PanelStep {
            direction: if code & 1 == 0 {
                Direction::Decrease
            } else {
                Direction::Increase
            },
            press: code & 2 != 0,
        },
        _ => return Err(Malformed),
    })
}

fn outcome_code(outcome: Outcome) -> [u8; 2] {
    match outcome {
        Outcome::Answered(status) => [1, status],
        Outcome::Refused => [2, 0],
        Outcome::NotSent => [3, 0],
        Outcome::Uncertain => [4, 0],
        Outcome::Denied => [5, 0],
        Outcome::Panel(Panel::Changed(level)) => [6, level],
        Outcome::Panel(Panel::Unchanged) => [7, 0],
        Outcome::Panel(Panel::NotApplied) => [8, 0],
    }
}

fn outcome_of(code: [u8; 2]) -> Result<Outcome, Malformed> {
    Ok(match code {
        [1, status] => Outcome::Answered(status),
        [2, 0] => Outcome::Refused,
        [3, 0] => Outcome::NotSent,
        [4, 0] => Outcome::Uncertain,
        [5, 0] => Outcome::Denied,
        [6, level] => Outcome::Panel(Panel::Changed(level)),
        [7, 0] => Outcome::Panel(Panel::Unchanged),
        [8, 0] => Outcome::Panel(Panel::NotApplied),
        _ => return Err(Malformed),
    })
}

const STATUS_BODY: usize = 4;
/// A status frame's body: its number, the resets, then the status.
const STATUS_FRAME: usize = 8 + STATUS_BODY;
const _: () = assert!(1 + HEADER + STATUS_FRAME <= FRAME_MAX);

const KEYBOARD_BRIGHTNESS: u8 = 1;
const DISPLAY_USAGE: u8 = 1 << 1;
const PANEL_STEP: u8 = 1 << 2;
const HOST_ROW: u8 = 1 << 3;
const FLAGS: u8 = KEYBOARD_BRIGHTNESS | DISPLAY_USAGE | PANEL_STEP | HOST_ROW;

fn status_body(status: Option<RowStatus>) -> [u8; STATUS_BODY] {
    let Some(status) = status else {
        return [0; STATUS_BODY];
    };
    [
        device_code(status.device),
        match status.primary {
            None => 0,
            Some(PrimaryMode::FunctionKeys) => 1,
            Some(PrimaryMode::MultimediaKeys) => 2,
        },
        match status.driver_mode {
            DriverMode::Unknown => 0,
            DriverMode::Inactive => 1,
            DriverMode::Active => 2,
        },
        [
            (status.keyboard_brightness, KEYBOARD_BRIGHTNESS),
            (status.display_usage, DISPLAY_USAGE),
            (status.panel_step, PANEL_STEP),
            (status.host_row, HOST_ROW),
        ]
        .into_iter()
        .filter(|(set, _)| *set)
        .fold(0, |flags, (_, flag)| flags | flag),
    ]
}

fn status_of(body: &[u8]) -> Result<Option<RowStatus>, Malformed> {
    if body == [0; STATUS_BODY] {
        return Ok(None);
    }
    let flags = body[3];
    if flags & !FLAGS != 0 {
        return Err(Malformed);
    }
    Ok(Some(RowStatus {
        device: device_of(body[0])?,
        primary: match body[1] {
            0 => None,
            1 => Some(PrimaryMode::FunctionKeys),
            2 => Some(PrimaryMode::MultimediaKeys),
            _ => return Err(Malformed),
        },
        driver_mode: match body[2] {
            0 => DriverMode::Unknown,
            1 => DriverMode::Inactive,
            2 => DriverMode::Active,
            _ => return Err(Malformed),
        },
        keyboard_brightness: flags & KEYBOARD_BRIGHTNESS != 0,
        display_usage: flags & DISPLAY_USAGE != 0,
        panel_step: flags & PANEL_STEP != 0,
        host_row: flags & HOST_ROW != 0,
    }))
}

impl ToWorker {
    pub(crate) fn encode(self, nonce: &Nonce) -> Frame {
        match self {
            Self::Hello => Frame::new(HELLO, nonce, &[]),
            Self::Status {
                sequence,
                published,
            } => {
                let mut body = [0u8; STATUS_FRAME];
                body[..4].copy_from_slice(&sequence.to_le_bytes());
                body[4..8].copy_from_slice(&published.resets.to_le_bytes());
                body[8..].copy_from_slice(&status_body(published.status));
                Frame::new(STATUS, nonce, &body)
            }
            Self::Reply { sequence, outcome } => {
                let mut body = [0u8; 6];
                body[..4].copy_from_slice(&sequence.to_le_bytes());
                body[4..].copy_from_slice(&outcome_code(outcome));
                Frame::new(REPLY, nonce, &body)
            }
        }
    }

    /// The message and the nonce it carries.
    pub(crate) fn decode(frame: &Frame) -> Result<(Self, Nonce), Malformed> {
        let (kind, nonce, body) = frame.parts()?;
        let message = match (kind, body.len()) {
            (HELLO, 0) => Self::Hello,
            (STATUS, STATUS_FRAME) => Self::Status {
                sequence: word(body),
                published: Published {
                    resets: word(&body[4..]),
                    status: status_of(&body[8..])?,
                },
            },
            (REPLY, 6) => Self::Reply {
                sequence: word(body),
                outcome: outcome_of([body[4], body[5]])?,
            },
            _ => return Err(Malformed),
        };
        Ok((message, nonce))
    }
}

impl Request {
    pub(crate) fn encode(self, nonce: &Nonce) -> Frame {
        let mut body = [0u8; 7];
        body[..4].copy_from_slice(&self.sequence.to_le_bytes());
        body[4] = device_code(self.device);
        body[5..].copy_from_slice(&operation_code(self.operation));
        Frame::new(REQUEST, nonce, &body)
    }

    /// The request and the nonce it carries.
    pub(crate) fn decode(frame: &Frame) -> Result<(Self, Nonce), Malformed> {
        let (kind, nonce, body) = frame.parts()?;
        if kind != REQUEST || body.len() != 7 {
            return Err(Malformed);
        }
        Ok((
            Self {
                sequence: word(body),
                device: device_of(body[4])?,
                operation: operation_of([body[5], body[6]])?,
            },
            nonce,
        ))
    }
}

/// Splits a byte stream into frames. Only `read` touches the stream and the
/// rest of the state lives here, so a `frame` future dropped in a `select!`
/// loses nothing.
#[derive(Default)]
pub(crate) struct Reader {
    buffer: [u8; FRAME_MAX],
    filled: usize,
}

impl Reader {
    /// The next whole frame. A length outside the closed set's bound is
    /// malformed; the end of the stream is `UnexpectedEof`.
    pub(crate) async fn frame<R: AsyncRead + Unpin>(
        &mut self,
        stream: &mut R,
    ) -> io::Result<Frame> {
        loop {
            if self.filled > 0 {
                let length = 1 + usize::from(self.buffer[0]);
                if !(1 + HEADER..=FRAME_MAX).contains(&length) {
                    return Err(Malformed.into());
                }
                if self.filled >= length {
                    let mut bytes = [0u8; FRAME_MAX];
                    bytes[..length].copy_from_slice(&self.buffer[..length]);
                    self.buffer.copy_within(length..self.filled, 0);
                    self.filled -= length;
                    return Ok(Frame { bytes, length });
                }
            }
            let read = stream.read(&mut self.buffer[self.filled..]).await?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.filled += read;
        }
    }
}
