use std::fmt::Write;

/// Code-hosting services whose pull-request page the app knows how to open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostingService {
    GitHub,
    GitLab,
    Bitbucket,
}

impl HostingService {
    /// The service of a web address: `github.com`, `gitlab.com`, `bitbucket.org`, and self-hosted `github.*` (GitHub
    /// Enterprise) or `gitlab.*` servers.
    pub fn from_web_url(url: &str) -> Option<Self> {
        let host = RemoteParts::parse(url)?.host.to_lowercase();
        if host.starts_with("github.") {
            Some(Self::GitHub)
        } else if host.starts_with("gitlab.") {
            Some(Self::GitLab)
        } else if host == "bitbucket.org" {
            Some(Self::Bitbucket)
        } else {
            None
        }
    }

    /// Display name of the service.
    pub fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
            Self::Bitbucket => "Bitbucket",
        }
    }
}

/// Address to open a pull request for `branch` on the repository at `web`; `None` on unknown hosts.
pub(crate) fn pull_request_url(web: &str, branch: &str) -> Option<String> {
    let branch = percent_encoded(branch, "-._~!$'()*,;:@/?");
    Some(match HostingService::from_web_url(web)? {
        HostingService::Bitbucket => format!("{web}/pull-requests/new?source={branch}&t=1"),
        HostingService::GitHub => format!("{web}/compare/{branch}?expand=1"),
        HostingService::GitLab => {
            format!("{web}/-/merge_requests/new?merge_request%5Bsource_branch%5D={branch}")
        }
    })
}

/// Encodes everything except ASCII letters, digits and `allowed`.
fn percent_encoded(text: &str, allowed: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || allowed.as_bytes().contains(&byte) {
            encoded.push(byte as char);
        } else {
            write!(encoded, "%{byte:02X}").ok();
        }
    }
    encoded
}

/// The host of an SSH remote (scp-like `[user@]host:path` or `ssh://`), which may be an alias from `~/.ssh/config`;
/// `None` for other remotes.
pub(crate) fn ssh_host(remote: &str) -> Option<String> {
    RemoteParts::parse(remote).filter(|parts| parts.is_ssh).map(|parts| parts.host)
}

struct RemoteParts {
    host: String,
    port: Option<u16>,
    /// Starts with `/` unless it is empty.
    path: String,
    scheme: &'static str,
    is_ssh: bool,
}

impl RemoteParts {
    fn parse(remote: &str) -> Option<Self> {
        let parts = match remote.split_once("://") {
            Some((scheme, rest)) => Self::parse_url(&scheme.to_lowercase(), rest)?,
            None => Self::parse_scp(remote)?,
        };
        let valid = |character: char| character.is_alphanumeric() || "._-:".contains(character);
        (!parts.host.is_empty() && parts.host.chars().all(valid)).then_some(parts)
    }

    fn parse_url(scheme: &str, rest: &str) -> Option<Self> {
        let (web_scheme, is_ssh) = match scheme {
            "https" => ("https", false),
            "http" => ("http", false),
            "git" => ("https", false),
            "ssh" | "git+ssh" | "ssh+git" => ("https", true),
            _ => return None,
        };
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        // Credentials are dropped here and never leave this function.
        let address = authority.rsplit_once('@').map_or(authority, |(_, address)| address);
        let (host, port) = match address.strip_prefix('[') {
            // IPv6.
            Some(address) => {
                let (host, rest) = address.split_once(']')?;
                (host, rest.strip_prefix(':'))
            }
            None => address.split_once(':').map_or((address, None), |(host, port)| (host, Some(port))),
        };
        let port = match port {
            Some(port) if !port.is_empty() => Some(port.parse().ok()?),
            _ => None,
        };
        Some(Self {
            host: host.to_owned(),
            // The ports of other protocols are not the web port.
            port: port.filter(|_| scheme.starts_with("http")),
            path: path.to_owned(),
            scheme: web_scheme,
            is_ssh,
        })
    }

    /// scp-like syntax. A slash before the colon means a local path, and so does a drive letter on Windows.
    fn parse_scp(remote: &str) -> Option<Self> {
        let (address, path) = remote.split_once(':')?;
        if address.contains('/') || (cfg!(windows) && address.len() == 1) {
            return None;
        }
        let host = address.rsplit_once('@').map_or(address, |(_, host)| host);
        Some(Self {
            host: host.trim_matches(['[', ']']).to_owned(),
            port: None,
            path: format!("/{}", path.trim_start_matches('/')),
            scheme: "https",
            is_ssh: true,
        })
    }
}

/// Web address for a remote URL. Credentials are never kept; ssh ports are dropped (they are not the web port).
/// Supports `scheme://[user[:password]@]host[:port]/path` and scp-like `[user@]host:path`. `ssh_host_name` gives the
/// real host name of an SSH host alias (`None` keeps the name as written).
pub(crate) fn web_url(remote: &str, ssh_host_name: impl Fn(&str) -> Option<String>) -> Option<String> {
    let RemoteParts { mut host, port, mut path, scheme, is_ssh } = RemoteParts::parse(remote)?;
    if is_ssh {
        host = ssh_host_name(&host).unwrap_or(host);
        // SSH endpoints whose web pages live on another host.
        match host.to_lowercase().as_str() {
            "ssh.github.com" => host = "github.com".into(),
            "altssh.gitlab.com" => host = "gitlab.com".into(),
            "altssh.bitbucket.org" => host = "bitbucket.org".into(),
            // Azure DevOps: ssh.dev.azure.com:v3/org/project/repo → dev.azure.com/org/project/_git/repo.
            "ssh.dev.azure.com" => {
                let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
                let &["v3", organization, project, repository] = parts.as_slice() else { return None };
                host = "dev.azure.com".into();
                path = format!("/{organization}/{project}/_git/{repository}");
            }
            _ => {}
        }
    }
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if path.len() <= 1 {
        return None;
    }
    // Already encoded characters stay as they are.
    let path = percent_encoded(path, "-._~!$&'()*+,;=:@/%");
    let host = if host.contains(':') { format!("[{host}]") } else { host };
    let port = port.map(|port| format!(":{port}")).unwrap_or_default();
    Some(format!("{scheme}://{host}{port}{path}"))
}
