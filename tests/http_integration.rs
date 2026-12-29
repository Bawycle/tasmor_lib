// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![cfg(feature = "http")]
//! Integration tests for HTTP protocol using wiremock.

use approx::assert_abs_diff_eq;
use std::time::Duration;

use tasmor_lib::command::{
    ColorTemperatureCommand, DimmerCommand, EnergyCommand, FadeCommand, FadeDurationCommand,
    HsbColorCommand, PowerCommand, StartupFadeCommand, StatusCommand,
};
use tasmor_lib::error::ProtocolError;
use tasmor_lib::protocol::{HttpClient, HttpClientBuilder, HttpConfig, Protocol};
use tasmor_lib::types::{ColorTemperature, Dimmer, FadeDuration, HsbColor, PowerIndex, PowerState};
use tasmor_lib::{Capabilities, Device, Error};
use wiremock::matchers::{method, query_param, query_param_contains};
use wiremock::{Mock, MockServer, ResponseTemplate};

// ============================================================================
// HttpClient Tests
// ============================================================================

mod http_client {
    use super::*;

    #[tokio::test]
    async fn send_power_on_command() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param_contains("cmnd", "Power1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "POWER1": "ON"
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = PowerCommand::Set {
            index: PowerIndex::one(),
            state: PowerState::On,
        };

        let response = client.send_command(&cmd).await.unwrap();
        assert!(response.body().contains("ON"));
    }

    #[tokio::test]
    async fn send_power_query_command() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "POWER1": "OFF"
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = PowerCommand::Get {
            index: PowerIndex::one(),
        };

        let response = client.send_command(&cmd).await.unwrap();
        assert!(response.body().contains("OFF"));
    }

    #[tokio::test]
    async fn send_status_command() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Status": {
                    "Module": 18,
                    "DeviceName": "Tasmota",
                    "FriendlyName": ["Light"],
                    "Topic": "tasmota",
                    "Power": 1
                },
                "StatusFWR": {
                    "Version": "13.1.0",
                    "BuildDateTime": "2024-01-01T00:00:00"
                },
                "StatusNET": {
                    "Hostname": "tasmota-device",
                    "IPAddress": "192.168.1.100"
                }
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = StatusCommand::all();
        let response = client.send_command(&cmd).await.unwrap();

        assert!(response.body().contains("Tasmota"));
        assert!(response.body().contains("13.1.0"));
    }

    #[tokio::test]
    async fn send_dimmer_command() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Dimmer 75"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Dimmer": 75
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = DimmerCommand::Set(Dimmer::new(75).unwrap());
        let response = client.send_command(&cmd).await.unwrap();

        assert!(response.body().contains("75"));
    }

    #[tokio::test]
    async fn send_color_temp_command() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "CT 250"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "CT": 250
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = ColorTemperatureCommand::Set(ColorTemperature::new(250).unwrap());
        let response = client.send_command(&cmd).await.unwrap();

        assert!(response.body().contains("250"));
    }

    #[tokio::test]
    async fn send_hsb_color_command() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "HSBColor 120,100,80"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "HSBColor": "120,100,80"
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = HsbColorCommand::Set(HsbColor::new(120, 100, 80).unwrap());
        let response = client.send_command(&cmd).await.unwrap();

        assert!(response.body().contains("120,100,80"));
    }

    #[tokio::test]
    async fn send_energy_command() {
        let mock_server = MockServer::start().await;

        // EnergyCommand::Get sends "Status 10" to get energy sensor data
        // (Status 10 replaces deprecated Status 8)
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 10"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "StatusSNS": {
                    "ENERGY": {
                        "TotalStartTime": "2024-01-01T00:00:00",
                        "Total": 123.456,
                        "Yesterday": 1.234,
                        "Today": 0.567,
                        "Power": 45,
                        "Voltage": 230,
                        "Current": 0.196
                    }
                }
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = EnergyCommand::Get;
        let response = client.send_command(&cmd).await.unwrap();

        assert!(response.body().contains("45"));
        assert!(response.body().contains("230"));
    }

    #[tokio::test]
    async fn send_fade_command() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Fade 1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Fade": "ON"
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = FadeCommand::Enable;
        let response = client.send_command(&cmd).await.unwrap();

        assert!(response.body().contains("ON"));
    }

    #[tokio::test]
    async fn send_speed_command() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Speed 20"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Speed": 20
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = FadeDurationCommand::Set(FadeDuration::new(Duration::from_secs(10)).unwrap());
        let response = client.send_command(&cmd).await.unwrap();

        assert!(response.body().contains("20"));
    }

    #[tokio::test]
    async fn send_startup_fade_command() {
        let mock_server = MockServer::start().await;

        // StartupFadeCommand uses SetOption91 in Tasmota
        Mock::given(method("GET"))
            .and(query_param("cmnd", "SetOption91 1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "SetOption91": "ON"
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .build()
            .unwrap();

        let cmd = StartupFadeCommand::Enable;
        let response = client.send_command(&cmd).await.unwrap();

        assert!(response.body().contains("ON"));
    }

    #[tokio::test]
    async fn client_with_authentication() {
        let mock_server = MockServer::start().await;

        // The auth is passed as query params in Tasmota
        Mock::given(method("GET"))
            .and(query_param("user", "admin"))
            .and(query_param("password", "secret"))
            .and(query_param_contains("cmnd", "Power1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "POWER1": "ON"
            })))
            .mount(&mock_server)
            .await;

        let client = HttpClientBuilder::new()
            .host(mock_server.uri().replace("http://", ""))
            .credentials("admin", "secret")
            .build()
            .unwrap();

        let cmd = PowerCommand::Set {
            index: PowerIndex::one(),
            state: PowerState::On,
        };

        let response = client.send_command(&cmd).await.unwrap();
        assert!(response.body().contains("ON"));
    }
}

// ============================================================================
// Device with Auto-Detection Tests
// ============================================================================

mod device_auto_detection {
    use super::*;

    fn create_full_status_response() -> serde_json::Value {
        serde_json::json!({
            "Status": {
                "Module": 18,
                "DeviceName": "Tasmota RGB Bulb",
                "FriendlyName": ["Living Room Light"],
                "Topic": "tasmota_bulb",
                "Power": 1
            },
            "StatusFWR": {
                "Version": "13.1.0",
                "BuildDateTime": "2024-01-01T00:00:00"
            },
            "StatusNET": {
                "Hostname": "tasmota-bulb",
                "IPAddress": "192.168.1.100"
            }
        })
    }

    fn mock_power_response() -> serde_json::Value {
        serde_json::json!({"POWER1": "OFF"})
    }

    #[tokio::test]
    async fn build_device_with_auto_detection() {
        let mock_server = MockServer::start().await;

        // Mock Status 0 for capability detection
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(create_full_status_response()))
            .mount(&mock_server)
            .await;

        // Mock Power1 for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(mock_power_response()))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _state) = Device::http(&host).build().await.unwrap();

        assert_eq!(device.capabilities().power_channels(), 1);
    }

    #[tokio::test]
    async fn http_build_populates_identity() {
        let mock_server = MockServer::start().await;

        // Status 0 carries firmware version and device name (already fetched).
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Status": {
                    "Module": 18,
                    "DeviceName": "Mon Device",
                    "FriendlyName": ["Living Room Light"],
                    "Topic": "tasmota_bulb",
                    "Power": 1
                },
                "StatusFWR": {
                    "Version": "13.4.0",
                    "BuildDateTime": "2024-01-01T00:00:00"
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(mock_power_response()))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (_device, state) = Device::http(&host).build().await.unwrap();

        let identity = state.identity().expect("identity should be populated");
        assert_eq!(identity.firmware_version(), Some("13.4.0"));
        assert_eq!(identity.device_name(), Some("Mon Device"));
    }

    #[tokio::test]
    async fn http_build_ignores_empty_firmware_version() {
        let mock_server = MockServer::start().await;

        // Empty firmware version must be normalized to absent.
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Status": {
                    "Module": 18,
                    "DeviceName": "Named Device",
                    "Topic": "tasmota_bulb",
                    "Power": 1
                },
                "StatusFWR": {
                    "Version": "",
                    "BuildDateTime": "2024-01-01T00:00:00"
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(mock_power_response()))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (_device, state) = Device::http(&host).build().await.unwrap();

        // Device name is still present, but firmware version is filtered out.
        let identity = state.identity().expect("identity should be populated");
        assert_eq!(identity.firmware_version(), None);
        assert_eq!(identity.device_name(), Some("Named Device"));
    }

    #[tokio::test]
    async fn build_device_detects_neo_coolcam() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Status": {
                    "Module": 49,
                    "DeviceName": "Neo Coolcam Plug",
                    "FriendlyName": ["Smart Plug"],
                    "Topic": "tasmota_plug"
                },
                "StatusSTS": {
                    "ENERGY": {
                        "Power": 45,
                        "Voltage": 230
                    }
                }
            })))
            .mount(&mock_server)
            .await;

        // Mock Power1 for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(mock_power_response()))
            .mount(&mock_server)
            .await;

        // Mock Status 10 for energy query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 10"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "StatusSNS": {
                    "ENERGY": {
                        "Power": 45,
                        "Voltage": 230,
                        "Current": 0.2,
                        "Today": 1.0,
                        "Yesterday": 2.0,
                        "Total": 100.0,
                        "ApparentPower": 46,
                        "ReactivePower": 10,
                        "Factor": 0.98
                    }
                }
            })))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _state) = Device::http(&host).build().await.unwrap();

        assert!(device.capabilities().supports_energy_monitoring());
    }

    #[tokio::test]
    async fn build_device_without_probe() {
        let mock_server = MockServer::start().await;

        // Mock Power1 for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(mock_power_response()))
            .mount(&mock_server)
            .await;

        // Mock Dimmer for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Dimmer"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"Dimmer": 50})),
            )
            .mount(&mock_server)
            .await;

        // Mock CT for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "CT"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"CT": 300})))
            .mount(&mock_server)
            .await;

        // Mock HSBColor for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "HSBColor"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"HSBColor": "0,100,100"})),
            )
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _state) = Device::http(&host)
            .with_capabilities(Capabilities::rgbcct_light())
            .build_without_probe()
            .await
            .unwrap();

        assert!(device.capabilities().supports_dimmer_control());
        assert!(device.capabilities().supports_color_temperature_control());
        assert!(device.capabilities().supports_rgb_control());
    }
}

// ============================================================================
// Device Power Commands Tests
// ============================================================================

mod device_power_commands {
    use super::*;

    async fn create_device_with_mock(mock_server: &MockServer) -> Device<HttpClient> {
        // Mock Power1 for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .mount(mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::basic())
            .build_without_probe()
            .await
            .unwrap();
        device
    }

    #[tokio::test]
    async fn power_on() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param_contains("cmnd", "Power1 ON"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "POWER1": "ON"
            })))
            .mount(&mock_server)
            .await;

        let device = create_device_with_mock(&mock_server).await;
        let response = device.power_on().await.unwrap();

        assert_eq!(response.first_power_state().unwrap(), PowerState::On);
    }

    #[tokio::test]
    async fn power_off() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param_contains("cmnd", "Power1 OFF"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "POWER1": "OFF"
            })))
            .mount(&mock_server)
            .await;

        let device = create_device_with_mock(&mock_server).await;
        let response = device.power_off().await.unwrap();

        assert_eq!(response.first_power_state().unwrap(), PowerState::Off);
    }

    #[tokio::test]
    async fn power_toggle() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param_contains("cmnd", "Power1 TOGGLE"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "POWER1": "ON"
            })))
            .mount(&mock_server)
            .await;

        let device = create_device_with_mock(&mock_server).await;
        let response = device.power_toggle().await.unwrap();

        assert_eq!(response.first_power_state().unwrap(), PowerState::On);
    }

    #[tokio::test]
    async fn power_query() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "POWER1": "OFF"
            })))
            .mount(&mock_server)
            .await;

        let device = create_device_with_mock(&mock_server).await;
        let response = device.get_power().await.unwrap();

        assert_eq!(response.first_power_state().unwrap(), PowerState::Off);
    }

    #[tokio::test]
    async fn set_power_specific_relay() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param_contains("cmnd", "Power2 ON"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "POWER2": "ON"
            })))
            .mount(&mock_server)
            .await;

        // Mock Power1 for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let caps = tasmor_lib::CapabilitiesBuilder::new()
            .power_channels(4)
            .build();

        let (device, _) = Device::http(&host)
            .with_capabilities(caps)
            .build_without_probe()
            .await
            .unwrap();

        let response = device
            .set_power(PowerIndex::new(2).unwrap(), PowerState::On)
            .await
            .unwrap();

        assert_eq!(response.power_state(2).unwrap().unwrap(), PowerState::On);
    }
}

// ============================================================================
// Device Light Commands Tests
// ============================================================================

mod device_light_commands {
    use super::*;

    async fn create_light_device(mock_server: &MockServer) -> Device<HttpClient> {
        // Mock queries for initial state
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .mount(mock_server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Dimmer"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"Dimmer": 50})),
            )
            .mount(mock_server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "CT"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"CT": 300})))
            .mount(mock_server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "HSBColor"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"HSBColor": "0,100,100"})),
            )
            .mount(mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::rgbcct_light())
            .build_without_probe()
            .await
            .unwrap();
        device
    }

    #[tokio::test]
    async fn set_dimmer() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Dimmer 75"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Dimmer": 75
            })))
            .mount(&mock_server)
            .await;

        let device = create_light_device(&mock_server).await;
        device.set_dimmer(Dimmer::new(75).unwrap()).await.unwrap();
    }

    #[tokio::test]
    async fn set_color_temperature() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "CT 300"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "CT": 300
            })))
            .mount(&mock_server)
            .await;

        let device = create_light_device(&mock_server).await;
        device
            .set_color_temperature(ColorTemperature::new(300).unwrap())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn set_hsb_color() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "HSBColor 240,100,50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "HSBColor": "240,100,50"
            })))
            .mount(&mock_server)
            .await;

        let device = create_light_device(&mock_server).await;
        device
            .set_hsb_color(HsbColor::new(240, 100, 50).unwrap())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn enable_fade() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Fade 1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Fade": "ON"
            })))
            .mount(&mock_server)
            .await;

        let device = create_light_device(&mock_server).await;
        device.enable_fade().await.unwrap();
    }

    #[tokio::test]
    async fn disable_fade() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Fade 0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Fade": "OFF"
            })))
            .mount(&mock_server)
            .await;

        let device = create_light_device(&mock_server).await;
        device.disable_fade().await.unwrap();
    }

    #[tokio::test]
    async fn set_fade_duration() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Speed 15"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Speed": 15
            })))
            .mount(&mock_server)
            .await;

        let device = create_light_device(&mock_server).await;
        device
            .set_fade_duration(FadeDuration::new(Duration::from_millis(7500)).unwrap())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn dimmer_fails_without_capability() {
        let mock_server = MockServer::start().await;

        // Mock Power1 for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::basic()) // No dimmer
            .build_without_probe()
            .await
            .unwrap();

        let result = device.set_dimmer(Dimmer::new(50).unwrap()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn color_temperature_fails_without_capability() {
        let mock_server = MockServer::start().await;

        // Mock queries for initial state (rgb_light has dimmer and rgb, no cct)
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Dimmer"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"Dimmer": 50})),
            )
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "HSBColor"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"HSBColor": "0,100,100"})),
            )
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::rgb_light()) // No CCT
            .build_without_probe()
            .await
            .unwrap();

        let result = device
            .set_color_temperature(ColorTemperature::NEUTRAL)
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn hsb_color_fails_without_capability() {
        let mock_server = MockServer::start().await;

        // Mock queries for initial state (cct_light has dimmer and cct, no rgb)
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Dimmer"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"Dimmer": 50})),
            )
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "CT"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"CT": 300})))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::cct_light()) // No RGB
            .build_without_probe()
            .await
            .unwrap();

        let result = device.set_hsb_color(HsbColor::red()).await;
        assert!(result.is_err());
    }
}

// ============================================================================
// Device Energy Commands Tests
// ============================================================================

mod device_energy_commands {
    use super::*;

    async fn create_energy_device(mock_server: &MockServer) -> Device<HttpClient> {
        // Mock queries for initial state
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .mount(mock_server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 10"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "StatusSNS": {
                    "ENERGY": {
                        "Power": 45,
                        "Voltage": 230,
                        "Current": 0.2,
                        "Today": 1.0,
                        "Yesterday": 2.0,
                        "Total": 100.0,
                        "ApparentPower": 46,
                        "ReactivePower": 10,
                        "Factor": 0.98
                    }
                }
            })))
            .mount(mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::neo_coolcam())
            .build_without_probe()
            .await
            .unwrap();
        device
    }

    #[tokio::test]
    async fn get_energy_0() {
        let mock_server = MockServer::start().await;

        // Energy command uses "Status 10" in Tasmota (replaces deprecated Status 8)
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 10"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "StatusSNS": {
                    "ENERGY": {
                        "TotalStartTime": "2024-01-01T00:00:00",
                        "Total": 123.456,
                        "Yesterday": 1.234,
                        "Today": 0.567,
                        "Power": 45,
                        "Voltage": 230,
                        "Current": 0.196
                    }
                }
            })))
            .mount(&mock_server)
            .await;

        let device = create_energy_device(&mock_server).await;
        let response = device.energy().await.unwrap();

        let energy = response.energy().unwrap();
        assert_abs_diff_eq!(energy.power.unwrap(), 45.0, epsilon = 1e-6);
        assert_abs_diff_eq!(energy.voltage.unwrap(), 230.0, epsilon = 1e-6);
    }

    #[tokio::test]
    async fn get_energy_1() {
        let mock_server = MockServer::start().await;

        // Energy command uses "Status 10" in Tasmota (replaces deprecated Status 8)
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 10"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "StatusSNS": {
                    "ENERGY": {
                        "TotalStartTime": "2024-01-01T00:00:00",
                        "Total": 123.45678,
                        "Yesterday": 1.23456,
                        "Today": 0.56789,
                        "Power": 45.123,
                        "Voltage": 230.234,
                        "Current": 0.19678
                    }
                }
            })))
            .mount(&mock_server)
            .await;

        let device = create_energy_device(&mock_server).await;
        let response = device.energy().await.unwrap();

        let energy = response.energy().unwrap();
        assert_abs_diff_eq!(energy.power.unwrap(), 45.123, epsilon = 0.001);
        assert_abs_diff_eq!(energy.voltage.unwrap(), 230.234, epsilon = 0.001);
    }

    #[tokio::test]
    async fn state_has_only_the_measurements_sent() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 10"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "StatusSNS": {"ENERGY": {"Power": 0, "Frequency": 50}}
            })))
            .mount(&mock_server)
            .await;

        let device = create_energy_device(&mock_server).await;
        let state = device.query_state().await.unwrap();

        assert_eq!(state.power_consumption(), Some(0.0));
        assert_eq!(state.frequency(), Some(50.0));
        assert_eq!(state.energy_total(), None);
        assert_eq!(state.voltage(), None);
    }

    #[tokio::test]
    async fn several_meters_are_added_up() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 10"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "StatusSNS": {"ENERGY": {"Total": 1.5, "Power": [12, 30]}}
            })))
            .mount(&mock_server)
            .await;

        let device = create_energy_device(&mock_server).await;
        let response = device.energy().await.unwrap();
        let state = device.query_state().await.unwrap();

        assert_eq!(response.power(), Some(42.0));
        assert_eq!(response.total_energy(), Some(1.5));
        assert_eq!(state.power_consumption(), Some(42.0));
        assert_eq!(state.energy_total(), Some(1.5));
    }

    #[tokio::test]
    async fn energy_fails_without_capability() {
        let mock_server = MockServer::start().await;

        // Mock Power1 for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::basic()) // No energy
            .build_without_probe()
            .await
            .unwrap();

        let result = device.energy().await;
        assert!(result.is_err());
    }
}

// ============================================================================
// Device Status Commands Tests
// ============================================================================

mod device_status_commands {
    use super::*;

    #[tokio::test]
    async fn get_status() {
        let mock_server = MockServer::start().await;

        // Mock Power1 for initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(query_param("cmnd", "Status 0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Status": {
                    "Module": 18,
                    "DeviceName": "Test Device",
                    "FriendlyName": ["Light"],
                    "Topic": "tasmota"
                },
                "StatusFWR": {
                    "Version": "13.1.0"
                },
                "StatusNET": {
                    "Hostname": "tasmota",
                    "IPAddress": "192.168.1.100"
                }
            })))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::basic())
            .build_without_probe()
            .await
            .unwrap();

        let status = device.status().await.unwrap();

        assert_eq!(status.module_id(), Some(18));
        assert_eq!(status.device_name(), Some("Test Device"));
        assert_eq!(status.firmware_version(), Some("13.1.0"));
        assert_eq!(status.ip_address(), Some("192.168.1.100"));
    }
}

// ============================================================================
// Error Handling Tests
// ============================================================================

mod error_handling {
    use super::*;

    // Building a device queries its state, so it fails if the device answers
    // nothing. build_without_query() creates a device without contacting it.

    #[tokio::test]
    async fn build_with_probe_fails_on_server_error() {
        let mock_server = MockServer::start().await;

        // Server returns 500 for all requests - build with probe should fail
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let result = Device::http(&host).build().await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn build_with_probe_fails_on_connection_refused() {
        // Use a port that's definitely not listening - build with probe should fail
        let result = Device::http("127.0.0.1:59999").build().await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn build_without_probe_fails_when_every_query_fails() {
        let mock_server = MockServer::start().await;

        // Server returns 500 for all requests
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let result = Device::http(&host)
            .with_capabilities(Capabilities::basic())
            .build_without_probe()
            .await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn state_query_stops_at_the_first_timeout() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
            .expect(1)
            .mount(&mock_server)
            .await;

        let config = HttpConfig::new("127.0.0.1")
            .with_port(mock_server.address().port())
            .with_timeout(Duration::from_millis(100));
        let device = Device::http_config(config)
            .with_capabilities(Capabilities::rgbcct_light())
            .build_without_query()
            .unwrap();
        let error = device.query_state().await.unwrap_err();

        assert!(
            matches!(error, Error::Protocol(ProtocolError::Timeout(100))),
            "unexpected error: {error:?}"
        );
    }

    #[tokio::test]
    async fn errors_do_not_reveal_the_password() {
        let device = Device::http("127.0.0.1:59999")
            .with_credentials("admin", "s3cret")
            .build_without_query()
            .unwrap();

        let error = device.power_on().await.unwrap_err();

        assert!(!format!("{error} {error:?}").contains("s3cret"));
    }

    #[tokio::test]
    async fn handles_server_error_during_command() {
        let mock_server = MockServer::start().await;

        // Mock successful initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        // Mock server error for subsequent requests
        Mock::given(method("GET"))
            .and(query_param_contains("cmnd", "Power1 ON"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::basic())
            .build_without_probe()
            .await
            .unwrap();

        let result = device.power_on().await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn handles_invalid_json_response_during_command() {
        let mock_server = MockServer::start().await;

        // Mock successful initial state query
        Mock::given(method("GET"))
            .and(query_param("cmnd", "Power1"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"POWER1": "OFF"})),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        // Mock invalid JSON for subsequent requests
        Mock::given(method("GET"))
            .and(query_param_contains("cmnd", "Power1 ON"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .mount(&mock_server)
            .await;

        let host = mock_server.uri().replace("http://", "");
        let (device, _) = Device::http(&host)
            .with_capabilities(Capabilities::basic())
            .build_without_probe()
            .await
            .unwrap();

        let result = device.power_on().await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn handles_connection_refused_during_command() {
        let device = Device::http("127.0.0.1:59999")
            .with_capabilities(Capabilities::basic())
            .build_without_query()
            .unwrap();

        let cmd_result = device.power_on().await;
        assert!(cmd_result.is_err());
    }
}
