//! The request-class stream channel against in-memory pipes. Managed parity is
//! `ServiceClient.PulseReactiveKeyAsync` (ServiceClient.cs 384-436): one
//! connection kept between requests, one retry on a retryable transport
//! failure or a capacity reply after the capacity delay, and a connection that
//! is never reused after any other end. No test reaches a real pipe.
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use tokio::time::{Instant, timeout};

use super::*;
use crate::session_native::service_client::stream::{
    Ended, Next, StreamChannel, is_capacity_unavailable, next,
};

pub(super) type Pair = (DuplexStream, DuplexStream);

/// The pipes a channel opens, in order. Opening past the script fails, so a
/// retry that managed would not make cannot hide.
pub(super) struct Pipes {
    clients: RefCell<VecDeque<DuplexStream>>,
    opened: Cell<usize>,
}

impl Pipes {
    pub(super) fn new(pairs: impl IntoIterator<Item = Pair>) -> (Rc<Self>, Vec<DuplexStream>) {
        let (clients, servers) = pairs.into_iter().unzip::<_, _, VecDeque<_>, Vec<_>>();
        (
            Rc::new(Self {
                clients: RefCell::new(clients),
                opened: Cell::new(0),
            }),
            servers,
        )
    }

    pub(super) async fn connect(&self) -> io::Result<DuplexStream> {
        self.opened.set(self.opened.get() + 1);
        self.clients
            .borrow_mut()
            .pop_front()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    pub(super) fn opened(&self) -> usize {
        self.opened.get()
    }
}

pub(super) fn pairs(count: usize) -> Vec<Pair> {
    (0..count).map(|_| duplex(16_384)).collect()
}

fn frame(payload: &[u8]) -> Vec<u8> {
    [(payload.len() as i32).to_le_bytes().as_slice(), payload].concat()
}

pub(super) fn response(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let mut value = serde_json::json!({
        "frame": "response",
        "version": 92,
        "requestId": REQUEST_ID,
        "success": true,
        "error": null,
        "status": null,
        "result": {"status": 1, "message": "Applied"},
        "archive": null,
        "errorCode": null,
    });
    edit(&mut value);
    frame(&serde_json::to_vec(&value).unwrap())
}

pub(super) fn applied() -> Vec<u8> {
    response(|_| ())
}

/// The Service's `CapacityUnavailable` refusal.
fn capacity() -> Vec<u8> {
    response(|value| {
        value["success"] = false.into();
        value["result"] = serde_json::Value::Null;
        value["error"] = "Service capacity is temporarily unavailable.".into();
        value["errorCode"] = 0.into();
    })
}

fn peer(_: &DuplexStream) -> io::Result<(u32, u32)> {
    Ok((PID, 0))
}

pub(super) async fn exchange(
    channel: &mut StreamChannel<'_, DuplexStream>,
    pipes: &Pipes,
    payload: &[u8],
) -> io::Result<u8> {
    // A request nobody answers stalls the exchange; on the paused clock the
    // bound fires at once and fails the test instead of hanging it.
    timeout(
        Duration::from_secs(60),
        channel.exchange_on(payload, REQUEST_ID, async || pipes.connect().await, peer),
    )
    .await
    .expect("the exchange stalled")
    .and_then(|reply| reply.mutation_status())
    .map(|status| status.expect("a result"))
}

/// What a server pipe read, and the pipe, to see afterwards whether the
/// client closed it.
pub(super) struct Seen {
    pub(super) requests: Vec<Vec<u8>>,
    server: DuplexStream,
}

impl Seen {
    /// The client closed its end and wrote nothing after the requests seen.
    pub(super) async fn closed(&mut self) -> bool {
        matches!(
            timeout(Duration::from_secs(1), read_payload(&mut self.server)).await,
            Ok(Err(_))
        )
    }
}

/// Read one request on `server` for each of `replies` and answer it with the
/// reply, if any. `None` reads the request and answers nothing, leaving the
/// client waiting. No replies reads nothing.
pub(super) async fn serve(mut server: DuplexStream, replies: Vec<Option<Vec<u8>>>) -> Seen {
    let mut requests = Vec::new();
    for reply in replies {
        let Ok(request) = read_payload(&mut server).await else {
            break;
        };
        requests.push(request);
        if let Some(reply) = reply {
            server.write_all(&reply).await.unwrap();
        }
    }
    Seen { requests, server }
}

#[tokio::test(start_paused = true)]
async fn one_pipe_carries_the_exchanges_one_request_at_a_time() {
    let authority = Authority::live();
    let (pipes, mut servers) = Pipes::new(pairs(1));
    let mut channel = StreamChannel::new(Some(&authority));
    let server = servers.pop().unwrap();
    let serving = async move {
        // A strict alternation: each request is read only after the reply to
        // the previous one was written, because the client sent nothing before
        // it had that reply.
        let mut server = server;
        for index in 0..3u8 {
            let request = read_payload(&mut server).await.unwrap();
            assert_eq!(request, [b'r', b'0' + index]);
            server.write_all(&applied()).await.unwrap();
        }
        server
    };
    let exchanging = async {
        for index in 0..3u8 {
            assert_eq!(
                exchange(&mut channel, &pipes, &[b'r', b'0' + index])
                    .await
                    .unwrap(),
                1
            );
        }
    };
    let _ = tokio::join!(exchanging, serving);
    assert_eq!(pipes.opened(), 1, "the pipe is kept between requests");
}

#[tokio::test(start_paused = true)]
async fn a_capacity_reply_is_retried_once_on_a_new_pipe_after_the_capacity_delay() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let started = Instant::now();
    let (result, mut first, second) = tokio::join!(
        exchange(&mut channel, &pipes, b"request"),
        serve(first, vec![Some(capacity())]),
        serve(second, vec![Some(applied())]),
    );
    assert_eq!(result.unwrap(), 1);
    // Managed waits `InitialReconnectDelay` after a capacity rejection.
    assert_eq!(started.elapsed(), INITIAL_RECONNECT_DELAY);
    assert_eq!(pipes.opened(), 2);
    assert_eq!(first.requests, [b"request"]);
    assert!(first.closed().await, "the refused pipe is dropped");
    assert_eq!(second.requests, [b"request"]);
}

#[tokio::test(start_paused = true)]
async fn a_second_capacity_reply_is_final() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(3));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second, third]: [_; 3] = servers.try_into().unwrap();
    let (result, _, _, _) = tokio::join!(
        exchange(&mut channel, &pipes, b"request"),
        serve(first, vec![Some(capacity())]),
        serve(second, vec![Some(capacity())]),
        serve(third, vec![]),
    );
    let error = result.unwrap_err();
    assert!(is_capacity_unavailable(&error));
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(pipes.opened(), 2, "one retry, not two");
}

#[tokio::test(start_paused = true)]
async fn a_retryable_transport_failure_is_retried_once_at_once() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let started = Instant::now();
    // The first server reads the request and hangs up without a reply.
    let hang_up = async move {
        let mut first = first;
        read_payload(&mut first).await.unwrap();
    };
    // A retry that never reaches the second pipe fails the bound, not the run.
    let (result, (), second) = tokio::join!(
        exchange(&mut channel, &pipes, b"request"),
        hang_up,
        timeout(
            Duration::from_secs(60),
            serve(second, vec![Some(applied())])
        ),
    );
    let second = second.expect("the retry reached the second pipe");
    assert_eq!(result.unwrap(), 1);
    assert_eq!(started.elapsed(), Duration::ZERO, "only capacity waits");
    assert_eq!(pipes.opened(), 2);
    assert_eq!(second.requests, [b"request"]);
}

#[tokio::test(start_paused = true)]
async fn a_second_transport_failure_is_final() {
    let authority = Authority::live();
    // A third pipe would answer; a second retry would reach it.
    let (pipes, servers) = Pipes::new(pairs(3));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second, third]: [_; 3] = servers.try_into().unwrap();
    let hang_up = |mut server: DuplexStream| async move {
        read_payload(&mut server).await.unwrap();
    };
    let (result, (), second, _) = tokio::join!(
        exchange(&mut channel, &pipes, b"request"),
        hang_up(first),
        timeout(Duration::from_secs(60), hang_up(second)),
        serve(third, vec![]),
    );
    second.expect("the retry reached the second pipe");
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    assert_eq!(pipes.opened(), 2, "one retry, not two");
}

#[tokio::test(start_paused = true)]
async fn a_connect_failure_is_final() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(0));
    let mut channel = StreamChannel::new(Some(&authority));
    drop(servers);
    let error = exchange(&mut channel, &pipes, b"request")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    // Managed connects outside its retry.
    assert_eq!(pipes.opened(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_malformed_reply_is_final_and_the_pipe_is_not_reused() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let wrong_request = response(|value| {
        value["requestId"] = "99999999-2222-4333-8444-555555555555".into();
    });
    // The first pipe answers another request's reply; the next exchange must
    // not find that pipe, with whatever it still holds, in the channel.
    let late = frame(b"{}");
    let (first_result, mut first_seen) = tokio::join!(
        exchange(&mut channel, &pipes, b"first"),
        serve(first, vec![Some([wrong_request, late].concat())]),
    );
    assert_eq!(first_result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(pipes.opened(), 1, "a refused reply is not retried");
    assert!(first_seen.closed().await, "the pipe is dropped");
    let (second_result, second_seen) = tokio::join!(
        exchange(&mut channel, &pipes, b"second"),
        serve(second, vec![Some(applied())]),
    );
    assert_eq!(second_result.unwrap(), 1);
    assert_eq!(pipes.opened(), 2, "the next request opens a new pipe");
    assert_eq!(second_seen.requests, [b"second"]);
}

#[tokio::test(start_paused = true)]
async fn a_canceled_exchange_drops_the_pipe() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    // The first request is answered, so the pipe is held. The second is read
    // and never answered; the role gives up on it.
    let (results, mut first_seen, second_seen) = tokio::join!(
        async {
            let answered = exchange(&mut channel, &pipes, b"one").await;
            let canceled = timeout(
                Duration::from_secs(1),
                exchange(&mut channel, &pipes, b"two"),
            )
            .await;
            let next = exchange(&mut channel, &pipes, b"three").await;
            (answered, canceled.is_err(), next)
        },
        serve(first, vec![Some(applied()), None]),
        serve(second, vec![Some(applied())]),
    );
    let (answered, canceled, next) = results;
    assert_eq!(answered.unwrap(), 1);
    assert!(canceled);
    assert_eq!(next.unwrap(), 1);
    assert_eq!(first_seen.requests, [b"one".to_vec(), b"two".to_vec()]);
    assert!(
        first_seen.closed().await,
        "the canceled exchange closed its pipe"
    );
    assert_eq!(second_seen.requests, [b"three"]);
    assert_eq!(pipes.opened(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_generation_that_changed_is_refused_before_a_byte_is_written() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let (results, mut first_seen, second_seen) = tokio::join!(
        async {
            let answered = exchange(&mut channel, &pipes, b"one").await;
            // The Service this pipe was opened to is gone; another process
            // now owns the installed Service.
            authority.pid.set(NonZeroU32::new(PID + 1));
            let refused = exchange(&mut channel, &pipes, b"two").await;
            (answered, refused)
        },
        serve(first, vec![Some(applied())]),
        serve(second, vec![]),
    );
    let (answered, refused) = results;
    assert_eq!(answered.unwrap(), 1);
    assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(first_seen.requests, [b"one"], "nothing was written after");
    assert!(
        first_seen.closed().await,
        "the pipe of a refused generation is dropped"
    );
    assert!(second_seen.requests.is_empty());
    // The other Service process gets a new pipe, which its peer (still the
    // old pid in this fake) refuses before a byte; the refusal is not retried.
    assert_eq!(pipes.opened(), 2, "a refused identity is not retried");
}

#[tokio::test(start_paused = true)]
async fn a_pipe_peer_that_is_not_the_service_is_refused_before_a_byte_is_written() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(1));
    let mut channel = StreamChannel::new(Some(&authority));
    let [server]: [_; 1] = servers.try_into().unwrap();
    let (result, mut seen) = tokio::join!(
        channel.exchange_on(
            b"request",
            REQUEST_ID,
            async || pipes.connect().await,
            |_: &DuplexStream| Ok((PID + 1, 0)),
        ),
        serve(server, vec![]),
    );
    assert_eq!(
        result.err().unwrap().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(seen.requests.is_empty());
    assert!(seen.closed().await);
    assert_eq!(pipes.opened(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_unavailable_authority_sends_nothing_and_opens_nothing() {
    let (pipes, _servers) = Pipes::new(pairs(1));
    let mut channel = StreamChannel::new(None);
    let error = exchange(&mut channel, &pipes, b"request")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(pipes.opened(), 0);
}

#[test]
fn the_retry_decision_follows_managed() {
    use io::ErrorKind::*;
    let delay = INITIAL_RECONNECT_DELAY;
    for (attempt, ended, expected) in [
        (0, Ended::Answered, Next::Done),
        (0, Ended::Capacity, Next::RetryAfterDelay(delay)),
        (0, Ended::Failed(UnexpectedEof), Next::Retry),
        (0, Ended::Failed(BrokenPipe), Next::Retry),
        (0, Ended::Failed(TimedOut), Next::Retry),
        (0, Ended::Failed(NotFound), Next::Retry),
        (0, Ended::Final, Next::Done),
        // A refused identity, a malformed frame and an unsupported transport
        // are final, as managed's non-IO exceptions are.
        (0, Ended::Failed(PermissionDenied), Next::Done),
        (0, Ended::Failed(InvalidData), Next::Done),
        (0, Ended::Failed(Unsupported), Next::Done),
        // Only the first attempt retries.
        (1, Ended::Capacity, Next::Done),
        (1, Ended::Failed(UnexpectedEof), Next::Done),
        (2, Ended::Failed(UnexpectedEof), Next::Done),
    ] {
        assert_eq!(next(attempt, &ended), expected, "{attempt} {ended:?}");
    }
}

/// An installed Service whose first generation retires once `retired` is
/// set; a later acquisition is a new, live generation with the same pid.
struct Retiring {
    retired: Cell<bool>,
    acquired: Cell<u32>,
}

struct RetiringGeneration<'a> {
    authority: &'a Retiring,
    first: bool,
}

impl InstalledServiceAuthority for Retiring {
    fn acquire_generation(
        &self,
    ) -> Result<Box<dyn InstalledServiceGeneration + '_>, ServiceAuthorityError> {
        self.acquired.set(self.acquired.get() + 1);
        Ok(Box::new(RetiringGeneration {
            authority: self,
            first: self.acquired.get() == 1,
        }))
    }
}

impl InstalledServiceGeneration for RetiringGeneration<'_> {
    fn verify_live_process(&self) -> Result<NonZeroU32, ServiceAuthorityError> {
        if self.first && self.authority.retired.get() {
            return Err(ServiceAuthorityError::Retired);
        }
        Ok(NonZeroU32::new(PID).unwrap())
    }
}

// Managed: ServiceClient.cs 396-428, where a request that was answered is
// never sent again and the catch-all resets the connection.
#[tokio::test(start_paused = true)]
async fn a_reply_followed_by_a_retired_generation_is_not_sent_again() {
    let authority = Retiring {
        retired: Cell::new(false),
        acquired: Cell::new(0),
    };
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let answering = async {
        let mut first = first;
        let request = read_payload(&mut first).await.unwrap();
        // The Service retires between the request and the check of its reply.
        authority.retired.set(true);
        first.write_all(&applied()).await.unwrap();
        (request, first)
    };
    let (result, (request, _first), second) = tokio::join!(
        exchange(&mut channel, &pipes, b"pulse"),
        answering,
        serve(second, vec![]),
    );
    assert_eq!(request, b"pulse");
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
    assert_eq!(pipes.opened(), 1, "the answered request was not resent");
    assert!(second.requests.is_empty());
}

// Managed: ValidateResponse throws InvalidDataException for a refusal, and
// the catch-all resets the connection.
#[tokio::test(start_paused = true)]
async fn a_refusal_is_invalid_data_and_drops_the_pipe() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let refusal = response(|value| {
        value["success"] = false.into();
        value["result"] = serde_json::Value::Null;
        value["error"] = "A lighting input stream accepts only one request type.".into();
    });
    let (results, mut first_seen, second_seen) = tokio::join!(
        async {
            let refused = exchange(&mut channel, &pipes, b"one").await;
            let next = exchange(&mut channel, &pipes, b"two").await;
            (refused, next)
        },
        serve(first, vec![Some(refusal)]),
        serve(second, vec![Some(applied())]),
    );
    assert_eq!(results.0.unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(results.1.unwrap(), 1);
    assert_eq!(pipes.opened(), 2, "the refused pipe was not reused");
    assert!(first_seen.closed().await);
    assert_eq!(second_seen.requests, [b"two"]);
}

// Managed: a success without a result throws InvalidDataException inside the
// try, which resets the connection.
#[tokio::test(start_paused = true)]
async fn a_reply_without_a_result_is_invalid_data_and_drops_the_pipe() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let empty = response(|value| value["result"] = serde_json::Value::Null);
    let (results, mut first_seen, second_seen) = tokio::join!(
        async {
            let first = exchange(&mut channel, &pipes, b"one").await;
            let next = exchange(&mut channel, &pipes, b"two").await;
            (first, next)
        },
        serve(first, vec![Some(empty)]),
        serve(second, vec![Some(applied())]),
    );
    assert_eq!(results.0.unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(results.1.unwrap(), 1);
    assert_eq!(pipes.opened(), 2, "the pipe of an invalid reply was reused");
    assert!(first_seen.closed().await);
    assert_eq!(second_seen.requests, [b"two"]);
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_changed_before_the_reply_is_refused_and_not_resent() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let peer_pid = Cell::new(PID);
    let answering = async {
        let mut first = first;
        read_payload(&mut first).await.unwrap();
        peer_pid.set(PID + 1);
        first.write_all(&applied()).await.unwrap();
        first
    };
    let (result, _first, second_seen) = tokio::join!(
        timeout(
            Duration::from_secs(60),
            channel.exchange_on(
                b"request",
                REQUEST_ID,
                async || pipes.connect().await,
                |_: &DuplexStream| Ok((peer_pid.get(), 0)),
            ),
        ),
        answering,
        serve(second, vec![]),
    );
    let error = result
        .expect("no stall")
        .err()
        .expect("the reply is refused");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(second_seen.requests.is_empty());
    assert_eq!(pipes.opened(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_failed_write_drops_the_pipe_and_the_retry_uses_a_new_one() {
    let authority = Authority::live();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&authority));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    // The first server is gone before the request: the write fails.
    drop(first);
    let (result, second_seen) = tokio::join!(
        exchange(&mut channel, &pipes, b"request"),
        timeout(
            Duration::from_secs(60),
            serve(second, vec![Some(applied())])
        ),
    );
    assert_eq!(result.unwrap(), 1);
    assert_eq!(pipes.opened(), 2);
    assert_eq!(
        second_seen.expect("a request on a new pipe").requests,
        [b"request"]
    );
}
