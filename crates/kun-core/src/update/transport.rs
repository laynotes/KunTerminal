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
const INVALID_RANGE: &str = "更新服务器不支持从当前位置续传。";
pub(super) const INTERRUPTED: &str = "更新下载中断，请稍后重试。";
const TOO_LARGE: &str = "GitHub 返回文件超过大小限制。";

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
pub(super) enum Access<'a> {
    GitHub,
    Mirror(&'a Mirror),
}

impl<'a> Access<'a> {
    pub(super) fn mirror(mirror: &'a Mirror) -> Self {
        Self::Mirror(mirror)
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
    /// A range request was rejected or cannot safely extend the prefix.
    Restart(String),
    /// Protocol, permission or validation failure; fallback would mask it.
    Stop(String),
}

fn allowed(uri: &Uri, access: Access<'_>) -> bool {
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
    let Access::Mirror(mirror) = access else {
        return false;
    };
    if !authority.eq_ignore_ascii_case(&mirror.host) {
        return false;
    }
    let Some(forwarded) = path.strip_prefix(mirror.path.as_ref()) else {
        return false;
    };
    if mirror.is_custom()
        && (forwarded.split('/').any(|part| matches!(part, "." | ".."))
            || forwarded.contains(['%', '\\']))
    {
        return false;
    }
    MIRROR_PATHS
        .iter()
        .any(|prefix| forwarded.starts_with(prefix))
}

fn redirect(source: &Uri, location: &str, access: Access<'_>) -> Result<Uri, Failure> {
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
        access: Access<'_>,
        idle: Duration,
        offset: u64,
    ) -> Result<Response<Incoming>, Failure> {
        if !allowed(&uri, access) {
            return Err(Failure::Stop(UNSAFE_URL.into()));
        }
        let request = get_request(uri.clone(), offset)?;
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
        access: Access<'_>,
        limit: u64,
        idle: Duration,
        progress: impl Fn(u64),
    ) -> Result<Option<Vec<u8>>, Failure> {
        let uri = url
            .parse::<Uri>()
            .map_err(|_| Failure::Stop(UNSAFE_URL.into()))?;
        fetch(uri, access, limit, idle, &progress, |target| {
            self.request(target, access, idle, 0)
        })
        .await
    }

    /// Fetch one response, keeping an interrupted package in caller-owned
    /// memory. The caller must authenticate the complete file before use.
    pub(super) async fn get_package(
        &self,
        url: &str,
        access: Access<'_>,
        size: u64,
        idle: Duration,
        bytes: &mut Vec<u8>,
        progress: impl Fn(u64),
    ) -> Result<bool, Failure> {
        let uri = url
            .parse::<Uri>()
            .map_err(|_| Failure::Stop(UNSAFE_URL.into()))?;
        fetch_package(
            uri,
            access,
            size,
            idle,
            bytes,
            progress,
            |target, offset| self.request(target, access, idle, offset),
        )
        .await
    }
}

fn get_request(uri: Uri, offset: u64) -> Result<Request<Empty<Bytes>>, Failure> {
    let mut request = Request::get(uri)
        .header(header::USER_AGENT, "KunTerminal-Updater")
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CACHE_CONTROL, "no-cache");
    if offset > 0 {
        request = request.header(header::RANGE, format!("bytes={offset}-"));
    }
    request
        .body(Empty::new())
        .map_err(|_| Failure::Stop(UNSAFE_URL.into()))
}

async fn fetch_response<B, F>(
    mut uri: Uri,
    access: Access<'_>,
    offset: u64,
    request: impl Fn(Uri, u64) -> F,
) -> Result<Option<Response<B>>, Failure>
where
    F: Future<Output = Result<Response<B>, Failure>>,
{
    for hop in 0..=MAX_REDIRECTS {
        let response = request(uri.clone(), offset).await?;
        match response.status() {
            StatusCode::OK => return Ok(Some(response)),
            StatusCode::PARTIAL_CONTENT if offset > 0 => return Ok(Some(response)),
            StatusCode::RANGE_NOT_SATISFIABLE if offset > 0 => {
                return Err(Failure::Restart(INVALID_RANGE.into()));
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

async fn fetch<B, F>(
    uri: Uri,
    access: Access<'_>,
    limit: u64,
    idle: Duration,
    progress: impl Fn(u64),
    request: impl Fn(Uri) -> F,
) -> Result<Option<Vec<u8>>, Failure>
where
    B: Body<Data = Bytes> + Unpin,
    F: Future<Output = Result<Response<B>, Failure>>,
{
    let Some(response) = fetch_response(uri, access, 0, |target, _| request(target)).await? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    read_body(response.into_body(), 0..limit, idle, &mut bytes, &progress).await?;
    progress(bytes.len() as u64);
    Ok(Some(bytes))
}

// A server may cap an open-ended range. Accept only a contiguous segment
// starting at the requested byte and reporting the signed total size.
fn partial_end(headers: &hyper::HeaderMap, offset: u64, size: u64) -> Option<u64> {
    fn decimal(text: &str) -> Option<u64> {
        if !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    }
    let mut ranges = headers.get_all(header::CONTENT_RANGE).iter();
    let (unit, range) = ranges.next()?.to_str().ok()?.split_once(' ')?;
    if ranges.next().is_some() || !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (range, total) = range.split_once('/')?;
    let (first, last) = range.split_once('-')?;
    let last = decimal(last)?;
    if decimal(first)? != offset || last < offset || last >= size || decimal(total)? != size {
        return None;
    }
    let end = last + 1;
    let mut lengths = headers.get_all(header::CONTENT_LENGTH).iter();
    if let Some(length) = lengths.next()
        && (lengths.next().is_some() || decimal(length.to_str().ok()?)? != end - offset)
    {
        return None;
    }
    Some(end)
}

async fn fetch_package<B, F>(
    uri: Uri,
    access: Access<'_>,
    size: u64,
    idle: Duration,
    bytes: &mut Vec<u8>,
    progress: impl Fn(u64),
    request: impl Fn(Uri, u64) -> F,
) -> Result<bool, Failure>
where
    B: Body<Data = Bytes> + Unpin,
    F: Future<Output = Result<Response<B>, Failure>>,
{
    let offset = bytes.len() as u64;
    if size > super::PACKAGE_LIMIT || offset >= size {
        return Err(Failure::Stop(TOO_LARGE.into()));
    }
    let Some(response) = fetch_response(uri, access, offset, request).await? else {
        return Ok(false);
    };
    let headers = response.headers();
    if headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err(Failure::Stop("GitHub 更新请求失败。".into()));
    }
    let range = if response.status() == StatusCode::PARTIAL_CONTENT {
        let end = partial_end(headers, offset, size)
            .ok_or_else(|| Failure::Restart(INVALID_RANGE.into()))?;
        offset..end
    } else {
        // A server ignoring Range sends a fresh, complete representation.
        if headers.contains_key(header::CONTENT_RANGE) {
            return Err(Failure::Restart(INVALID_RANGE.into()));
        }
        0..size
    };
    let expected = range.end;
    let result = read_body(response.into_body(), range, idle, bytes, &progress).await;
    progress(bytes.len() as u64);
    if result? < expected {
        return Err(Failure::Retry(INTERRUPTED.into()));
    }
    Ok(true)
}

async fn read_body(
    mut body: impl Body<Data = Bytes> + Unpin,
    range: std::ops::Range<u64>,
    idle: Duration,
    bytes: &mut Vec<u8>,
    progress: impl Fn(u64),
) -> Result<u64, Failure> {
    let oversized = || {
        if range.start > 0 {
            Failure::Restart(INVALID_RANGE.into())
        } else {
            Failure::Stop(TOO_LARGE.into())
        }
    };
    if body.size_hint().lower() > range.end - range.start {
        return Err(oversized());
    }
    let mut cursor = range.start as usize;
    let mut last = Instant::now();
    while let Some(frame) = timeout(idle, body.frame())
        .await
        .map_err(|_| Failure::Retry(TIMEOUT.into()))?
    {
        let frame = frame.map_err(|_| Failure::Retry(INTERRUPTED.into()))?;
        if let Some(data) = frame.data_ref()
            && !data.is_empty()
        {
            if data.len() as u64 > range.end - cursor as u64 {
                bytes.truncate(range.start as usize);
                return Err(oversized());
            }
            if cursor == 0 && !bytes.is_empty() {
                progress(0);
            }
            // On a full 200 response, preserve a longer interrupted prefix
            // only as long as every byte read so far is identical.
            let overlap = data.len().min(bytes.len() - cursor);
            let tail = if bytes[cursor..cursor + overlap] == data[..overlap] {
                &data[overlap..]
            } else {
                bytes.truncate(cursor);
                &data[..]
            };
            bytes
                .try_reserve(tail.len())
                .map_err(|_| Failure::Stop("更新文件过大，内存不足。".into()))?;
            bytes.extend_from_slice(tail);
            cursor += data.len();
            if last.elapsed() >= Duration::from_millis(100) {
                progress(cursor as u64);
                last = Instant::now();
            }
        }
    }
    Ok(cursor as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::Full;
    use hyper::body::Frame;
    use std::cell::{Cell, RefCell};
    use std::future::ready;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    const ORIGIN: &str =
        "https://github.com/laynotes/KunTerminal/releases/latest/download/latest.json";
    const IDLE: Duration = Duration::from_secs(5);

    #[derive(Clone)]
    struct Interrupted {
        first: Option<Bytes>,
        stall: bool,
    }

    impl Body for Interrupted {
        type Data = Bytes;
        type Error = ();

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, ()>>> {
            match self.first.take() {
                Some(bytes) => Poll::Ready(Some(Ok(Frame::data(bytes)))),
                None if self.stall => Poll::Pending,
                None => Poll::Ready(Some(Err(()))),
            }
        }
    }

    #[tokio::test]
    async fn interrupted_package_resumes_after_redirect_without_repeating_the_first_third() {
        for stall in [false, true] {
            let mut bytes = Vec::new();
            let result = fetch_package(
                Uri::from_static(ORIGIN),
                Access::GitHub,
                9,
                Duration::from_millis(5),
                &mut bytes,
                |_| {},
                |uri, offset| {
                    let request = get_request(uri, offset).unwrap();
                    assert!(!request.headers().contains_key(header::RANGE));
                    ready(Ok(Response::new(Interrupted {
                        first: Some(Bytes::from_static(b"abc")),
                        stall,
                    })))
                },
            )
            .await;
            let reason = if stall { TIMEOUT } else { INTERRUPTED };
            assert!(matches!(result, Err(Failure::Retry(text)) if text == reason));
            assert_eq!(bytes, b"abc");
            let hops = Cell::new(0);
            let complete = fetch_package(
                Uri::from_static(ORIGIN),
                Access::GitHub,
                9,
                IDLE,
                &mut bytes,
                |_| {},
                |uri, offset| {
                    let request = get_request(uri, offset).unwrap();
                    assert_eq!(request.headers()[header::RANGE], "bytes=3-");
                    assert_eq!(request.headers()[header::ACCEPT_ENCODING], "identity");
                    hops.set(hops.get() + 1);
                    let response = if hops.get() == 1 {
                        Response::builder()
                            .status(302)
                            .header(
                                header::LOCATION,
                                "https://release-assets.githubusercontent.com/id",
                            )
                            .body(Full::new(Bytes::new()))
                    } else {
                        assert_eq!(
                            request.uri().host(),
                            Some("release-assets.githubusercontent.com")
                        );
                        Response::builder()
                            .status(206)
                            .header(header::CONTENT_RANGE, "bytes 3-8/9")
                            .header(header::CONTENT_LENGTH, "6")
                            .body(Full::new(Bytes::from_static(b"defghi")))
                    };
                    ready(Ok(response.unwrap()))
                },
            )
            .await
            .unwrap();
            assert!(complete);
            assert_eq!(hops.get(), 2);
            assert_eq!(bytes, b"abcdefghi");
        }
    }

    async fn package(
        bytes: &mut Vec<u8>,
        response: Response<impl Body<Data = Bytes> + Clone + Unpin>,
    ) -> Result<bool, Failure> {
        fetch_package(
            Uri::from_static(ORIGIN),
            Access::GitHub,
            9,
            IDLE,
            bytes,
            |_| {},
            |_, _| ready(Ok(response.clone())),
        )
        .await
    }

    #[tokio::test]
    async fn short_eof_keeps_bytes_and_a_capped_range_can_be_continued() {
        let mut bytes = Vec::new();
        let first = Response::new(Full::new(Bytes::from_static(b"abc")));
        assert!(matches!(
            package(&mut bytes, first).await,
            Err(Failure::Retry(_))
        ));
        assert_eq!(bytes, b"abc");
        let partial = |range: &str, data: &'static [u8]| {
            Response::builder()
                .status(206)
                .header(header::CONTENT_RANGE, range)
                .body(Full::new(Bytes::from_static(data)))
                .unwrap()
        };
        assert!(
            package(&mut bytes, partial("bytes 3-5/9", b"def"))
                .await
                .unwrap()
        );
        assert_eq!(bytes, b"abcdef");
        let result = package(&mut bytes, partial("bytes 6-8/9", b"gh")).await;
        assert!(matches!(result, Err(Failure::Retry(_))));
        assert_eq!(bytes, b"abcdefgh");
        assert!(
            package(&mut bytes, partial("bytes 8-8/9", b"i"))
                .await
                .unwrap()
        );
        assert_eq!(bytes, b"abcdefghi");
    }

    #[tokio::test]
    async fn ignored_range_restarts_progress_and_never_appends_the_duplicate_prefix() {
        let mut bytes = b"abc".to_vec();
        let short = Response::new(Full::new(Bytes::from_static(b"ab")));
        assert!(matches!(
            package(&mut bytes, short).await,
            Err(Failure::Retry(_))
        ));
        assert_eq!(bytes, b"abc");
        let progress = RefCell::new(Vec::new());
        let complete = fetch_package(
            Uri::from_static(ORIGIN),
            Access::GitHub,
            9,
            IDLE,
            &mut bytes,
            |n| progress.borrow_mut().push(n),
            |_, _| {
                ready(Ok(Response::new(Full::new(Bytes::from_static(
                    b"XYZ123456",
                )))))
            },
        )
        .await
        .unwrap();
        assert!(complete);
        assert_eq!(bytes, b"XYZ123456");
        assert_eq!(progress.borrow().first(), Some(&0));
        assert_eq!(progress.borrow().last(), Some(&9));
    }

    #[tokio::test]
    async fn invalid_resume_responses_do_not_extend_the_prefix() {
        let mut bytes = b"abc".to_vec();
        let range = |value: &str| {
            Response::builder()
                .status(206)
                .header(header::CONTENT_RANGE, value)
        };
        for builder in [
            Response::builder().status(416),
            Response::builder().status(206),
            Response::builder()
                .status(200)
                .header(header::CONTENT_RANGE, "bytes 3-5/9"),
            range("bytes 3-5/9").header(header::CONTENT_RANGE, "bytes 3-5/9"),
            range("bytes 3-5/9").header(header::CONTENT_LENGTH, "2"),
            range("bytes 3-4/9"), // body exceeds the advertised range
            range("bytes 3-5/10"),
            range("bytes 3-5/*"),
            range("items 3-5/9"),
            range("bytes +3-5/9"),
            range("bytes 2-5/9"),
            range("bytes 4-5/9"),
            range("bytes 3-2/9"),
            range("bytes 3-9/9"),
        ] {
            let response = builder.body(Full::new(Bytes::from_static(b"def"))).unwrap();
            assert!(matches!(
                package(&mut bytes, response).await,
                Err(Failure::Restart(_))
            ));
            assert_eq!(bytes, b"abc");
        }
        // A chunked response has no useful size hint. Enforce the same
        // boundary while reading, before appending any overflowing frame.
        let streamed = range("bytes 3-4/9")
            .body(Interrupted {
                first: Some(Bytes::from_static(b"def")),
                stall: false,
            })
            .unwrap();
        assert!(matches!(
            package(&mut bytes, streamed).await,
            Err(Failure::Restart(_))
        ));
        let compressed = range("bytes 3-5/9")
            .header(header::CONTENT_ENCODING, "gzip")
            .body(Full::new(Bytes::from_static(b"def")))
            .unwrap();
        assert!(matches!(
            package(&mut bytes, compressed).await,
            Err(Failure::Stop(_))
        ));
        let missing = Response::builder()
            .status(404)
            .body(Full::new(Bytes::new()))
            .unwrap();
        assert!(!package(&mut bytes, missing).await.unwrap());
        let oversized = Response::new(Full::new(Bytes::from_static(b"0123456789")));
        assert!(matches!(
            package(&mut bytes, oversized).await,
            Err(Failure::Stop(_))
        ));
        assert_eq!(bytes, b"abc");
    }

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
        assert!(matches!(simulate(401).await, Err(Failure::Stop(text)) if text.contains("权限")));
        assert!(matches!(simulate(503).await, Err(Failure::Retry(_))));
        assert!(matches!(simulate(429).await, Err(Failure::Retry(_))));
        assert!(matches!(simulate(302).await, Err(Failure::Stop(text)) if text.contains("重定向")));
        assert!(matches!(simulate(200).await, Err(Failure::Stop(text)) if text.contains("大小")));
    }

    #[test]
    fn custom_mirror_redirects_are_scoped_to_the_configured_prefix() {
        let mirror = Mirror::custom("https://proxy.example:8443/gh/").unwrap();
        let access = Access::mirror(&mirror);
        let source = mirror.url_for(ORIGIN).parse::<Uri>().unwrap();
        assert!(allowed(&source, access));
        assert!(!allowed(&source, Access::GitHub));
        for location in [
            ORIGIN,
            "/gh/https://github.com/laynotes/KunTerminal/releases/download/v1.0.12/latest.json",
            "/gh/https://release-assets.githubusercontent.com/id?token=signed%2Fquery",
            "https://release-assets.githubusercontent.com/id?token=signed%2Fquery",
        ] {
            assert!(redirect(&source, location, access).is_ok(), "{location}");
        }
        for location in [
            "/gh/",
            "/gh/https://github.com/other/repo/releases/download/v2.1.0/Test.zip",
            "/gh/https://github.com/laynotes/KunTerminal/releases/../../other",
            "/gh/https://github.com/laynotes/KunTerminal/releases/%2e%2e/other",
            "/https://github.com/laynotes/KunTerminal/releases/latest/download/latest.json",
            "/gh2/https://github.com/laynotes/KunTerminal/releases/latest/download/latest.json",
            "http://proxy.example:8443/gh/https://release-assets.githubusercontent.com/id",
            "https://proxy.example/gh/https://release-assets.githubusercontent.com/id",
            "https://other.example:8443/gh/https://release-assets.githubusercontent.com/id",
            "https://gh-proxy.com/https://release-assets.githubusercontent.com/id",
        ] {
            assert!(
                matches!(redirect(&source, location, access), Err(Failure::Stop(_))),
                "{location}"
            );
        }
    }

    #[test]
    fn mirror_access_only_allows_its_own_prefixed_paths_and_github_assets() {
        let mirror = &super::super::mirrors::builtin()[0];
        let access = Access::mirror(mirror);
        let ok = [
            format!(
                "{}/https://github.com/laynotes/KunTerminal/releases/download/v2.1.0/Test.zip",
                mirror.base
            ),
            format!(
                "https://{}/https://release-assets.githubusercontent.com/github-production-release-asset/some%20file?token=x",
                mirror.host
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
            "https://ghproxy.io/https://release-assets.githubusercontent.com/id",
            "https://gh-proxy.com@evil.invalid/https://github.com/laynotes/KunTerminal/releases/download/v2.1.0/Test.zip",
        ];
        for url in bad {
            assert!(!allowed(&url.parse().unwrap(), access), "{url}");
            assert!(!allowed(&url.parse().unwrap(), Access::GitHub), "{url}");
        }
    }
}
