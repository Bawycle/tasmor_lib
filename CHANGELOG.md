# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.13.0] - 2026-12-29

### Added

- `StateChange::from(&energy)` converts the energy data returned by `Device::energy()`.
- `response::EnergyData` and `response::SensorStatus`, the types of this data, are exported.
  They can be named, and have a documentation page.

### Changed

- **Breaking:** the values of the energy data returned by `Device::energy()` and
  `Device::reset_energy_total()` are optional, as are the results of
  `power_factor_percent()`, `is_consuming()` and `estimated_daily_cost()`. A value that the
  device does not report was `0`, and is now `None`. The same applies to the accessors of
  `EnergyResponse` and to the state returned by `query_state()` and the builders.
- `paho-mqtt` 0.14.2 or later is required. With 0.14.0, an incoming topic that is not valid
  UTF-8 aborts the process.

### Fixed

- A failed connection to a broker no longer blocks every MQTT client of the process for good.
  It happened when the broker answered or failed after the timeout of
  `MqttBrokerBuilder::build()`, when that call was cancelled, and sometimes when the
  connection was refused.
- The measurements of a device with several meters are read, instead of being all ignored.
  Powers, currents and energies are added up, the voltage and the frequency are those of the
  first meter, and the power factor is computed from the total powers.
- An energy value that cannot be read no longer hides the others. It is absent, with a warning
  in the log.
- The state returned by `query_state()` and the builders contains the AC frequency.

## [0.12.1] - 2026-12-29

### Fixed

- `build()` over MQTT returns an error when an answer needed to detect the capabilities is
  lost or incomplete. The device was previously created without these capabilities, which
  turned a color light into a plain switch. `discover_devices()` skips such a device, with a
  warning.
- The result of a command sent by another program is no longer taken for the description of
  the device during this detection.
- `build()` over MQTT detects every relay and the module of the device. It always reported a
  single relay. Capabilities saved by an application for a device with several relays must be
  detected again.
- `Device::status()` over MQTT contains the sensor data (`StatusResponse::sensors`), as over
  HTTP. It was always absent.
- Two programs with the same process id, such as two containers, no longer disconnect each
  other from the broker. The MQTT client identifier is now random (`tasmor_` followed by 16
  hexadecimal digits) instead of containing the process id. It is written to the log when
  the connection is made.
- `StatusDeviceParameters::power` contains the current state of each relay, one bit per relay.
  With several relays, the value was wrong: `11` instead of `3` with two relays on, and `0`
  with four relays on. Nothing changes for a device with a single relay.

## [0.12.0] - 2026-12-29

### Added

- `BrokerDeviceBuilder::build_detached()` returns a `DetachedDevice`: callbacks are
  registered first, then `attach()` subscribes without sending any command or waiting for
  the device. Callbacks receive the announcement retained by the broker, so a device that is
  switched off is reported at once.
- `HttpDeviceBuilder::build_without_query()` creates an HTTP device without contacting it.
- `MqttBroker::discover_topics()` finds device topics, including those of offline devices,
  without creating a device or sending a command.
- `MqttBroker::watch_connection()` observes the connection to the broker, with or without
  devices. `ConnectionStatus::session()` reveals a loss too short to be observed.
- `LightMode`, `DeviceState::light_mode()`, `TelemetryState::light_mode()` and
  `StateChange::LightMode` tell whether a light uses its color or its white LEDs.

### Changed

- **BREAKING**: a topic can be followed by only one device at a time on a broker. Creating a
  second one returns `DeviceError::TopicInUse` instead of silently replacing the first.
  To migrate, drop the first device or call `disconnect()` before creating it again. A device
  whose own callbacks hold a clone of it is never dropped, so it must be disconnected.
- **BREAKING**: `query_state()`, `build()` and `build_without_probe()` return an error when the
  device answers nothing, instead of an empty state. To create a device that may be
  unreachable, use `build_detached()` with MQTT or `build_without_query()` with HTTP.
- **BREAKING**: `discover_devices()` leaves out the topics already followed on the broker and
  the devices announced as offline. It no longer sends `Status 0` to the `tasmotas` group: a
  device without a retained `LWT` message is only found if it publishes its state before the
  timeout.
- **BREAKING**: `StateChange` and `DeviceError` are now `#[non_exhaustive]`. Add a `_` arm to
  the `match` expressions that list every variant.
- **BREAKING**: requests that exceed the HTTP timeout return `ProtocolError::Timeout` instead
  of `ProtocolError::Http`.
- `query_state()` stops at the first timeout and returns the values obtained so far. A silent
  device is reported after one timeout instead of up to eight.
- MQTT messages still waiting when the connection to the broker is lost are discarded.
- `dropped_event_count()` only counts messages: connection changes are never dropped.
- MQTT devices are created about 100 ms faster: a fixed delay was removed.

### Removed

- **BREAKING**: `SharedMqttClient::register_callbacks()`. Callbacks are registered through
  `Subscribable`.

### Fixed

- Dropping or disconnecting a device no longer removes the subscription of another device
  created on the same topic. A device can be created again immediately after a drop.
- `discover_devices()` no longer interrupts the devices already followed.
- A reconnection to the broker can no longer be missed when the message channel is full,
  which left every device unsubscribed.
- The connection to the broker is closed once the `MqttBroker` and its devices are dropped.
  It previously stayed open until the end of the program.
- `query_state()` returns the state of every relay, not only the first one.
- `on_connected` callbacks are no longer called with an empty state when the device does not
  answer. The query is repeated until it answers or goes offline.
- The `on_reconnected` example kept its device alive forever.

### Security

- Error messages of HTTP devices no longer contain the URL of the request, which includes the
  password.

## [0.11.0] - 2026-12-29

### Added

- `DeviceIdentity` struct (in `tasmor_lib::state`) exposing `firmware_version` and
  `device_name`, accessible via `DeviceState::identity()`. Populated from the `Status 0`
  response already fetched during `query_state()` — no additional network round-trip.
  Empty firmware version / device name strings are normalized to absent.
- `MqttBroker::dropped_event_count()` — observable counter of broker events dropped when
  the internal paho→Tokio bridge channel is full. Normally `0`; non-zero indicates
  backpressure under sustained load.
- `MqttBrokerBuilder::event_channel_capacity()` — configures the bridge channel capacity
  (default 1024). Panics on `0`.

### Changed

- **BREAKING**: `TasmotaDateTime` now uses [`jiff`](https://docs.rs/jiff) types instead of
  `chrono` types, because `chrono` is no longer maintained (RUSTSEC-2026-0543):

  | Item | Before | After |
  |------|--------|-------|
  | `naive()` | `chrono::NaiveDateTime` | `jiff::civil::DateTime` |
  | `timezone_offset()` | `Option<chrono::FixedOffset>` | `Option<jiff::tz::Offset>` |
  | `to_datetime()` | `Option<chrono::DateTime<FixedOffset>>` | `Option<jiff::ZonedDateTime>` |
  | `From` | `NaiveDateTime`, `DateTime<FixedOffset>` | `civil::DateTime`, `ZonedDateTime` |

  To migrate, add `jiff = "1"` to your dependencies, replace `.format(...)` with
  `.strftime(...)` and `local_minus_utc()` with `seconds()`. The `Datelike` and `Timelike`
  imports are no longer needed.
- Serialized `TasmotaDateTime` values with a timezone no longer pad fractional seconds
  with trailing zeros (`.52` instead of `.520`).
- The internal paho→Tokio event bridge now uses a **bounded** channel (default capacity 1024)
  instead of an unbounded one. This bounds memory under sustained load; overflow events are
  dropped (counted via `dropped_event_count()`) and logged at `WARN` rather than queued
  without limit. At typical load the channel utilization is negligible.
- The primary repository moved from Codeberg to
  [CodeFloe](https://codefloe.com/Bawycle/tasmor_lib).
- The published crate no longer includes the `.claude/` and `.github/` directories.

### Fixed

- `on_connected` callbacks are now called when a device announces itself as online. They
  were previously accepted but never invoked. The device state is queried after the
  announcement and passed to the callbacks; if the device goes offline in the meantime,
  the connection is not reported.
- Concurrent commands sent to the same MQTT device no longer receive each other's
  responses. Exchanges with a device are now serialized, so a command waits for the
  previous one to complete or time out.
- Results received while no command is in progress, such as those caused by a device's
  physical button, no longer stop the delivery of all MQTT events after about 20 of them.
- Unused constant warning when building without the `mqtt` feature.
- README examples that did not compile or ignored the credentials. They are now compiled as
  documentation tests.

## [0.10.0] - 2026-06-06

### Added

- `MqttBrokerBuilder::tls_system_roots()` — enables TLS using the OS system CA trust store,
  without requiring an explicit CA certificate file. Certificate chain and hostname verification
  are always enforced. Relies on OpenSSL's default verify paths (`SSL_CTX_set_default_verify_paths`).
  Tested on Linux only; behavior on Windows and macOS is undefined — use `tls_ca_cert()` on
  those platforms.

### Changed

- `MqttBroker::subscription_count()` is now `#[must_use]` — the compiler will warn if the
  return value is discarded.

### Fixed

- Single-feature builds (`--no-default-features --features http` or `--features mqtt`) no
  longer fail to compile tests and examples. Doc tests, integration tests, and all examples
  are now correctly gated behind their required feature flags.
- `set_dimmer()` and `energy()` now document `Error::Parse` as a possible return value in
  their `# Errors` sections; this error was already returned but undocumented.

## [0.9.0] - 2026-06-05

### Added

- `MqttBrokerBuilder::tls_ca_cert(path)` — enables TLS for the broker connection with
  mandatory CA certificate verification (PEM format). Server certificate verification is
  always enforced; no insecure mode is provided by design. The file is read
  by the paho-mqtt C library at connection time on its own thread — no file I/O occurs on
  the calling async runtime.

### Changed

- **BREAKING**: `ProtocolError::Http` and `ProtocolError::Mqtt` now wrap `String` instead
  of `reqwest::Error` / `paho_mqtt::Error`, removing backend crate types from the public
  API surface. `From<reqwest::Error>` and `From<paho_mqtt::Error>` impls are still provided
  for seamless `?` propagation. Code that pattern-matched on the inner error type (e.g.
  `ProtocolError::Mqtt(paho_err)`) must be updated.

### Fixed

- IPv6 addresses are now correctly wrapped in brackets in MQTT broker URIs
  (e.g. `tcp://[::1]:1883` instead of the invalid `tcp://::1:1883`).

## [0.8.0] - 2026-06-04

### Security

- **Credential zeroization (CWE-316)** — `MqttBrokerConfig`, `HttpConfig`, `DiscoveryOptions`, `HttpClientBuilder`, and `HttpClient` now store credentials in zeroized allocations that overwrite heap memory on `Drop`. `Debug` output of these structs now prints `[REDACTED]` for credentials instead of the plaintext value. Residual: `paho-mqtt` and `reqwest` hold their own copies for the connection lifetime, outside Rust's control — use TLS to protect credentials in transit.
- **HTTP debug log no longer includes credentials** — The per-command debug trace previously logged the full request URL, which includes `user=` and `password=` query parameters. It now logs only the command name.

## [0.7.0] - 2026-05-27

### Changed

- **BREAKING: `ProtocolError::Mqtt` inner type changed** — Now wraps `paho_mqtt::Error` instead of `rumqttc::ClientError`. Affects only code that pattern-matches on this variant and uses the inner error type directly.
- **MQTT backend replaced: rumqttc → paho-mqtt 0.14** — New system requirements: `cmake` at build time, `libssl`/`libcrypto` (OpenSSL) at runtime. See README for details.

## [0.6.0] - 2026-04-20

### Added

- **`frequency` field on energy types** — `EnergyData` (HTTP response), `StateChange::Energy`, `DeviceState`, and the subscription `EnergyData` callback struct now all carry `frequency: Option<f32>` (Hz). The field is `None` for DC monitors and devices that do not report it. Fully propagated through the MQTT telemetry pipeline (`EnergyReading` → `StateChange::Energy` → subscriber callbacks). New convenience accessors: `EnergyResponse::frequency()` and `DeviceState::frequency()` / `set_frequency()`.

### Fixed

- **BREAKING: Energy power and voltage fields are now `f32`** — `EnergyData` and `EnergyReading` fields `power`, `apparent_power`, `reactive_power` (previously `u32`) and `voltage` (previously `u16`) are now `f32`. Tasmota devices configured with `WattRes`/`VoltRes` > 0 report these fields as floats; the previous integer types caused serde deserialization failures. Update any code that assigned these fields to integer variables or cast them explicitly.

## [0.5.0] - 2026-01-09

### Changed

- **BREAKING: Uptime now returns `Duration`** - `SystemInfo::uptime()`, `DeviceState::uptime()`, and `TelemetryState::uptime()` now return `Option<Duration>` instead of `Option<u64>`. Use `.as_secs()` if you need the raw seconds value
- **BREAKING: `Command` trait extended** - Added `response_spec()` method. Existing implementations remain compatible thanks to the default implementation
- **BREAKING: `WakeupDuration::new()` now takes `Duration`** - Use `WakeupDuration::new(Duration::from_secs(300))` instead of `WakeupDuration::new(300)`. Range: 1-3000 seconds
- **BREAKING: `FadeSpeed` renamed to `FadeDuration`** - Also renamed: `FadeSpeedCommand` → `FadeDurationCommand`, `FadeSpeedResponse` → `FadeDurationResponse`, `Device::set_fade_speed()` → `set_fade_duration()`, `Device::get_fade_speed()` → `get_fade_duration()`. Now takes `Duration` (range: 0.5-20 seconds)

### Removed

- **BREAKING: `uptime_seconds()` and `uptime_string()`** - Use `uptime()` instead, which returns `Option<Duration>`
- **BREAKING: `WakeupDuration::from_minutes()`** - Use `WakeupDuration::new(Duration::from_secs(minutes * 60))` instead
- **BREAKING: `FadeSpeed::FAST`, `MEDIUM`, `SLOW` constants** - Use `FadeDuration::new(Duration::...)` instead

### Fixed

- **MQTT status queries now return complete data** - `query_state()` and `build()` via MQTT now return the same complete device information as HTTP, including uptime. Previously some fields were missing when using MQTT

## [0.4.1] - 2026-01-08

### Fixed

- **Device<SharedMqttClient> now implements Clone and Debug** - Fixed `#[derive(Clone, Debug)]` adding unnecessary `P: Clone + Debug` bounds. Manual implementations now correctly allow `Device<P>` to be Clone/Debug for any `P: Protocol`, matching the documented behavior

## [0.4.0] - 2026-01-08

### Added

- **Device is now Clone** - `Device<P>` implements `Clone`, enabling easy sharing across async tasks. Clones share the same connection and callbacks (via `Arc`), following the pattern of `reqwest::Client` and `rumqttc::AsyncClient`
- **System info in DeviceState** - New `SystemInfo` struct provides access to device diagnostics (uptime, Wi-Fi RSSI, heap memory). Available via `DeviceState::system_info()` and convenience method `DeviceState::uptime_seconds()`. System info is populated from `Status 0` during `query_state()` (heap, rssi) and from MQTT telemetry via `TelemetryState::to_system_info()` (uptime, rssi)
- **MQTT command timeout** - New `MqttBrokerBuilder::command_timeout()` configures the timeout for waiting on command responses (default: 5 seconds). Useful for slow-responding devices or routines with delays. Consistent with HTTP's `HttpConfig::with_timeout()`

### Changed

- **BREAKING: Renamed callback** - `on_energy_updated()` renamed to `on_energy_changed()` for API consistency with other callbacks (`on_power_changed`, `on_dimmer_changed`, etc.)
- **BREAKING: Removed `uptime_sec()`** - Use `uptime_seconds()` instead for consistency with `TelemetryState`

### Changed

- **Enhanced documentation** - Added `# Examples` sections to main Device methods (`power_on`, `power_off`, `power_toggle`, `set_dimmer`, `energy`)
- **Better error documentation** - Enriched `# Errors` sections with specific error conditions and types
- **Type cross-references** - Type modules now link to relevant Device methods (e.g., `Dimmer` → `set_dimmer()`)
- **API pattern documentation** - Documented `query_state()` vs `get_*` methods usage pattern

## [0.3.0] - 2025-12-31

### Added

- **MQTT reconnection handling** - Automatic topic resubscription when broker connection is restored. New `on_reconnected()` callback notifies applications when reconnection occurs

### Fixed

- **MQTT connection resilience** - Event loop no longer terminates on connection errors, allowing rumqttc to automatically reconnect

## [0.2.1] - 2025-12-29

### Fixed

- **Documentation** - Fixed outdated version references in README examples

## [0.2.0] - 2025-12-29

### Added

- **Command routines** - Execute multiple commands as a single atomic operation with optional delays between steps (max 30 steps). Supports power, lighting, fade, and scheme commands
- **MQTT device discovery** - Automatically discover all Tasmota devices connected to an MQTT broker
- **Device disconnect** - Properly close device connections to release resources
- **Fade state tracking** - Initial device state now includes fade enabled/disabled status and fade duration for light devices

### Changed

- **BREAKING: Simplified MQTT API** - Use `MqttBroker` to connect to a broker, then create devices with `broker.device()`. The previous `Device::mqtt()` method has been removed:
  ```rust
  // Before (removed):
  // let (device, _) = Device::mqtt("mqtt://broker:1883", "topic").build().await?;

  // After:
  let broker = MqttBroker::builder().host("192.168.1.50").build().await?;
  let (device, _) = broker.device("topic").build().await?;

  // Clean disconnect when done
  device.disconnect().await;
  broker.disconnect().await?;
  ```
- **Streamlined exports** - Reduced public API surface; internal types moved to submodules (e.g., `command::PowerCommand` instead of root export)

### Fixed

- **MQTT command responses** - Commands now reliably receive their correct response, even after executing routines with delays
- **MQTT capability detection** - Device capabilities (dimmer, color, energy monitoring) are now correctly detected for MQTT devices
- **Status parsing** - Fixed parsing of timezone and wakeup duration fields for compatibility with various Tasmota firmware versions

## [0.1.0] - 2025-12-27

### Added

- **Core types**
  - `PowerState`, `PowerIndex` for relay control
  - `Dimmer` (0-100) for brightness control
  - `HsbColor` for HSB color control (hue 0-360, saturation 0-100, brightness 0-100)
  - `RgbColor` for RGB color with hex parsing (#RRGGBB)
  - `ColorTemperature` for CCT control (153-500 mireds)
  - `Scheme` for light effects (0-4: Single, Wakeup, Cycle Up, Cycle Down, Random)
  - `WakeupDuration` for wakeup effect timing (1-3000 seconds)
  - `FadeSpeed` for transition speed control (1-40)
  - `TasmotaDateTime` for timestamp parsing with timezone support

- **Device control**
  - HTTP protocol support with async/await
  - MQTT protocol support with shared broker connections
  - Power control: `power_on()`, `power_off()`, `power_toggle()`, `set_power()`
  - Light control: `set_dimmer()`, `set_hsb_color()`, `set_rgb_color()`, `set_color_temperature()`
  - Scheme control: `set_scheme()`, `get_scheme()`, `set_wakeup_duration()`, `get_wakeup_duration()`
  - Fade control: `enable_fade()`, `disable_fade()`, `set_fade_speed()`
  - Energy monitoring: `get_energy()`, `reset_energy_total()`
  - Status queries: `get_status()`, `get_firmware_info()`, `get_network_info()`

- **State management**
  - `DeviceState` for tracking device state
  - `StateChange` enum for state updates
  - State is automatically updated from command responses

- **MQTT subscriptions**
  - `on_power_changed()` - Power state callbacks
  - `on_dimmer_changed()` - Dimmer level callbacks
  - `on_hsb_color_changed()` - Color change callbacks
  - `on_color_temperature_changed()` - CT change callbacks
  - `on_scheme_changed()` - Scheme change callbacks
  - `on_connected()` / `on_disconnected()` - Connection status
  - `on_state_changed()` - Generic state change callbacks

- **Telemetry parsing**
  - Parse `tele/<topic>/STATE` messages
  - Parse `tele/<topic>/SENSOR` messages (energy data)
  - Parse `tele/<topic>/LWT` messages (online/offline)

- **Capabilities system**
  - `Capabilities` for describing device features
  - `CapabilitiesBuilder` for custom capability sets
  - Predefined profiles: `basic()`, `neo_coolcam()`, `rgbcct_light()`, `rgb_light()`, `cct_light()`
  - Auto-detection from device status response

- **Feature flags**
  - `http` - Enable HTTP protocol (default)
  - `mqtt` - Enable MQTT protocol (default)

- **Documentation**
  - Full API documentation with examples
  - README with usage examples
  - CONTRIBUTING.md with development guidelines

[Unreleased]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.13.0...HEAD
[0.13.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.12.1...v0.13.0
[0.12.1]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.12.0...v0.12.1
[0.12.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.11.0...v0.12.0
[0.11.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.10.0...v0.11.0
[0.10.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.9.0...v0.10.0
[0.9.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.8.0...v0.9.0
[0.8.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.7.0...v0.8.0
[0.7.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.6.0...v0.7.0
[0.6.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.5.0...v0.6.0
[0.5.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.4.1...v0.5.0
[0.4.1]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.4.0...v0.4.1
[0.4.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.3.0...v0.4.0
[0.3.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.2.1...v0.3.0
[0.2.1]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.2.0...v0.2.1
[0.2.0]: https://codefloe.com/Bawycle/tasmor_lib/compare/v0.1.0...v0.2.0
[0.1.0]: https://codefloe.com/Bawycle/tasmor_lib/releases/tag/v0.1.0
