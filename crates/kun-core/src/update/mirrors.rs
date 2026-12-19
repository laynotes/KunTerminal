//! Built-in GitHub release accelerators.
//!
//! A mirror only changes the transport origin: the signed manifest still names
//! the canonical GitHub release URL, and both the manifest and the downloaded
//! package are verified locally before anything is trusted. The host list is
//! static so redirects can be checked against it without trusting configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mirror {
    /// Stable identifier persisted in user preferences.
    pub id: &'static str,
    /// Display label shown in update settings.
    pub name: &'static str,
    /// Request origin; also the primary allowed authority for redirects.
    pub host: &'static str,
    /// Prefix origin built as `{base}/{canonical_github_url}`.
    pub base: &'static str,
    /// Additional proxy hosts this mirror may redirect its prefixed path to.
    pub redirect_hosts: &'static [&'static str],
}

impl Mirror {
    /// Wrap a canonical GitHub URL in this mirror's prefix form.
    pub fn url_for(&self, canonical: &str) -> String {
        format!("{}/{canonical}", self.base)
    }
}

/// Default mirror order. Reviewed at release time; keep the list short so a
/// failed GitHub attempt does not spend the whole check budget on dead hosts.
pub const BUILTIN: [Mirror; 3] = [
    Mirror {
        id: "gh-proxy-com",
        name: "gh-proxy.com",
        host: "gh-proxy.com",
        base: "https://gh-proxy.com",
        redirect_hosts: &[],
    },
    Mirror {
        id: "ghfast-top",
        name: "ghfast.top",
        host: "ghfast.top",
        base: "https://ghfast.top",
        // ghfast.top currently redirects prefixed paths to its ghproxy.io alias.
        redirect_hosts: &["ghproxy.io"],
    },
    Mirror {
        id: "gh-proxy-org",
        name: "gh-proxy.org",
        host: "gh-proxy.org",
        base: "https://gh-proxy.org",
        redirect_hosts: &[],
    },
];

/// All built-in mirrors in their default order.
pub fn builtin() -> &'static [Mirror] {
    &BUILTIN
}

/// Resolve persisted mirror ids into the effective ordered list.
///
/// Valid user-ordered ids come first (duplicates and unknown ids are ignored);
/// built-ins missing from the saved order are appended in default order so new
/// mirrors appear without discarding the user's arrangement.
pub fn resolve_order(order: &[String]) -> Vec<Mirror> {
    let mut resolved = Vec::with_capacity(BUILTIN.len());
    for id in order {
        if let Some(mirror) = BUILTIN.iter().find(|mirror| mirror.id == id.trim())
            && !resolved.contains(mirror)
        {
            resolved.push(*mirror);
        }
    }
    for mirror in &BUILTIN {
        if !resolved.contains(mirror) {
            resolved.push(*mirror);
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_order_and_missing_builtins_are_appended() {
        let default: Vec<String> = builtin().iter().map(|m| m.id.to_owned()).collect();
        assert_eq!(
            resolve_order(&[]),
            BUILTIN.to_vec(),
            "empty order uses the default sequence"
        );
        let custom = vec![
            "unknown".to_owned(),
            "gh-proxy-org".to_owned(),
            "gh-proxy-org".to_owned(),
            "gh-proxy-com".to_owned(),
        ];
        let ids: Vec<&str> = resolve_order(&custom).iter().map(|m| m.id).collect();
        assert_eq!(ids, ["gh-proxy-org", "gh-proxy-com", "ghfast-top"]);
        assert_eq!(resolve_order(&default), BUILTIN.to_vec());
    }

    #[test]
    fn mirrors_wrap_canonical_urls_without_rewriting_them() {
        let canonical = "https://github.com/laynotes/KunTerminal/releases/download/v1.0.8/KunTerminal.zip";
        for mirror in builtin() {
            let wrapped = mirror.url_for(canonical);
            assert!(wrapped.starts_with(&format!("{}/https://github.com/", mirror.base)));
            assert!(wrapped.ends_with(canonical));
            assert!(wrapped.starts_with("https://"));
        }
    }
}
