//! Display-only matching. The password handshake always sees the original
//! live bytes, including any control frames in the same packet as the echo.
use super::super::internal_script;
use super::switch_user::{Handshake, valid_su_user};
use kun_terminal::ReplayChunk;

const PREFIX: &[u8] = b"/bin/bash -pc 'set +ax; unset p; ";
const END: &[u8] = br#";X\007'; exit "$1")"#;
const LIMIT: usize = 8192;

impl Handshake {
    pub(super) fn compact_echo(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        if !self.awaiting_reader() {
            return None;
        }
        let mut saved = std::mem::take(&mut self.pending_echo);
        let input = if saved.is_empty() {
            bytes
        } else {
            saved.extend_from_slice(bytes);
            &saved
        };
        let live = (self.echo.trim_start().as_bytes(), self.target.as_str());
        let (display, consumed) = compact(input, input.len(), Some(live));
        self.pending_echo.extend_from_slice(&input[consumed..]);
        display.or_else(|| (!saved.is_empty()).then_some(saved))
    }
}

// A restored pane has no active handshake. Only replace an exact copy of a
// generated command, reconstructed from its recorded account and nonce.
fn replay_target(plain: &[u8]) -> Option<&str> {
    let line = std::str::from_utf8(plain).ok()?;
    let nonce = line.split_once("KunSu;")?.1.split_once('"')?.0;
    let user = line.split_once("/usr/bin/id -u ")?.1.split_once(' ')?.0;
    if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) || !valid_su_user(user) {
        return None;
    }
    let expected = Handshake::script(user, nonce, line.starts_with(internal_script::MARKER));
    (expected.trim_start() == line).then_some(user)
}

pub(in crate::terminal_view) fn compact_replay(chunks: &mut [ReplayChunk]) {
    // Look ahead across recorded resizes, but keep every unrelated byte
    // at its original terminal size. Most replays have just one size.
    if let [only] = chunks {
        if let (Some(display), _) = compact(&only.data, only.data.len(), None) {
            only.data = display;
        }
        return;
    }
    let history: Vec<_> = chunks
        .iter()
        .flat_map(|chunk| chunk.data.iter().copied())
        .collect();
    let (mut offset, mut cursor) = (0, 0);
    for chunk in chunks {
        offset += chunk.data.len();
        if cursor >= offset {
            chunk.data.clear();
            continue;
        }
        let (display, consumed) = compact(&history[cursor..], offset - cursor, None);
        if let Some(display) = display {
            chunk.data = display;
        } else if consumed < chunk.data.len() {
            chunk.data.drain(..chunk.data.len() - consumed);
        }
        cursor += consumed;
    }
}

enum Candidate {
    Partial,
    Other,
    Complete(usize, String),
}

// Only normalize redisplay bytes in a candidate. On any mismatch the caller
// forwards the untouched raw bytes, including colors, prompts and errors.
fn candidate(raw: &[u8], live: Option<(&[u8], &str)>) -> Candidate {
    // Most slashes in replay belong to ordinary paths.
    if let Some(b) = raw.get(1)
        && !matches!(*b, b'b' | b' ' | b'\r' | 0x1b)
    {
        return Candidate::Other;
    }
    let prefix = if raw.starts_with(b":") {
        internal_script::MARKER.as_bytes()
    } else {
        PREFIX
    };
    let expected = live.map_or(prefix, |(line, _)| line);
    let mut plain = Vec::new();
    let mut i = 0;
    while i < raw.len() && i < LIMIT {
        let tail = &raw[i..];
        match tail {
            // Bash Readline fills the margin with a space and returns.
            [b' ', b'\r', ..] if tail.get(2) != Some(&b'\n') => i += 2,
            [b'\r', b'\n', ..] => i += 2,
            [b' '] | [b'\r'] | [0x1b] => return Candidate::Partial,
            // Zsh clears the line and reprints the first character.
            [b'\r', next, ..] if plain.last() == Some(next) => i += 2,
            [0x1b, b'[', rest @ ..] => {
                let Some(end) = rest
                    .iter()
                    .take(32)
                    .position(|b| !b.is_ascii_digit() && *b != b';')
                else {
                    return if rest.len() < 32 {
                        Candidate::Partial
                    } else {
                        Candidate::Other
                    };
                };
                if !matches!(rest[end], b'K' | b'm') {
                    return Candidate::Other;
                }
                i += end + 3;
            }
            [byte @ b' '..=b'~', ..] => {
                if expected.get(plain.len()).is_some_and(|want| want != byte) {
                    return Candidate::Other;
                }
                plain.push(*byte);
                i += 1;
                if let Some((line, user)) = live {
                    if plain.len() == line.len() {
                        return Candidate::Complete(i, user.to_owned());
                    }
                } else if plain.ends_with(END) {
                    return match replay_target(&plain) {
                        Some(user) => Candidate::Complete(i, user.to_owned()),
                        None => Candidate::Other,
                    };
                }
            }
            _ => return Candidate::Other,
        }
    }
    if i >= LIMIT {
        Candidate::Other
    } else {
        Candidate::Partial
    }
}

// Return the displayed bytes (None means unchanged) and the raw byte
// count consumed. Only an active switch can wait for another network packet.
fn compact(input: &[u8], end: usize, live: Option<(&[u8], &str)>) -> (Option<Vec<u8>>, usize) {
    let mut cursor = 0;
    let mut display = Vec::new();
    for (start, byte) in input[..end].iter().enumerate() {
        if !matches!(*byte, b'/' | b':') || start < cursor {
            continue;
        }
        match candidate(&input[start..], live) {
            Candidate::Complete(len, user) => {
                display.extend_from_slice(&input[cursor..start]);
                display.extend_from_slice(format!("su - root → su - {user}").as_bytes());
                cursor = start + len;
            }
            Candidate::Partial if live.is_some() => {
                display.extend_from_slice(&input[cursor..start]);
                return (Some(display), start);
            }
            _ => {}
        }
    }
    if cursor == 0 {
        return (None, end);
    }
    if cursor < end {
        display.extend_from_slice(&input[cursor..end]);
    }
    (Some(display), cursor.max(end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_current_script_is_compacted_live() {
        let (line, mut switch) = Handshake::new("capaa");
        let (other, _) = Handshake::new("capaa");
        let before = format!("Last login: yesterday\r\n{other}\r\n/bin/bash -pc 'echo hi'\r\n$ ");
        let wrapped = line
            .replace("unset p", "un\x1b[32mset\x1b[0m p")
            .replace("kun ", "kun \r\n");
        let data = format!("{before}{wrapped}\r\nsu: denied\r\n");
        let mut display = Vec::new();
        for byte in data.as_bytes().chunks(1) {
            match switch.compact_echo(byte) {
                Some(bytes) => display.extend(bytes),
                None => display.extend(byte),
            }
        }
        assert_eq!(
            display,
            format!("{before} su - root → su - capaa\r\nsu: denied\r\n").as_bytes()
        );
    }

    #[test]
    fn replay_preserves_paths_and_errors_across_resizes() {
        let (script, _) = Handshake::new("capaa");
        let chunk = |cols, data: &str| ReplayChunk {
            cols,
            rows: 24,
            data: data.as_bytes().to_vec(),
        };
        let mut chunks = [
            chunk(100, "output /bin/"),
            chunk(85, &format!("bash\r\n$ {}", &script[..120])),
            chunk(60, &script[120..500]),
            chunk(80, &format!("{}\r\nsu: denied", &script[500..])),
        ];
        compact_replay(&mut chunks);
        assert_eq!(chunks[0].data, b"output /bin/");
        assert_eq!(
            chunks[1].data,
            "bash\r\n$  su - root → su - capaa".as_bytes()
        );
        assert!(chunks[2].data.is_empty());
        assert_eq!(chunks[3].data, b"\r\nsu: denied");
    }

    #[test]
    fn replay_requires_the_complete_template_and_preserves_non_matches() {
        let (line, _) = Handshake::new("capaa");
        let changed = line.replace("unset p", "unset other");
        let text = format!("{line}\r\n{changed}\r\n/bin/bash -pc");
        let mut chunks: Vec<_> = text
            .as_bytes()
            .chunks(43)
            .map(|bytes| ReplayChunk {
                cols: 80,
                rows: 24,
                data: bytes.to_vec(),
            })
            .collect();
        compact_replay(&mut chunks);
        let display = chunks
            .into_iter()
            .flat_map(|chunk| chunk.data)
            .collect::<Vec<_>>();
        assert_eq!(
            display,
            format!(" su - root → su - capaa\r\n{changed}\r\n/bin/bash -pc").as_bytes()
        );
    }
}
