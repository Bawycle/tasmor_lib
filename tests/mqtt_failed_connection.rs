// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A failed connection must not block the MQTT library.
//!
//! The block is for the whole process, so these tests have their own binary.

#![cfg(feature = "mqtt")]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

use tasmor_lib::MqttBroker;

/// Far longer than a refused connection takes; only reached when blocked.
const BLOCKED: Duration = Duration::from_secs(10);
const GIVE_UP: Duration = Duration::from_millis(100);

/// Checks that connection attempts still end, whatever the broker.
///
/// The attempt runs in a thread, because a blocked call cannot be cancelled.
fn assert_not_blocked() {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let port = unused_port();
        let result = runtime.block_on(MqttBroker::builder().host("127.0.0.1").port(port).build());
        let _ = tx.send(result.is_err());
    });
    assert_eq!(rx.recv_timeout(BLOCKED), Ok(true), "the library is blocked");
}

fn unused_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Accepts connections without ever answering. Gives them to the receiver.
fn silent_broker() -> (u16, mpsc::Receiver<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            if tx.send(socket.unwrap()).is_err() {
                return;
            }
        }
    });
    (port, rx)
}

/// The attempt is abandoned first, then fails: its client must not be destroyed
/// by the callback that reports the failure.
#[test]
fn a_connection_that_fails_after_the_timeout_does_not_block() {
    let (port, sockets) = silent_broker();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let attempt = MqttBroker::builder()
        .host("127.0.0.1")
        .port(port)
        .connection_timeout(GIVE_UP)
        .build();
    assert!(runtime.block_on(attempt).is_err());
    // The abandoned attempt must not depend on the runtime.
    drop(runtime);

    // Closing the connection makes the attempt fail. It tries once more, with
    // an older version of the protocol.
    drop(sockets.recv_timeout(BLOCKED).unwrap());
    while sockets.recv_timeout(Duration::from_secs(4)).is_ok() {}

    assert_not_blocked();
}

/// As above, but the abandoned attempt succeeds.
#[test]
fn a_connection_that_succeeds_after_the_timeout_does_not_block() {
    const CONNACK: &[u8] = &[0x20, 2, 0, 0];
    let (port, sockets) = silent_broker();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let attempt = MqttBroker::builder()
        .host("127.0.0.1")
        .port(port)
        .connection_timeout(GIVE_UP)
        .build();
    assert!(runtime.block_on(attempt).is_err());

    let mut socket = sockets.recv_timeout(BLOCKED).unwrap();
    socket.write_all(CONNACK).unwrap();
    socket.set_read_timeout(Some(BLOCKED)).unwrap();
    // The end of the stream shows that the client was destroyed.
    let closed = socket.read_to_end(&mut Vec::new());

    assert!(closed.is_ok(), "the connection is still open: {closed:?}");
    assert_not_blocked();
}

/// The failure is reported while the client is being dropped: a race, so it is
/// provoked many times.
#[test]
fn refused_connections_do_not_block() {
    const CLIENTS: usize = 8;
    /// Paho takes up to 100 ms to report each one.
    const REFUSALS: usize = 100;
    let port = unused_port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        for _ in 0..CLIENTS {
            let tx = tx.clone();
            runtime.spawn(async move {
                for _ in 0..REFUSALS {
                    let attempt = MqttBroker::builder().host("127.0.0.1").port(port).build();
                    let _ = tx.send(attempt.await.is_err());
                }
            });
        }
        std::thread::park();
    });

    for count in 0..CLIENTS * REFUSALS {
        let refused = rx.recv_timeout(BLOCKED);
        assert_eq!(refused, Ok(true), "blocked after {count} refusals");
    }
}
