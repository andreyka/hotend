//! The still client against stand-in cameras on loopback, inside this process. Nothing here
//! leaves the machine: every stand-in listens on 127.0.0.1, and its H.264 is written by
//! test code ([`h264`]): no stored stream, no encoder.
#![cfg(feature = "lan-status")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/h264.rs"]
mod h264;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use h264::{Rtp, Size, annex_b, idr_picture, interleaved, non_idr_slice, pps, sps};
use hotend_printer::AccessCode;
use hotend_printer::ident::Serial;
use hotend_printer::lan::Trust;
use hotend_printer::lan::camera::{CameraTarget, Form, Limits, Refusal};
use hotend_printer::lan::still::{STILL_READ_FOR, still_limits, take_still};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use sha2::{Digest, Sha256};

const SERIAL: &str = "20P0TEST00000004";
const CODE: &str = "t3stc0de";
/// `bblp:t3stc0de` in base64 (RFC 4648).
const BASIC: &str = "Basic YmJscDp0M3N0YzBkZQ==";
const SIZE: Size = Size {
    width_mbs: 8,
    height_mbs: 4,
};

fn code() -> AccessCode {
    AccessCode::new(CODE.to_owned()).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if index <= chunk.len() {
                char::from(TABLE[((n >> shift) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

/// A server configuration with a made-up certificate naming the serial; its SHA-256.
fn certificate() -> (Arc<ServerConfig>, String) {
    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, SERIAL);
    let certificate = params.self_signed(&key).unwrap();
    let der: CertificateDer<'static> = certificate.der().clone();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![der.clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
        .unwrap();
    (Arc::new(config), hex(&Sha256::digest(der.as_ref())))
}

/// What a stand-in camera's stream holds after PLAY.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stream {
    /// Parameter sets in one STAP-A, a key picture in three slices (FU-A), then dependent
    /// pictures.
    Whole,
    /// A dependent picture first, then [`Stream::Whole`].
    DependentFirst,
    /// A key picture with one packet lost, then a second, whole one.
    GapThenWhole,
    /// The parameter sets only in the description's `sprop-parameter-sets`; the stream has
    /// the key picture alone.
    PropsInDescription,
    /// The parameter sets and the key picture come before the PLAY answer.
    BeforePlay,
    /// Dependent pictures only, for ten seconds.
    NeverKey,
    /// Large frames without a key picture, as fast as they go.
    Flood,
}

struct StandIn {
    port: u16,
    connections: Arc<AtomicUsize>,
    received: Arc<Mutex<Vec<u8>>>,
    sha256: String,
}

impl StandIn {
    fn start(stream: Stream) -> Self {
        let (config, sha256) = certificate();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(AtomicUsize::new(0));
        let received = Arc::new(Mutex::new(Vec::new()));
        let (count, record) = (Arc::clone(&connections), Arc::clone(&received));
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(socket) = socket else { continue };
                count.fetch_add(1, Ordering::SeqCst);
                let (record, config) = (Arc::clone(&record), Arc::clone(&config));
                std::thread::spawn(move || serve(stream, socket, config, &record));
            }
        });
        Self {
            port,
            connections,
            received,
            sha256,
        }
    }

    fn target(&self) -> CameraTarget {
        CameraTarget::new(
            Ipv4Addr::LOCALHOST,
            self.port,
            Serial::new(SERIAL).unwrap(),
            Form::Rtsp,
        )
        .unwrap()
    }

    fn still(&self) -> Result<hotend_printer::lan::still::Still, Refusal> {
        take_still(
            &self.target(),
            &Trust::Pinned(self.sha256.clone()),
            &code(),
            still_limits(Duration::from_secs(2)),
        )
    }

    fn requests(&self) -> Vec<String> {
        String::from_utf8_lossy(&self.received.lock().unwrap())
            .split("\r\n\r\n")
            .filter(|r| !r.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

fn read_request(stream: &mut impl Read, record: &Mutex<Vec<u8>>) -> Option<String> {
    let mut request = Vec::new();
    let mut byte = [0u8; 1];
    while !request.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        request.push(byte[0]);
        record.lock().unwrap().push(byte[0]);
    }
    Some(String::from_utf8_lossy(&request).into_owned())
}

fn header<'a>(request: &'a str, name: &str) -> Option<&'a str> {
    request.split("\r\n").find_map(|line| {
        let (n, v) = line.split_once(':')?;
        n.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

fn description(stream: Stream) -> String {
    let mut sdp = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=Stand-in\r\nm=video 0 RTP/AVP 96\r\n\
                   a=rtpmap:96 H264/90000\r\n"
        .to_owned();
    if stream == Stream::PropsInDescription {
        sdp.push_str(&format!(
            "a=fmtp:96 packetization-mode=1;sprop-parameter-sets={},{}\r\n",
            base64(&sps(SIZE)),
            base64(&pps())
        ));
    }
    sdp.push_str("a=control:track1\r\n");
    sdp
}

/// The packets of a whole key picture (`id`) with its parameter sets in one STAP-A.
fn key_picture(rtp: &mut Rtp, timestamp: u32, id: u32) -> Vec<Vec<u8>> {
    let (s, p) = (sps(SIZE), pps());
    let mut packets = vec![rtp.stap_a(timestamp, &[&s, &p], false)];
    packets.extend(rtp.picture(timestamp, &idr_picture(SIZE, id, 3)));
    packets
}

fn dependent(rtp: &mut Rtp, timestamp: u32) -> Vec<Vec<u8>> {
    rtp.picture(timestamp, &[non_idr_slice(0, 3000)])
}

fn frames(packets: Vec<Vec<u8>>) -> Vec<u8> {
    packets
        .iter()
        .flat_map(|packet| interleaved(0, packet))
        .collect()
}

fn serve(stream: Stream, socket: TcpStream, config: Arc<ServerConfig>, record: &Mutex<Vec<u8>>) {
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), socket);
    let mut rtp = Rtp::default();
    while let Some(request) = read_request(&mut tls, record) {
        let sequence = header(&request, "cseq").unwrap_or("0").to_owned();
        let method = request.split_whitespace().next().unwrap_or_default();
        if header(&request, "authorization") != Some(BASIC) {
            let answer = format!(
                "RTSP/1.0 401 Unauthorized\r\nCSeq: {sequence}\r\nWWW-Authenticate: Basic \
                 realm=\"cam\"\r\n\r\n"
            );
            if tls.write_all(answer.as_bytes()).is_err() {
                return;
            }
            continue;
        }
        let answer = match method {
            "DESCRIBE" => {
                let sdp = description(stream);
                format!(
                    "RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\nContent-Type: application/sdp\r\n\
                     Content-Length: {}\r\n\r\n{sdp}",
                    sdp.len()
                )
            }
            "SETUP" => format!(
                "RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\nSession: 77;timeout=60\r\n\
                 Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n\r\n"
            ),
            "PLAY" => format!("RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\nSession: 77\r\n\r\n"),
            _ => format!("RTSP/1.0 455 Method Not Valid\r\nCSeq: {sequence}\r\n\r\n"),
        };
        if method == "PLAY" && stream == Stream::BeforePlay {
            let early = frames(key_picture(&mut rtp, 9000, 0));
            if tls.write_all(&early).is_err() {
                return;
            }
        }
        if tls.write_all(answer.as_bytes()).is_err() {
            return;
        }
        if method == "PLAY" {
            play(stream, &mut tls, &mut rtp);
            return;
        }
    }
}

fn play(stream: Stream, tls: &mut impl Write, rtp: &mut Rtp) {
    let mut send = |bytes: Vec<u8>| tls.write_all(&bytes).is_ok();
    let rtcp = interleaved(1, &[0x80, 200, 0, 6, 0, 0, 0, 1]);
    let mut timestamp = 18000;
    let mut packets = Vec::new();
    match stream {
        Stream::Whole | Stream::BeforePlay => packets.extend(key_picture(rtp, timestamp, 1)),
        Stream::DependentFirst => {
            packets.extend(dependent(rtp, timestamp));
            timestamp += 3000;
            packets.extend(key_picture(rtp, timestamp, 1));
        }
        Stream::GapThenWhole => {
            let mut first = key_picture(rtp, timestamp, 1);
            first.remove(3);
            packets.extend(first);
            timestamp += 3000;
            packets.extend(key_picture(rtp, timestamp, 2));
        }
        Stream::PropsInDescription => {
            packets.extend(rtp.picture(timestamp, &idr_picture(SIZE, 1, 3)));
        }
        Stream::NeverKey | Stream::Flood => {}
    }
    if !send(rtcp.clone()) || !send(frames(packets)) {
        return;
    }
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        timestamp += 3000;
        let more = if stream == Stream::Flood {
            frames(rtp.picture(timestamp, &[non_idr_slice(0, 60_000)]))
        } else {
            std::thread::sleep(Duration::from_millis(30));
            frames(dependent(rtp, timestamp))
        };
        if !send(more) {
            return;
        }
    }
}

fn whole() -> Vec<u8> {
    let units: Vec<Vec<u8>> = [sps(SIZE), pps()]
        .into_iter()
        .chain(idr_picture(SIZE, 1, 3))
        .collect();
    annex_b(&units)
}

#[test]
fn a_whole_key_picture_is_taken_with_its_parameter_sets_and_nothing_after_it() {
    let stand_in = StandIn::start(Stream::Whole);
    let still = stand_in.still().unwrap();
    assert_eq!(still.slices, 3);
    assert_eq!(still.annex_b, whole());
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    let requests = stand_in.requests();
    let methods: Vec<&str> = requests
        .iter()
        .filter_map(|r| r.split_whitespace().next())
        .collect();
    assert_eq!(methods, ["DESCRIBE", "DESCRIBE", "SETUP", "PLAY"]);
    for request in &requests {
        assert_eq!(header(request, "user-agent"), Some("hotend"));
    }
}

#[test]
fn a_dependent_picture_before_the_key_picture_is_left_out() {
    let stand_in = StandIn::start(Stream::DependentFirst);
    let still = stand_in.still().unwrap();
    assert_eq!(still.annex_b, whole());
}

#[test]
fn a_key_picture_cut_by_a_lost_packet_is_dropped_and_the_next_whole_one_taken() {
    let stand_in = StandIn::start(Stream::GapThenWhole);
    let still = stand_in.still().unwrap();
    let units: Vec<Vec<u8>> = [sps(SIZE), pps()]
        .into_iter()
        .chain(idr_picture(SIZE, 2, 3))
        .collect();
    assert_eq!(still.annex_b, annex_b(&units));
}

#[test]
fn parameter_sets_given_only_in_the_description_are_used() {
    let stand_in = StandIn::start(Stream::PropsInDescription);
    let still = stand_in.still().unwrap();
    assert_eq!(still.annex_b, whole());
}

#[test]
fn a_key_picture_that_comes_before_the_play_answer_is_taken() {
    let stand_in = StandIn::start(Stream::BeforePlay);
    let still = stand_in.still().unwrap();
    let units: Vec<Vec<u8>> = [sps(SIZE), pps()]
        .into_iter()
        .chain(idr_picture(SIZE, 0, 3))
        .collect();
    assert_eq!(still.annex_b, annex_b(&units));
}

#[test]
fn a_stream_without_a_key_picture_is_refused_after_the_reading_time() {
    let stand_in = StandIn::start(Stream::NeverKey);
    let started = Instant::now();
    assert_eq!(stand_in.still(), Err(Refusal::NoKeyPicture));
    let took = started.elapsed();
    assert!(took >= STILL_READ_FOR, "{took:?}");
    assert!(took < STILL_READ_FOR + Duration::from_secs(2), "{took:?}");
}

#[test]
fn a_stream_past_the_byte_cap_is_refused() {
    let stand_in = StandIn::start(Stream::Flood);
    let limits = Limits {
        max_bytes: 512 * 1024,
        ..still_limits(Duration::from_secs(2))
    };
    let refused = take_still(
        &stand_in.target(),
        &Trust::Pinned(stand_in.sha256.clone()),
        &code(),
        limits,
    );
    assert_eq!(refused, Err(Refusal::StillTooLarge));
}

#[test]
fn the_framed_port_is_not_asked_for_a_still() {
    let target = CameraTarget::new(
        Ipv4Addr::LOCALHOST,
        1,
        Serial::new(SERIAL).unwrap(),
        Form::Frames,
    )
    .unwrap();
    assert!(matches!(
        take_still(
            &target,
            &Trust::Pinned("0".repeat(64)),
            &code(),
            still_limits(Duration::from_secs(1))
        ),
        Err(Refusal::Protocol(_))
    ));
}
