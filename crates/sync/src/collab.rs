//! LAN peer-to-peer collaborative editing (no server).
//!
//! Principles borrowed from the local-first collab projects
//! (Yjs/y-webrtc, Automerge LAN sync, mDNS-discovered Rust
//! peers): discovery is link-local (here UDP broadcast, the
//! same job mDNS/DNS-SD does, without a daemon), transport is a
//! direct TCP connection between the two machines, presence is
//! an ephemeral channel separate from document state, and
//! concurrent edits merge instead of locking.
//!
//! Our merge model, sized for a Markdown editor rather than a
//! character CRDT: the sharing peer sequences updates (Lamport
//! style `seq`), every update carries the full text plus the
//! `base_seq` it was edited from, and the host three-way merges
//! `base / host / guest` line-wise ([`merge3`]). Non-overlapping
//! edits combine; overlapping edits keep BOTH sides (host lines
//! then guest lines) so nothing typed is ever silently lost.
//! Permissions: the host picks read-only or editable; read-only
//! guests' updates are rejected by the host, not just hidden in
//! their UI. Joining needs the 6-digit room code shown on the
//! host, so a random LAN neighbour cannot wander in.

use serde::{Deserialize, Serialize};

/// UDP broadcast discovery port (announce + listen).
pub const DISCOVERY_PORT: u16 = 47821;
/// Magic prefix so foreign UDP traffic is ignored cheaply.
pub const MAGIC: &str = "EIRVAN-COLLAB/1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Permission {
    ReadOnly,
    Editable,
}

impl Permission {
    pub fn label(self) -> &'static str {
        match self {
            Permission::ReadOnly => "只读",
            Permission::Editable => "可编辑",
        }
    }
}

/// One discovery announcement (UDP broadcast, JSON after MAGIC).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Announce {
    pub name: String,
    pub title: String,
    pub tcp_port: u16,
    pub permission: Permission,
}

pub fn encode_announce(announce: &Announce) -> Vec<u8> {
    let mut out = MAGIC.as_bytes().to_vec();
    out.push(b'\n');
    out.extend_from_slice(
        serde_json::to_string(announce)
            .unwrap_or_default()
            .as_bytes(),
    );
    out
}

pub fn decode_announce(bytes: &[u8]) -> Option<Announce> {
    let text = std::str::from_utf8(bytes).ok()?;
    let json = text.strip_prefix(MAGIC)?.strip_prefix('\n')?;
    serde_json::from_str(json).ok()
}

/// Wire frames over the direct TCP connection, length-prefixed
/// JSON (u32 BE length + payload) — see [`encode_frame`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Frame {
    /// Guest -> host first frame: who + room code.
    Hello {
        name: String,
        code: String,
    },
    /// Host -> guest: accepted, current document + permission.
    Welcome {
        title: String,
        text: String,
        seq: u64,
        permission: Permission,
        peers: Vec<String>,
    },
    /// Host -> guest: rejected (wrong code / full / stopped).
    Denied {
        reason: String,
    },
    /// Either way: full text edited from `base_seq`.
    Update {
        base_seq: u64,
        text: String,
    },
    /// Host -> all: sequenced merged text (the new truth).
    Synced {
        seq: u64,
        text: String,
        from: String,
    },
    /// Ephemeral presence (name + caret byte offset).
    Presence {
        name: String,
        caret: usize,
    },
    /// Host -> all: peer list changed.
    Peers {
        peers: Vec<String>,
    },
    Bye,
}

pub fn encode_frame(frame: &Frame) -> Vec<u8> {
    let payload = serde_json::to_vec(frame).unwrap_or_default();
    let mut out = (payload.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&payload);
    out
}

/// Incremental frame decoder for a TCP byte stream.
#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Frame> {
        self.buf.extend_from_slice(bytes);
        let mut frames = Vec::new();
        loop {
            if self.buf.len() < 4 {
                break;
            }
            let len =
                u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
            // 32 MiB cap: a document frame, never a flood.
            if len > 32 * 1024 * 1024 {
                self.buf.clear();
                break;
            }
            if self.buf.len() < 4 + len {
                break;
            }
            let payload: Vec<u8> = self.buf.drain(..4 + len).skip(4).collect();
            if let Ok(frame) = serde_json::from_slice::<Frame>(&payload) {
                frames.push(frame);
            }
        }
        frames
    }
}

/// 6-digit room code from a seed (host shows it, guest types it).
pub fn room_code(seed: u64) -> String {
    format!("{:06}", seed % 1_000_000)
}

/// Line-wise three-way merge. `base` is the last synced text,
/// `ours`/`theirs` the two divergent edits. Regions only one
/// side touched take that side; regions both touched keep both
/// (ours first) unless identical. Never drops typed lines.
pub fn merge3(base: &str, ours: &str, theirs: &str) -> String {
    if ours == theirs {
        return ours.to_owned();
    }
    if ours == base {
        return theirs.to_owned();
    }
    if theirs == base {
        return ours.to_owned();
    }
    let base_lines: Vec<&str> = base.lines().collect();
    let our_hunks = diff_hunks(&base_lines, ours);
    let their_hunks = diff_hunks(&base_lines, theirs);
    let mut out: Vec<String> = Vec::new();
    let mut at = 0usize;
    let mut oi = 0usize;
    let mut ti = 0usize;
    while at < base_lines.len() || oi < our_hunks.len() || ti < their_hunks.len() {
        let next_our = our_hunks.get(oi).map(|h| h.0).unwrap_or(usize::MAX);
        let next_their = their_hunks.get(ti).map(|h| h.0).unwrap_or(usize::MAX);
        let next = next_our.min(next_their);
        if next > at {
            let end = next.min(base_lines.len());
            out.extend(base_lines[at..end].iter().map(|s| s.to_string()));
            at = end;
            continue;
        }
        // At a change region: gather overlapping hunks from both.
        let mut region_end = at;
        let mut our_lines: Vec<String> = Vec::new();
        let mut their_lines: Vec<String> = Vec::new();
        loop {
            let mut grew = false;
            while oi < our_hunks.len() && our_hunks[oi].0 <= region_end {
                region_end = region_end.max(our_hunks[oi].1);
                our_lines.extend(our_hunks[oi].2.iter().cloned());
                oi += 1;
                grew = true;
            }
            while ti < their_hunks.len() && their_hunks[ti].0 <= region_end {
                region_end = region_end.max(their_hunks[ti].1);
                their_lines.extend(their_hunks[ti].2.iter().cloned());
                ti += 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        if our_lines == their_lines || their_lines.is_empty() {
            out.extend(our_lines);
        } else if our_lines.is_empty() {
            out.extend(their_lines);
        } else {
            out.extend(our_lines);
            out.extend(their_lines);
        }
        at = region_end;
    }
    let mut merged = out.join("\n");
    if ours.ends_with('\n') || theirs.ends_with('\n') {
        merged.push('\n');
    }
    merged
}

/// Changed regions of `edited` vs `base`: (base_start, base_end,
/// replacement lines). LCS-based, documents are note-sized.
fn diff_hunks(base: &[&str], edited: &str) -> Vec<(usize, usize, Vec<String>)> {
    let edit_lines: Vec<&str> = edited.lines().collect();
    let (n, m) = (base.len(), edit_lines.len());
    // LCS lengths table.
    let mut lcs = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if base[i] == edit_lines[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut hunks = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n || j < m {
        if i < n && j < m && base[i] == edit_lines[j] {
            i += 1;
            j += 1;
            continue;
        }
        let start = i;
        let mut replacement = Vec::new();
        while i < n || j < m {
            if i < n && j < m && base[i] == edit_lines[j] {
                break;
            }
            if j < m && (i >= n || lcs[i][j + 1] >= lcs[i + 1][j]) {
                replacement.push(edit_lines[j].to_owned());
                j += 1;
            } else if i < n {
                i += 1;
            }
        }
        hunks.push((start, i, replacement));
    }
    hunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announce_and_frame_roundtrip() {
        let announce = Announce {
            name: "小明".into(),
            title: "笔记".into(),
            tcp_port: 50001,
            permission: Permission::Editable,
        };
        assert_eq!(decode_announce(&encode_announce(&announce)), Some(announce));
        assert_eq!(decode_announce(b"hello"), None);
        let frame = Frame::Update {
            base_seq: 3,
            text: "正文".into(),
        };
        let mut decoder = FrameDecoder::default();
        let bytes = encode_frame(&frame);
        // Split delivery still decodes once complete.
        assert!(decoder.push(&bytes[..3]).is_empty());
        assert_eq!(decoder.push(&bytes[3..]), vec![frame]);
        assert_eq!(room_code(1234567), "234567");
    }

    #[test]
    fn tcp_loopback_frame_exchange() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut decoder = FrameDecoder::default();
            let mut buf = [0u8; 4096];
            let frames = loop {
                let n = stream.read(&mut buf).unwrap();
                let frames = decoder.push(&buf[..n]);
                if !frames.is_empty() {
                    break frames;
                }
            };
            assert!(matches!(&frames[0], Frame::Hello { code, .. } if code == "123456"));
            stream
                .write_all(&encode_frame(&Frame::Welcome {
                    title: "笔记".into(),
                    text: "正文".into(),
                    seq: 0,
                    permission: Permission::ReadOnly,
                    peers: vec![],
                }))
                .unwrap();
        });
        let mut client = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        client
            .write_all(&encode_frame(&Frame::Hello {
                name: "客人".into(),
                code: "123456".into(),
            }))
            .unwrap();
        let mut decoder = FrameDecoder::default();
        let mut buf = [0u8; 4096];
        let frames = loop {
            let n = client.read(&mut buf).unwrap();
            let frames = decoder.push(&buf[..n]);
            if !frames.is_empty() {
                break frames;
            }
        };
        assert!(matches!(
            &frames[0],
            Frame::Welcome {
                permission: Permission::ReadOnly,
                ..
            }
        ));
        server.join().unwrap();
    }

    #[test]
    fn merge3_combines_and_never_drops() {
        let base = "一\n二\n三\n";
        // Different regions: both edits survive, in place.
        assert_eq!(
            merge3(base, "一改\n二\n三\n", "一\n二\n三改\n"),
            "一改\n二\n三改\n"
        );
        // Same line both edited: both versions kept.
        let merged = merge3(base, "一\n甲\n三\n", "一\n乙\n三\n");
        assert!(merged.contains('甲') && merged.contains('乙'), "{merged}");
        // One side unchanged / identical sides.
        assert_eq!(merge3(base, base, "新\n"), "新\n");
        assert_eq!(merge3(base, "同\n", "同\n"), "同\n");
        // Insertions at different places.
        let merged = merge3(base, "头\n一\n二\n三\n", "一\n二\n三\n尾\n");
        assert!(
            merged.starts_with("头") && merged.contains("尾"),
            "{merged}"
        );
    }
}
