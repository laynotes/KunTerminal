//! Small, bounded GitHub Releases transport. Never log redirected URLs
//! (GitHub includes short-lived download credentials in their query string).
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Empty};
use hyper::body::{Body, Bytes, Incoming};
use hyper::{Request, Response, StatusCode, Uri, header};
use hyper_rustls::{ConfigBuilderExt, HttpsConnector};
use hyper_util::client::legacy::{
    Client as HttpClient,
    connect::{HttpConnector, proxy::Tunnel},
};
use hyper_util::client::proxy::matcher::Matcher;
use hyper_util::rt::TokioExecutor;
use tokio::time::timeout;

use super::mirrors::Mirror;

const MAX_REDIRECTS: usize = 5;
pub(super) const TIMEOUT: &str = "连接 GitHub 超时，请检查网络或代理。";
const UNSAFE_URL: &str = "GitHub 更新重定向地址不受信任。";

const GITHUB_RELEASE_PATH: &str = "/laynotes/KunTerminal/releases/";
const ASSET_HOSTS: [&str; 3] = [
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
    "github-releases.githubusercontent.com",
];
/// Prefixed paths a mirror may serve; mirrors only forward these GitHub URLs.
const MIRROR_PATHS: [&str; 3] = [
    "/https://github.com/laynotes/KunTerminal/releases/",
    "/https://release-assets.githubusercontent.com/",
    "/https://objects.githubusercontent.com/",
];

pub(super) fn run<T>(
    limit: Duration,
    future: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "无法启动更新任务。")?;
    let result = runtime.block_on(async { timeout(limit, future).await });
    // A platform DNS resolver can outlive cancellation or the overall timeout.
    runtime.shutdown_background();
    result.map_err(|_| TIMEOUT)?
}

#[cfg(target_os = "macos")]
fn mac_proxy() -> Option<String> {
    use system_configuration::{
        core_foundation::{number::CFNumber, string::CFString},
        dynamic_store::SCDynamicStoreBuilder,
    };
    let proxies = SCDynamicStoreBuilder::new("KunTerminal update")
        .build()
        .get_proxies()?;
    let number = |k: &str| {
        proxies
            .find(&CFString::new(k))?
            .downcast::<CFNumber>()?
            .to_i32()
    };
    if number("HTTPSEnable")? != 1 {
        return None;
    }
    let host = proxies
        .find(&CFString::new("HTTPSProxy"))?
        .downcast::<CFString>()?
        .to_string();
    let port = u16::try_from(number("HTTPSPort")?).ok()?;
    Some(format!("http://{host}:{port}"))
}

fn proxy_matcher() -> Matcher {
    #[cfg(target_os = "macos")]
    if ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
        && let Some(proxy) = mac_proxy()
    {
        let no = std::env::var("NO_PROXY")
            .or_else(|_| std::env::var("no_proxy"))
            .unwrap_or_default();
        return Matcher::builder().https(proxy).no(no).build();
    }
    Matcher::from_env()
}

/// Which origins the current attempt may contact and redirect to.
#[derive(Clone, Copy, Debug)]
pub(super) enum Access {
    GitHub,
    Mirror {
        host: &'static str,
        aliases: &'static [&'static str],
    },
}

impl Access {
    pub(super) fn mirror(mirror: &Mirror) -> Self {
        Self::Mirror {
            host: mirror.host,
            aliases: mirror.redirect_hosts,
        }
    }
}

pub(super) struct Client {
    tls: Arc<rustls::ClientConfig>,
    proxies: Matcher,
}

#[derive(Debug)]
pub(super) enum Failure {
    /// Transient transport failure; trying the next mirror is safe.
    Retry(String),
    /// Protocol, permission or validation failure; fallback would mask it.
    Stop(String),
}

fn allowed(uri: &Uri, access: Access) -> bool {
    if uri.scheme_str() != Some("https") {
        return false;
    }
    let Some(authority) = uri.authority().map(|a| a.as_str()) else {
        return false;
    };
    let path = uri.path();
    if authority == "github.com" {
        return path.starts_with(GITHUB_RELEASE_PATH);
    }
    if ASSET_HOSTS.contains(&authority) {
        return true;
    }
    let Access::Mirror { host, aliases } = access else {
        return false;
    };
    if authority == host || aliases.contains(&authority) {
        return MIRROR_PATHS.iter().any(|prefix| path.starts_with(prefix));
    }
    false
}

fn redirect(source: &Uri, location: &str, access: Access) -> Result<Uri, Failure> {
    // GitHub sometimes sends a root-relative Location for the first hop.
    let target = if location.starts_with('/') && !location.starts_with("//") {
        Uri::builder()
            .scheme("https")
            .authority(
                source
                    .authority()
                    .ok_or_else(|| Failure::Stop(UNSAFE_URL.into()))?
                    .clone(),
            )
            .path_and_query(location)
            .build()
            .map_err(|_| Failure::Stop(UNSAFE_URL.into()))?
    } else {
        location
            .parse::<Uri>()
            .map_err(|_| Failure::Stop(UNSAFE_URL.into()))?
    };
    if !allowed(&target, access) {
        return Err(Failure::Stop(UNSAFE_URL.into()));
    }
    Ok(target)
}

impl Client {
    pub(super) fn new() -> Result<Self, String> {
        let tls = rustls::ClientConfig::builder()
            .with_native_roots()
            .map_err(|_| "无法加载系统证书。")?
            .with_no_client_auth();
        Ok(Self {
            tls: Arc::new(tls),
            proxies: proxy_matcher(),
        })
    }

    async fn request(
        &self,
        uri: Uri,
        access: Access,
        idle: Duration,
    ) -> Result<Response<Incoming>, Failure> {
        if !allowed(&uri, access) {
            return Err(Failure::Stop(UNSAFE_URL.into()));
        }
        let request = Request::get(uri.clone())
            .header(header::USER_AGENT, "KunTerminal-Updater")
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Empty::<Bytes>::new())
            .map_err(|_| Failure::Stop(UNSAFE_URL.into()))?;
        let mut http = HttpConnector::new();
        http.enforce_http(false);
        let connector = HttpsConnector::from((http, self.tls.clone()));
        let builder = HttpClient::builder(TokioExecutor::new());
        let future = if let Some(proxy) = self.proxies.intercept(&uri) {
            if !matches!(proxy.uri().scheme_str(), Some("http" | "https")) {
                return Err(Failure::Stop("在线更新仅支持 HTTP 或 HTTPS 代理。".into()));
            }
            let mut tunnel = Tunnel::new(proxy.uri().clone(), connector);
            if let Some(header) = proxy.basic_auth() {
                tunnel = tunnel.with_auth(header.clone());
            }
            // The proxy sees a CONNECT for the target. Verify the inner TLS
            // connection to GitHub independently of the proxy's transport.
            let connector = HttpsConnector::from((tunnel, self.tls.clone()));
            builder.build(connector).request(request)
        } else {
            builder.build(connector).request(request)
        };
        timeout(idle, future)
            .await
            .map_err(|_| Failure::Retry(TIMEOUT.into()))?
            .map_err(|_| Failure::Retry("无法连接 GitHub，请检查网络、系统证书或代理。".into()))
    }

    /// One attempt for one URL; retries and mirror fallback are decided by the
    /// caller so a stalled candidate consumes a single bounded budget.
    pub(super) async fn get(
        &self,
        url: &str,
        access: Access,
        limit: u64,
        idle: Duration,
        progress: impl Fn(u64),
    ) -> Result<Option<Vec<u8>>, Failure> {
        let uri = url
            .parse::<Uri>()
            .map_err(|_| Failure::Stop(UNSAFE_URL.into()))?;
        fetch(uri, access, limit, idle, &progress, |target| {
            self.request(target, access, idle)
        })
        .await
    }
}

async fn fetch<B, F>(
    mut uri: Uri,
    access: Access,
    limit: u64,
    idle: Duration,
    progress: impl Fn(u64),
    request: impl Fn(Uri) -> F,
) -> Result<Option<Vec<u8>>, Failure>
where
    B: Body<Data = Bytes> + Unpin,
    F: Future<Output = Result<Response<B>, Failure>>,
{
    for hop in 0..=MAX_REDIRECTS {
        let response = request(uri.clone()).await?;
        match response.status() {
            StatusCode::OK => {
                return read_body(response.into_body(), limit, idle, progress)
                    .await
                    .map(Some);
            }
            StatusCode::NOT_FOUND if hop == 0 => return Ok(None),
            StatusCode::NOT_FOUND => {
                return Err(Failure::Stop("GitHub 发布文件不存在，请稍后再试。".into()));
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(Failure::Stop(
                    "GitHub 拒绝了访问请求，请检查网络或访问权限。".into(),
                ));
            }
            StatusCode::TOO_MANY_REQUESTS => {
                return Err(Failure::Retry("GitHub 请求过于频繁，请稍后再试。".into()));
            }
            StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT => {
                let location = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| Failure::Stop(UNSAFE_URL.into()))?;
                uri = redirect(&uri, location, access)?;
            }
            status if status.is_server_error() || status == StatusCode::REQUEST_TIMEOUT => {
                return Err(Failure::Retry("GitHub 暂时不可用，请稍后再试。".into()));
            }
            _ => return Err(Failure::Stop("GitHub 更新请求失败。".into())),
        }
    }
    Err(Failure::Stop("GitHub 更新重定向次数过多。".into()))
}

async fn read_body(
    mut body: impl Body<Data = Bytes> + Unpin,
    limit: u64,
    idle: Duration,
    progress: impl Fn(u64),
) -> Result<Vec<u8>, Failure> {
    const TOO_LARGE: &str = "GitHub 返回文件超过大小限制。";
    if body.size_hint().lower() > limit {
        return Err(Failure::Stop(TOO_LARGE.into()));
    }
    let mut bytes = Vec::new();
    let mut last = Instant::now();
    while let Some(frame) = timeout(idle, body.frame())
        .await
        .map_err(|_| Failure::Retry(TIMEOUT.into()))?
    {
        let frame = frame.map_err(|_| Failure::Retry("更新下载中断，请稍后重试。".into()))?;
        if let Some(data) = frame.data_ref() {
            if (bytes.len() + data.len()) as u64 > limit {
                return Err(Failure::Stop(TOO_LARGE.into()));
            }
            bytes
                .try_reserve(data.len())
                .map_err(|_| Failure::Stop("更新文件过大，内存不足。".into()))?;
            bytes.extend_from_slice(data);
            if last.elapsed() >= Duration::from_millis(100) {
                progress(bytes.len() as u64);
                last = Instant::now();
            }
        }
    }
    progress(bytes.len() as u64);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::Full;
    use std::cell::Cell;
    use std::future::ready;
    const ORIGIN: &str =
        "https://github.com/laynotes/KunTerminal/releases/latest/download/latest.json";
    const IDLE: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn github_redirects_are_checked_before_the_next_request() {
        let origin = Uri::from_static(ORIGIN);
        for url in [
            "http://github.com/laynotes/KunTerminal/releases/latest",
            "https://github.com/other/repo",
            "https://github.com:8443/laynotes/KunTerminal/releases/latest",
            "https://github.com@evil.invalid/laynotes/KunTerminal/releases/latest",
            "//evil.invalid",
            "https://release-assets.githubusercontent.com.example.invalid/link",
            "https://localhost/latest.json",
        ] {
            let requests = Cell::new(0);
            let result = fetch(
                origin.clone(),
                Access::GitHub,
                100,
                IDLE,
                |_| {},
                |_| {
                    requests.set(requests.get() + 1);
                    ready(Ok(Response::builder()
                        .status(302)
                        .header(header::LOCATION, url)
                        .body(Full::new(Bytes::new()))
                        .unwrap()))
                },
            )
            .await;
            assert!(result.is_err());
            assert_eq!(requests.get(), 1);
        }
        let requests = Cell::new(0);
        let progress = Cell::new(0);
        let response = fetch(
            origin,
            Access::GitHub,
            5,
            IDLE,
            |size| progress.set(size),
            |target| {
                let hop = requests.get();
                requests.set(hop + 1);
                let response = Response::builder();
                let response = match hop {
                    0 => response.status(302).header(
                        header::LOCATION,
                        "/laynotes/KunTerminal/releases/download/v1.0.3/latest.json",
                    ),
                    1 => response.status(302).header(
                        header::LOCATION,
                        "https://release-assets.githubusercontent.com/github-production-release-asset/id?token=example",
                    ),
                    _ => {
                        assert_eq!(target.host(), Some("release-assets.githubusercontent.com"));
                        response.status(200)
                    }
                };
                ready(Ok(response
                    .body(Full::new(Bytes::from_static(b"hello")))
                    .unwrap()))
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response, b"hello");
        assert_eq!(progress.get(), 5);
        assert_eq!(requests.get(), 3);
    }

    #[tokio::test]
    async fn missing_auth_failure_and_oversized_download_are_distinct() {
        async fn simulate(status: u16) -> Result<Option<Vec<u8>>, Failure> {
            fetch(
                Uri::from_static(ORIGIN),
                Access::GitHub,
                1,
                IDLE,
                |_| {},
                |_| {
                    ready(Ok(Response::builder()
                        .status(status)
                        .header(header::LOCATION, ORIGIN)
                        .body(Full::new(Bytes::from_static(b"too big")))
                        .unwrap()))
                },
            )
            .await
        }
        assert!(simulate(404).await.unwrap().is_none());
        assert!(
            matches!(simulate(401).await, Err(Failure::Stop(text)) if text.contains("权限"))
        );
        assert!(matches!(simulate(503).await, Err(Failure::Retry(_))));
        assert!(matches!(simulate(429).await, Err(Failure::Retry(_))));
        assert!(matches!(simulate(302).await, Err(Failure::Stop(text)) if text.contains("重定向")));
        assert!(matches!(simulate(200).await, Err(Failure::Stop(text)) if text.contains("大小")));
    }

    #[test]
    fn mirror_access_only_allows_prefixed_github_paths_and_alias_hosts() {
        let mirror = super::super::mirrors::BUILTIN[1];
        let access = Access::mirror(&mirror);
        let ok = [
            format!(
                "{}/https://github.com/laynotes/KunTerminal/releases/download/v2.1.0/Test.zip",
                mirror.base
            ),
            format!(
                "https://{}/https://github.com/laynotes/KunTerminal/releases/download/v2.1.0/Test.zip",
                mirror.host
            ),
            format!(
                "https://{}/https://release-assets.githubusercontent.com/github-production-release-asset/id?token=x",
                mirror.redirect_hosts[0]
            ),
            "https://release-assets.githubusercontent.com/github-production-release-asset/id?token=x"
                .to_owned(),
        ];
        for url in &ok {
            assert!(allowed(&url.parse().unwrap(), access), "{url}");
        }
        let bad = [
            "http://gh-proxy.com/https://github.com/laynotes/KunTerminal/releases/download/v2.1.0/Test.zip",
            "https://gh-proxy.com/https://github.com/other/repo/releases/download/v2.1.0/Test.zip",
            "https://gh-proxy.com/",
            "https://gh-proxy.com:443/https://github.com/laynotes/KunTerminal/releases/download/v2.1.0/Test.zip",
            "https://gh-proxy.org/https://github.com/laynotes/KunTerminal/releases/download/v2.1.0/Test.zip",
            "https://gh-proxy.com@evil.invalid/https://github.com/laynotes/KunTerminal/releases/download/v2.1.0/Test.zip",
        ];
        for url in bad {
            assert!(!allowed(&url.parse().unwrap(), access), "{url}");
            assert!(!allowed(&url.parse().unwrap(), Access::GitHub), "{url}");
        }
    }
}
