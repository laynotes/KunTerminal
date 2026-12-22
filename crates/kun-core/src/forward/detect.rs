use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

const MAX_PENDING_BYTES: usize = 4096;
const MAX_LINE_BYTES: usize = 1024;
const HINT_TTL_LINES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedService {
    pub host: String,
    pub port: u16,
    pub url: String,
    pub web: bool,
    pub suggested_name: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum EscapeState {
    #[default]
    Normal,
    Esc,
    Csi,
    Osc {
        esc_seen: bool,
    },
}

#[derive(Default)]
pub struct PortOutputDetector {
    raw_tail: Vec<u8>,
    escape: EscapeState,
    pending: String,
    seen: HashSet<(String, u16)>,
    recent_hint: Option<(&'static str, usize)>,
}

impl PortOutputDetector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<DetectedService> {
        let text = self.decode_clean_text(bytes);
        if text.is_empty() {
            return Vec::new();
        }
        self.pending.push_str(&text);
        if self.pending.len() > MAX_PENDING_BYTES {
            let mut cut = self.pending.len() - MAX_PENDING_BYTES;
            while cut < self.pending.len() && !self.pending.is_char_boundary(cut) {
                cut += 1;
            }
            self.pending.drain(..cut);
        }

        let mut detected = Vec::new();
        while let Some(newline) = self.pending.find('\n') {
            let line = self.pending[..newline].to_owned();
            self.pending.drain(..=newline);
            self.scan_line(&line, &mut detected);
        }
        detected
    }

    pub fn clear(&mut self) {
        self.raw_tail.clear();
        self.escape = EscapeState::Normal;
        self.pending.clear();
        self.seen.clear();
        self.recent_hint = None;
    }

    fn decode_clean_text(&mut self, bytes: &[u8]) -> String {
        let mut combined = std::mem::take(&mut self.raw_tail);
        combined.extend_from_slice(bytes);
        let valid_len = utf8_valid_prefix_len(&combined);
        if valid_len < combined.len() {
            self.raw_tail.extend_from_slice(&combined[valid_len..]);
        }
        let valid = std::str::from_utf8(&combined[..valid_len]).unwrap_or_default();
        let mut out = String::with_capacity(valid.len());
        let mut chars = valid.chars();
        while let Some(ch) = chars.next() {
            match self.escape {
                EscapeState::Normal => match ch {
                    '\x1b' => self.escape = EscapeState::Esc,
                    '\r' | '\n' => out.push('\n'),
                    '\t' => out.push(' '),
                    c if c.is_control() => {}
                    c => out.push(c),
                },
                EscapeState::Esc => match ch {
                    '[' => self.escape = EscapeState::Csi,
                    ']' => self.escape = EscapeState::Osc { esc_seen: false },
                    _ => self.escape = EscapeState::Normal,
                },
                EscapeState::Csi => {
                    if matches!(ch as u32, 0x40..=0x7e) {
                        self.escape = EscapeState::Normal;
                    }
                }
                EscapeState::Osc { esc_seen } => match ch {
                    '\x07' => self.escape = EscapeState::Normal,
                    '\\' if esc_seen => self.escape = EscapeState::Normal,
                    '\x1b' => self.escape = EscapeState::Osc { esc_seen: true },
                    _ => self.escape = EscapeState::Osc { esc_seen: false },
                },
            }
        }
        out
    }

    fn scan_line(&mut self, line: &str, out: &mut Vec<DetectedService>) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let slice = if trimmed.len() > MAX_LINE_BYTES {
            let mut end = MAX_LINE_BYTES;
            while end > 0 && !trimmed.is_char_boundary(end) {
                end -= 1;
            }
            &trimmed[..end]
        } else {
            trimmed
        };
        let lower = slice.to_ascii_lowercase();
        if let Some(hint) = detect_framework_hint(&lower) {
            self.recent_hint = Some((hint, 0));
        } else if let Some((_, age)) = &mut self.recent_hint {
            *age += 1;
            if *age > HINT_TTL_LINES {
                self.recent_hint = None;
            }
        }

        for caps in url_regex().captures_iter(slice) {
            let Some(full) = caps.get(0) else { continue };
            if preceded_by_at(slice, full.start()) {
                continue;
            }
            let Some(scheme) = caps.get(1).map(|m| m.as_str().to_ascii_lowercase()) else {
                continue;
            };
            let Some(raw_host) = caps.get(2).map(|m| m.as_str()) else {
                continue;
            };
            let Some(port) = caps.get(3).and_then(|m| parse_service_port(m.as_str())) else {
                continue;
            };
            let host = normalize_target_host(raw_host);
            let url = format!("{scheme}://{host}:{port}");
            self.record_match(&host, port, url, true, &lower, out);
        }

        if has_listening_context(&lower) {
            for caps in listen_addr_regex().captures_iter(slice) {
                let Some(full) = caps.get(0) else { continue };
                if preceded_by_at(slice, full.start()) {
                    continue;
                }
                let Some(raw_host) = caps.get(1).map(|m| m.as_str()) else {
                    continue;
                };
                let Some(port) = caps.get(2).and_then(|m| parse_service_port(m.as_str())) else {
                    continue;
                };
                let host = normalize_target_host(raw_host);
                let web = is_common_web_port(port);
                let url = if web {
                    let scheme = if port == 443 { "https" } else { "http" };
                    format!("{scheme}://{host}:{port}")
                } else {
                    format!("{host}:{port}")
                };
                self.record_match(&host, port, url, web, &lower, out);
            }
        }
    }

    fn record_match(
        &mut self,
        host: &str,
        port: u16,
        url: String,
        web: bool,
        lower_line: &str,
        out: &mut Vec<DetectedService>,
    ) {
        let key = (host.to_owned(), port);
        if !self.seen.insert(key) {
            return;
        }
        let suggested_name = suggest_service_name(port, lower_line, self.recent_hint);
        self.recent_hint = None;
        out.push(DetectedService {
            host: host.to_owned(),
            port,
            url,
            web,
            suggested_name,
        });
    }
}

fn utf8_valid_prefix_len(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Ok(_) => bytes.len(),
        Err(err) => {
            if err.error_len().is_none() {
                err.valid_up_to()
            } else {
                bytes.len()
            }
        }
    }
}

fn preceded_by_at(text: &str, start: usize) -> bool {
    text[..start].ends_with('@')
}

fn parse_service_port(raw: &str) -> Option<u16> {
    let port: u16 = raw.parse().ok()?;
    (port >= 80 && port != 22).then_some(port)
}

fn normalize_target_host(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "0.0.0.0" | "localhost" | "[::1]" | "[::]" => "127.0.0.1".to_owned(),
        _ => lower,
    }
}

fn is_common_web_port(port: u16) -> bool {
    matches!(port, 80 | 443 | 3000..=3099 | 4000..=4999 | 5000..=5999 | 8000..=8999)
}

fn has_listening_context(lower: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "listening",
        "running",
        "serving",
        "started",
        "bound",
        "local:",
        "address:",
        "ready on",
        "ready in",
        "available at",
        "server",
        "监听",
        "启动于",
        "访问地址",
    ];
    KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn detect_framework_hint(lower: &str) -> Option<&'static str> {
    const HINTS: &[(&str, &str)] = &[
        ("vite", "Vite dev"),
        ("next.js", "Next.js"),
        ("next ", "Next.js"),
        ("nuxt", "Nuxt"),
        ("webpack", "Webpack"),
        ("astro", "Astro"),
        ("storybook", "Storybook"),
        ("grafana", "Grafana"),
        ("fastapi", "FastAPI"),
        ("uvicorn", "Uvicorn"),
        ("flask", "Flask"),
        ("django", "Django"),
        ("jupyter", "Jupyter"),
        ("mysql", "MySQL"),
        ("postgres", "PostgreSQL"),
        ("redis", "Redis"),
        ("mongodb", "MongoDB"),
    ];
    HINTS
        .iter()
        .find(|(needle, _)| lower.contains(needle))
        .map(|(_, label)| *label)
}

fn suggest_service_name(
    port: u16,
    lower_line: &str,
    recent_hint: Option<(&'static str, usize)>,
) -> String {
    if let Some(hint) = detect_framework_hint(lower_line) {
        return hint.to_owned();
    }
    match port {
        3306 => "MySQL".to_owned(),
        5432 => "PostgreSQL".to_owned(),
        6379 => "Redis".to_owned(),
        27017 => "MongoDB".to_owned(),
        5173 => "Vite dev".to_owned(),
        9000 => "MinIO / PHP-FPM".to_owned(),
        _ => {
            if let Some((hint, _)) = recent_hint {
                hint.to_owned()
            } else {
                format!("服务 :{port}")
            }
        }
    }
}

fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(https?)://(127\.0\.0\.1|localhost|0\.0\.0\.0|\[::1\]|\[::\]):(\d{2,5})(?:/[^\s\)\]\x22']*)?",
        )
        .expect("valid URL regex")
    })
}

fn listen_addr_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(127\.0\.0\.1|localhost|0\.0\.0\.0|\[::1\]|\[::\]):(\d{2,5})(?:\b|$)")
            .expect("valid listen addr regex")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_ansi_vite_output_and_deduplicates_seen_ports() {
        let mut detector = PortOutputDetector::new();
        let sample = b"Last login: Wed Dec 16 16:43:12 2025 from 10.0.0.2\r\n\
            \x1b[32m> vite\x1b[0m\r\n\
            \x1b[32;1mVITE\x1b[0m v6.0.3  ready in 312 ms\r\n\
            \x1b[32m\xe2\x9e\x9c\x1b[0m  Local:   \x1b[34mhttp://127.0.0.1:3000/\x1b[0m\r\n";

        let found = detector.feed(sample);
        assert_eq!(
            found,
            vec![DetectedService {
                host: "127.0.0.1".into(),
                port: 3000,
                url: "http://127.0.0.1:3000".into(),
                web: true,
                suggested_name: "Vite dev".into(),
            }]
        );

        let again = detector.feed(b"Local: http://127.0.0.1:3000/\n");
        assert!(again.is_empty());
    }

    #[test]
    fn detects_listening_host_ports_and_splits_across_chunks() {
        let mut detector = PortOutputDetector::new();
        assert!(
            detector
                .feed(b"INFO:     Uvicorn running on http://0.0.0.0:80")
                .is_empty()
        );
        let found = detector.feed(b"00 (Press CTRL+C to quit)\r\n");
        assert_eq!(
            found,
            vec![DetectedService {
                host: "127.0.0.1".into(),
                port: 8000,
                url: "http://127.0.0.1:8000".into(),
                web: true,
                suggested_name: "Uvicorn".into(),
            }]
        );

        let tcp = detector.feed(b"Redis Server listening at localhost:6379\n");
        assert_eq!(
            tcp,
            vec![DetectedService {
                host: "127.0.0.1".into(),
                port: 6379,
                url: "127.0.0.1:6379".into(),
                web: false,
                suggested_name: "Redis".into(),
            }]
        );
    }

    #[test]
    fn ignores_ssh_endpoints_timestamps_and_external_urls() {
        let mut detector = PortOutputDetector::new();
        let noise = b"Last login: 16:43:12 from 10.0.0.2\r\n\
            Connecting root@127.0.0.1:22\r\n\
            See https://github.com:443/laynotes/KunTerminal\r\n\
            Random mention localhost:3000 without context\r\n";
        assert!(detector.feed(noise).is_empty());
    }
}
