//! Built-in and user-defined GitHub release accelerators.
//! Only the transport URL changes. Every candidate still uses the signed
//! manifest and package from the canonical GitHub release.
use std::borrow::Cow;

use hyper::Uri;

pub const MAX_CUSTOM: usize = 8;
pub const GITHUB_ID: &str = "github";
const INVALID_ADDRESS: &str = "请输入有效的 HTTPS 镜像地址，不含账号、参数或片段。";
const RESERVED_ADDRESS: &str = "该地址已由 GitHub 或内置镜像提供。";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mirror {
    /// Stable identifier persisted in user preferences.
    pub id: Cow<'static, str>,
    /// Display label shown in update settings.
    pub name: Cow<'static, str>,
    /// Prefix built as `{base}/{canonical_github_url}`.
    pub base: Cow<'static, str>,
    // The redirect allowlist is derived from the validated address. Do not
    // deserialize an independently supplied host or path.
    pub(super) host: Cow<'static, str>,
    pub(super) path: Cow<'static, str>,
}

impl Mirror {
    const fn builtin(id: &'static str, host: &'static str, base: &'static str) -> Self {
        Self {
            id: Cow::Borrowed(id),
            name: Cow::Borrowed(host),
            base: Cow::Borrowed(base),
            host: Cow::Borrowed(host),
            path: Cow::Borrowed(""),
        }
    }

    /// Parse the prefix again on load, including addresses added outside the UI.
    pub fn custom(input: &str) -> Result<Self, String> {
        let input = input.trim();
        // Uri discards fragments, so reject them before parsing.
        if input.len() > 2048 || input.contains(['#', '?', '@', '\\']) {
            return Err(INVALID_ADDRESS.into());
        }
        let uri = input.parse::<Uri>().map_err(|_| INVALID_ADDRESS)?;
        if uri.scheme_str() != Some("https") {
            return Err(INVALID_ADDRESS.into());
        }
        let authority = uri.authority().ok_or(INVALID_ADDRESS)?;
        let host = authority.host();
        let suffix = authority
            .as_str()
            .strip_prefix(host)
            .ok_or(INVALID_ADDRESS)?;
        let mut host = normalize_host(host).ok_or(INVALID_ADDRESS)?;
        if host == "github.com"
            || host.ends_with(".github.com")
            || host == "githubusercontent.com"
            || host.ends_with(".githubusercontent.com")
            || builtin().iter().any(|m| m.host == host)
        {
            return Err(RESERVED_ADDRESS.into());
        }
        if !suffix.is_empty() {
            // An invalid or overflowing port can also yield port_u16() == None.
            let port = suffix
                .strip_prefix(':')
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|p| *p != 0)
                .ok_or(INVALID_ADDRESS)?;
            if port != 443 {
                host.push_str(&format!(":{port}"));
            }
        }
        let path = uri.path().trim_end_matches('/');
        // A literal, unambiguous prefix keeps redirects within this path.
        if path.split('/').skip(1).any(|part| {
            matches!(part, "" | "." | "..")
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        }) {
            return Err(INVALID_ADDRESS.into());
        }
        let name = format!("{host}{path}");
        let base = format!("https://{name}");
        Ok(Self {
            id: format!("custom:{base}").into(),
            name: name.into(),
            base: base.into(),
            host: host.into(),
            path: path.to_owned().into(),
        })
    }

    pub fn is_custom(&self) -> bool {
        self.id.starts_with("custom:")
    }

    /// Wrap a canonical GitHub URL in this mirror's prefix form.
    pub fn url_for(&self, canonical: &str) -> String {
        format!("{}/{canonical}", self.base)
    }
}

fn normalize_host(host: &str) -> Option<String> {
    if let Some(address) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Some(format!("[{}]", address.parse::<std::net::Ipv6Addr>().ok()?));
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.len() > 253
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// Default mirror order after GitHub.
pub static BUILTIN: [Mirror; 2] = [
    Mirror::builtin("gh-proxy-com", "gh-proxy.com", "https://gh-proxy.com"),
    Mirror::builtin("gh-proxy-org", "gh-proxy.org", "https://gh-proxy.org"),
];

pub fn builtin() -> &'static [Mirror] {
    &BUILTIN
}

pub fn resolve_order(order: &[String]) -> Vec<Mirror> {
    resolve_with_custom(order, &[])
}

/// Only validated, saved addresses may introduce a new source. Unknown order
/// IDs are ignored. Unlisted mirrors keep their built-in or insertion order.
pub fn resolve_with_custom(order: &[String], custom: &[String]) -> Vec<Mirror> {
    Sources::resolve(order, custom, &[])
        .0
        .into_iter()
        .flatten()
        .collect()
}

/// The order shown in settings is also the order used for every update request.
/// Exactly one direct GitHub entry (None) is present, even for legacy preferences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sources(Vec<Option<Mirror>>);

impl Sources {
    pub fn github_first(mirrors: &[Mirror]) -> Self {
        Self(
            std::iter::once(None)
                .chain(mirrors.iter().cloned().map(Some))
                .collect(),
        )
    }

    pub fn resolve(order: &[String], custom: &[String], removed: &[String]) -> Self {
        let mut sources = Self::github_first(builtin());
        let mut added = 0;
        for input in custom {
            if let Ok(mirror) = Mirror::custom(input)
                && !sources.0.iter().flatten().any(|m| m.id == mirror.id)
            {
                sources.0.push(Some(mirror));
                added += 1;
                if added == MAX_CUSTOM {
                    break;
                }
            }
        }
        sources.0.retain(|entry| {
            entry
                .as_ref()
                .is_none_or(|m| m.is_custom() || !removed.iter().any(|id| id == &m.id))
        });
        // Older versions only saved the relative order of the mirrors.
        // Reserve rank zero for GitHub when it has no explicit position.
        sources.0.sort_by_key(|entry| {
            let id = entry.as_ref().map_or(GITHUB_ID, |m| m.id.as_ref());
            order
                .iter()
                .position(|saved| saved.trim() == id)
                .map_or(if entry.is_none() { 0 } else { usize::MAX }, |i| i + 1)
        });
        sources
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = Option<&Mirror>> {
        self.0.iter().map(Option::as_ref)
    }

    pub(super) fn mirror_count(&self) -> usize {
        self.0.len() - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_prefix_is_canonical_and_retains_its_path_and_nonstandard_port() {
        let mirror = Mirror::custom(" https://Proxy.Example:8443/Git-Hub/v1/ ").unwrap();
        assert_eq!(mirror.id, "custom:https://proxy.example:8443/Git-Hub/v1");
        assert_eq!(mirror.name, "proxy.example:8443/Git-Hub/v1");
        assert_eq!(
            mirror.url_for(
                "https://github.com/laynotes/KunTerminal/releases/latest/download/latest.json"
            ),
            "https://proxy.example:8443/Git-Hub/v1/https://github.com/laynotes/KunTerminal/releases/latest/download/latest.json"
        );
        assert!(mirror.is_custom());
        assert!(!builtin()[0].is_custom());
        assert_eq!(
            Mirror::custom("https://Proxy.Example.:443/").unwrap(),
            Mirror::custom("https://proxy.example").unwrap()
        );
        assert_eq!(
            Mirror::custom("https://[2001:db8::1]:8443/gh/")
                .unwrap()
                .base,
            "https://[2001:db8::1]:8443/gh"
        );
    }

    #[test]
    fn custom_addresses_reject_credentials_and_ambiguous_or_reserved_origins() {
        for address in [
            "",
            "http://proxy.example",
            "proxy.example",
            "https://",
            "https:///gh",
            "https://user:secret@proxy.example",
            "https://github.com@proxy.example/",
            "https://proxy.example?key=secret",
            "https://proxy.example/#hidden",
            "https://proxy.example:0",
            "https://proxy.example:65536",
            "https://proxy.example:",
            "https://proxy.example:abc",
            "https://proxy..example",
            "https://-proxy.example",
            "https://[bogus]",
            "https://proxy.example/gh/..",
            "https://proxy.example/gh/./v1",
            "https://proxy.example/gh/%2e%2e",
            "https://proxy.example/gh//other",
            "https://proxy.example/https://github.com",
            "https://proxy.example/gh\\x",
        ] {
            assert_eq!(
                Mirror::custom(address).unwrap_err(),
                INVALID_ADDRESS,
                "{address}"
            );
        }
        for address in [
            "https://GitHub.com./",
            "https://release-assets.githubusercontent.com/gh",
            "https://GH-PROXY.com:443",
            "https://gh-proxy.org/",
        ] {
            assert_eq!(
                Mirror::custom(address).unwrap_err(),
                RESERVED_ADDRESS,
                "{address}"
            );
        }
    }

    #[test]
    fn ordered_custom_sources_are_validated_deduplicated_and_bounded_on_load() {
        let custom = [
            "https://first.example".to_owned(),
            "https://FIRST.example:443/".to_owned(),
            "http://unsafe.example".to_owned(),
            "https://next.example/gh".to_owned(),
        ];
        let order = [
            "custom:https://missing.example".to_owned(),
            "custom:https://next.example/gh".to_owned(),
            "gh-proxy-org".to_owned(),
            "custom:https://next.example/gh".to_owned(),
        ];
        let resolved = resolve_with_custom(&order, &custom);
        let names: Vec<&str> = resolved.iter().map(|m| m.name.as_ref()).collect();
        assert_eq!(
            names,
            [
                "next.example/gh",
                "gh-proxy.org",
                "gh-proxy.com",
                "first.example"
            ]
        );
        let excess = (0..MAX_CUSTOM + 3)
            .map(|n| format!("https://mirror-{n}.example"))
            .collect::<Vec<_>>();
        let result = resolve_with_custom(&[], &excess);
        assert_eq!(result.len(), builtin().len() + MAX_CUSTOM);
        assert!(result.starts_with(builtin()));
        assert_eq!(result.last().unwrap().base, excess[MAX_CUSTOM - 1]);
    }

    #[test]
    fn default_order_and_missing_builtins_are_appended() {
        let default: Vec<String> = builtin().iter().map(|m| m.id.to_string()).collect();
        assert_eq!(
            resolve_order(&[]),
            BUILTIN.to_vec(),
            "empty order uses the default sequence"
        );
        let custom = vec![
            "unknown".to_owned(),
            "gh-proxy-org".to_owned(),
            "gh-proxy-org".to_owned(),
        ];
        let ordered = resolve_order(&custom);
        let ids: Vec<&str> = ordered.iter().map(|m| m.id.as_ref()).collect();
        assert_eq!(ids, ["gh-proxy-org", "gh-proxy-com"]);
        assert_eq!(resolve_order(&default), BUILTIN.to_vec());
    }

    #[test]
    fn retired_mirror_is_absent_from_defaults_and_saved_orders() {
        let ids = |order: &[String]| {
            Sources::resolve(order, &[], &[])
                .iter()
                .map(|source| source.map_or(GITHUB_ID, |m| m.id.as_ref()).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&[]), ["github", "gh-proxy-com", "gh-proxy-org"]);
        let legacy = ["ghfast-top".into(), "gh-proxy-org".into(), "github".into()];
        assert_eq!(ids(&legacy), ["gh-proxy-org", "github", "gh-proxy-com"]);
    }

    #[test]
    fn mirrors_wrap_canonical_urls_without_rewriting_them() {
        let canonical =
            "https://github.com/laynotes/KunTerminal/releases/download/v1.0.8/KunTerminal.zip";
        for mirror in builtin() {
            let wrapped = mirror.url_for(canonical);
            assert!(wrapped.starts_with(&format!("{}/https://github.com/", mirror.base)));
            assert!(wrapped.ends_with(canonical));
            assert!(wrapped.starts_with("https://"));
        }
    }
}
