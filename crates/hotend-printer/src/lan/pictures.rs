//! The pictures of the camera's stream, whole and in order, for the watch view's decoder.
//!
//! A decoder needs every picture since the last key picture. So [`Cutter`] joins the stream's
//! units into whole pictures, key and dependent ones, and says when one was lost; and
//! [`Queue`] holds the few that wait for the decoder. After a loss, and when the decoder falls
//! behind, nothing is given until the next key picture: pictures are skipped, never piled up.

use std::collections::VecDeque;
use std::time::SystemTime;

use super::still::{
    Depacketizer, Event, NAL_IDR, NAL_PPS, NAL_SLICE, NAL_SPS, STILL_MAX_BYTES, annex_b_of,
    first_mb_in_slice, parameter_sets_of,
};

/// The most pictures, and the most bytes of them, that wait for the decoder.
pub const WAITING_MAX: usize = 60;
pub const WAITING_MAX_BYTES: usize = 8 * 1024 * 1024;
/// With more than this many waiting, a key picture that arrives replaces them.
const BEHIND: usize = 15;

/// A whole picture of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPicture {
    /// The picture's slices as Annex B bytes; of a key picture, after its parameter sets.
    pub annex_b: Vec<u8>,
    /// Whether it needs no other picture.
    pub key: bool,
    /// When its last byte was read.
    pub arrived: SystemTime,
    /// How many more waited when it was taken from the queue.
    pub behind: usize,
}

/// What [`Cutter`] found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Cut {
    /// A whole picture.
    Picture { annex_b: Vec<u8>, key: bool },
    /// Something was lost: what depends on it cannot be decoded.
    Lost,
}

#[derive(Debug)]
struct Current {
    timestamp: u32,
    key: bool,
    slices: Vec<Vec<u8>>,
    bytes: usize,
    broken: bool,
}

/// Interleaved frames in, whole pictures out.
#[derive(Debug)]
pub(crate) struct Cutter {
    channel: u8,
    rtp: Depacketizer,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    current: Option<Current>,
}

impl Cutter {
    /// `description` is the camera's SDP, whose parameter sets count until the stream's own
    /// come.
    pub(crate) fn new(channel: u8, description: &[u8]) -> Self {
        let (sps, pps) = parameter_sets_of(description);
        Self {
            channel,
            rtp: Depacketizer::default(),
            sps,
            pps,
            current: None,
        }
    }

    /// Takes one whole interleaved frame, its four-byte head included.
    pub(crate) fn feed(&mut self, frame: &[u8]) -> Vec<Cut> {
        let mut found = Vec::new();
        if frame.len() < 4 || frame[1] != self.channel {
            return found;
        }
        for event in self.rtp.packet(&frame[4..]) {
            match event {
                Event::Cut => {
                    if let Some(current) = self.current.as_mut() {
                        current.broken = true;
                    }
                    found.push(Cut::Lost);
                }
                Event::Unit { timestamp, unit } => {
                    // The first unit of the next picture ends the one before it.
                    if self
                        .current
                        .as_ref()
                        .is_some_and(|current| current.timestamp != timestamp)
                    {
                        found.extend(self.finish());
                    }
                    self.unit(timestamp, unit);
                }
                Event::End { timestamp } => {
                    if self
                        .current
                        .as_ref()
                        .is_some_and(|current| current.timestamp == timestamp)
                    {
                        found.extend(self.finish());
                    }
                }
            }
        }
        found
    }

    fn unit(&mut self, timestamp: u32, unit: Vec<u8>) {
        let key = match unit[0] & 0x1F {
            NAL_SPS => {
                self.sps = Some(unit);
                return;
            }
            NAL_PPS => {
                self.pps = Some(unit);
                return;
            }
            NAL_IDR => true,
            NAL_SLICE => false,
            _ => return,
        };
        let current = self.current.get_or_insert_with(|| Current {
            timestamp,
            key,
            slices: Vec::new(),
            bytes: 0,
            // A picture is taken only from its first macroblock on.
            broken: first_mb_in_slice(&unit) != Some(0),
        });
        current.bytes += unit.len();
        if current.key != key || current.bytes > STILL_MAX_BYTES {
            current.broken = true;
        }
        if current.broken {
            current.slices.clear();
        } else {
            current.slices.push(unit);
        }
    }

    fn finish(&mut self) -> Option<Cut> {
        let current = self.current.take()?;
        if current.broken {
            return Some(Cut::Lost);
        }
        let annex_b = if current.key {
            let (Some(sps), Some(pps)) = (&self.sps, &self.pps) else {
                return Some(Cut::Lost);
            };
            annex_b_of([sps, pps].into_iter().chain(&current.slices))
        } else {
            annex_b_of(&current.slices)
        };
        if annex_b.len() > STILL_MAX_BYTES {
            return Some(Cut::Lost);
        }
        Some(Cut::Picture {
            annex_b,
            key: current.key,
        })
    }
}

/// The pictures that wait for the decoder. Nothing is kept while nobody decodes.
#[derive(Debug, Default)]
pub(crate) struct Queue {
    on: bool,
    /// Nothing is taken until the next key picture.
    until_key: bool,
    pictures: VecDeque<VideoPicture>,
    bytes: usize,
}

impl Queue {
    /// Starts anew with the next key picture.
    pub(crate) fn start_at_key(&mut self) {
        self.on = true;
        self.lose();
    }

    pub(crate) fn off(&mut self) {
        self.on = false;
        self.lose();
    }

    fn lose(&mut self) {
        self.until_key = true;
        self.clear();
    }

    fn clear(&mut self) {
        self.pictures.clear();
        self.bytes = 0;
    }

    /// Takes what the stream brought at `arrived`. After a loss the pictures before it are
    /// still good and stay.
    pub(crate) fn put(&mut self, cut: Cut, arrived: SystemTime) {
        if !self.on {
            return;
        }
        let Cut::Picture { annex_b, key } = cut else {
            self.until_key = true;
            return;
        };
        if key {
            if self.pictures.len() > BEHIND {
                self.clear();
            }
            self.until_key = false;
        } else if self.until_key {
            return;
        }
        if self.pictures.len() >= WAITING_MAX || self.bytes + annex_b.len() > WAITING_MAX_BYTES {
            self.lose();
            return;
        }
        self.bytes += annex_b.len();
        self.pictures.push_back(VideoPicture {
            annex_b,
            key,
            arrived,
            behind: 0,
        });
    }

    pub(crate) fn take(&mut self) -> Option<VideoPicture> {
        let mut picture = self.pictures.pop_front()?;
        self.bytes -= picture.annex_b.len();
        picture.behind = self.pictures.len();
        Some(picture)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    fn rtp(sequence: u16, timestamp: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
        let mut packet = vec![0x80, (u8::from(marker) << 7) | 96];
        packet.extend_from_slice(&sequence.to_be_bytes());
        packet.extend_from_slice(&timestamp.to_be_bytes());
        packet.extend_from_slice(&[0, 0, 0, 1]);
        packet.extend_from_slice(payload);
        let mut out = vec![b'$', 0];
        out.extend_from_slice(&(packet.len() as u16).to_be_bytes());
        out.extend_from_slice(&packet);
        out
    }

    const SPS: [u8; 4] = [0x67, 0x64, 0x00, 0x28];
    const PPS: [u8; 3] = [0x68, 0xCE, 0x38];

    /// A slice: an IDR one or a dependent one, from macroblock 0 or a later one.
    fn slice(key: bool, first: bool, name: u8) -> Vec<u8> {
        let kind = if key { 0x65 } else { 0x41 };
        vec![kind, if first { 0x80 } else { 0x40 }, 0x11, name]
    }

    /// A key picture's or a dependent picture's bytes, of these slices.
    fn bytes(key: bool, slices: &[Vec<u8>]) -> Vec<u8> {
        let (sps, pps) = (SPS.to_vec(), PPS.to_vec());
        if key {
            annex_b_of([&sps, &pps].into_iter().chain(slices))
        } else {
            annex_b_of(slices)
        }
    }

    fn picture(key: bool, slices: &[Vec<u8>]) -> Cut {
        Cut::Picture {
            annex_b: bytes(key, slices),
            key,
        }
    }

    fn described() -> Vec<u8> {
        // SPS and PPS above, in base64.
        b"m=video 0 RTP/AVP 96\r\na=fmtp:96 packetization-mode=1;\
          sprop-parameter-sets=Z2QAKA==,aM44\r\n"
            .to_vec()
    }

    #[test]
    fn pictures_of_several_slices_come_whole_and_in_order() {
        let mut cutter = Cutter::new(0, b"");
        let key = [slice(true, true, 1), slice(true, false, 2)];
        let next = [slice(false, true, 3), slice(false, false, 4)];
        let last = [slice(false, true, 5)];
        assert_eq!(cutter.feed(&rtp(10, 100, false, &SPS)), []);
        assert_eq!(cutter.feed(&rtp(11, 100, false, &PPS)), []);
        assert_eq!(cutter.feed(&rtp(12, 100, false, &key[0])), []);
        // The marker ends a picture at once.
        assert_eq!(
            cutter.feed(&rtp(13, 100, true, &key[1])),
            [picture(true, &key)]
        );
        assert_eq!(cutter.feed(&rtp(14, 200, false, &next[0])), []);
        assert_eq!(cutter.feed(&rtp(15, 200, false, &next[1])), []);
        // Without one, the next picture's first unit does.
        assert_eq!(
            cutter.feed(&rtp(16, 300, true, &last[0])),
            [picture(false, &next), picture(false, &last)]
        );
        // Another channel is not the video.
        let mut control = rtp(17, 400, true, &last[0]);
        control[1] = 1;
        assert_eq!(cutter.feed(&control), []);
    }

    #[test]
    fn parameter_sets_may_come_from_the_description_only() {
        let key = [slice(true, true, 1)];
        let mut with = Cutter::new(0, &described());
        assert_eq!(
            with.feed(&rtp(1, 100, true, &key[0])),
            [picture(true, &key)]
        );
        let mut without = Cutter::new(0, b"");
        assert_eq!(without.feed(&rtp(1, 100, true, &key[0])), [Cut::Lost]);
    }

    #[test]
    fn a_lost_packet_a_missing_start_and_mixed_slices_are_losses() {
        let key = [slice(true, true, 1)];
        // A gap inside a picture, and one between two pictures.
        let mut cutter = Cutter::new(0, &described());
        assert_eq!(cutter.feed(&rtp(1, 100, false, &key[0])), []);
        assert_eq!(
            cutter.feed(&rtp(3, 100, true, &slice(true, false, 2))),
            [Cut::Lost, Cut::Lost]
        );
        let next = [slice(false, true, 3)];
        assert_eq!(
            cutter.feed(&rtp(5, 200, true, &next[0])),
            [Cut::Lost, picture(false, &next)]
        );
        // A picture whose first slice never came.
        assert_eq!(
            cutter.feed(&rtp(6, 300, true, &slice(false, false, 4))),
            [Cut::Lost]
        );
        // Key and dependent slices at one time.
        assert_eq!(cutter.feed(&rtp(7, 400, false, &key[0])), []);
        assert_eq!(
            cutter.feed(&rtp(8, 400, true, &slice(false, false, 5))),
            [Cut::Lost]
        );
        // A piece of a unit that the next time stamp cuts.
        let mut piece = vec![0x7C, 0x80 | 5];
        piece.extend_from_slice(&key[0][1..]);
        assert_eq!(cutter.feed(&rtp(9, 500, false, &piece)), []);
        let mut end = piece.clone();
        end[1] = 0x40 | 5;
        assert_eq!(cutter.feed(&rtp(10, 600, true, &end)), [Cut::Lost]);
    }

    fn cut(key: bool, size: usize) -> Cut {
        Cut::Picture {
            annex_b: vec![u8::from(key); size],
            key,
        }
    }

    /// The kinds of the pictures taken until the queue is empty.
    fn taken(queue: &mut Queue) -> Vec<bool> {
        std::iter::from_fn(|| queue.take()).map(|p| p.key).collect()
    }

    #[test]
    fn it_starts_with_a_key_picture_and_waits_for_one_after_a_loss() {
        let now = SystemTime::now();
        let mut queue = Queue::default();
        queue.put(cut(true, 1), now);
        assert!(queue.take().is_none(), "nobody decodes");
        queue.start_at_key();
        for key in [false, true, false, false] {
            queue.put(cut(key, 1), now);
        }
        queue.put(Cut::Lost, now);
        queue.put(cut(false, 1), now);
        assert_eq!(
            taken(&mut queue),
            [true, false, false],
            "those before it are good"
        );
        queue.put(cut(false, 1), now);
        assert!(queue.take().is_none());
        queue.put(cut(true, 1), now);
        assert_eq!(taken(&mut queue), [true]);
        queue.put(cut(false, 1), now);
        queue.off();
        assert!(queue.take().is_none());
    }

    #[test]
    fn a_decoder_that_falls_behind_goes_on_at_a_key_picture_and_nothing_piles_up() {
        let now = SystemTime::now();
        let mut queue = Queue::default();
        queue.start_at_key();
        queue.put(cut(true, 1), now);
        for _ in 0..BEHIND {
            queue.put(cut(false, 1), now);
        }
        queue.put(cut(true, 1), now);
        assert_eq!(taken(&mut queue), [true], "the ones before are skipped");
        // Too many, and too large: all go, up to the next key picture.
        for (size, most) in [(1, WAITING_MAX), (WAITING_MAX_BYTES / 4, 4)] {
            queue.start_at_key();
            queue.put(cut(true, size), now);
            for _ in 1..most {
                queue.put(cut(false, size), now);
            }
            assert_eq!(queue.pictures.len(), most);
            queue.put(cut(false, size), now);
            assert_eq!((queue.pictures.len(), queue.bytes), (0, 0));
            queue.put(cut(false, size), now);
            assert!(queue.take().is_none());
            queue.put(cut(true, size), now);
            assert_eq!(taken(&mut queue), [true]);
        }
    }
}
