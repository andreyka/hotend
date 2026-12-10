//! One still from the linked printer's camera: the stream's parameter sets and every slice
//! of ONE key (IDR) picture, as Annex B bytes, for the decode helper (`hotend-decode`). This
//! module never decodes.
//!
//! What is written on the connection is exactly what the camera test writes on its RTSP
//! port ([`super::camera`]): DESCRIBE (signed in as the camera asks, at most
//! [`super::camera::MAX_SIGN_INS`] times), SETUP of the described video track interleaved on
//! the same connection, PLAY; then the connection is closed, without TEARDOWN. The same
//! checked address, the same certificate checks as the status link, the same Digest or
//! Basic sign-in. One connection per still.
//!
//! What is kept of the stream:
//! - RTP (RFC 3550) in interleaved frames (RFC 2326 10.12) on the video channel the camera
//!   chose in its SETUP answer; other channels (RTCP) are read past.
//! - H.264 payloads (RFC 6184): single units, STAP-A and FU-A. A unit cut by a gap in the
//!   sequence numbers is dropped, and so is the key picture it belonged to.
//! - The latest SPS and PPS, from the stream or from `sprop-parameter-sets` in the
//!   description; then every slice of the first key picture that is seen from its first
//!   macroblock on, up to the RTP marker or the first unit of the next picture. Nothing
//!   after it is kept: the helper never sees a picture that depends on another.
//!
//! Bounded: reading the stream takes at most [`STILL_READ_FOR`] and [`STILL_MAX_BYTES`];
//! past either without a whole key picture, a typed refusal.

use std::time::{Duration, Instant};

use super::Trust;
use super::camera::{self, CameraTarget, Counter, Form, Limits, Refusal};
use crate::secret::AccessCode;

/// How long the stream is read for one still: the printer's camera sends a key picture
/// about every second.
pub const STILL_READ_FOR: Duration = Duration::from_secs(3);
/// How much of the stream is read for one still.
pub const STILL_MAX_BYTES: usize = 4 * 1024 * 1024;
const USER_AGENT: &str = "hotend";

/// A whole key picture with its parameter sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Still {
    /// SPS, PPS and the picture's slices, each after a four-byte start code.
    pub annex_b: Vec<u8>,
    /// How many slices the picture came in.
    pub slices: usize,
    /// How many stream bytes were read to find it.
    pub bytes_read: u64,
}

/// The limits of one still: connecting as given (at most 5 s), reading at most
/// [`STILL_READ_FOR`] and [`STILL_MAX_BYTES`].
pub fn still_limits(connect_for: Duration) -> Limits {
    Limits {
        connect_for,
        read_for: STILL_READ_FOR,
        max_bytes: STILL_MAX_BYTES,
    }
}

/// Takes one still from the RTSP port `target`. `limits` above [`still_limits`]'s caps
/// are lowered to them.
pub fn take_still(
    target: &CameraTarget,
    trust: &Trust,
    code: &AccessCode,
    limits: Limits,
) -> Result<Still, Refusal> {
    if target.form() != Form::Rtsp {
        return Err(Refusal::Protocol(
            "a still is taken from the RTSP port only",
        ));
    }
    let limits = Limits {
        connect_for: limits.connect_for,
        read_for: limits.read_for.min(STILL_READ_FOR),
        max_bytes: limits.max_bytes.min(STILL_MAX_BYTES),
    }
    .held();
    let mut report = camera::PortReport::new(target.port(), Form::Rtsp);
    let mut link = camera::open(target, trust, limits, &mut report)?;
    let outcome = read_still(&mut link, target, code, limits, &mut report);
    link.close();
    outcome
}

fn read_still(
    link: &mut camera::Link,
    target: &CameraTarget,
    code: &AccessCode,
    limits: Limits,
    report: &mut camera::PortReport,
) -> Result<Still, Refusal> {
    // Interleaved frames that come before the PLAY answer are part of the stream.
    let mut before = Vec::new();
    let (description, setup_bytes) = {
        let mut counter = Counter::new(limits.max_bytes as u64, Some(&mut before));
        let started = camera::rtsp_start(link, target, code, &mut counter, report, USER_AGENT)?;
        (started.description, counter.bytes)
    };
    let channel = report
        .transport
        .and_then(|t| t.channels)
        .map_or(0, |(rtp, _)| rtp);
    let mut collector = Collector::new(channel);
    collector.parameter_sets(&description);
    collector.feed(&before)?;
    let mut counter = Counter::new((limits.max_bytes as u64).saturating_sub(setup_bytes), None);
    let until = Instant::now() + limits.read_for;
    let leftover = std::mem::take(&mut link.pending);
    let taken = counter.take(&leftover).to_vec();
    collector.feed(&taken)?;
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        if let Some(still) = collector.still() {
            return Ok(still_of(still, setup_bytes + counter.bytes));
        }
        if counter.full() {
            return Err(Refusal::StillTooLarge);
        }
        match link.read_some(until, &mut buf) {
            Ok(0) => return Err(camera::CLOSED),
            Ok(n) => {
                let taken = counter.take(&buf[..n]).to_vec();
                collector.feed(&taken)?;
            }
            Err(_) => return Err(Refusal::NoKeyPicture),
        }
    }
}

pub(super) fn still_of((units, slices): (Vec<Vec<u8>>, usize), bytes_read: u64) -> Still {
    Still {
        annex_b: annex_b_of(&units),
        slices,
        bytes_read,
    }
}

/// `units` as Annex B bytes: each after a four-byte start code.
pub(super) fn annex_b_of<'a>(units: impl IntoIterator<Item = &'a Vec<u8>>) -> Vec<u8> {
    let mut annex_b = Vec::new();
    for unit in units {
        annex_b.extend_from_slice(&[0, 0, 0, 1]);
        annex_b.extend_from_slice(unit);
    }
    annex_b
}

pub(super) const NAL_SLICE: u8 = 1;
pub(super) const NAL_IDR: u8 = 5;
pub(super) const NAL_SPS: u8 = 7;
pub(super) const NAL_PPS: u8 = 8;
const NAL_STAP_A: u8 = 24;
const NAL_FU_A: u8 = 28;
/// The largest unit kept (a key picture's slice; FU-A pieces are joined up to it), and the
/// largest key picture.
const MAX_UNIT_BYTES: usize = STILL_MAX_BYTES;

/// The key picture being collected.
#[derive(Debug)]
struct Picture {
    timestamp: u32,
    slices: Vec<Vec<u8>>,
    bytes: usize,
    broken: bool,
}

impl Picture {
    /// Keeps one more slice; past [`MAX_UNIT_BYTES`] in all the picture is given up.
    fn push(&mut self, slice: &[u8]) {
        self.bytes += slice.len();
        if self.bytes > MAX_UNIT_BYTES {
            self.broken = true;
            self.slices.clear();
        }
        if !self.broken {
            self.slices.push(slice.to_vec());
        }
    }
}

/// What one RTP packet brought.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// Packets were lost, or a unit was cut: the picture it belongs to is not whole.
    Cut,
    /// One whole NAL unit, never empty.
    Unit { timestamp: u32, unit: Vec<u8> },
    /// The packet was its picture's last one.
    End { timestamp: u32 },
}

/// RTP packets in, NAL units out (RFC 6184: single units, STAP-A, FU-A).
#[derive(Debug, Default)]
pub(super) struct Depacketizer {
    expected: Option<u16>,
    /// An FU-A unit being joined, and its timestamp.
    fragment: Option<(u32, Vec<u8>)>,
}

impl Depacketizer {
    /// One RTP packet. A packet that is not RTP version 2 is read past.
    pub(super) fn packet(&mut self, packet: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        if packet.len() < 12 || packet[0] >> 6 != 2 {
            return events;
        }
        let contributors = usize::from(packet[0] & 0x0F);
        let marker = packet[1] & 0x80 != 0;
        let sequence = u16::from_be_bytes([packet[2], packet[3]]);
        let timestamp = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
        let mut start = 12 + 4 * contributors;
        if packet[0] & 0x10 != 0 {
            let Some(words) = packet.get(start + 2..start + 4) else {
                return events;
            };
            start += 4 + 4 * usize::from(u16::from_be_bytes([words[0], words[1]]));
        }
        let mut end = packet.len();
        if packet[0] & 0x20 != 0 {
            end = end.saturating_sub(usize::from(packet[packet.len() - 1]));
        }
        if start >= end {
            return events;
        }
        if let Some(expected) = self.expected
            && sequence != expected
        {
            // A gap: the unit being joined is cut, and its picture with it.
            self.fragment = None;
            events.push(Event::Cut);
        }
        self.expected = Some(sequence.wrapping_add(1));
        self.payload(timestamp, &packet[start..end], &mut events);
        if marker {
            events.push(Event::End { timestamp });
        }
        events
    }

    fn payload(&mut self, timestamp: u32, payload: &[u8], events: &mut Vec<Event>) {
        let mut unit = |timestamp, unit: &[u8]| {
            events.push(Event::Unit {
                timestamp,
                unit: unit.to_vec(),
            });
        };
        let Some(&first) = payload.first() else {
            return;
        };
        match first & 0x1F {
            1..=23 => unit(timestamp, payload),
            NAL_STAP_A => {
                let mut rest = &payload[1..];
                while rest.len() >= 2 {
                    let size = usize::from(u16::from_be_bytes([rest[0], rest[1]]));
                    let Some(one) = rest.get(2..2 + size) else {
                        break;
                    };
                    if !one.is_empty() {
                        unit(timestamp, one);
                    }
                    rest = &rest[2 + size..];
                }
            }
            NAL_FU_A => {
                let Some(&header) = payload.get(1) else {
                    return;
                };
                let piece = &payload[2..];
                if header & 0x80 != 0 {
                    let mut joined = vec![(first & 0xE0) | (header & 0x1F)];
                    joined.extend_from_slice(piece);
                    self.fragment = Some((timestamp, joined));
                } else if let Some((at, joined)) = self.fragment.as_mut() {
                    if *at != timestamp || joined.len() + piece.len() > MAX_UNIT_BYTES {
                        self.fragment = None;
                        events.push(Event::Cut);
                        return;
                    }
                    joined.extend_from_slice(piece);
                }
                // A piece without its start (after a gap) is dropped.
                if header & 0x40 != 0
                    && let Some((at, joined)) = self.fragment.take()
                {
                    unit(at, &joined);
                }
            }
            _ => {}
        }
    }
}

/// Interleaved frames in, one whole key picture out.
#[derive(Debug)]
pub(crate) struct Collector {
    channel: u8,
    /// The interleaved frame being read: its four-byte head, then its data.
    head: Vec<u8>,
    frame: Vec<u8>,
    want: usize,
    rtp: Depacketizer,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    picture: Option<Picture>,
    done: Option<(Vec<Vec<u8>>, usize)>,
}

impl Collector {
    pub(crate) fn new(channel: u8) -> Self {
        Self {
            channel,
            head: Vec::with_capacity(4),
            frame: Vec::new(),
            want: 0,
            rtp: Depacketizer::default(),
            sps: None,
            pps: None,
            picture: None,
            done: None,
        }
    }

    /// Takes the description's parameter sets ([`parameter_sets_of`]); the stream's own
    /// replace them.
    pub(crate) fn parameter_sets(&mut self, description: &[u8]) {
        let (sps, pps) = parameter_sets_of(description);
        self.sps = sps.or(self.sps.take());
        self.pps = pps.or(self.pps.take());
    }

    /// The picture, once whole: SPS, PPS, its slices; and how many slices.
    pub(crate) fn still(&self) -> Option<(Vec<Vec<u8>>, usize)> {
        self.done.clone()
    }

    /// The picture, once whole, taken out: what is fed next may complete another.
    pub(crate) fn take(&mut self) -> Option<(Vec<Vec<u8>>, usize)> {
        self.done.take()
    }

    /// Takes stream bytes: interleaved frames only.
    pub(crate) fn feed(&mut self, mut data: &[u8]) -> Result<(), Refusal> {
        while !data.is_empty() && self.done.is_none() {
            if self.head.len() < 4 {
                if self.head.is_empty() && data[0] != b'$' {
                    return Err(Refusal::Protocol(
                        "the camera's stream is not in interleaved frames",
                    ));
                }
                self.head.push(data[0]);
                data = &data[1..];
                if self.head.len() == 4 {
                    self.want = usize::from(u16::from_be_bytes([self.head[2], self.head[3]]));
                    self.frame.clear();
                }
            } else {
                let n = (self.want - self.frame.len()).min(data.len());
                self.frame.extend_from_slice(&data[..n]);
                data = &data[n..];
            }
            if self.head.len() == 4 && self.frame.len() == self.want {
                if self.head[1] == self.channel {
                    let frame = std::mem::take(&mut self.frame);
                    self.packet(&frame);
                }
                self.head.clear();
                self.frame.clear();
            }
        }
        Ok(())
    }

    fn packet(&mut self, packet: &[u8]) {
        for event in self.rtp.packet(packet) {
            match event {
                Event::Cut => {
                    if let Some(picture) = self.picture.as_mut() {
                        picture.broken = true;
                    }
                }
                Event::Unit { timestamp, unit } => self.unit(timestamp, &unit),
                Event::End { timestamp } => {
                    if self
                        .picture
                        .as_ref()
                        .is_some_and(|picture| picture.timestamp == timestamp)
                    {
                        self.finish();
                    }
                }
            }
        }
    }

    fn unit(&mut self, timestamp: u32, unit: &[u8]) {
        if self
            .picture
            .as_ref()
            .is_some_and(|picture| picture.timestamp != timestamp)
        {
            // The first unit of the next picture ends the key picture. The unit itself still
            // counts: it may begin the key picture after it.
            self.finish();
        }
        match unit[0] & 0x1F {
            NAL_SPS if self.picture.is_none() => self.sps = Some(unit.to_vec()),
            NAL_PPS if self.picture.is_none() => self.pps = Some(unit.to_vec()),
            NAL_IDR => match self.picture.as_mut() {
                Some(picture) => picture.push(unit),
                // A key picture is taken only from its first macroblock on.
                None if first_mb_in_slice(unit) == Some(0) => {
                    self.picture = Some(Picture {
                        timestamp,
                        slices: vec![unit.to_vec()],
                        bytes: unit.len(),
                        broken: false,
                    });
                }
                None => {}
            },
            NAL_SLICE => {
                if let Some(picture) = self.picture.as_mut() {
                    // A dependent slice within the key picture's time: not a whole key
                    // picture.
                    picture.broken = true;
                }
            }
            _ => {}
        }
    }

    /// Ends the key picture: kept when whole and the parameter sets are known.
    fn finish(&mut self) {
        let Some(picture) = self.picture.take() else {
            return;
        };
        if picture.broken {
            return;
        }
        let (Some(sps), Some(pps)) = (&self.sps, &self.pps) else {
            return;
        };
        let count = picture.slices.len();
        let mut units = vec![sps.clone(), pps.clone()];
        units.extend(picture.slices);
        self.done = Some((units, count));
    }
}

/// The SPS and PPS of `sprop-parameter-sets` in the first video section of an SDP
/// description, when given (RFC 6184 8.2.1).
pub(super) fn parameter_sets_of(description: &[u8]) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let (mut sps, mut pps) = (None, None);
    let text = String::from_utf8_lossy(description);
    let mut video = false;
    let mut seen_video = false;
    for line in text.lines() {
        let line = line.trim_end();
        if let Some(media) = line.strip_prefix("m=") {
            video = media.starts_with("video ") && !seen_video;
            seen_video |= video;
            continue;
        }
        if !video || !line.starts_with("a=fmtp:") {
            continue;
        }
        let Some(sets) = line
            .split([';', ' '])
            .find_map(|part| part.trim().strip_prefix("sprop-parameter-sets="))
        else {
            continue;
        };
        for set in sets.split(',') {
            let Some(unit) = base64_decode(set.trim()) else {
                continue;
            };
            match unit.first().map(|b| b & 0x1F) {
                Some(NAL_SPS) => sps = Some(unit),
                Some(NAL_PPS) => pps = Some(unit),
                _ => {}
            }
        }
    }
    (sps, pps)
}

/// `first_mb_in_slice`, the first exp-Golomb number after a slice's NAL header, read past
/// emulation prevention bytes.
pub(super) fn first_mb_in_slice(unit: &[u8]) -> Option<u32> {
    let mut bits = Vec::with_capacity(64);
    let mut zeros = 0;
    for &byte in unit.iter().skip(1).take(12) {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        for shift in (0..8).rev() {
            bits.push((byte >> shift) & 1 == 1);
        }
    }
    let leading = bits.iter().take_while(|bit| !**bit).count();
    if leading > 31 || bits.len() < 2 * leading + 1 {
        return None;
    }
    let mut value: u64 = 1;
    for bit in &bits[leading + 1..2 * leading + 1] {
        value = (value << 1) | u64::from(*bit);
    }
    u32::try_from(value - 1).ok()
}

/// Standard base64 with padding (RFC 4648 4), as `sprop-parameter-sets` uses it.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u32> {
        Some(u32::from(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        }))
    }
    let text = text.trim_end_matches('=').as_bytes();
    if text.is_empty() || text.len() % 4 == 1 || text.len() > 4096 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for chunk in text.chunks(4) {
        let mut n = 0u32;
        for (index, c) in chunk.iter().enumerate() {
            n |= value(*c)? << (18 - 6 * index);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn rtp(sequence: u16, timestamp: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0x80, (u8::from(marker) << 7) | 96];
        out.extend_from_slice(&sequence.to_be_bytes());
        out.extend_from_slice(&timestamp.to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(payload);
        out
    }

    fn framed(channel: u8, packet: &[u8]) -> Vec<u8> {
        let mut out = vec![b'$', channel];
        out.extend_from_slice(&(packet.len() as u16).to_be_bytes());
        out.extend_from_slice(packet);
        out
    }

    /// An IDR slice header whose first macroblock is `first` (exp-Golomb), then filler.
    fn idr(first: u8) -> Vec<u8> {
        // ue(0) = "1", ue(1) = "010", ue(2) = "011".
        let head = match first {
            0 => 0b1000_0000,
            1 => 0b0100_0000,
            _ => 0b0110_0000,
        };
        vec![0x65, head, 0x11, 0x22]
    }

    const SPS: [u8; 4] = [0x67, 0x42, 0xC0, 0x1E];
    const PPS: [u8; 3] = [0x68, 0xCE, 0x3C];

    fn stap(units: &[&[u8]]) -> Vec<u8> {
        let mut out = vec![0x78];
        for unit in units {
            out.extend_from_slice(&(unit.len() as u16).to_be_bytes());
            out.extend_from_slice(unit);
        }
        out
    }

    #[test]
    fn first_mb_in_slice_is_read() {
        assert_eq!(first_mb_in_slice(&idr(0)), Some(0));
        assert_eq!(first_mb_in_slice(&idr(1)), Some(1));
        assert_eq!(first_mb_in_slice(&idr(2)), Some(2));
        assert_eq!(first_mb_in_slice(&[0x65]), None);
    }

    #[test]
    fn base64_reads_padded_and_unpadded_sets_and_refuses_other_text() {
        assert_eq!(base64_decode("Z0LAHg=="), Some(SPS.to_vec()));
        assert_eq!(base64_decode("aM48"), Some(PPS.to_vec()));
        assert_eq!(base64_decode("a*"), None);
        assert_eq!(base64_decode(""), None);
    }

    #[test]
    fn a_key_picture_in_two_slices_is_kept_whole_with_its_parameter_sets() {
        let mut c = Collector::new(0);
        let mut data = framed(0, &rtp(1, 90, false, &stap(&[&SPS, &PPS])));
        data.extend(framed(1, &[0x80, 200, 0, 0])); // RTCP on the other channel
        data.extend(framed(0, &rtp(2, 90, false, &idr(0))));
        data.extend(framed(0, &rtp(3, 90, true, &idr(2))));
        data.extend(framed(0, &rtp(4, 180, true, &[0x41, 0x9A])));
        c.feed(&data).unwrap();
        let (units, slices) = c.still().unwrap();
        assert_eq!(slices, 2);
        assert_eq!(units, vec![SPS.to_vec(), PPS.to_vec(), idr(0), idr(2)]);
    }

    #[test]
    fn a_fragmented_slice_is_joined_and_the_next_picture_ends_one_without_a_marker() {
        let mut c = Collector::new(0);
        let slice = idr(0);
        let mut data = framed(0, &rtp(7, 5, false, &SPS));
        data.extend(framed(0, &rtp(8, 5, false, &PPS)));
        data.extend(framed(
            0,
            &rtp(9, 10, false, &[0x7C, 0x85, slice[1], slice[2]]),
        ));
        data.extend(framed(0, &rtp(10, 10, false, &[0x7C, 0x45, slice[3]])));
        // No marker: the next picture's first unit ends it.
        data.extend(framed(0, &rtp(11, 20, false, &[0x41, 0x9A])));
        // Fed in small pieces, as reads come.
        for piece in data.chunks(3) {
            c.feed(piece).unwrap();
        }
        let (units, slices) = c.still().unwrap();
        assert_eq!(slices, 1);
        assert_eq!(units[2], slice);
    }

    #[test]
    fn taken_out_a_picture_makes_room_for_the_next_even_without_markers() {
        let mut c = Collector::new(0);
        c.feed(&framed(0, &rtp(1, 90, false, &stap(&[&SPS, &PPS]))))
            .unwrap();
        c.feed(&framed(0, &rtp(2, 90, false, &idr(0)))).unwrap();
        assert_eq!(c.take(), None);
        // The next key picture's first slice ends the first one and begins its own.
        c.feed(&framed(0, &rtp(3, 180, false, &idr(0)))).unwrap();
        assert_eq!(c.take().unwrap().1, 1);
        assert_eq!(c.take(), None);
        c.feed(&framed(0, &rtp(4, 270, true, &[0x41, 0x9A])))
            .unwrap();
        assert_eq!(c.take().unwrap().1, 1);
    }

    #[test]
    fn a_key_picture_past_the_cap_is_given_up_and_not_kept_in_memory() {
        let mut picture = Picture {
            timestamp: 1,
            slices: Vec::new(),
            bytes: 0,
            broken: false,
        };
        let slice = vec![0u8; MAX_UNIT_BYTES / 2];
        picture.push(&slice);
        picture.push(&slice);
        assert_eq!((picture.slices.len(), picture.broken), (2, false));
        picture.push(&[0]);
        picture.push(&slice);
        assert_eq!((picture.slices.len(), picture.broken), (0, true));
    }

    #[test]
    fn a_gap_drops_the_key_picture_and_the_next_whole_one_is_taken() {
        let mut c = Collector::new(0);
        let mut data = framed(0, &rtp(1, 90, false, &stap(&[&SPS, &PPS])));
        data.extend(framed(0, &rtp(2, 90, false, &idr(0))));
        // Sequence 3 is lost.
        data.extend(framed(0, &rtp(4, 90, true, &idr(2))));
        c.feed(&data).unwrap();
        assert_eq!(c.still(), None);
        let mut data = framed(0, &rtp(5, 180, true, &idr(0)));
        data.extend(framed(0, &rtp(6, 270, true, &[0x41, 0x9A])));
        c.feed(&data).unwrap();
        let (units, slices) = c.still().unwrap();
        assert_eq!((units.len(), slices), (3, 1));
    }

    #[test]
    fn a_key_picture_joined_in_its_middle_is_not_taken() {
        let mut c = Collector::new(0);
        let mut data = framed(0, &rtp(1, 90, false, &stap(&[&SPS, &PPS])));
        data.extend(framed(0, &rtp(2, 90, true, &idr(2))));
        c.feed(&data).unwrap();
        assert_eq!(c.still(), None);
    }

    #[test]
    fn without_parameter_sets_a_key_picture_is_not_whole_and_sprop_gives_them() {
        let mut c = Collector::new(0);
        c.feed(&framed(0, &rtp(1, 90, true, &idr(0)))).unwrap();
        assert_eq!(c.still(), None);
        let mut c = Collector::new(0);
        c.parameter_sets(
            b"v=0\r\nm=audio 0 RTP/AVP 0\r\na=fmtp:0 sprop-parameter-sets=AAAA\r\n\
              m=video 0 RTP/AVP 96\r\na=fmtp:96 packetization-mode=1; \
              sprop-parameter-sets=Z0LAHg==,aM48\r\n",
        );
        c.feed(&framed(0, &rtp(1, 90, true, &idr(0)))).unwrap();
        assert_eq!(c.still().unwrap().0[..2], [SPS.to_vec(), PPS.to_vec()]);
    }

    #[test]
    fn bytes_that_are_not_interleaved_frames_are_refused() {
        let mut c = Collector::new(0);
        assert!(c.feed(b"RTSP/1.0 200 OK\r\n").is_err());
    }
}
