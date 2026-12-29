//! Where releases come from (D-047).
//!
//! Prism takes `BuildConfig.UPDATER_GITHUB_REPO` or `--update-url`, accepts
//! only `github.com` URLs and asks `api.github.com/repos/<owner>/<repo>/releases`
//! (`PrismUpdaterApp::loadReleaseList`). Bora has no built-in repository
//! unless one is given at build time (`BORA_UPDATE_URL`); `bora_update.cfg`
//! (`update_url`) or `--update-url` can name one. Besides GitHub, any URL is
//! taken as a releases endpoint that answers in GitHub's format (a
//! self-hosted forge or a mirror). Plain `http` is accepted only for the
//! local machine.

use url::Url;

use crate::Error;

/// GitHub's API.
pub const GITHUB_API: &str = "https://api.github.com";
/// `downloadReleasePage`: releases per page.
pub const PER_PAGE: usize = 30;

/// A releases endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseSource {
    /// `…/releases`, without a query.
    pub api_url: String,
    /// It is GitHub's API (send its headers).
    pub github: bool,
}

fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Plain HTTP is for the local machine only (GOAL §7: TLS).
pub fn check_transport(url: &str) -> Result<Url, Error> {
    let parsed = Url::parse(url).map_err(|e| Error::Source(format!("'{url}' is not a URL: {e}")))?;
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" if loopback(&parsed) => Ok(parsed),
        _ => Err(Error::Source(format!("'{url}' is not an https URL"))),
    }
}

impl ReleaseSource {
    /// `owner/repo`, `https://github.com/owner/repo[…]`, or a releases endpoint URL.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let text = text.trim();
        if text.is_empty() {
            return Err(Error::Source("no update source is configured".into()));
        }
        let github = |owner: &str, repo: &str| {
            let repo = repo.strip_suffix(".git").unwrap_or(repo);
            if owner.is_empty() || repo.is_empty() {
                return Err(Error::Source(format!("'{text}' does not name a GitHub repository")));
            }
            Ok(ReleaseSource { api_url: format!("{GITHUB_API}/repos/{owner}/{repo}/releases"), github: true })
        };
        if !text.contains("://") {
            // QUrl::fromUserInput("github.com/o/r") or our "owner/repo"
            if let Some(rest) = text.strip_prefix("github.com/") {
                let mut parts = rest.split('/');
                return github(parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            }
            return match text.split('/').collect::<Vec<_>>()[..] {
                [owner, repo] => github(owner, repo),
                _ => Err(Error::Source(format!("'{text}' is neither owner/repo nor a URL"))),
            };
        }
        let url = check_transport(text)?;
        if url.host_str().is_some_and(|h| h.eq_ignore_ascii_case("github.com") || h.eq_ignore_ascii_case("www.github.com")) {
            let mut parts = url.path_segments().into_iter().flatten();
            return github(parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        }
        let mut api = url;
        api.set_query(None);
        api.set_fragment(None);
        let api_url = api.as_str().trim_end_matches('/').to_owned();
        let github = api.host_str().is_some_and(|h| h.eq_ignore_ascii_case("api.github.com"));
        Ok(ReleaseSource { api_url, github })
    }

    /// The source built into this binary (`BORA_UPDATE_URL`), if any.
    pub fn built_in() -> Option<String> {
        option_env!("BORA_UPDATE_URL").map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
    }

    /// `?per_page=30&page=N`.
    pub fn page_url(&self, page: usize) -> String {
        format!("{}?per_page={PER_PAGE}&page={page}", self.api_url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources() {
        let gh = ReleaseSource::parse("https://github.com/someone/bora").unwrap();
        assert_eq!(gh, ReleaseSource { api_url: "https://api.github.com/repos/someone/bora/releases".into(), github: true });
        assert_eq!(ReleaseSource::parse("someone/bora").unwrap(), gh);
        assert_eq!(ReleaseSource::parse("github.com/someone/bora").unwrap(), gh);
        assert_eq!(ReleaseSource::parse("https://github.com/someone/bora.git").unwrap(), gh);
        assert_eq!(ReleaseSource::parse("https://github.com/someone/bora/releases/latest").unwrap(), gh);
        assert_eq!(gh.page_url(2), "https://api.github.com/repos/someone/bora/releases?per_page=30&page=2");
        let forge = ReleaseSource::parse("https://git.example.org/api/v1/repos/someone/bora/releases/?x=1").unwrap();
        assert_eq!(forge, ReleaseSource { api_url: "https://git.example.org/api/v1/repos/someone/bora/releases".into(), github: false });
        assert!(ReleaseSource::parse("http://127.0.0.1:8080/releases").is_ok());
        assert!(ReleaseSource::parse("http://localhost/releases").is_ok());
        assert!(ReleaseSource::parse("http://[::1]:1/releases").is_ok());
        // TLS everywhere else
        assert!(ReleaseSource::parse("http://example.org/releases").is_err());
        assert!(ReleaseSource::parse("ftp://example.org/releases").is_err());
        assert!(ReleaseSource::parse("").is_err());
        assert!(ReleaseSource::parse("https://github.com/someone").is_err());
        assert!(ReleaseSource::parse("a/b/c").is_err());
    }

    /// D-047: nothing points at Prism's repository.
    #[test]
    fn no_default_source() {
        let built = ReleaseSource::built_in().unwrap_or_default();
        assert!(!built.to_lowercase().contains("prismlauncher"), "{built}");
    }
}
