use laravel::config::Section;

/// The app's own settings. Sources, runner scopes and their credentials are in the
/// configuration file; the listen address is the framework's `SERVER_HOST` and `SERVER_PORT`.
#[derive(Debug, Clone, Section)]
pub struct Settings {
    /// The configuration file with the viewer's settings, sources and runner scopes.
    #[env("CIVIEW_CONFIG", default = "ciview.toml")]
    pub config: String,

    /// Hostnames, besides localhost, that MCP answers to, separated by commas.
    #[env("CIVIEW_MCP_ALLOWED_HOSTS", default = "")]
    pub mcp_allowed_hosts: String,
}

impl Settings {
    /// Whether MCP answers a request made to `host`: localhost always, and the allowed hosts.
    pub fn allows_host(&self, host: &str) -> bool {
        let plain = |host: &str| host.trim_matches(['[', ']']).to_lowercase();
        let host = plain(host);

        ["localhost", "127.0.0.1", "::1"].contains(&host.as_str())
            || self
                .mcp_allowed_hosts
                .split(',')
                .any(|allowed| !allowed.trim().is_empty() && plain(allowed.trim()) == host)
    }
}
