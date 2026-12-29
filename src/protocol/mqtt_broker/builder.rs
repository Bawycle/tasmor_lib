// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use tokio::sync::{Mutex, mpsc, watch};
use uuid::Uuid;

use crate::credentials::Credentials;
use crate::error::ProtocolError;

use super::broker::{MqttBroker, MqttBrokerInner};
use super::config::{MqttBrokerConfig, TlsConfig};
use super::connection::{ConnectionStatus, record_connected, record_disconnected};
use super::events::{IncomingMessage, run_event_loop, try_forward};
use super::pending_connection::PendingConnection;

/// Builder for creating an MQTT broker connection.
///
/// # Examples
///
/// ```no_run
/// use tasmor_lib::protocol::MqttBroker;
/// use std::time::Duration;
///
/// # async fn example() -> tasmor_lib::Result<()> {
/// let broker = MqttBroker::builder()
///     .host("192.168.1.50")
///     .port(1883)
///     .credentials("user", "password")
///     .keep_alive(Duration::from_secs(60))
///     .connection_timeout(Duration::from_secs(5))
///     .build()
///     .await?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Default)]
pub struct MqttBrokerBuilder {
    pub(super) config: MqttBrokerConfig,
}

impl MqttBrokerBuilder {
    /// Sets the broker host address.
    #[must_use]
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.config.host = host.into();
        self
    }

    /// Sets the broker port (default: 1883).
    #[must_use]
    pub fn port(mut self, port: u16) -> Self {
        self.config.port = port;
        self
    }

    /// Sets authentication credentials.
    #[must_use]
    pub fn credentials(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.config.credentials = Some(Credentials::new(username, password));
        self
    }

    /// Sets the keep-alive interval (default: 30 seconds).
    #[must_use]
    pub fn keep_alive(mut self, duration: Duration) -> Self {
        self.config.keep_alive = duration;
        self
    }

    /// Sets the connection timeout (default: 10 seconds).
    ///
    /// The MQTT library cannot cancel an attempt. After this timeout, a thread
    /// waits in the background for its end, usually about 30 seconds after its
    /// start, and closes the connection if it succeeds.
    #[must_use]
    pub fn connection_timeout(mut self, duration: Duration) -> Self {
        self.config.connection_timeout = duration;
        self
    }

    /// Sets the timeout for waiting on command responses (default: 5 seconds).
    ///
    /// This timeout applies to all commands sent via devices created from this broker.
    /// Increase this value if you have slow-responding devices or routines with delays.
    ///
    /// Commands sent concurrently to the same device run one after another. The timeout
    /// starts when a command is sent, so it does not include the time spent waiting for
    /// the previous ones.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tasmor_lib::MqttBroker;
    /// use std::time::Duration;
    ///
    /// # async fn example() -> tasmor_lib::Result<()> {
    /// // Increase timeout for slow devices
    /// let broker = MqttBroker::builder()
    ///     .host("192.168.1.50")
    ///     .command_timeout(Duration::from_secs(15))
    ///     .build()
    ///     .await?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn command_timeout(mut self, duration: Duration) -> Self {
        self.config.command_timeout = duration;
        self
    }

    /// Sets the capacity of the internal paho→Tokio message channel
    /// (default: 1024).
    ///
    /// Incoming MQTT messages are forwarded from paho's C-thread callbacks into
    /// a bounded channel drained by the Tokio event loop. When the channel is
    /// full, messages are dropped (counted via
    /// [`MqttBroker::dropped_event_count`](crate::MqttBroker::dropped_event_count))
    /// rather than queued without bound. Raise this if you expect very high
    /// telemetry rates or large reconnection bursts.
    ///
    /// Connection changes do not use this channel, so they are never dropped.
    ///
    /// # Panics
    ///
    /// Panics if `capacity` is `0` (Tokio's bounded channel requires capacity ≥ 1).
    #[must_use]
    pub fn event_channel_capacity(mut self, capacity: usize) -> Self {
        assert!(capacity >= 1, "event_channel_capacity must be at least 1");
        self.config.event_channel_capacity = capacity;
        self
    }

    /// Enables TLS for the broker connection, verifying it against the CA certificate
    /// at `ca_cert_pem_path` (PEM format).
    ///
    /// When TLS is enabled, the port is automatically set to 8883 if it was still at the
    /// plain-text default (1883). Call `.port()` after `tls_ca_cert()` to override.
    ///
    /// Server certificate verification is always enforced; there is intentionally no
    /// insecure mode.
    ///
    /// Calling this method after [`Self::tls_system_roots`] (or vice versa) replaces the
    /// previous TLS configuration — last call wins.
    ///
    /// # Errors at `build()` time
    ///
    /// `build()` performs a brief access check on the certificate file and returns
    /// [`ProtocolError::Tls`] if the file cannot be opened — for example because it does
    /// not exist or because of a permission error.
    #[must_use]
    pub fn tls_ca_cert(mut self, ca_cert_pem_path: impl Into<PathBuf>) -> Self {
        self.config.tls = TlsConfig::CaCert {
            ca_cert_path: ca_cert_pem_path.into(),
        };
        if self.config.port == 1883 {
            self.config.port = 8883;
        }
        self
    }

    /// Enables TLS for the broker connection using the OS system CA trust store.
    ///
    /// Full certificate chain validation and hostname verification are always enforced —
    /// there is intentionally no insecure mode.
    ///
    /// ## How trust anchors are resolved
    ///
    /// This method relies on OpenSSL's default verify paths
    /// (`SSL_CTX_set_default_verify_paths`), which loads CA certificates from the locations
    /// compiled into the system's OpenSSL library. On most Linux distributions these are the
    /// paths maintained by the OS package manager (e.g. the `ca-certificates` package). The
    /// `SSL_CERT_FILE` and `SSL_CERT_DIR` environment variables can be used to override the
    /// paths at runtime.
    ///
    /// On macOS and Windows, OpenSSL may not consult the system keychain or certificate
    /// store. Use [`Self::tls_ca_cert`] for reliable cross-platform behavior.
    ///
    /// ## Errors at `build()` time
    ///
    /// Unlike [`Self::tls_ca_cert`], no file is checked at `build()` time. A missing or untrusted
    /// CA will surface as a connection error at handshake time
    /// (`ProtocolError::ConnectionFailed`).
    ///
    /// Calling this method after [`Self::tls_ca_cert`] (or vice versa) replaces the
    /// previous TLS configuration — last call wins.
    ///
    /// ## Port promotion
    ///
    /// When TLS is enabled, the port is automatically set to 8883 if it was still at the
    /// plain-text default (1883). Call `.port()` after `tls_system_roots()` to override.
    #[must_use]
    pub fn tls_system_roots(mut self) -> Self {
        self.config.tls = TlsConfig::SystemRoots;
        if self.config.port == 1883 {
            self.config.port = 8883;
        }
        self
    }

    /// Builds and connects to the MQTT broker.
    ///
    /// # Errors
    ///
    /// Returns error if:
    /// - Host is not set
    /// - TLS is enabled and the CA certificate file cannot be accessed
    /// - Connection fails or times out
    pub async fn build(self) -> Result<MqttBroker, ProtocolError> {
        if self.config.host.is_empty() {
            return Err(ProtocolError::InvalidAddress(
                "MQTT broker host is required".to_string(),
            ));
        }

        if let TlsConfig::CaCert { ca_cert_path } = &self.config.tls
            && let Err(e) = std::fs::File::open(ca_cert_path)
        {
            let msg = match e.kind() {
                std::io::ErrorKind::NotFound => {
                    format!("CA certificate file not found: {}", ca_cert_path.display())
                }
                std::io::ErrorKind::PermissionDenied => format!(
                    "CA certificate file is not readable (permission denied): {}",
                    ca_cert_path.display()
                ),
                _ => format!("CA certificate file cannot be opened: {e}"),
            };
            return Err(ProtocolError::Tls(msg));
        }

        let client_id = random_client_id();

        let create_opts = paho_mqtt::CreateOptionsBuilder::new()
            .server_uri(build_server_uri(&self.config))
            .client_id(&client_id)
            .finalize();

        let client = paho_mqtt::AsyncClient::new(create_opts)
            .map_err(|e| ProtocolError::ConnectionFailed(e.to_string()))?;

        let conn_opts = build_connect_options(&self.config)?;

        // Drop counter shared with the paho callbacks. Created before the inner
        // so both the inner and the callbacks hold clones of the same Arc.
        let dropped_events = Arc::new(AtomicU64::new(0));
        let event_channel_capacity = self.config.event_channel_capacity;

        let connection = Arc::new(watch::Sender::new(ConnectionStatus::default()));

        let inner = MqttBrokerInner {
            client,
            subscriptions: parking_lot::RwLock::new(HashMap::new()),
            topic_operations: Mutex::new(()),
            config: self.config,
            connection: Arc::clone(&connection),
            discovery: Mutex::new(()),
            discovered: parking_lot::Mutex::new(None),
            dropped_events: Arc::clone(&dropped_events),
        };
        let broker = MqttBroker {
            inner: Arc::new(inner),
        };

        // Bounded channel bridges paho C-thread callbacks into the Tokio event
        // loop. Callbacks use `try_forward` (non-blocking) so the C thread is
        // never blocked; overflow is dropped and counted via `dropped_events`.
        let (message_tx, message_rx) = mpsc::channel::<IncomingMessage>(event_channel_capacity);
        register_callbacks(
            &broker.inner.client,
            message_tx,
            &dropped_events,
            &connection,
        );

        // Connect and wait with a user-defined timeout. The connected callback
        // may run just after the connection completes, so wait for it as well.
        let timeout = broker.inner.config.connection_timeout;
        let mut connection_rx = connection.subscribe();
        let connecting = async {
            PendingConnection::start(&broker.inner.client, conn_opts).await?;
            let _ = connection_rx.wait_for(|status| status.session() > 0).await;
            Ok::<_, paho_mqtt::Error>(())
        };
        match tokio::time::timeout(timeout, connecting).await {
            Ok(Ok(())) => {
                tracing::info!(
                    host = %broker.inner.config.host,
                    port = %broker.inner.config.port,
                    client_id = %client_id,
                    "Connected to MQTT broker"
                );
            }
            Ok(Err(e)) => {
                return Err(ProtocolError::ConnectionFailed(e.to_string()));
            }
            Err(_) => {
                return Err(ProtocolError::ConnectionFailed(format!(
                    "MQTT connection timeout after {}s",
                    timeout.as_secs()
                )));
            }
        }

        // No device exists yet, so none has to be told about this connection.
        let handled = *connection_rx.borrow_and_update();
        // The loop must not keep the broker alive: dropping the last handle
        // closes the connection and ends the loop.
        tokio::spawn(run_event_loop(
            message_rx,
            connection_rx,
            handled,
            Arc::downgrade(&broker.inner),
        ));

        Ok(broker)
    }
}

/// Returns a client identifier that no other connection uses.
///
/// A broker disconnects a client when another one connects with the same
/// identifier. The process id cannot tell them apart: programs in different
/// containers or on different machines often share it.
///
/// With 23 characters, this has the longest length that every MQTT 3.1.1 broker
/// must accept.
fn random_client_id() -> String {
    let (_, random) = Uuid::new_v4().as_u64_pair();
    format!("tasmor_{random:016x}")
}

/// Wires the paho callbacks, which run on a C thread and must not block.
///
/// Messages go to the bounded bridge channel. Connection changes update the
/// connection status directly, so they cannot be lost.
///
/// The callbacks do not capture the broker itself: that would create an `Arc`
/// cycle keeping the inner alive forever.
fn register_callbacks(
    client: &paho_mqtt::AsyncClient,
    message_tx: mpsc::Sender<IncomingMessage>,
    dropped_events: &Arc<AtomicU64>,
    connection: &Arc<watch::Sender<ConnectionStatus>>,
) {
    let drop_counter = Arc::clone(dropped_events);
    let status = Arc::clone(connection);
    client.set_message_callback(move |_cli, msg| {
        if let Some(msg) = msg {
            let session = status.borrow().session();
            try_forward(
                &message_tx,
                IncomingMessage {
                    session,
                    topic: msg.topic().to_string(),
                    payload: msg.payload_str().into_owned(),
                    retained: msg.retained(),
                },
                &drop_counter,
            );
        }
    });

    let status = Arc::clone(connection);
    client.set_connected_callback(move |_cli| record_connected(&status));

    let status = Arc::clone(connection);
    client.set_connection_lost_callback(move |_cli| record_disconnected(&status));
}

/// Builds the broker server URI from its config.
///
/// Returns `ssl://` scheme when TLS is enabled, `tcp://` otherwise.
/// IPv6 addresses are wrapped in brackets as required by the URI format.
fn build_server_uri(config: &MqttBrokerConfig) -> String {
    // One arm per variant: any future TlsConfig variant must explicitly declare its scheme.
    #[allow(clippy::match_same_arms)]
    let scheme = match config.tls {
        TlsConfig::Disabled => "tcp",
        TlsConfig::SystemRoots => "ssl",
        TlsConfig::CaCert { .. } => "ssl",
    };
    let host = if config.host.contains(':') && !config.host.starts_with('[') {
        format!("[{}]", config.host)
    } else {
        config.host.clone()
    };
    format!("{scheme}://{host}:{}", config.port)
}

/// Builds the `SslOptions` for the given TLS configuration.
///
/// Returns `None` for plaintext connections, `Some` for both TLS modes.
/// Full certificate chain validation and hostname verification are always enforced.
fn build_ssl_options(tls: &TlsConfig) -> Result<Option<paho_mqtt::SslOptions>, ProtocolError> {
    match tls {
        TlsConfig::Disabled => Ok(None),
        TlsConfig::SystemRoots => {
            let mut ssl_b = paho_mqtt::SslOptionsBuilder::new();
            // No trust_store() call: paho C delegates to SSL_CTX_set_default_verify_paths(),
            // loading the system CA bundle. disable_default_trust_store defaults to false.
            ssl_b.enable_server_cert_auth(true).verify(true);
            Ok(Some(ssl_b.finalize()))
        }
        TlsConfig::CaCert { ca_cert_path } => {
            let mut ssl_b = paho_mqtt::SslOptionsBuilder::new();
            ssl_b
                .trust_store(ca_cert_path)
                .map_err(|e| ProtocolError::Tls(e.to_string()))?
                .enable_server_cert_auth(true)
                .verify(true);
            Ok(Some(ssl_b.finalize()))
        }
    }
}

/// Builds the paho `ConnectOptions` from the broker config.
///
/// Configures keep-alive, session, auto-reconnect, optional credentials, and
/// TLS when enabled.
fn build_connect_options(
    config: &MqttBrokerConfig,
) -> Result<paho_mqtt::ConnectOptions, ProtocolError> {
    let mut b = paho_mqtt::ConnectOptionsBuilder::new();
    b.keep_alive_interval(config.keep_alive)
        .clean_session(true)
        .automatic_reconnect(Duration::from_millis(500), Duration::from_secs(60));
    if let Some(creds) = &config.credentials {
        b.user_name(creds.username()).password(creds.password());
    }
    if let Some(ssl_opts) = build_ssl_options(&config.tls)? {
        b.ssl_options(ssl_opts);
    }
    Ok(b.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_ids_are_unique_and_short_enough_for_every_broker() {
        let first = random_client_id();

        assert_ne!(first, random_client_id());
        assert_eq!(first.len(), 23);
    }

    #[test]
    fn builder_default_values() {
        let builder = MqttBrokerBuilder::default();
        assert_eq!(builder.config.port, 1883);
        assert!(builder.config.host.is_empty());
        assert!(builder.config.credentials.is_none());
        assert_eq!(builder.config.keep_alive, Duration::from_secs(30));
        assert_eq!(builder.config.connection_timeout, Duration::from_secs(10));
    }

    #[test]
    fn builder_with_host() {
        let builder = MqttBrokerBuilder::default().host("192.168.1.50");
        assert_eq!(builder.config.host, "192.168.1.50");
    }

    #[test]
    fn builder_with_port() {
        let builder = MqttBrokerBuilder::default().port(8883);
        assert_eq!(builder.config.port, 8883);
    }

    #[test]
    fn builder_with_credentials() {
        let builder = MqttBrokerBuilder::default().credentials("user", "pass");
        let creds = builder.config.credentials.unwrap();
        assert_eq!(creds.username(), "user");
        assert_eq!(creds.password(), "pass");
    }

    #[test]
    fn builder_with_keep_alive() {
        let builder = MqttBrokerBuilder::default().keep_alive(Duration::from_secs(60));
        assert_eq!(builder.config.keep_alive, Duration::from_secs(60));
    }

    #[test]
    fn builder_with_connection_timeout() {
        let builder = MqttBrokerBuilder::default().connection_timeout(Duration::from_secs(5));
        assert_eq!(builder.config.connection_timeout, Duration::from_secs(5));
    }

    #[test]
    fn builder_with_command_timeout() {
        let builder = MqttBrokerBuilder::default().command_timeout(Duration::from_secs(15));
        assert_eq!(builder.config.command_timeout, Duration::from_secs(15));
    }

    #[test]
    fn builder_default_command_timeout() {
        let builder = MqttBrokerBuilder::default();
        assert_eq!(builder.config.command_timeout, Duration::from_secs(5));
    }

    #[test]
    fn builder_chain() {
        let builder = MqttBrokerBuilder::default()
            .host("192.168.1.50")
            .port(8883)
            .credentials("admin", "secret")
            .keep_alive(Duration::from_secs(45))
            .connection_timeout(Duration::from_secs(15))
            .command_timeout(Duration::from_secs(10));

        assert_eq!(builder.config.host, "192.168.1.50");
        assert_eq!(builder.config.port, 8883);
        assert!(builder.config.credentials.is_some());
        assert_eq!(builder.config.keep_alive, Duration::from_secs(45));
        assert_eq!(builder.config.connection_timeout, Duration::from_secs(15));
        assert_eq!(builder.config.command_timeout, Duration::from_secs(10));
    }

    #[tokio::test]
    async fn builder_missing_host_fails() {
        let result = MqttBrokerBuilder::default().build().await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, ProtocolError::InvalidAddress(_)));
    }

    #[test]
    fn builder_default_tls_disabled() {
        let builder = MqttBrokerBuilder::default();
        assert!(matches!(builder.config.tls, TlsConfig::Disabled));
    }

    #[test]
    fn builder_tls_ca_cert_sets_variant() {
        let builder = MqttBrokerBuilder::default().tls_ca_cert("/path/to/ca.pem");
        assert!(matches!(builder.config.tls, TlsConfig::CaCert { .. }));
    }

    #[test]
    fn builder_tls_ca_cert_overrides_previous_call() {
        let builder = MqttBrokerBuilder::default()
            .tls_ca_cert("/first/ca.pem")
            .tls_ca_cert("/second/ca.pem");
        if let TlsConfig::CaCert { ca_cert_path } = &builder.config.tls {
            assert_eq!(ca_cert_path.to_str().unwrap(), "/second/ca.pem");
        } else {
            panic!("expected TlsConfig::CaCert");
        }
    }

    #[test]
    fn builder_tls_ca_cert_bumps_default_port() {
        let builder = MqttBrokerBuilder::default().tls_ca_cert("/ca.pem");
        assert_eq!(builder.config.port, 8883);
    }

    #[test]
    fn builder_tls_ca_cert_preserves_explicit_port() {
        let builder = MqttBrokerBuilder::default()
            .port(8885)
            .tls_ca_cert("/ca.pem");
        assert_eq!(builder.config.port, 8885);
    }

    #[test]
    fn builder_chain_includes_tls_ca_cert() {
        let builder = MqttBrokerBuilder::default()
            .host("192.168.1.50")
            .port(8883)
            .credentials("admin", "secret")
            .keep_alive(Duration::from_secs(45))
            .connection_timeout(Duration::from_secs(15))
            .command_timeout(Duration::from_secs(10))
            .tls_ca_cert("/etc/ssl/broker-ca.pem");

        assert_eq!(builder.config.host, "192.168.1.50");
        assert_eq!(builder.config.port, 8883);
        assert!(builder.config.credentials.is_some());
        assert!(matches!(builder.config.tls, TlsConfig::CaCert { .. }));
    }

    #[test]
    fn build_server_uri_tcp() {
        let config = MqttBrokerConfig {
            host: "192.168.1.50".to_string(),
            port: 1883,
            ..MqttBrokerConfig::default()
        };
        assert_eq!(build_server_uri(&config), "tcp://192.168.1.50:1883");
    }

    #[test]
    fn build_server_uri_ssl_ca_cert() {
        let config = MqttBrokerConfig {
            host: "broker.example.com".to_string(),
            port: 8883,
            tls: TlsConfig::CaCert {
                ca_cert_path: "/etc/ssl/ca.pem".into(),
            },
            ..MqttBrokerConfig::default()
        };
        assert_eq!(build_server_uri(&config), "ssl://broker.example.com:8883");
    }

    #[test]
    fn build_server_uri_ssl_system_roots() {
        let config = MqttBrokerConfig {
            host: "broker.example.com".to_string(),
            port: 8883,
            tls: TlsConfig::SystemRoots,
            ..MqttBrokerConfig::default()
        };
        assert_eq!(build_server_uri(&config), "ssl://broker.example.com:8883");
    }

    #[test]
    fn build_server_uri_ipv6_wrapped_in_brackets() {
        let config = MqttBrokerConfig {
            host: "::1".to_string(),
            port: 1883,
            ..MqttBrokerConfig::default()
        };
        assert_eq!(build_server_uri(&config), "tcp://[::1]:1883");
    }

    #[test]
    fn build_server_uri_ipv6_already_bracketed() {
        let config = MqttBrokerConfig {
            host: "[::1]".to_string(),
            port: 1883,
            ..MqttBrokerConfig::default()
        };
        assert_eq!(build_server_uri(&config), "tcp://[::1]:1883");
    }

    #[test]
    fn build_connect_options_tls_nul_byte_returns_tls_error() {
        let config = MqttBrokerConfig {
            host: "broker.example.com".to_string(),
            port: 8883,
            tls: TlsConfig::CaCert {
                ca_cert_path: "path/with\0nul".into(),
            },
            ..MqttBrokerConfig::default()
        };
        let result = build_connect_options(&config);
        assert!(matches!(result, Err(ProtocolError::Tls(_))));
    }

    #[test]
    fn build_connect_options_preserves_credentials() {
        let config = MqttBrokerConfig {
            credentials: Some(crate::credentials::Credentials::new("user", "pass")),
            ..MqttBrokerConfig::default()
        };
        let opts = build_connect_options(&config).unwrap();
        // We cannot inspect ConnectOptions fields directly; verify build succeeds
        // when credentials are present (regression guard for the extraction refactor).
        drop(opts);
    }

    #[tokio::test]
    async fn build_tls_missing_cert_returns_tls_error() {
        let result = MqttBrokerBuilder::default()
            .host("127.0.0.1")
            .tls_ca_cert("/nonexistent/path/ca.pem")
            .build()
            .await;
        assert!(matches!(result, Err(ProtocolError::Tls(_))));
    }

    #[tokio::test]
    async fn build_tls_not_found_message_contains_path() {
        let result = MqttBrokerBuilder::default()
            .host("127.0.0.1")
            .tls_ca_cert("/nonexistent/path/ca.pem")
            .build()
            .await;
        let Err(ProtocolError::Tls(msg)) = result else {
            panic!("expected Tls error");
        };
        assert!(
            msg.contains("/nonexistent/path/ca.pem"),
            "error message did not contain the cert path: {msg}"
        );
    }

    #[tokio::test]
    async fn build_missing_host_and_tls_cert_returns_invalid_address_not_tls() {
        // The host guard must fire before the TLS file check.
        let result = MqttBrokerBuilder::default()
            .tls_ca_cert("/nonexistent/ca.pem")
            .build()
            .await;
        assert!(matches!(result, Err(ProtocolError::InvalidAddress(_))));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn build_tls_unreadable_cert_returns_permission_denied_message() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let cert = dir.path().join("ca.pem");
        std::fs::write(&cert, b"fake cert").unwrap();
        std::fs::set_permissions(&cert, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Skip when running as root — root bypasses file permission checks.
        if std::fs::File::open(&cert).is_ok() {
            return;
        }
        let result = MqttBrokerBuilder::default()
            .host("127.0.0.1")
            .tls_ca_cert(&cert)
            .build()
            .await;
        let Err(ProtocolError::Tls(msg)) = result else {
            panic!("expected Tls error");
        };
        assert!(
            msg.contains("permission denied"),
            "error message did not mention permission denied: {msg}"
        );
    }

    #[test]
    fn protocol_error_mqtt_from_paho_error_preserves_message() {
        let paho_err = paho_mqtt::Error::Failure;
        let proto_err: ProtocolError = paho_err.into();
        assert!(matches!(proto_err, ProtocolError::Mqtt(ref msg) if !msg.is_empty()));
    }

    // --- event_channel_capacity() builder method ---

    #[test]
    fn builder_event_channel_capacity_default() {
        let builder = MqttBrokerBuilder::default();
        assert_eq!(builder.config.event_channel_capacity, 1024);
    }

    #[test]
    fn builder_event_channel_capacity_custom() {
        let builder = MqttBrokerBuilder::default().event_channel_capacity(512);
        assert_eq!(builder.config.event_channel_capacity, 512);
    }

    #[test]
    #[should_panic(expected = "event_channel_capacity must be at least 1")]
    fn builder_event_channel_capacity_zero_panics() {
        let _ = MqttBrokerBuilder::default().event_channel_capacity(0);
    }

    // --- tls_system_roots() builder method ---

    #[test]
    fn builder_tls_system_roots_sets_variant() {
        let builder = MqttBrokerBuilder::default().tls_system_roots();
        assert!(matches!(builder.config.tls, TlsConfig::SystemRoots));
    }

    #[test]
    fn builder_tls_system_roots_bumps_default_port() {
        let builder = MqttBrokerBuilder::default().tls_system_roots();
        assert_eq!(builder.config.port, 8883);
    }

    #[test]
    fn builder_tls_system_roots_preserves_explicit_port() {
        let builder = MqttBrokerBuilder::default().port(8885).tls_system_roots();
        assert_eq!(builder.config.port, 8885);
    }

    #[test]
    fn builder_tls_ca_cert_then_system_roots_wins() {
        let builder = MqttBrokerBuilder::default()
            .tls_ca_cert("/ca.pem")
            .tls_system_roots();
        assert!(matches!(builder.config.tls, TlsConfig::SystemRoots));
    }

    #[test]
    fn builder_tls_system_roots_then_ca_cert_wins() {
        let builder = MqttBrokerBuilder::default()
            .tls_system_roots()
            .tls_ca_cert("/ca.pem");
        assert!(matches!(builder.config.tls, TlsConfig::CaCert { .. }));
    }

    // --- build_ssl_options() helper ---

    #[test]
    fn build_ssl_options_disabled_returns_none() {
        let result = build_ssl_options(&TlsConfig::Disabled);
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn build_ssl_options_system_roots_returns_some() {
        let result = build_ssl_options(&TlsConfig::SystemRoots);
        assert!(matches!(result, Ok(Some(_))));
    }

    #[test]
    fn build_ssl_options_system_roots_no_trust_store() {
        let ssl_opts = build_ssl_options(&TlsConfig::SystemRoots).unwrap().unwrap();
        // trust_store() returns an empty PathBuf when not set.
        assert_eq!(ssl_opts.trust_store(), std::path::PathBuf::new());
        // default trust store must NOT be disabled — this is the core invariant of system-roots mode.
        assert!(!ssl_opts.is_default_trust_store_disabled());
    }

    #[test]
    fn build_ssl_options_system_roots_server_auth_enforced() {
        let ssl_opts = build_ssl_options(&TlsConfig::SystemRoots).unwrap().unwrap();
        assert!(ssl_opts.enable_server_cert_auth());
        // SslOptions has no verify() getter; the setter is always called in build_ssl_options().
        // Covered by build_ssl_options_system_roots_no_trust_store and visual inspection.
    }

    #[test]
    fn build_connect_options_system_roots_and_credentials() {
        let mut config = MqttBrokerConfig {
            tls: TlsConfig::SystemRoots,
            ..MqttBrokerConfig::default()
        };
        config.credentials = Some(crate::credentials::Credentials::new("user", "pass"));
        let result = build_connect_options(&config);
        assert!(result.is_ok());
    }

    // --- TlsConfig Debug ---

    #[test]
    fn tls_config_debug_system_roots() {
        let dbg = format!("{:?}", TlsConfig::SystemRoots);
        assert!(dbg.contains("SystemRoots"));
    }

    #[test]
    fn tls_config_debug_ca_cert_redacted() {
        let tls = TlsConfig::CaCert {
            ca_cert_path: "/secret/path/ca.pem".into(),
        };
        let dbg = format!("{tls:?}");
        assert!(
            dbg.contains("[REDACTED]"),
            "Debug should redact the path: {dbg}"
        );
        assert!(
            !dbg.contains("/secret/path/ca.pem"),
            "Debug must not leak the cert path: {dbg}"
        );
    }

    // --- build() integration: system roots skips file guard ---

    #[tokio::test]
    async fn build_tls_system_roots_skips_file_guard() {
        // Short timeout so the test fails fast at connection, not at file-guard.
        // The assertion is that we do NOT get a ProtocolError::Tls (which would indicate
        // the file-existence guard fired). ConnectionFailed or timeout are both acceptable.
        let result = MqttBrokerBuilder::default()
            .host("127.0.0.1")
            .connection_timeout(Duration::from_millis(100))
            .tls_system_roots()
            .build()
            .await;
        assert!(
            !matches!(result, Err(ProtocolError::Tls(_))),
            "build() with tls_system_roots() must not trigger the CA file guard; got: {result:?}"
        );
    }
}
