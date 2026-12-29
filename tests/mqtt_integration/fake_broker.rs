// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! An in-process MQTT 3.1.1 broker for one client, with simulated lights.
//!
//! It applies topic filters, keeps retained messages, records the commands it
//! receives and accepts reconnections. As sessions are clean, a new connection
//! has no subscription.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

const CONNACK: &[u8] = &[0x20, 2, 0, 0];
const PINGRESP: &[u8] = &[0xd0, 0];
/// Each part of the status: the suffix of its topic, and its content. As with
/// Tasmota, the relays are described by the part without a number.
const STATUS_PARTS: [(&str, &str); 10] = [
    ("", r#"{"Status":{"Module":18,"FriendlyName":["Light"]}}"#),
    ("1", r#"{"StatusPRM":{}}"#),
    ("2", "{}"),
    ("3", "{}"),
    ("4", "{}"),
    ("5", "{}"),
    ("6", "{}"),
    ("7", "{}"),
    ("10", r#"{"StatusSNS":{"Time":"2026-01-01T00:00:00"}}"#),
    ("11", r#"{"StatusSTS":{}}"#),
];
/// What Tasmota answers to a command it does not support.
const UNKNOWN_COMMAND: &str = r#"{"Command":"Unknown"}"#;

/// A simulated light: its answer to each command it knows.
#[derive(Clone)]
pub struct Light {
    answers: BTreeMap<&'static str, String>,
    /// Parts of the status, by topic suffix.
    status: BTreeMap<&'static str, String>,
    /// Whether another program's result comes before each part of the status.
    is_shared: bool,
    /// Commands answered late, so that a later command is answered first.
    slow: BTreeSet<&'static str>,
}

impl Light {
    /// A light that is on, at 42 %.
    pub fn new() -> Self {
        let answers = [
            ("Power1", r#"{"POWER":"ON"}"#),
            ("Dimmer", r#"{"Dimmer":42}"#),
            ("Fade", r#"{"Fade":"OFF"}"#),
            ("Speed", r#"{"Speed":1}"#),
        ];
        Self {
            answers: answers.map(|(name, json)| (name, json.into())).into(),
            status: STATUS_PARTS
                .map(|(suffix, json)| (suffix, json.into()))
                .into(),
            is_shared: false,
            slow: BTreeSet::new(),
        }
    }

    /// Makes the light refuse a command.
    pub fn without(mut self, command: &str) -> Self {
        self.answers.remove(command);
        self
    }

    /// Sets the runtime state sent in the answer to `Status`.
    pub fn with_runtime_state(self, json: &str) -> Self {
        self.with_status("11", &format!(r#"{{"StatusSTS":{json}}}"#))
    }

    /// Sets the content of a part of the status, given its topic suffix.
    pub fn with_status(mut self, suffix: &'static str, json: &str) -> Self {
        self.status.insert(suffix, json.to_string());
        self
    }

    /// Makes a part of the status never arrive.
    pub fn losing_status(mut self, suffix: &str) -> Self {
        self.status.remove(suffix);
        self
    }

    /// Makes the result of another program's command arrive before each part of
    /// the status.
    pub fn shared_with_another_program(mut self) -> Self {
        self.is_shared = true;
        self
    }

    /// Makes the light answer a command after 100 ms.
    pub fn slow(mut self, command: &'static str) -> Self {
        self.slow.insert(command);
        self
    }

    fn answers_to(&self, topic: &str, command: &str, argument: &str) -> Vec<(String, String)> {
        if command == "Status" {
            return self
                .status
                .iter()
                .filter(|(suffix, _)| argument == "0" || **suffix == argument)
                .flat_map(|(suffix, json)| {
                    let foreign = self
                        .is_shared
                        .then(|| (format!("stat/{topic}/RESULT"), r#"{"Fade":"OFF"}"#.into()));
                    let part = (format!("stat/{topic}/STATUS{suffix}"), json.clone());
                    foreign.into_iter().chain([part])
                })
                .collect();
        }
        let answer = self
            .answers
            .get(command)
            .map_or(UNKNOWN_COMMAND, String::as_str);
        vec![(format!("stat/{topic}/RESULT"), answer.to_string())]
    }
}

#[derive(Default)]
struct State {
    socket: Option<TcpStream>,
    /// Connections accepted since the start.
    accepted: usize,
    /// Client identifier of each connection, in order.
    client_ids: Vec<String>,
    /// Connections currently open.
    open: usize,
    filters: BTreeSet<String>,
    retained: BTreeMap<String, String>,
    lights: BTreeMap<String, Light>,
    /// Topics of the commands received, in order.
    commands: Vec<String>,
}

/// The broker. Clones share the same state.
#[derive(Clone)]
pub struct FakeBroker {
    port: u16,
    state: Arc<Mutex<State>>,
}

impl FakeBroker {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let broker = Self {
            port: listener.local_addr().unwrap().port(),
            state: Arc::default(),
        };
        let accepting = broker.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                accepting.accept(socket.unwrap());
            }
        });
        broker
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Adds a light that is powered, with its retained `Online` message.
    pub fn add_light(&self, topic: &str, light: Light) {
        self.lock().lights.insert(topic.to_string(), light);
        self.retain(&format!("tele/{topic}/LWT"), "Online");
    }

    /// Makes a light silent, as when it is switched off at the wall.
    pub fn silence(&self, topic: &str) {
        self.lock().lights.remove(topic);
    }

    /// Stores a retained message, sent to each new matching subscription.
    pub fn retain(&self, topic: &str, payload: &str) {
        let mut state = self.lock();
        state
            .retained
            .insert(topic.to_string(), payload.to_string());
    }

    /// Publishes a message, as a device would.
    pub fn publish(&self, topic: &str, payload: &str) {
        self.lock().publish(topic, payload);
    }

    /// Cuts the current connection. The client may connect again.
    pub fn cut_connection(&self) {
        let state = self.lock();
        let socket = state.socket.as_ref().expect("a client is connected");
        socket.shutdown(Shutdown::Both).unwrap();
    }

    /// Topics of the commands received since the start, in order.
    pub fn commands(&self) -> Vec<String> {
        self.lock().commands.clone()
    }

    /// Client identifier of each connection since the start, in order.
    pub fn client_ids(&self) -> Vec<String> {
        self.lock().client_ids.clone()
    }

    /// Number of connections accepted since the start.
    pub fn accepted_connections(&self) -> usize {
        self.lock().accepted
    }

    /// Number of connections currently open.
    pub fn open_connections(&self) -> usize {
        self.lock().open
    }

    /// Whether the client currently subscribes to exactly this filter.
    pub fn has_filter(&self, filter: &str) -> bool {
        self.lock().filters.contains(filter)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn accept(&self, socket: TcpStream) {
        let mut state = self.lock();
        state.socket = Some(socket.try_clone().unwrap());
        state.accepted += 1;
        state.open += 1;
        state.filters.clear();
        drop(state);

        let broker = self.clone();
        std::thread::spawn(move || broker.serve(socket));
    }

    fn serve(&self, mut socket: TcpStream) {
        while let Ok((header, body)) = read_packet(&mut socket) {
            self.handle(header, &body);
        }
        self.lock().open -= 1;
    }

    fn handle(&self, header: u8, body: &[u8]) {
        let mut state = self.lock();
        match header >> 4 {
            1 => {
                // After the protocol name, its level, the flags and the keep-alive.
                state.client_ids.push(read_string(body, 10).to_string());
                state.send(CONNACK);
            }
            3 => {
                let topic = read_string(body, 0);
                let mut end = 2 + topic.len();
                if header & 0x06 != 0 {
                    state.send(&[0x40, 2, body[end], body[end + 1]]);
                    end += 2;
                }
                drop(state);
                self.answer(topic, std::str::from_utf8(&body[end..]).unwrap());
            }
            8 => state.subscribe([body[0], body[1]], read_string(body, 2)),
            10 => {
                state.filters.remove(read_string(body, 2));
                state.send(&[0xb0, 2, body[0], body[1]]);
            }
            12 => state.send(PINGRESP),
            _ => {}
        }
    }

    /// Answers a command on behalf of each light it is addressed to.
    fn answer(&self, command_topic: &str, argument: &str) {
        let mut parts = command_topic.split('/');
        let (Some("cmnd"), Some(target), Some(command)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return;
        };
        let mut state = self.lock();
        state.commands.push(command_topic.to_string());
        let addressed: Vec<_> = state
            .lights
            .iter()
            .filter(|(topic, _)| target == "tasmotas" || target == topic.as_str())
            .map(|(topic, light)| {
                (
                    light.answers_to(topic, command, argument),
                    light.slow.contains(command),
                )
            })
            .collect();
        for (answers, slow) in addressed {
            if slow {
                let broker = self.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    broker.lock().publish_all(&answers);
                });
            } else {
                state.publish_all(&answers);
            }
        }
    }
}

impl State {
    fn subscribe(&mut self, id: [u8; 2], filter: &str) {
        self.filters.insert(filter.to_string());
        self.send(&[0x90, 3, id[0], id[1], 1]);
        let packets: Vec<_> = self
            .retained
            .iter()
            .filter(|(topic, _)| matches(filter, topic))
            .map(|(topic, payload)| publish_packet(topic, payload, true))
            .collect();
        for packet in packets {
            self.send(&packet);
        }
    }

    fn publish(&mut self, topic: &str, payload: &str) {
        if self.filters.iter().any(|filter| matches(filter, topic)) {
            self.send(&publish_packet(topic, payload, false));
        }
    }

    fn publish_all(&mut self, messages: &[(String, String)]) {
        for (topic, payload) in messages {
            self.publish(topic, payload);
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        if let Some(socket) = self.socket.as_mut() {
            // The client may already be gone, at the end of a test or after a cut.
            let _ = socket.write_all(bytes);
        }
    }
}

/// Whether a topic matches a filter. Only the `+` wildcard is supported.
fn matches(filter: &str, topic: &str) -> bool {
    filter.split('/').count() == topic.split('/').count()
        && filter
            .split('/')
            .zip(topic.split('/'))
            .all(|(expected, level)| expected == "+" || expected == level)
}

fn publish_packet(topic: &str, payload: &str, retained: bool) -> Vec<u8> {
    let mut packet = vec![0x30 | u8::from(retained)];
    let mut length = 2 + topic.len() + payload.len();
    loop {
        let byte = u8::try_from(length % 128).unwrap();
        length /= 128;
        packet.push(if length > 0 { byte | 0x80 } else { byte });
        if length == 0 {
            break;
        }
    }
    packet.extend(u16::try_from(topic.len()).unwrap().to_be_bytes());
    packet.extend(topic.as_bytes());
    packet.extend(payload.as_bytes());
    packet
}

/// Reads a string preceded by its length, at the given position.
fn read_string(body: &[u8], start: usize) -> &str {
    let length = usize::from(u16::from_be_bytes([body[start], body[start + 1]]));
    std::str::from_utf8(&body[start + 2..start + 2 + length]).unwrap()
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
