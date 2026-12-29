// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Integration tests for MQTT devices, run against an in-process fake broker.
//!
//! The fake broker speaks just enough MQTT 3.1.1 for one client, and plays the
//! part of a single Tasmota light: it answers the commands it receives and lets
//! the test publish messages on the device's behalf.

#![cfg(feature = "mqtt")]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use tasmor_lib::subscription::Subscribable;
use tasmor_lib::{CapabilitiesBuilder, Device, MqttBroker, PowerState};

const TOPIC: &str = "fake_light";
/// Long enough for a loaded CI machine; only reached when a test fails.
const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

struct FakeBroker {
    port: u16,
    stream: Arc<Mutex<Option<TcpStream>>>,
}

impl FakeBroker {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stream = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&stream);
        std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            *shared.lock().unwrap() = Some(socket.try_clone().unwrap());
            serve(socket, &shared);
        });
        Self { port, stream }
    }

    /// Publishes a message to the client, as the device would.
    fn publish(&self, topic: &str, payload: &str) {
        publish(&self.stream, topic, payload);
    }
}

fn send(stream: &Mutex<Option<TcpStream>>, bytes: &[u8]) {
    if let Some(socket) = stream.lock().unwrap().as_mut() {
        // The client may already have gone away at the end of a test.
        let _ = socket.write_all(bytes);
    }
}

fn publish(stream: &Mutex<Option<TcpStream>>, topic: &str, payload: &str) {
    let length = 2 + topic.len() + payload.len();
    let mut packet = vec![0x30, u8::try_from(length).expect("test packets stay short")];
    assert!(length < 128, "fake broker only writes one-byte lengths");
    packet.extend(u16::try_from(topic.len()).unwrap().to_be_bytes());
    packet.extend(topic.as_bytes());
    packet.extend(payload.as_bytes());
    send(stream, &packet);
}

fn read_packet(socket: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut byte = [0u8; 1];
    socket.read_exact(&mut byte)?;
    let header = byte[0];
    let (mut length, mut shift) = (0usize, 0);
    loop {
        socket.read_exact(&mut byte)?;
        length |= usize::from(byte[0] & 0x7f) << shift;
        shift += 7;
        if byte[0] & 0x80 == 0 {
            break;
        }
    }
    let mut body = vec![0; length];
    socket.read_exact(&mut body)?;
    Ok((header, body))
}

fn serve(mut socket: TcpStream, stream: &Arc<Mutex<Option<TcpStream>>>) {
    while let Ok((header, body)) = read_packet(&mut socket) {
        match header >> 4 {
            1 => send(stream, &[0x20, 2, 0, 0]),                // CONNECT
            8 => send(stream, &[0x90, 3, body[0], body[1], 1]), // SUBSCRIBE
            10 => send(stream, &[0xb0, 2, body[0], body[1]]),   // UNSUBSCRIBE
            12 => send(stream, &[0xd0, 0]),                     // PINGREQ
            3 => {
                let end = 2 + usize::from(u16::from_be_bytes([body[0], body[1]]));
                let topic = std::str::from_utf8(&body[2..end]).unwrap();
                if header & 0x06 != 0 {
                    send(stream, &[0x40, 2, body[end], body[end + 1]]);
                }
                answer_command(topic, stream);
            }
            _ => {}
        }
    }
}

/// Answers a command like a Tasmota light that is on at 42 %.
///
/// The dimmer answer is deliberately slow, so that a command sent right after
/// it is answered first.
fn answer_command(topic: &str, stream: &Arc<Mutex<Option<TcpStream>>>) {
    let result = |payload: &str| publish(stream, &format!("stat/{TOPIC}/RESULT"), payload);
    match topic.rsplit('/').next().unwrap() {
        name if name.starts_with("Power") => result(r#"{"POWER":"ON"}"#),
        "Fade" => result(r#"{"Fade":"OFF"}"#),
        "Speed" => result(r#"{"Speed":1}"#),
        "Status" => {
            for suffix in ["", "1", "2", "3", "4", "5", "6", "7", "11"] {
                publish(stream, &format!("stat/{TOPIC}/STATUS{suffix}"), "{}");
            }
        }
        "Dimmer" => {
            let stream = Arc::clone(stream);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                publish(&stream, &format!("stat/{TOPIC}/RESULT"), r#"{"Dimmer":42}"#);
            });
        }
        name => panic!("the fake device does not know the command {name}"),
    }
}

async fn connect(
    fake: &FakeBroker,
) -> (MqttBroker, Device<tasmor_lib::protocol::SharedMqttClient>) {
    let broker = MqttBroker::builder()
        .host("127.0.0.1")
        .port(fake.port)
        .command_timeout(Duration::from_secs(1))
        .build()
        .await
        .unwrap();
    let capabilities = CapabilitiesBuilder::new().with_dimmer_control().build();
    let (device, _) = broker
        .device(TOPIC)
        .with_capabilities(capabilities)
        .build_without_probe()
        .await
        .unwrap();
    (broker, device)
}

#[tokio::test(flavor = "multi_thread")]
async fn on_connected_reports_fresh_state_when_device_returns() {
    let fake = FakeBroker::start();
    let (_broker, device) = connect(&fake).await;
    let (tx, rx) = mpsc::channel();
    let offline_tx = tx.clone();
    device.on_disconnected(move || offline_tx.send(None).unwrap());
    device.on_connected(move |state| tx.send(Some(state.clone())).unwrap());

    fake.publish(&format!("tele/{TOPIC}/LWT"), "Offline");
    assert!(rx.recv_timeout(EVENT_TIMEOUT).unwrap().is_none());

    fake.publish(&format!("tele/{TOPIC}/LWT"), "Online");
    let state = rx
        .recv_timeout(EVENT_TIMEOUT)
        .expect("on_connected should be called")
        .expect("the event should be a connection");
    assert_eq!(state.power(1), Some(PowerState::On));
    assert_eq!(state.dimmer().map(|d| d.value()), Some(42));
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_commands_receive_their_own_responses() {
    let fake = FakeBroker::start();
    let (_broker, device) = connect(&fake).await;

    let (dimmer, power) = tokio::join!(device.get_dimmer(), device.get_power());

    assert_eq!(dimmer.expect("dimmer response").dimmer(), 42);
    assert_eq!(
        power.expect("power response").first_power_state().unwrap(),
        PowerState::On
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unread_results_do_not_block_the_event_loop() {
    let fake = FakeBroker::start();
    let (_broker, device) = connect(&fake).await;
    let (tx, rx) = mpsc::channel();
    device.on_disconnected(move || tx.send(()).unwrap());

    // Results of actions the application did not request, such as button
    // presses. Well above the capacity of the response channel.
    for _ in 0..50 {
        fake.publish(&format!("stat/{TOPIC}/RESULT"), r#"{"POWER":"OFF"}"#);
    }
    fake.publish(&format!("tele/{TOPIC}/LWT"), "Offline");

    rx.recv_timeout(EVENT_TIMEOUT)
        .expect("later events should still be delivered");
    // The unread results must not be mistaken for the answer to a new command.
    let power = device.get_power().await.expect("power response");
    assert_eq!(power.first_power_state().unwrap(), PowerState::On);
}
