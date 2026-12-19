//! Persistent lighting input connections (G10). Managed's pipe server keeps a
//! connection open after the first Pulse, Ambient or Uniform request and
//! reads more of the same class from it with no read deadline, because the
//! Session Agent streams frames over one connection
//! (`ServiceControlPipeServer`: the stream classes, a cap of two lighting
//! streams, a close after a transport failure: a refused request, not a Failed
//! operation result).
//!
//! The connection is one of `MAX_CONNECTIONS` while it lives. It takes the
//! source lock once, for the handle of the lighting input; each request then
//! re-checks its caller against the active console pair, and a frame waits
//! only for the runtime's operation gate, bounded by the frame budget
//! (`Runtime::input_frame`).
use super::*;

/// Managed's cap on lighting stream connections.
pub(super) const MAX_LIGHTING_STREAMS: usize = 2;
/// Managed's text for a request of another class on a stream connection.
const CLASS_LOCKED: &str = "A lighting input stream accepts only one request type.";
/// Managed's text for a stream past the cap.
const STREAMS_FULL: &str = "The service has reached its lighting stream capacity.";
/// `ServiceResponseErrorCode.CapacityUnavailable`.
const CAPACITY_UNAVAILABLE: i32 = 0;
/// Managed's text for a caller outside the active console session.
const OTHER_SESSION: &str = "Another Windows session currently controls OpenBlade hardware.";

/// Whether `request` opens a lighting input stream.
pub(super) fn is_stream_class(request: &StatusRequest) -> bool {
    matches!(
        request,
        StatusRequest::PulseReactiveKey { .. }
            | StatusRequest::PushAmbientLightingFrame { .. }
            | StatusRequest::PushUniformLightingFrame { .. }
    )
}

/// Serves `first` and every request of its class that follows on `stream`,
/// until the peer closes it or a request is refused before it is served: one of
/// another class, or from outside the active console session (a failure
/// response, then closed). Only fatal evidence is a runtime
/// error; a client's closing is the connection's ordinary end.
pub(super) async fn serve_lighting_stream(
    stream: &mut dyn Stream,
    first: StatusRequest,
    original: Caller,
    source: &Mutex<Box<dyn StatusSource>>,
    subscriptions: &Subscriptions,
    guard: &dyn Fn() -> io::Result<()>,
) -> Result<(), ExchangeError> {
    use ExchangeError::{Client, Runtime};
    let Ok(_slot) = subscriptions.lighting_stream() else {
        let response = StatusResponse::failure(&first, STREAMS_FULL, Some(CAPACITY_UNAVAILABLE));
        return write_payload(stream, &encode(&response).map_err(Runtime)?)
            .await
            .map_err(Client);
    };
    let input = source.lock().await.lighting_input();
    let class = std::mem::discriminant(&first);
    let mut request = first;
    loop {
        guard().map_err(Runtime)?;
        let caller = refresh_caller(stream, original)?;
        // A refusal before the request is served is a transport failure, which
        // closes the connection (managed's `Failure` response, `Success: false`);
        // a Failed operation result is an ordinary reply and keeps it open.
        let refusal = if std::mem::discriminant(&request) != class {
            Some(CLASS_LOCKED)
        } else if caller.access().map_err(Client)? != 0 {
            Some(OTHER_SESSION)
        } else {
            None
        };
        if let Some(text) = refusal {
            let response = StatusResponse::failure(&request, text, None);
            return write_payload(stream, &encode(&response).map_err(Runtime)?)
                .await
                .map_err(Client);
        }
        let outcome = if let Some(input) = &input {
            // Only the uniform ladder reads the caller's SID.
            let sid = if matches!(request, StatusRequest::PushUniformLightingFrame { .. }) {
                stream.user_sid_after_read().map_err(Client)?
            } else {
                String::new()
            };
            input.serve(&request, caller, &sid).await.map_err(Runtime)?
        } else {
            thermal_mutation::Outcome::blocked("Signed mutation runtime is unavailable.")
        };
        guard().map_err(Runtime)?;
        let response = StatusResponse::mutation(
            &request,
            serde_json::to_value(outcome).map_err(|e| Runtime(e.into()))?,
        );
        write_payload(stream, &encode(&response).map_err(Runtime)?)
            .await
            .map_err(Client)?;
        // No read deadline: the producer is idle between frames.
        let payload = match read_payload(&mut *stream).await {
            Ok(payload) => payload,
            // The producer closing between frames is the stream's ordinary end.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::BrokenPipe
                        | io::ErrorKind::ConnectionReset
                ) =>
            {
                return Ok(());
            }
            Err(error) => return Err(Client(error)),
        };
        request = StatusRequest::decode(&payload).map_err(Client)?;
    }
}
