//! One tokio task per session drives a [`Core`]: it is the only owner of that state, so no
//! locks are needed. Inputs are raw datagrams (from the listener's single shared socket, or a
//! client's own reader task), application sends and close requests; outputs go straight to the
//! shared socket. A task per session (instead of one big loop) keeps a slow or hostile session
//! from delaying others, and tokio's scheduler provides the fairness.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};
use tokio::time::{MissedTickBehavior, interval};

use crate::conn::SessionEnds;
use crate::core::{Core, State};
use crate::error::CloseReason;
use crate::limits::{PENDING_HIGH_WATER, RECV_QUEUE_BYTES, TICK};

pub(crate) struct SessionIo {
    pub socket: Arc<UdpSocket>,
    pub reply_addr: SocketAddr,
    pub inbound: mpsc::Receiver<Vec<u8>>,
    pub ends: SessionEnds,
    pub shutdown: Option<watch::Receiver<bool>>,
    /// Runs once when the handshake completes; returns false to abort the session.
    pub on_connected: Option<Box<dyn FnOnce() -> bool + Send>>,
    /// Dropped when the session ends (deregisters it from the listener).
    pub _guard: Box<dyn Send>,
}

/// Moves every queued application send into the core (used right before closing).
fn drain_cmds(
    core: &mut Core,
    cmd_rx: &mut mpsc::Receiver<crate::conn::Cmd>,
    queued_bytes: &std::sync::atomic::AtomicUsize,
) {
    while let Ok(c) = cmd_rx.try_recv() {
        queued_bytes.fetch_sub(c.payload.len(), Ordering::AcqRel);
        let _ = core.queue_send(c.payload, c.reliability, c.channel);
    }
}

/// Datagrams handled per wake-up before ACKs are flushed and output is written.
const BATCH: usize = 64;

pub(crate) async fn run(mut core: Core, io: SessionIo) {
    let SessionIo {
        socket,
        reply_addr,
        mut inbound,
        ends,
        shutdown,
        mut on_connected,
        _guard,
    } = io;
    let SessionEnds {
        mut cmd_rx,
        queued_bytes,
        recv_tx,
        recv_bytes,
        mut close_rx,
        closed_tx,
    } = ends;
    let mut shutdown = shutdown;
    let mut shutting_down = false;
    let mut tick = interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        let now = Instant::now();
        let closing = core.is_closing();
        tokio::select! {
            d = inbound.recv() => match d {
                None => {
                    // The listener replaced this session with a newer one from the same address.
                    core.closed = Some(CloseReason::Replaced);
                }
                Some(d) => {
                    core.handle_datagram(now, &d);
                    for _ in 1..BATCH {
                        match inbound.try_recv() {
                            Ok(d) => core.handle_datagram(now, &d),
                            Err(_) => break,
                        }
                    }
                }
            },
            cmd = cmd_rx.recv(), if !closing && core.pending_bytes() < PENDING_HIGH_WATER => match cmd {
                Some(c) => {
                    queued_bytes.fetch_sub(c.payload.len(), Ordering::AcqRel);
                    let _ = core.queue_send(c.payload, c.reliability, c.channel);
                    for _ in 1..BATCH {
                        if core.pending_bytes() >= PENDING_HIGH_WATER {
                            break;
                        }
                        match cmd_rx.try_recv() {
                            Ok(c) => {
                                queued_bytes.fetch_sub(c.payload.len(), Ordering::AcqRel);
                                let _ = core.queue_send(c.payload, c.reliability, c.channel);
                            }
                            Err(_) => break,
                        }
                    }
                }
                // Every handle was dropped.
                None => {
                    drain_cmds(&mut core, &mut cmd_rx, &queued_bytes);
                    core.begin_close(now);
                }
            },
            _ = close_rx.changed(), if !closing => {
                // Packets queued before close() must still go out ahead of the disconnect.
                drain_cmds(&mut core, &mut cmd_rx, &queued_bytes);
                core.begin_close(now);
            }
            _ = async { shutdown.as_mut().expect("guarded").changed().await },
                if !closing && shutdown.is_some() =>
            {
                shutting_down = true;
                drain_cmds(&mut core, &mut cmd_rx, &queued_bytes);
                core.begin_close(now);
            }
            _ = tick.tick() => core.poll(now),
        }

        let now = Instant::now();
        core.flush_acks();
        core.flush(now);

        if core.state == State::Connected
            && let Some(f) = on_connected.take()
            && !f()
        {
            core.begin_close(now);
        }
        while let Some(p) = core.delivered.pop_front() {
            // The application is gone (handle dropped): nothing to deliver, nothing to bound.
            if recv_tx.is_closed() {
                continue;
            }
            // Bounded in packets (channel capacity) and in bytes (`RECV_QUEUE_BYTES`).
            let len = p.len();
            let queued = recv_bytes.fetch_add(len, Ordering::AcqRel);
            if queued + len > RECV_QUEUE_BYTES || recv_tx.try_send(p).is_err() {
                recv_bytes.fetch_sub(len, Ordering::AcqRel);
                core.closed = Some(CloseReason::ReceiveQueueFull);
                break;
            }
        }
        for d in core.out.drain(..) {
            // Send errors (e.g. ICMP-induced resets on Windows) are not fatal: lost datagrams
            // are recovered by the reliability layer or the idle timeout.
            let _ = socket.send_to(&d, reply_addr).await;
        }
        if let Some(mut reason) = core.closed {
            if shutting_down && reason == CloseReason::Local {
                reason = CloseReason::ListenerShutdown;
            }
            let _ = closed_tx.send(Some(reason));
            break;
        }
    }
}
