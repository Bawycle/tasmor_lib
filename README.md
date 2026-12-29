# TasmoR Lib

[![Crates.io](https://img.shields.io/crates/v/tasmor_lib.svg)](https://crates.io/crates/tasmor_lib)
[![Documentation](https://docs.rs/tasmor_lib/badge.svg)](https://docs.rs/tasmor_lib)
[![License: MPL 2.0](https://img.shields.io/badge/License-MPL_2.0-blue.svg)](https://opensource.org/licenses/MPL-2.0)
[![Rust](https://img.shields.io/badge/rust-1.92%2B-orange.svg)](https://www.rust-lang.org)

> **Primary repository**: [CodeFloe](https://codefloe.com/Bawycle/tasmor_lib) — Please submit issues and pull requests there.

A modern, type-safe Rust library for controlling [Tasmota](https://tasmota.github.io) IoT devices via MQTT and HTTP protocols.

> **Early Development**: This project is in active development (v0.x.x). The API may change between versions. Not recommended for production use yet.

> **Tested with**: Tasmota firmware v15.2.0

## Features

- **Type-safe API** - Compile-time guarantees for valid commands and values
- **Dual protocol support** - Control devices via MQTT or HTTP (real-time events require MQTT)
- **Async/await** - Built on [Tokio](https://tokio.rs) for efficient async I/O
- **Full device support** - Lights (RGB/CCT), switches, relays, energy monitors
- **Event-driven architecture** - Subscribe to device state changes in real-time (MQTT)
- **Well-tested** - Comprehensive unit and integration tests (700+ tests)

### Supported Capabilities

| Capability | Description |
|------------|-------------|
| Power control | On/Off/Toggle for single and multi-relay devices |
| Lighting | Dimmer, color temperature (CCT), HSB color control, color or white mode |
| Energy monitoring | Power, voltage, current, energy consumption tracking |
| Device status | Query firmware, network, and sensor information |
| Transitions | Fade effects and duration control |
| Light schemes | Effects (wakeup, color cycling, random) |
| RGB colors | Hex color input (#RRGGBB) with HSB conversion |
| Routines | Execute multiple commands atomically via Backlog0 |
| Device discovery | Auto-discover Tasmota devices on MQTT broker |

## Installation

Add to your `Cargo.toml`:

```toml
[dependencies]
tasmor_lib = "0.13"
tokio = { version = "1", features = ["rt-multi-thread", "macros", "signal"] }
```

### System Requirements

The MQTT feature (enabled by default) links against the [Eclipse Paho MQTT C library](https://github.com/eclipse/paho.mqtt.c), which is compiled from source during `cargo build`.

**Build-time dependencies** (required when the `mqtt` feature is enabled):

| Dependency | Purpose | Install |
|---|---|---|
| C compiler (`cc`) | Compile paho.mqtt.c | Usually pre-installed |
| `cmake` ≥ 3.12 | Build system for paho.mqtt.c | `apt install cmake` / `brew install cmake` / `pacman -S cmake` |
| OpenSSL development files | TLS support in paho.mqtt.c | `apt install libssl-dev` / `brew install openssl` / `pacman -S openssl` |

**Runtime dependencies** (required in the final binary):

| Library | Purpose |
|---|---|
| `libssl` + `libcrypto` (OpenSSL) | TLS support in paho.mqtt.c |

OpenSSL is present on most Linux/macOS systems. For **minimal Docker images** (e.g., `debian:slim`, `alpine`), add it explicitly:

```dockerfile
# Debian/Ubuntu
RUN apt-get install -y libssl3

# Alpine
RUN apk add --no-cache libssl3 libcrypto3
```

If you only use HTTP (`default-features = false, features = ["http"]`), none of these system dependencies apply.

### Feature Flags

Both HTTP and MQTT protocols are enabled by default. To reduce compile time and binary size, you can enable only the protocol you need:

```toml
# HTTP only (no C dependencies, no OpenSSL requirement)
tasmor_lib = { version = "0.13", default-features = false, features = ["http"] }

# MQTT only (no HTTP dependencies)
tasmor_lib = { version = "0.13", default-features = false, features = ["mqtt"] }
```

## Quick Start

### Basic Switch Control

The simplest use case - controlling a smart switch or relay:

```rust,no_run
use tasmor_lib::{Device, Capabilities};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Connect to a Tasmota switch via HTTP
    let (device, initial_state) = Device::http("192.168.1.100")
        .with_capabilities(Capabilities::basic())
        .build_without_probe()
        .await?;

    // Check current state
    println!("Power is {:?}", initial_state.power(1));

    // Toggle power and get the response
    let response = device.power_toggle().await?;
    println!("Power is now {:?}", response.power_state(1));

    Ok(())
}
```

### MQTT Connection

For persistent connections with real-time updates:

```rust,no_run
use tasmor_lib::{MqttBroker, Capabilities};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Connect to MQTT broker
    let broker = MqttBroker::builder()
        .host("192.168.1.50")
        .credentials("mqtt_user", "mqtt_password")
        .build()
        .await?;

    // Create device from broker
    let (device, initial_state) = broker.device("tasmota_switch")
        .with_capabilities(Capabilities::basic())
        .build_without_probe()
        .await?;

    println!("Power is {:?}", initial_state.power(1));
    device.power_on().await?;

    // Clean disconnect when done
    device.disconnect().await;
    broker.disconnect().await?;

    Ok(())
}
```

## Building Devices

### `build()` vs `build_without_probe()`

Both methods return `(Device, DeviceState)` - the device handle and its initial state. Both fail if the device does not answer; see [Devices That May Be Unreachable](#devices-that-may-be-unreachable).

| Method | When to use |
|--------|-------------|
| `build()` | Auto-detects device capabilities by querying device status. Use when you don't know the device type. Over MQTT, it fails if a single answer is lost, rather than miss a capability. |
| `build_without_probe()` | Uses capabilities you provide. Faster startup, recommended when you know the device type. |

```rust,no_run
use tasmor_lib::{Capabilities, Device};

async fn connect() -> tasmor_lib::Result<()> {
    // Auto-detection: queries the device to discover capabilities
    let (device, state) = Device::http("192.168.1.100")
        .build()
        .await?;

    // Manual: you specify the capabilities (no capability query)
    let (device, state) = Device::http("192.168.1.100")
        .with_capabilities(Capabilities::rgbcct_light())
        .build_without_probe()
        .await?;

    Ok(())
}
```

Both methods query the device for its current state (power, dimmer, energy, etc.) and return it as `DeviceState`.

### Devices That May Be Unreachable

These methods create a device from its capabilities, without contacting it:

| Protocol | Method | Result |
|----------|--------|--------|
| HTTP | `build_without_query()` | A `Device`. Call `query_state()` when you need its state. |
| MQTT | `build_detached()` | A `DetachedDevice`. Register callbacks, then call `attach()`. |

With MQTT, the broker keeps the last announcement of each device. Callbacks registered before `attach()` receive it, so a device that is switched off is reported at once:

```rust,no_run
use tasmor_lib::{Capabilities, MqttBroker, Subscribable};

async fn follow(broker: &MqttBroker) -> tasmor_lib::Result<()> {
    let detached = broker.device("tasmota_bulb")
        .with_capabilities(Capabilities::rgbcct_light())
        .build_detached();

    detached.on_connected(|state| println!("Online, power: {:?}", state.power(1)));
    detached.on_disconnected(|| println!("Offline"));

    // Subscribes without waiting for the device
    let device = detached.attach().await?;
    Ok(())
}
```

A topic belongs to one device at a time on a broker: creating a second one returns `DeviceError::TopicInUse`. Drop the first device, or call `disconnect()`, to follow the topic again.

### Predefined Capabilities

```rust,no_run
use tasmor_lib::Capabilities;

let switch = Capabilities::basic();             // Simple switch (1 relay)
let plug = Capabilities::neo_coolcam();         // Smart plug with energy monitoring
let rgbcct_bulb = Capabilities::rgbcct_light(); // Full RGB + CCT light bulb
let rgb_bulb = Capabilities::rgb_light();       // RGB only light
let cct_bulb = Capabilities::cct_light();       // Color temperature only light
```

### Custom Capabilities

```rust,no_run
use tasmor_lib::CapabilitiesBuilder;

let caps = CapabilitiesBuilder::new()
    .power_channels(2)                // Dual relay
    .with_dimmer_control()
    .with_energy_monitoring()
    .build();
```

## Examples by Use Case

### Light Control (RGB/CCT)

```rust,no_run
use tasmor_lib::{Device, Capabilities, ColorTemperature, Dimmer, HsbColor};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (device, _) = Device::http("192.168.1.100")
        .with_capabilities(Capabilities::rgbcct_light())
        .build_without_probe()
        .await?;

    // Power and brightness
    device.power_on().await?;
    device.set_dimmer(Dimmer::new(75)?).await?;

    // Color temperature (warm to cold)
    device.set_color_temperature(ColorTemperature::WARM).await?;

    // RGB color
    device.set_hsb_color(HsbColor::blue()).await?;

    // Custom HSB color (hue: 0-360, saturation: 0-100, brightness: 0-100)
    device.set_hsb_color(HsbColor::new(120, 80, 100)?).await?;

    Ok(())
}
```

### Multi-Relay Control

For devices with multiple relays (e.g., dual switch):

```rust,no_run
use tasmor_lib::{Device, CapabilitiesBuilder, PowerIndex, PowerState};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let caps = CapabilitiesBuilder::new()
        .power_channels(2)
        .build();

    let (device, state) = Device::http("192.168.1.100")
        .with_capabilities(caps)
        .build_without_probe()
        .await?;

    // Check each relay
    println!("Relay 1: {:?}", state.power(1));
    println!("Relay 2: {:?}", state.power(2));

    // Control individual relays
    device.set_power(PowerIndex::new(1)?, PowerState::On).await?;
    device.set_power(PowerIndex::new(2)?, PowerState::Off).await?;

    // Toggle a specific relay
    device.power_toggle_index(PowerIndex::new(2)?).await?;

    Ok(())
}
```

### Energy Monitoring

```rust,no_run
use tasmor_lib::{Device, Capabilities};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (device, state) = Device::http("192.168.1.101")
        .with_capabilities(Capabilities::neo_coolcam())
        .build_without_probe()
        .await?;

    // Energy data is available in initial state
    println!("Power:     {:?} W", state.power_consumption());
    println!("Voltage:   {:?} V", state.voltage());
    println!("Current:   {:?} A", state.current());
    println!("Today:     {:?} kWh", state.energy_today());
    println!("Yesterday: {:?} kWh", state.energy_yesterday());
    println!("Total:     {:?} kWh", state.energy_total());

    // Reset total energy counter
    let updated = device.reset_energy_total().await?;
    if let Some(energy) = updated.energy() {
        println!("Reset! New total: {:?} kWh", energy.total);
    }

    Ok(())
}
```

A value that the device does not report is `None`, which is not the same as 0. With several
meters, the values are those of the whole device: powers, currents and energies are added up.

### Typed Responses

All commands return typed responses for reliable parsing:

```rust,no_run
use tasmor_lib::{Device, Capabilities, Dimmer};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (device, _) = Device::http("192.168.1.100")
        .with_capabilities(Capabilities::rgbcct_light())
        .build_without_probe()
        .await?;

    // PowerResponse
    let power_resp = device.power_on().await?;
    println!("Relay 1 state: {:?}", power_resp.power_state(1));
    println!("All relays: {:?}", power_resp.all_power_states());

    // DimmerResponse
    let dimmer_resp = device.set_dimmer(Dimmer::new(50)?).await?;
    println!("Dimmer level: {}", dimmer_resp.dimmer());

    // ColorTemperatureResponse
    let ct_resp = device.set_color_temperature(153u16.try_into()?).await?;
    println!("Color temp: {} mireds", ct_resp.color_temperature());

    // HsbColorResponse
    let hsb_resp = device.set_hsb_color((180u16, 100u8, 100u8).try_into()?).await?;
    println!("HSB: {:?}", hsb_resp.hsb_color());

    Ok(())
}
```

### Real-Time Updates (MQTT Callbacks)

Subscribe to device state changes pushed via MQTT:

```rust,no_run
use tasmor_lib::{MqttBroker, Capabilities};
use tasmor_lib::subscription::Subscribable;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let broker = MqttBroker::builder()
        .host("192.168.1.50")
        .credentials("mqtt_user", "mqtt_pass")
        .build()
        .await?;

    let (device, _) = broker.device("tasmota_bulb")
        .with_capabilities(Capabilities::rgbcct_light())
        .build_without_probe()
        .await?;

    // Subscribe to power changes (triggered by external events)
    device.on_power_changed(|relay_index, power_state| {
        println!("Relay {} changed to {:?}", relay_index, power_state);
    });

    // Subscribe to dimmer changes
    device.on_dimmer_changed(|dimmer| {
        println!("Dimmer changed to {}", dimmer.value());
    });

    // Subscribe to all state changes
    device.on_state_changed(|change| {
        println!("State change: {:?}", change);
    });

    // Handle connection events
    device.on_connected(|state| {
        println!("Device is online, power is {:?}", state.power(1));
    });

    device.on_disconnected(|| {
        println!("Connection lost!");
    });

    device.on_reconnected(|| {
        println!("Broker is back; on_connected follows with a fresh state");
    });

    // Keep the application running to receive callbacks
    tokio::signal::ctrl_c().await?;

    device.disconnect().await;
    broker.disconnect().await?;
    Ok(())
}
```

`on_disconnected` is called when the device or the broker is lost. To tell them apart, or to follow the broker without any device, observe its connection:

```rust,no_run
use tasmor_lib::MqttBroker;

async fn report_connection(broker: &MqttBroker) {
    let mut connection = broker.watch_connection();
    while connection.changed().await.is_ok() {
        let status = *connection.borrow_and_update();
        println!("Broker connected: {}", status.is_connected());
    }
}
```

### Multi-Device Management

Multiple devices can share a single broker connection for efficiency:

```rust,no_run
use tasmor_lib::{MqttBroker, Capabilities, Dimmer};
use tasmor_lib::subscription::Subscribable;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Connect to broker once
    let broker = MqttBroker::builder()
        .host("192.168.1.50")
        .credentials("mqtt_user", "mqtt_pass")
        .build()
        .await?;

    // Create multiple devices sharing the broker connection
    let (living_room, living_state) = broker.device("tasmota_living")
        .with_capabilities(Capabilities::rgbcct_light())
        .build_without_probe()
        .await?;

    let (bedroom, bedroom_state) = broker.device("tasmota_bedroom")
        .with_capabilities(Capabilities::rgbcct_light())
        .build_without_probe()
        .await?;

    // Initial states are immediately available
    println!("Living room: {:?}", living_state.power(1));
    println!("Bedroom: {:?}", bedroom_state.power(1));

    // Subscribe to changes on each device
    living_room.on_power_changed(|relay, state| {
        println!("Living room relay {} -> {:?}", relay, state);
    });

    bedroom.on_power_changed(|relay, state| {
        println!("Bedroom relay {} -> {:?}", relay, state);
    });

    // Control devices
    living_room.power_on().await?;
    living_room.set_dimmer(Dimmer::new(75)?).await?;
    bedroom.power_on().await?;

    // Clean disconnect
    living_room.disconnect().await;
    bedroom.disconnect().await;
    broker.disconnect().await?;

    Ok(())
}
```

### MQTT Device Discovery

Automatically discover the Tasmota devices on an MQTT broker. Devices that are offline, that do not answer completely, or that are already followed on this broker, are left out:

```rust,no_run
use tasmor_lib::MqttBroker;
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Connect to broker
    let broker = MqttBroker::builder()
        .host("192.168.1.50")
        .port(1883)
        .credentials("mqtt_user", "mqtt_pass")
        .build()
        .await?;

    // Discover devices (10 second timeout)
    let devices = broker.discover_devices(Duration::from_secs(10)).await?;

    println!("Found {} devices:", devices.len());
    for (device, state) in &devices {
        println!("  - {}: power {:?}, dimmer {:?}", device.topic(), state.power(1), state.dimmer());
    }

    // Use discovered devices...
    for (device, _) in devices {
        device.power_toggle().await?;
    }

    broker.disconnect().await?;
    Ok(())
}
```

To list every device, including those that are offline, without creating or contacting any:

```rust,no_run
use std::time::Duration;
use tasmor_lib::MqttBroker;

async fn list(broker: &MqttBroker) -> tasmor_lib::Result<()> {
    for found in broker.discover_topics(Duration::from_secs(2)).await? {
        println!("{} (online: {:?})", found.topic, found.online);
    }
    Ok(())
}
```

### Command Routines

Execute multiple commands atomically using the Routine builder:

```rust,no_run
use std::time::Duration;
use tasmor_lib::{Device, Capabilities, Routine, Dimmer, HsbColor, PowerIndex};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (device, _) = Device::http("192.168.1.100")
        .with_capabilities(Capabilities::rgbcct_light())
        .build_without_probe()
        .await?;

    // Build a routine with multiple commands
    let wakeup_routine = Routine::builder()
        .set_dimmer(Dimmer::new(10)?)
        .power_on(PowerIndex::one())
        .delay(Duration::from_secs(5))
        .set_dimmer(Dimmer::new(50)?)
        .delay(Duration::from_secs(5))
        .set_dimmer(Dimmer::new(100)?)
        .build()?;

    // Execute all commands atomically
    device.run(&wakeup_routine).await?;

    // RGB color transition routine
    let color_routine = Routine::builder()
        .set_hsb_color(HsbColor::red())
        .delay(Duration::from_secs(2))
        .set_hsb_color(HsbColor::green())
        .delay(Duration::from_secs(2))
        .set_hsb_color(HsbColor::blue())
        .build()?;

    device.run(&color_routine).await?;

    Ok(())
}
```

### Parsing External Telemetry

If you're using your own MQTT client and want to parse Tasmota messages:

```rust,no_run
use tasmor_lib::telemetry::{parse_telemetry, TelemetryMessage};

fn handle_mqtt_message(topic: &str, payload: &str) {
    if let Ok(msg) = parse_telemetry(topic, payload) {
        match msg {
            TelemetryMessage::State { device_topic, state } => {
                println!("[{}] Power: {:?}, Dimmer: {:?}",
                    device_topic, state.power(), state.dimmer());
            }
            TelemetryMessage::Sensor { device_topic, data } => {
                if let Some(energy) = data.energy() {
                    println!("[{}] Power: {:?} W", device_topic, energy.power);
                }
            }
            TelemetryMessage::LastWill { device_topic, online } => {
                println!("[{}] {}", device_topic, if online { "online" } else { "offline" });
            }
            _ => {}
        }
    }
}
```

## Runnable Examples

The `examples/` directory contains complete runnable examples:

| Example | Description |
|---------|-------------|
| `bulb_test.rs` | Basic light bulb control |
| `energy_test.rs` | Energy monitoring with formatted output |
| `routine_test.rs` | Wakeup routine with gradual brightness increase |
| `discovery_test.rs` | MQTT device discovery |
| `uptime.rs` | Device uptime retrieval via HTTP, MQTT, and subscriptions |

```bash
cargo run --example bulb_test -- 192.168.1.50 tasmota_topic user pass
cargo run --example energy_test -- 192.168.1.50 tasmota_plug user pass
cargo run --example routine_test -- 192.168.1.50 tasmota_bulb user pass
cargo run --example discovery_test -- 192.168.1.50 1883 user pass
cargo run --example uptime -- http 192.168.1.100 admin password
cargo run --example uptime -- mqtt 192.168.1.50 tasmota_device user pass
```

## Documentation

- [API Documentation](https://docs.rs/tasmor_lib) - Full API reference
- [Tasmota Commands Reference](https://tasmota.github.io/docs/Commands/) - Official Tasmota protocol

## Roadmap

- [ ] Stabilize API for 1.0 release

## Development

```bash
# Run tests
cargo test

# Run tests with a single protocol
cargo test --no-default-features --features http
cargo test --no-default-features --features mqtt

# Check code coverage
cargo tarpaulin --out Stdout

# Full verification pipeline
cargo check && cargo build && cargo test && cargo fmt --check && cargo clippy --all-targets -- -D warnings -W clippy::pedantic
```

## Contributing

Contributions are welcome! Please read our [Contributing Guide](CONTRIBUTING.md) for details on:

- Development setup
- Code style and linting
- Testing requirements
- Commit message conventions
- Pull request process

## License

Licensed under the [Mozilla Public License 2.0](LICENSE) (MPL-2.0).

## Credits

Built for controlling [Tasmota](https://tasmota.github.io/) open-source firmware.

**Key dependencies:**
- [Tokio](https://tokio.rs) - Async runtime
- [paho-mqtt](https://github.com/eclipse/paho.mqtt.rust) - MQTT client (wraps Eclipse Paho C library)
- [reqwest](https://github.com/seanmonstar/reqwest) - HTTP client

**Testing:**
- [wiremock](https://github.com/LukeMathWalker/wiremock-rs) - HTTP mocking
