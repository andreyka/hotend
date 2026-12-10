//! A made-up H.264 stream for the camera tests, written by code and never stored: a
//! Baseline SPS and PPS and IDR pictures of I_PCM macroblocks, whose raw samples are colour
//! bars. That is valid H.264 that needs no encoder, and a decoder must give back exactly the
//! samples written (I_PCM carries them as they are; deblocking is switched off in every
//! slice).
//!
//! Also an RTP packetizer (RFC 6184: single units, STAP-A, FU-A) and the interleaved framing
//! of RTSP (RFC 2326 10.12), so a stand-in camera can serve the stream as a real one does.
//!
//! Syntax: ITU-T H.264 7.3.2.1 (SPS), 7.3.2.2 (PPS), 7.3.3 (slice header), 7.3.4 and 7.3.5
//! (slice data, macroblock layer with `mb_type` I_PCM = 25 in an I slice), 9.1 (exp-Golomb),
//! 7.4.1 (emulation prevention).
#![allow(dead_code)]

/// Writes bits, most significant first.
#[derive(Default)]
pub struct Bits {
    bytes: Vec<u8>,
    used: u8,
}

impl Bits {
    pub fn bit(&mut self, one: bool) {
        if self.used == 0 {
            self.bytes.push(0);
        }
        if one {
            let last = self.bytes.len() - 1;
            self.bytes[last] |= 0x80 >> self.used;
        }
        self.used = (self.used + 1) % 8;
    }

    /// `u(n)`.
    pub fn u(&mut self, n: u32, value: u32) {
        for shift in (0..n).rev() {
            self.bit((value >> shift) & 1 == 1);
        }
    }

    /// `ue(v)`: exp-Golomb.
    pub fn ue(&mut self, value: u32) {
        let coded = u64::from(value) + 1;
        let length = 64 - coded.leading_zeros();
        for _ in 1..length {
            self.bit(false);
        }
        for shift in (0..length).rev() {
            self.bit((coded >> shift) & 1 == 1);
        }
    }

    /// `se(v)`.
    pub fn se(&mut self, value: i32) {
        let mapped = if value > 0 {
            2 * value.unsigned_abs() - 1
        } else {
            2 * value.unsigned_abs()
        };
        self.ue(mapped);
    }

    pub fn aligned(&self) -> bool {
        self.used == 0
    }

    /// Zero bits up to the next byte.
    pub fn align_zero(&mut self) {
        while !self.aligned() {
            self.bit(false);
        }
    }

    pub fn byte(&mut self, value: u8) {
        assert!(self.aligned());
        self.bytes.push(value);
    }

    /// `rbsp_trailing_bits`: a one, then zeros to the byte.
    pub fn trailing(mut self) -> Vec<u8> {
        self.bit(true);
        self.align_zero();
        self.bytes
    }
}

/// A NAL unit: its header byte and the RBSP with emulation prevention (7.4.1).
pub fn nal(ref_idc: u8, kind: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = vec![(ref_idc << 5) | kind];
    let mut zeros = 0;
    for &byte in rbsp {
        if zeros >= 2 && byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    out
}

/// The picture: `width` x `height` macroblocks (16 x 16 samples each).
#[derive(Debug, Clone, Copy)]
pub struct Size {
    pub width_mbs: u32,
    pub height_mbs: u32,
}

impl Size {
    pub fn pixels(self) -> (u32, u32) {
        (self.width_mbs * 16, self.height_mbs * 16)
    }
}

/// Baseline profile (66), level 3.0, picture order count type 2, no cropping, no VUI.
pub fn sps(size: Size) -> Vec<u8> {
    let mut b = Bits::default();
    b.u(8, 66); // profile_idc
    b.u(8, 0xC0); // constraint_set0 and constraint_set1
    b.u(8, 30); // level_idc
    b.ue(0); // seq_parameter_set_id
    b.ue(0); // log2_max_frame_num_minus4
    b.ue(2); // pic_order_cnt_type
    b.ue(1); // max_num_ref_frames
    b.u(1, 0); // gaps_in_frame_num_value_allowed_flag
    b.ue(size.width_mbs - 1);
    b.ue(size.height_mbs - 1);
    b.u(1, 1); // frame_mbs_only_flag
    b.u(1, 1); // direct_8x8_inference_flag
    b.u(1, 0); // frame_cropping_flag
    b.u(1, 0); // vui_parameters_present_flag
    nal(3, 7, &b.trailing())
}

/// CAVLC, one slice group, deblocking control present.
pub fn pps() -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(0); // pic_parameter_set_id
    b.ue(0); // seq_parameter_set_id
    b.u(1, 0); // entropy_coding_mode_flag
    b.u(1, 0); // bottom_field_pic_order_in_frame_present_flag
    b.ue(0); // num_slice_groups_minus1
    b.ue(0); // num_ref_idx_l0_default_active_minus1
    b.ue(0); // num_ref_idx_l1_default_active_minus1
    b.u(1, 0); // weighted_pred_flag
    b.u(2, 0); // weighted_bipred_idc
    b.se(0); // pic_init_qp_minus26
    b.se(0); // pic_init_qs_minus26
    b.se(0); // chroma_qp_index_offset
    b.u(1, 1); // deblocking_filter_control_present_flag
    b.u(1, 0); // constrained_intra_pred_flag
    b.u(1, 0); // redundant_pic_cnt_present_flag
    nal(3, 8, &b.trailing())
}

/// Eight bars, left to right: white, yellow, cyan, green, magenta, red, blue, black, as
/// limited-range Y, Cb, Cr (BT.601).
pub const BARS: [(u8, u8, u8); 8] = [
    (235, 128, 128),
    (210, 16, 146),
    (170, 166, 16),
    (145, 54, 34),
    (106, 202, 222),
    (81, 90, 240),
    (41, 240, 110),
    (16, 128, 128),
];

/// The bar of luma column `x` in a picture `width` samples wide.
pub fn bar(x: u32, width: u32) -> (u8, u8, u8) {
    BARS[(x * 8 / width) as usize]
}

/// One IDR slice of I_PCM macroblocks, from macroblock `first` for `count` macroblocks.
pub fn idr_slice(size: Size, idr_pic_id: u32, first: u32, count: u32) -> Vec<u8> {
    let (width, _) = size.pixels();
    let mut b = Bits::default();
    b.ue(first); // first_mb_in_slice
    b.ue(7); // slice_type: I, all slices of the picture
    b.ue(0); // pic_parameter_set_id
    b.u(4, 0); // frame_num (log2_max_frame_num = 4)
    b.ue(idr_pic_id);
    b.u(1, 0); // no_output_of_prior_pics_flag
    b.u(1, 0); // long_term_reference_flag
    b.se(0); // slice_qp_delta
    b.ue(1); // disable_deblocking_filter_idc: off
    for mb in first..first + count {
        let x0 = (mb % size.width_mbs) * 16;
        b.ue(25); // mb_type I_PCM
        b.align_zero(); // pcm_alignment_zero_bit
        for _row in 0..16 {
            for x in x0..x0 + 16 {
                b.byte(bar(x, width).0);
            }
        }
        for plane in [1, 2] {
            for _row in 0..8 {
                for cx in 0..8 {
                    let (_, cb, cr) = bar(x0 + cx * 2, width);
                    b.byte(if plane == 1 { cb } else { cr });
                }
            }
        }
    }
    nal(3, 5, &b.trailing())
}

/// The IDR picture in `slices` slices of whole macroblock rows (the last takes what is left).
pub fn idr_picture(size: Size, idr_pic_id: u32, slices: u32) -> Vec<Vec<u8>> {
    let total = size.width_mbs * size.height_mbs;
    let rows_each = (size.height_mbs / slices).max(1);
    let mut out = Vec::new();
    let mut first = 0;
    while first < total {
        let count = if out.len() as u32 + 1 >= slices {
            total - first
        } else {
            (rows_each * size.width_mbs).min(total - first)
        };
        out.push(idr_slice(size, idr_pic_id, first, count));
        first += count;
    }
    out
}

/// A slice that is not of an IDR picture (type 1), as far as a depacketizer looks: its first
/// macroblock and some bytes. Not meant to be decoded.
pub fn non_idr_slice(first: u32, length: usize) -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(first);
    b.ue(5); // slice_type P
    let mut rbsp = b.trailing();
    rbsp.resize(length.max(rbsp.len()), 0x5A);
    nal(2, 1, &rbsp)
}

/// High profile (100), level 4.0, picture order count type 0 with 8 bits, one reference frame:
/// a stream whose decoder has to think about the order of its pictures.
pub fn high_sps(size: Size) -> Vec<u8> {
    let mut b = Bits::default();
    b.u(8, 100); // profile_idc
    b.u(8, 0); // no constraint
    b.u(8, 40); // level_idc
    b.ue(0); // seq_parameter_set_id
    b.ue(1); // chroma_format_idc: 4:2:0
    b.ue(0); // bit_depth_luma_minus8
    b.ue(0); // bit_depth_chroma_minus8
    b.u(1, 0); // qpprime_y_zero_transform_bypass_flag
    b.u(1, 0); // seq_scaling_matrix_present_flag
    b.ue(0); // log2_max_frame_num_minus4
    b.ue(0); // pic_order_cnt_type
    b.ue(4); // log2_max_pic_order_cnt_lsb_minus4
    b.ue(1); // max_num_ref_frames
    b.u(1, 0); // gaps_in_frame_num_value_allowed_flag
    b.ue(size.width_mbs - 1);
    b.ue(size.height_mbs - 1);
    b.u(1, 1); // frame_mbs_only_flag
    b.u(1, 1); // direct_8x8_inference_flag
    b.u(1, 0); // frame_cropping_flag
    b.u(1, 0); // vui_parameters_present_flag
    nal(3, 7, &b.trailing())
}

/// A moving stream of [`high_sps`], made as it goes: in every picture one macroblock more has
/// its own flat colour. A key picture carries every macroblock, a dependent one only the one
/// that changes and leaves the rest as they were, so a wrong or missing picture before it
/// shows. [`Moving::luma`] is what a decoder must give back, exactly.
pub struct Moving {
    pub size: Size,
    /// A key picture every so many pictures.
    pub key_every: u32,
    /// Slices of one picture.
    pub slices: u32,
    /// The luma of every macroblock after the last picture.
    pub luma: Vec<u8>,
    made: u32,
}

impl Moving {
    pub fn new(size: Size, key_every: u32, slices: u32) -> Self {
        Self {
            size,
            key_every,
            slices,
            luma: vec![40; (size.width_mbs * size.height_mbs) as usize],
            made: 0,
        }
    }

    /// The next picture's units (a key picture without its parameter sets), and whether it is
    /// a key picture.
    pub fn next_picture(&mut self) -> (Vec<Vec<u8>>, bool) {
        let at = self.made % self.key_every;
        let total = self.size.width_mbs * self.size.height_mbs;
        let changed = self.made * 5 % total;
        self.luma[changed as usize] = 50 + (self.made * 37 % 180) as u8;
        let rows = self.size.height_mbs.div_ceil(self.slices);
        let each = rows * self.size.width_mbs;
        let units = (0..total.div_ceil(each))
            .map(|slice| {
                let first = slice * each;
                self.slice(at, first, each.min(total - first), changed)
            })
            .collect();
        self.made += 1;
        (units, at == 0)
    }

    fn slice(&self, at: u32, first: u32, count: u32, changed: u32) -> Vec<u8> {
        let key = at == 0;
        let mut b = Bits::default();
        b.ue(first); // first_mb_in_slice
        b.ue(if key { 7 } else { 5 }); // slice_type: I or P, all slices of the picture
        b.ue(0); // pic_parameter_set_id
        b.u(4, at % 16); // frame_num
        if key {
            b.ue(self.made / self.key_every % 8); // idr_pic_id
        }
        b.u(8, at * 2 % 256); // pic_order_cnt_lsb
        if key {
            b.u(1, 0); // no_output_of_prior_pics_flag
            b.u(1, 0); // long_term_reference_flag
        } else {
            b.u(1, 0); // num_ref_idx_active_override_flag
            b.u(1, 0); // ref_pic_list_modification_flag_l0
            b.u(1, 0); // adaptive_ref_pic_marking_mode_flag
        }
        b.se(0); // slice_qp_delta
        b.ue(1); // disable_deblocking_filter_idc: off
        let mut skipped = 0;
        for mb in first..first + count {
            if !key && mb != changed {
                skipped += 1;
                continue;
            }
            if !key {
                b.ue(skipped); // mb_skip_run
                skipped = 0;
            }
            b.ue(if key { 25 } else { 30 }); // mb_type I_PCM, in an I or a P slice
            b.align_zero(); // pcm_alignment_zero_bit
            for _ in 0..256 {
                b.byte(self.luma[mb as usize]);
            }
            for _ in 0..128 {
                b.byte(128);
            }
        }
        if skipped > 0 {
            b.ue(skipped);
        }
        nal(3, if key { 5 } else { 1 }, &b.trailing())
    }
}

/// The Annex B form of `units`: each after a four-byte start code.
pub fn annex_b<'a>(units: impl IntoIterator<Item = &'a Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    for unit in units {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(unit);
    }
    out
}

/// An RTP packetizer for one stream (payload type 96, 90 kHz).
pub struct Rtp {
    pub sequence: u16,
    pub ssrc: u32,
    /// The largest payload of one packet.
    pub mtu: usize,
}

impl Default for Rtp {
    fn default() -> Self {
        Self {
            sequence: 1000,
            ssrc: 0x1234_5678,
            mtu: 1400,
        }
    }
}

impl Rtp {
    fn packet(&mut self, timestamp: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0x80, (u8::from(marker) << 7) | 96];
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(&timestamp.to_be_bytes());
        out.extend_from_slice(&self.ssrc.to_be_bytes());
        out.extend_from_slice(payload);
        self.sequence = self.sequence.wrapping_add(1);
        out
    }

    /// One STAP-A packet holding `units` (all small).
    pub fn stap_a(&mut self, timestamp: u32, units: &[&[u8]], marker: bool) -> Vec<u8> {
        let nri = units.iter().map(|u| u[0] & 0x60).max().unwrap_or(0);
        let mut payload = vec![nri | 24];
        for unit in units {
            payload.extend_from_slice(&(unit.len() as u16).to_be_bytes());
            payload.extend_from_slice(unit);
        }
        self.packet(timestamp, marker, &payload)
    }

    /// One unit: a single packet when it fits, FU-A packets when not. `last` sets the
    /// marker on the unit's last packet.
    pub fn unit(&mut self, timestamp: u32, unit: &[u8], last: bool) -> Vec<Vec<u8>> {
        if unit.len() <= self.mtu {
            return vec![self.packet(timestamp, last, unit)];
        }
        let indicator = (unit[0] & 0xE0) | 28;
        let kind = unit[0] & 0x1F;
        let body = &unit[1..];
        let pieces: Vec<&[u8]> = body.chunks(self.mtu - 2).collect();
        let count = pieces.len();
        pieces
            .into_iter()
            .enumerate()
            .map(|(index, piece)| {
                let start = index == 0;
                let end = index + 1 == count;
                let header = (u8::from(start) << 7) | (u8::from(end) << 6) | kind;
                let mut payload = vec![indicator, header];
                payload.extend_from_slice(piece);
                self.packet(timestamp, last && end, &payload)
            })
            .collect()
    }

    /// Every packet of one picture made of `units`, the marker on the last.
    pub fn picture(&mut self, timestamp: u32, units: &[Vec<u8>]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for (index, unit) in units.iter().enumerate() {
            out.extend(self.unit(timestamp, unit, index + 1 == units.len()));
        }
        out
    }
}

/// One interleaved frame on channel `channel` (RFC 2326 10.12).
pub fn interleaved(channel: u8, packet: &[u8]) -> Vec<u8> {
    let mut out = vec![b'$', channel];
    out.extend_from_slice(&(packet.len() as u16).to_be_bytes());
    out.extend_from_slice(packet);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exp_golomb_is_written_as_the_standard_table_says() {
        let mut b = Bits::default();
        for value in [0, 1, 2, 3, 7] {
            b.ue(value);
        }
        // 1 010 011 00100 0001000
        assert_eq!(b.trailing(), vec![0b1010_0110, 0b0100_0001, 0b0001_0000]);
    }
}
