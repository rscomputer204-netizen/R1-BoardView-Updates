//! Anonymous networking used by the viewer.
use std::time::Duration;

pub const DEFAULT_REPO: &str = "rscomputer204-netizen/R1-BoardViewer-Library";
const USER_AGENT: &str = "R1-BoardViewer";

/// HTTP agent using Windows' own TLS (schannel); status codes are returned, not raised.
pub fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        .timeout_global(Some(Duration::from_secs(180)))
        .build()
        .into()
}
