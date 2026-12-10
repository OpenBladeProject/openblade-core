//! How often the stream channel proves the Service generation in full. An
//! exchange makes the cheap checks between full proofs (the generation's
//! `unchanged`, the pipe peer), and any doubt falls back to the full proof,
//! which alone classifies a failure. The generation is a counting fake and the
//! clock is paused, so no test waits or reaches a real Service.
use tokio::time::{advance, sleep, timeout};

use super::stream::{Pipes, applied, exchange, pairs, response, serve};
use super::*;
use crate::session_native::service_client::stream::{PROOF_INTERVAL, StreamChannel};

/// An installed Service whose generations count their proofs. `exit` ends
/// the running generation's process; a later acquisition is a new, live one.
#[derive(Default)]
struct Probe {
    acquired: Cell<u32>,
    full: Cell<u32>,
    cheap: Cell<u32>,
    epoch: Cell<u32>,
    denied: Cell<bool>,
    /// Doubts the cheap check on its call number, counted from the next one.
    doubt_on_call: Cell<Option<u32>>,
}

impl Probe {
    fn exit(&self) {
        self.epoch.set(self.epoch.get() + 1);
    }
}

struct ProbeGeneration<'a> {
    probe: &'a Probe,
    epoch: u32,
}

impl InstalledServiceAuthority for Probe {
    fn acquire_generation(
        &self,
    ) -> Result<Box<dyn InstalledServiceGeneration + '_>, ServiceAuthorityError> {
        if self.denied.get() {
            return Err(ServiceAuthorityError::Denied(
                io::ErrorKind::PermissionDenied.into(),
            ));
        }
        self.acquired.set(self.acquired.get() + 1);
        Ok(Box::new(ProbeGeneration {
            probe: self,
            epoch: self.epoch.get(),
        }))
    }
}

impl InstalledServiceGeneration for ProbeGeneration<'_> {
    fn verify_live_process(&self) -> Result<NonZeroU32, ServiceAuthorityError> {
        self.probe.full.set(self.probe.full.get() + 1);
        if self.probe.denied.get() {
            return Err(ServiceAuthorityError::Denied(
                io::ErrorKind::PermissionDenied.into(),
            ));
        }
        if self.probe.epoch.get() != self.epoch {
            return Err(ServiceAuthorityError::Retired);
        }
        Ok(NonZeroU32::new(PID).unwrap())
    }

    fn unchanged(&self) -> bool {
        self.probe.cheap.set(self.probe.cheap.get() + 1);
        if let Some(call) = self.probe.doubt_on_call.get() {
            self.probe.doubt_on_call.set(call.checked_sub(1));
            if call == 0 {
                return false;
            }
        }
        !self.probe.denied.get() && self.probe.epoch.get() == self.epoch
    }
}

/// One exchange whose pipe peer is `peer_pid`.
async fn exchange_as(
    channel: &mut StreamChannel<'_, DuplexStream>,
    pipes: &Pipes,
    payload: &[u8],
    peer_pid: &Cell<u32>,
) -> io::Result<u8> {
    timeout(
        Duration::from_secs(60),
        channel.exchange_on(
            payload,
            REQUEST_ID,
            async || pipes.connect().await,
            |_: &DuplexStream| Ok((peer_pid.get(), 0)),
        ),
    )
    .await
    .expect("the exchange stalled")
    .and_then(|reply| reply.mutation_status())
    .map(|status| status.expect("a result"))
}

/// A server that answers `count` requests on one pipe.
async fn answer(mut server: DuplexStream, count: usize) -> DuplexStream {
    answer_on(&mut server, count).await;
    server
}

async fn answer_on(server: &mut DuplexStream, count: usize) {
    for _ in 0..count {
        read_payload(server).await.unwrap();
        server.write_all(&applied()).await.unwrap();
    }
}

/// The proofs one full exchange makes, measured on the first exchange.
async fn first_exchange_proofs(
    channel: &mut StreamChannel<'_, DuplexStream>,
    pipes: &Pipes,
    probe: &Probe,
) -> u32 {
    exchange(channel, pipes, b"first").await.unwrap();
    probe.full.get()
}

#[tokio::test(start_paused = true)]
async fn sixty_exchanges_a_second_prove_in_full_once_per_interval() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(1));
    let mut channel = StreamChannel::new(Some(&probe));
    let [server]: [_; 1] = servers.try_into().unwrap();
    let exchanging = async {
        let mut one_full_exchange = 0;
        for index in 0..180 {
            exchange(&mut channel, &pipes, b"frame").await.unwrap();
            if index == 0 {
                one_full_exchange = probe.full.get();
            }
            advance(Duration::from_micros(16_667)).await;
        }
        one_full_exchange
    };
    let (one_full_exchange, _server) = tokio::join!(exchanging, answer(server, 180));
    assert!(one_full_exchange > 0);
    // Three seconds: the first exchange and the first one at or after each
    // second, not 180 of them. A full proof that is never repeated would make
    // one, and an interval that a full proof does not restart would make a
    // full proof of every exchange after the first second.
    assert_eq!(probe.full.get(), 3 * one_full_exchange);
    assert!(probe.cheap.get() > 0, "the other exchanges check cheaply");
    assert_eq!(
        probe.acquired.get(),
        1,
        "one generation for the three seconds"
    );
    assert_eq!(pipes.opened(), 1);
}

#[tokio::test(start_paused = true)]
async fn the_full_proof_runs_again_once_the_interval_has_passed() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(1));
    let mut channel = StreamChannel::new(Some(&probe));
    let [server]: [_; 1] = servers.try_into().unwrap();
    let exchanging = async {
        let full = first_exchange_proofs(&mut channel, &pipes, &probe).await;
        advance(PROOF_INTERVAL - Duration::from_millis(1)).await;
        exchange(&mut channel, &pipes, b"inside").await.unwrap();
        assert_eq!(probe.full.get(), full, "inside the interval");
        advance(Duration::from_millis(1)).await;
        exchange(&mut channel, &pipes, b"outside").await.unwrap();
        assert_eq!(probe.full.get(), 2 * full, "at the interval");
        // The interval restarts with that proof.
        advance(PROOF_INTERVAL - Duration::from_millis(1)).await;
        exchange(&mut channel, &pipes, b"again").await.unwrap();
        assert_eq!(probe.full.get(), 2 * full, "a new interval");
    };
    let _ = tokio::join!(exchanging, answer(server, 4));
}

#[tokio::test(start_paused = true)]
async fn a_retry_on_a_new_pipe_proves_in_full_inside_the_interval() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&probe));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    // The first pipe answers once and then reads a request and hangs up, a
    // retryable failure; the retry opens the second pipe.
    let flaky = async move {
        let mut first = answer(first, 1).await;
        read_payload(&mut first).await.unwrap();
    };
    let exchanging = async {
        let full = first_exchange_proofs(&mut channel, &pipes, &probe).await;
        exchange(&mut channel, &pipes, b"second").await.unwrap();
        // The failed attempt made cheap checks only, and the retry, on a new
        // pipe, one full proof of its own.
        assert_eq!(probe.full.get(), 2 * full);
        assert_eq!(pipes.opened(), 2);
        // The new pipe's proof starts the interval again.
        exchange(&mut channel, &pipes, b"third").await.unwrap();
        assert_eq!(probe.full.get(), 2 * full);
    };
    let (_, (), _) = tokio::join!(exchanging, flaky, answer(second, 2));
}

#[tokio::test(start_paused = true)]
async fn a_new_pipe_after_a_dropped_one_proves_in_full_inside_the_interval() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&probe));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let refusal = response(|value| {
        value["success"] = false.into();
        value["result"] = serde_json::Value::Null;
        value["error"] = "refused".into();
    });
    let exchanging = async {
        let full = first_exchange_proofs(&mut channel, &pipes, &probe).await;
        // A refusal is final and drops the pipe.
        assert_eq!(
            exchange(&mut channel, &pipes, b"refused")
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        exchange(&mut channel, &pipes, b"next").await.unwrap();
        assert_eq!(pipes.opened(), 2);
        assert_eq!(probe.full.get(), 2 * full, "the new pipe proves in full");
    };
    let (_, _first, _second) = tokio::join!(
        exchanging,
        serve(first, vec![Some(applied()), Some(refusal)]),
        serve(second, vec![Some(applied())]),
    );
}

#[tokio::test(start_paused = true)]
async fn a_process_exit_seen_after_the_reply_ends_the_exchange_as_a_full_proof_does() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&probe));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let answering = async {
        let mut first = answer(first, 1).await;
        read_payload(&mut first).await.unwrap();
        // The Service process ends between the request and its reply.
        probe.exit();
        first.write_all(&applied()).await.unwrap();
        first
    };
    let exchanging = async {
        exchange(&mut channel, &pipes, b"one").await.unwrap();
        let error = exchange(&mut channel, &pipes, b"two").await.unwrap_err();
        // The full proof the cheap check fell back to classifies the exit.
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(pipes.opened(), 1, "the answered request was not resent");
        // The pipe is dropped and the next exchange proves a new generation.
        exchange(&mut channel, &pipes, b"three").await.unwrap();
        assert_eq!(pipes.opened(), 2);
        assert_eq!(probe.acquired.get(), 2);
    };
    let (_, _first, second_seen) =
        tokio::join!(exchanging, answering, serve(second, vec![Some(applied())]));
    assert_eq!(second_seen.requests, [b"three"]);
}

#[tokio::test(start_paused = true)]
async fn a_process_exit_between_exchanges_acquires_a_new_generation() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(1));
    let mut channel = StreamChannel::new(Some(&probe));
    let [server]: [_; 1] = servers.try_into().unwrap();
    let exchanging = async {
        let full = first_exchange_proofs(&mut channel, &pipes, &probe).await;
        probe.exit();
        exchange(&mut channel, &pipes, b"two").await.unwrap();
        assert_eq!(probe.acquired.get(), 2, "the exit is not proved away");
        assert_eq!(
            probe.full.get(),
            2 * full + 1,
            "a full proof, not a cheap one"
        );
    };
    let _ = tokio::join!(exchanging, answer(server, 2));
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_changed_between_full_proofs_is_refused_before_the_write() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(1));
    let mut channel = StreamChannel::new(Some(&probe));
    let [server]: [_; 1] = servers.try_into().unwrap();
    let peer_pid = Cell::new(PID);
    let exchanging = async {
        exchange_as(&mut channel, &pipes, b"one", &peer_pid)
            .await
            .unwrap();
        peer_pid.set(PID + 1);
        exchange_as(&mut channel, &pipes, b"two", &peer_pid).await
    };
    let (result, mut seen) = tokio::join!(exchanging, serve(server, vec![Some(applied())]));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(seen.requests, [b"one"], "nothing was written after");
    assert!(seen.closed().await, "the pipe is dropped");
    assert_eq!(pipes.opened(), 1, "a refused identity is not retried");
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_changed_before_the_reply_between_full_proofs_is_refused_and_not_resent() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&probe));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let peer_pid = Cell::new(PID);
    let answering = async {
        let mut first = answer(first, 1).await;
        read_payload(&mut first).await.unwrap();
        peer_pid.set(PID + 1);
        first.write_all(&applied()).await.unwrap();
        first
    };
    let exchanging = async {
        exchange_as(&mut channel, &pipes, b"one", &peer_pid)
            .await
            .unwrap();
        exchange_as(&mut channel, &pipes, b"two", &peer_pid).await
    };
    let (result, _first, second_seen) = tokio::join!(exchanging, answering, serve(second, vec![]));
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert!(second_seen.requests.is_empty());
    assert_eq!(pipes.opened(), 1, "the answered request was not resent");
}

#[tokio::test(start_paused = true)]
async fn a_denied_full_proof_after_the_interval_is_final_and_drops_the_pipe() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(2));
    let mut channel = StreamChannel::new(Some(&probe));
    let [first, second]: [_; 2] = servers.try_into().unwrap();
    let exchanging = async {
        exchange(&mut channel, &pipes, b"one").await.unwrap();
        probe.denied.set(true);
        advance(PROOF_INTERVAL).await;
        exchange(&mut channel, &pipes, b"two").await
    };
    let (result, mut first_seen, second_seen) = tokio::join!(
        exchanging,
        serve(first, vec![Some(applied())]),
        serve(second, vec![]),
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(first_seen.requests, [b"one"], "nothing was written after");
    assert!(first_seen.closed().await, "the pipe is dropped");
    assert!(second_seen.requests.is_empty());
    assert_eq!(pipes.opened(), 1, "a denied proof is not retried");
}

#[tokio::test(start_paused = true)]
async fn a_full_proof_a_cheap_doubt_ran_restarts_the_interval() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(1));
    let mut channel = StreamChannel::new(Some(&probe));
    let [server]: [_; 1] = servers.try_into().unwrap();
    let exchanging = async {
        let full = first_exchange_proofs(&mut channel, &pipes, &probe).await;
        advance(PROOF_INTERVAL / 2).await;
        // A cheap exchange asks `unchanged` three times: when the generation
        // is taken, before the write and after the reply. The doubt after the
        // reply is settled by a full proof, which passes.
        probe.doubt_on_call.set(Some(2));
        exchange(&mut channel, &pipes, b"doubted").await.unwrap();
        assert!(probe.full.get() > full, "a full proof ran");
        let after_doubt = probe.full.get();
        // That proof, not the first, starts the interval.
        advance(PROOF_INTERVAL - Duration::from_millis(1)).await;
        exchange(&mut channel, &pipes, b"inside").await.unwrap();
        assert_eq!(probe.full.get(), after_doubt, "inside the new interval");
    };
    let _ = tokio::join!(exchanging, answer(server, 3));
}

#[tokio::test(start_paused = true)]
async fn the_interval_starts_at_the_proof_after_a_slow_reply() {
    let probe = Probe::default();
    let (pipes, servers) = Pipes::new(pairs(1));
    let mut channel = StreamChannel::new(Some(&probe));
    let [mut server]: [_; 1] = servers.try_into().unwrap();
    let serving = async {
        read_payload(&mut server).await.unwrap();
        sleep(Duration::from_millis(900)).await;
        server.write_all(&applied()).await.unwrap();
        answer_on(&mut server, 1).await;
    };
    let exchanging = async {
        let full = first_exchange_proofs(&mut channel, &pipes, &probe).await;
        // The proof that accepted the reply, not the one before the write,
        // opens the interval, so 500 ms later the next exchange is cheap.
        advance(Duration::from_millis(500)).await;
        exchange(&mut channel, &pipes, b"next").await.unwrap();
        assert_eq!(probe.full.get(), full);
    };
    let _ = tokio::join!(exchanging, serving);
}
