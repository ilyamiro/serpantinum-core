//! The HTTPS client shared by the commands that fetch something.

use std::sync::Arc;
use std::time::Duration;

use ureq::config::ConfigBuilder;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::typestate::AgentScope;

/// HTTPS with Mozilla's roots, proxies from the environment, and `timeout` for a whole request
#[expect(deprecated, reason = "ring lacks post-quantum key exchange, which public data does not need")]
pub fn config(timeout: Duration) -> ConfigBuilder<AgentScope> {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder().tls_config(tls).timeout_global(Some(timeout)).http_status_as_error(false)
}
