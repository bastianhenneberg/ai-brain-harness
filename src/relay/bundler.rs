//! The bundler (pure, no network).

use base64::Engine;

use super::{BLOCK_LIMIT, RAW_BLOCK};

/// One line of `imkr tap`.
#[derive(Debug, PartialEq, Eq)]
pub enum TapLine {
    Screen {
        bytes: Vec<u8>,
        rows: u64,
        cols: u64,
    },
    Output(Vec<u8>),
    Gap(u64),
    Exit,
}

pub fn parse_tap_line(line: &str) -> Option<TapLine> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let b64 = |s: &serde_json::Value| {
        base64::engine::general_purpose::STANDARD
            .decode(s.as_str()?)
            .ok()
    };

    if let Some(screen) = value.get("screen") {
        return Some(TapLine::Screen {
            bytes: b64(screen)?,
            rows: value.get("rows")?.as_u64()?,
            cols: value.get("cols")?.as_u64()?,
        });
    }

    if let Some(out) = value.get("out") {
        return Some(TapLine::Output(b64(out)?));
    }

    if let Some(n) = value.get("gap") {
        return Some(TapLine::Gap(n.as_u64()?));
    }

    value.get("exit").map(|_| TapLine::Exit)
}

/// How many bytes at the end are an incomplete UTF-8 character.
///
/// They are held back and put in front of the next block. Otherwise a block
/// ending in the middle of an "ä" would no longer be UTF-8 and would go as
/// base64, and so would the next one.
pub fn incomplete_utf8_tail(bytes: &[u8]) -> usize {
    let n = bytes.len();

    for k in 1..=n.min(3) {
        let b = bytes[n - k];

        if b & 0xC0 == 0x80 {
            continue;
        }

        let needed = match b {
            0xF0.. => 4,
            0xE0.. => 3,
            0xC0.. => 2,
            _ => 1,
        };

        return if needed > k { k } else { 0 };
    }

    0
}

/// Splits into pieces of at most `raw` bytes, never inside a UTF-8 character.
pub fn split_utf8(bytes: &[u8], raw: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let mut end = (i + raw).min(bytes.len());

        if end < bytes.len() {
            while end > i && bytes[end] & 0xC0 == 0x80 {
                end -= 1;
            }

            if end == i {
                end = (i + raw).min(bytes.len());
            }
        }

        out.push(&bytes[i..end]);
        i = end;
    }

    out
}

/// `text` if that is shorter as JSON than base64, else `b64`.
///
/// Terminal output is full of ESC, and each one becomes six characters in
/// JSON. For colourful output base64 is therefore sometimes the shorter form.
pub fn encode_bytes(bytes: &[u8]) -> (&'static str, String) {
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);

    if let Ok(text) = std::str::from_utf8(bytes) {
        let escaped = serde_json::to_string(text).map_or(usize::MAX, |s| s.len() - 2);

        if escaped <= b64.len() {
            return ("text", text.to_string());
        }
    }

    ("b64", b64)
}

/// A finished payload for `/geraete/ausgabe`.
#[derive(Debug)]
pub struct Block {
    pub json: String,
    pub seq: u64,
    pub full_screen: bool,
}

pub struct Bundler {
    pane: String,
    seq: u64,
    rest: Vec<u8>,
    dropped: u64,
    awaiting_screen: bool,
    /// Has a full screen for this tap ARRIVED at Brain yet? Without it no
    /// `ende`: Brain keeps the session per device, and an `ende` without a
    /// start might hit someone else's.
    started: bool,
    pub finished: bool,
    /// Raw bytes per block; shrinks when Brain answers 422 with `grenze`.
    raw: usize,
    /// What a whole payload may weigh: Brain's `grenze` once known.
    pub limit: usize,
}

impl Bundler {
    pub fn new(pane: &str) -> Self {
        Bundler {
            pane: pane.to_string(),
            seq: 0,
            rest: Vec::new(),
            dropped: 0,
            awaiting_screen: true,
            started: false,
            finished: false,
            raw: RAW_BLOCK,
            limit: BLOCK_LIMIT,
        }
    }

    /// Takes a run of tap lines and returns the finished payloads.
    ///
    /// Consecutive `out` lines are merged; that is the bundling. Everything
    /// before the first full screen (and after a gap until the next one) is
    /// only counted: without a full screen before it the browser cannot place
    /// it.
    pub fn take_lines(&mut self, lines: Vec<TapLine>) -> Vec<Block> {
        let mut out = Vec::new();
        let mut buffer = Vec::new();

        for line in lines {
            match line {
                TapLine::Output(bytes) => {
                    if self.awaiting_screen {
                        self.dropped += bytes.len() as u64;
                    } else {
                        buffer.extend(bytes);
                    }
                }
                TapLine::Screen { bytes, rows, cols } => {
                    self.flow(&mut buffer, &mut out);
                    self.screen(&bytes, rows, cols, &mut out);
                }
                TapLine::Gap(n) => {
                    self.flow(&mut buffer, &mut out);
                    self.dropped += n + self.rest.len() as u64;
                    self.rest.clear();
                    self.awaiting_screen = true;
                }
                TapLine::Exit => {
                    self.flow(&mut buffer, &mut out);
                    self.finished = true;

                    // A full screen from THIS batch counts too: it goes out
                    // before the `ende` and opens the session.
                    if self.started || out.iter().any(|b| b.full_screen) {
                        out.push(self.end_block());
                    }

                    return out;
                }
            }
        }

        self.flow(&mut buffer, &mut out);

        out
    }

    /// After 409: from the start, seq 0, again only from a full screen on.
    ///
    /// `finished` resets too: if the end marker got lost in the same batch, the
    /// thread sends it again as soon as imkr is gone.
    pub fn restart(&mut self) {
        self.seq = 0;
        self.started = false;
        self.finished = false;
        self.rest.clear();
        self.awaiting_screen = true;
    }

    /// Brain surely did NOT accept the block (422, or our own bolt): its seq
    /// and all after it count as never assigned.
    ///
    /// Otherwise the next accepted run would start with a gap, and the browser
    /// would take that for lost output. This does NOT apply on a network
    /// error: there it is open whether Brain got the block.
    pub fn not_accepted(&mut self, block: &Block) {
        self.seq = self.seq.min(block.seq);
    }

    /// Brain accepted the block.
    pub fn delivered(&mut self, block: &Block) {
        if block.full_screen {
            self.started = true;
        }
    }

    /// Brain reports 422 with `grenze` and `gewicht`: bundle smaller from now on.
    ///
    /// The ratio of the two says how far the block was over the limit; ten
    /// percent off on top, so the next block is not just barely over again.
    /// Never below 1 KB: smaller does not help, it only means more requests.
    pub fn shrink(&mut self, limit: u64, weight: u64) {
        self.limit = self.limit.min(usize::try_from(limit).unwrap_or(usize::MAX));

        if weight > 0 {
            let raw = u128::try_from(self.raw).unwrap_or(u128::MAX);
            let new =
                raw.saturating_mul(u128::from(limit)).saturating_mul(9) / (u128::from(weight) * 10);
            let new = usize::try_from(new).unwrap_or(usize::MAX);
            self.raw = new.clamp(1024, self.raw.max(1024));
        }
    }

    /// A block did not arrive: count it and wait for the next full screen.
    pub fn lost(&mut self, bytes: u64) {
        self.dropped += bytes;
        self.finished = false;
        self.rest.clear();
        self.awaiting_screen = true;
    }

    fn flow(&mut self, buffer: &mut Vec<u8>, out: &mut Vec<Block>) {
        if buffer.is_empty() {
            return;
        }

        let mut bytes = std::mem::take(&mut self.rest);
        bytes.append(buffer);

        let halt = incomplete_utf8_tail(&bytes);
        self.rest = bytes.split_off(bytes.len() - halt);

        for piece in split_utf8(&bytes, self.raw) {
            out.push(self.block(piece, false, None));
        }
    }

    fn screen(&mut self, bytes: &[u8], rows: u64, cols: u64, out: &mut Vec<Block>) {
        // A full screen replaces everything before it, an incomplete
        // character too.
        self.dropped += self.rest.len() as u64;
        self.rest.clear();
        self.awaiting_screen = false;

        let pieces = split_utf8(bytes, self.raw);
        let pieces: Vec<&[u8]> = if pieces.is_empty() {
            vec![&[][..]]
        } else {
            pieces
        };

        for (i, piece) in pieces.into_iter().enumerate() {
            let size = (i == 0).then_some((rows, cols));
            out.push(self.block(piece, i == 0, size));
        }
    }

    fn end_block(&mut self) -> Block {
        let rest = std::mem::take(&mut self.rest);

        let mut block = self.raw_block(&rest, false, None);
        block.insert("ende".to_string(), true.into());

        Block {
            json: serde_json::Value::Object(block).to_string(),
            seq: self.seq - 1,
            full_screen: false,
        }
    }

    fn block(&mut self, bytes: &[u8], full_screen: bool, size: Option<(u64, u64)>) -> Block {
        let json = serde_json::Value::Object(self.raw_block(bytes, full_screen, size)).to_string();

        Block {
            json,
            seq: self.seq - 1,
            full_screen,
        }
    }

    fn raw_block(
        &mut self,
        bytes: &[u8],
        full_screen: bool,
        size: Option<(u64, u64)>,
    ) -> serde_json::Map<String, serde_json::Value> {
        let mut m = serde_json::Map::new();
        m.insert("pane".to_string(), self.pane.clone().into());
        m.insert("seq".to_string(), self.seq.into());
        self.seq += 1;

        if full_screen {
            m.insert("vollbild".to_string(), true.into());
            m.insert(
                "verworfen".to_string(),
                std::mem::take(&mut self.dropped).into(),
            );
        }

        if let Some((rows, cols)) = size {
            m.insert(
                "groesse".to_string(),
                serde_json::json!({ "rows": rows, "cols": cols }),
            );
        }

        let (field, value) = encode_bytes(bytes);
        m.insert(field.to_string(), value.into());

        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(s: &str) -> serde_json::Value {
        serde_json::from_str(s).unwrap()
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[test]
    fn tap_lines() {
        assert_eq!(
            parse_tap_line(&format!(
                r#"{{"screen":"{}","rows":24,"cols":80}}"#,
                b64(b"hallo")
            )),
            Some(TapLine::Screen {
                bytes: b"hallo".to_vec(),
                rows: 24,
                cols: 80
            })
        );
        assert_eq!(
            parse_tap_line(&format!(r#"{{"out":"{}"}}"#, b64(b"x"))),
            Some(TapLine::Output(b"x".to_vec()))
        );
        assert_eq!(
            parse_tap_line(r#"{"gap":412000}"#),
            Some(TapLine::Gap(412_000))
        );
        assert_eq!(parse_tap_line(r#"{"exit":true}"#), Some(TapLine::Exit));
        assert_eq!(parse_tap_line("not json"), None);
    }

    #[test]
    fn incomplete_utf8() {
        let ae = "ä".as_bytes(); // C3 A4
        let euro = "€".as_bytes(); // E2 82 AC

        assert_eq!(incomplete_utf8_tail(b"abc"), 0);
        assert_eq!(incomplete_utf8_tail(ae), 0);
        assert_eq!(incomplete_utf8_tail(&ae[..1]), 1);
        assert_eq!(incomplete_utf8_tail(&euro[..2]), 2);
        assert_eq!(incomplete_utf8_tail(&[b'a', euro[0]]), 1);
        assert_eq!(incomplete_utf8_tail(&[0xF0, 0x9F, 0x98]), 3);
        assert_eq!(incomplete_utf8_tail(&[]), 0);
    }

    #[test]
    fn text_or_b64() {
        assert_eq!(encode_bytes(b"ls -la\r\n").0, "text");
        // All ESC: six times as long escaped, base64 only 4/3.
        assert_eq!(encode_bytes(&[0x1b; 30]).0, "b64");
        assert_eq!(encode_bytes(&[0xff, 0xfe]).0, "b64", "not UTF-8");
    }

    fn parse(blocks: &[Block]) -> Vec<serde_json::Value> {
        blocks.iter().map(|b| json(&b.json)).collect()
    }

    #[test]
    fn before_first_full_screen_only_counted() {
        let mut b = Bundler::new("imkr/3");
        let out = b.take_lines(vec![
            TapLine::Output(b"before".to_vec()),
            TapLine::Screen {
                bytes: b"frame".to_vec(),
                rows: 24,
                cols: 80,
            },
            TapLine::Output(b"a".to_vec()),
            TapLine::Output(b"b".to_vec()),
        ]);
        let out = parse(&out);

        assert_eq!(out.len(), 2, "two out bundled into one block");
        assert_eq!(out[0]["seq"], 0);
        assert_eq!(out[0]["vollbild"], true);
        assert_eq!(out[0]["verworfen"], 6);
        assert_eq!(out[0]["groesse"], json(r#"{"rows":24,"cols":80}"#));
        assert_eq!(out[0]["text"], "frame");
        assert_eq!(out[1]["seq"], 1);
        assert_eq!(out[1]["text"], "ab");
        assert!(out[1].get("vollbild").is_none());
    }

    #[test]
    fn gap_drops_until_next_full_screen() {
        let mut b = Bundler::new("imkr/3");
        b.take_lines(vec![TapLine::Screen {
            bytes: b"x".to_vec(),
            rows: 1,
            cols: 1,
        }]);

        let out = parse(&b.take_lines(vec![
            TapLine::Gap(1000),
            TapLine::Output(b"old".to_vec()),
            TapLine::Screen {
                bytes: b"neu".to_vec(),
                rows: 1,
                cols: 1,
            },
        ]));

        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["seq"], 1, "seq stays gapless");
        assert_eq!(out[0]["verworfen"], 1003);
    }

    #[test]
    fn utf8_is_held_across_block_boundaries() {
        let mut b = Bundler::new("imkr/3");
        b.take_lines(vec![TapLine::Screen {
            bytes: vec![],
            rows: 1,
            cols: 1,
        }]);

        let ae = "ä".as_bytes();
        let first_part = parse(&b.take_lines(vec![TapLine::Output(vec![b'a', ae[0]])]));
        let then_part = parse(&b.take_lines(vec![TapLine::Output(vec![ae[1], b'b'])]));

        assert_eq!(first_part[0]["text"], "a");
        assert_eq!(then_part[0]["text"], "äb");
    }

    #[test]
    fn large_is_chunked_and_stays_under_the_limit() {
        let mut b = Bundler::new(&format!("{}/1", "s".repeat(100)));

        // The worst case for text: all control characters.
        let screen: Vec<u8> = (0..100_000u32).map(|i| (i % 32) as u8).collect();
        let colourful: Vec<u8> = (0..150_000u32)
            .map(|i| if i % 2 == 0 { 0x1b } else { b'[' })
            .collect();
        let umlauts = "äöü€".repeat(30_000).into_bytes();

        let out = b.take_lines(vec![
            TapLine::Screen {
                bytes: screen,
                rows: 1000,
                cols: 1000,
            },
            TapLine::Output(colourful),
            TapLine::Output(umlauts.clone()),
        ]);

        assert!(out.len() > 5);
        for (i, block) in out.iter().enumerate() {
            assert!(
                block.json.len() <= BLOCK_LIMIT,
                "block {i} weighs {}",
                block.json.len()
            );
        }

        let out = parse(&out);
        for (i, block) in out.iter().enumerate() {
            assert_eq!(block["seq"], i as u64);
        }
        assert_eq!(out[0]["vollbild"], true);
        assert!(
            out[1].get("vollbild").is_none(),
            "only the first piece is a full screen"
        );

        // The umlauts arrive as text, not cut apart.
        let text: String = out
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .collect();
        assert!(text.ends_with(&"äöü€".repeat(100)));
    }

    #[test]
    fn end_carries_rest_and_marker() {
        let mut b = Bundler::new("imkr/3");
        for block in b.take_lines(vec![TapLine::Screen {
            bytes: b"x".to_vec(),
            rows: 1,
            cols: 1,
        }]) {
            b.delivered(&block);
        }
        let out = parse(&b.take_lines(vec![TapLine::Output(b"bye".to_vec()), TapLine::Exit]));

        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["ende"], true);
        assert_eq!(out[1]["seq"], 2);
        assert!(b.finished);
    }

    #[test]
    fn no_end_without_start() {
        let mut b = Bundler::new("imkr/3");
        let out = b.take_lines(vec![TapLine::Output(b"before".to_vec()), TapLine::Exit]);

        assert!(
            out.is_empty(),
            "an ende without a full screen would hit the whole device's session"
        );
        assert!(b.finished);

        // A full screen that never arrived opens no session either.
        let mut b = Bundler::new("imkr/3");
        b.take_lines(vec![TapLine::Screen {
            bytes: b"x".to_vec(),
            rows: 1,
            cols: 1,
        }]);
        assert!(b.take_lines(vec![TapLine::Exit]).is_empty());

        // In the same batch it counts: it goes out before the ende.
        let mut b = Bundler::new("imkr/3");
        let out = parse(&b.take_lines(vec![
            TapLine::Screen {
                bytes: b"x".to_vec(),
                rows: 1,
                cols: 1,
            },
            TapLine::Exit,
        ]));
        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["ende"], true);
    }

    #[test]
    fn after_422_bundle_smaller() {
        let mut b = Bundler::new("imkr/3");
        b.shrink(20_000, 50_000);

        assert_eq!(b.limit, 20_000);
        assert_eq!(b.raw, RAW_BLOCK * 9 / 25);

        let colourful: Vec<u8> = (0..100_000u32).map(|i| (i % 32) as u8).collect();
        let out = b.take_lines(vec![TapLine::Screen {
            bytes: colourful,
            rows: 1,
            cols: 1,
        }]);

        assert!(out.iter().all(|block| block.json.len() <= 20_000));

        b.shrink(1, 1_000_000);
        assert_eq!(b.raw, 1024, "never below 1 KB");

        // The refused block gives its seq back: the next run starts where the
        // refused one started.
        let first = out.into_iter().next().unwrap();
        b.not_accepted(&first);
        b.lost(0);
        let new = parse(&b.take_lines(vec![TapLine::Screen {
            bytes: b"y".to_vec(),
            rows: 1,
            cols: 1,
        }]));
        assert_eq!(new[0]["seq"], 0);
    }

    #[test]
    fn after_409_from_the_start() {
        let mut b = Bundler::new("imkr/3");
        b.take_lines(vec![TapLine::Screen {
            bytes: b"x".to_vec(),
            rows: 1,
            cols: 1,
        }]);
        b.restart();

        let out = parse(&b.take_lines(vec![
            TapLine::Output(b"too early".to_vec()),
            TapLine::Screen {
                bytes: b"y".to_vec(),
                rows: 1,
                cols: 1,
            },
        ]));

        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["seq"], 0);
        assert_eq!(out[0]["vollbild"], true);
    }
}
