//! The camera test's receive-only look against stand-in cameras on loopback, inside this
//! process. Nothing here leaves the machine: every stand-in listens on 127.0.0.1.
//!
//! Each stand-in records every byte it is sent after the handshake and counts the
//! connections it accepts, so the tests hold what the look writes (DESCRIBE, SETUP, PLAY
//! for RTSP; the one sign-in packet for the framed form), that it opens one connection per
//! port, and that it stops at its time and byte limits.
#![cfg(feature = "camera-test")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hotend_printer::AccessCode;
use hotend_printer::ident::Serial;
use hotend_printer::lan::Trust;
use hotend_printer::lan::camera::{
    CameraTarget, Form, Limits, PortReport, Refusal, SignInTry, Transport, digest_response, look,
};
use hotend_printer::lan::tls::Issuers;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use sha2::{Digest, Sha256};

const SERIAL: &str = "20P0TEST00000003";
const CODE: &str = "t3stc0de";
/// `bblp:t3stc0de` in base64 (RFC 4648).
const BASIC: &str = "Basic YmJscDp0M3N0YzBkZQ==";

fn code() -> AccessCode {
    AccessCode::new(CODE.to_owned()).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The stand-in authority and a certificate it signs for `common_name`.
struct Certificates {
    authority_pem: String,
    config: Arc<ServerConfig>,
    sha256: String,
}

fn certificates(common_name: &str) -> Certificates {
    let authority_key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "Stand-in camera CA");
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    let authority_pem = params.self_signed(&authority_key).unwrap().pem();
    let issuer = rcgen::Issuer::new(params, authority_key);

    let key = rcgen::KeyPair::generate().unwrap();
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, common_name);
    let certificate = params.signed_by(&key, &issuer).unwrap();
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
    Certificates {
        authority_pem,
        config: Arc::new(config),
        sha256: hex(&Sha256::digest(der.as_ref())),
    }
}

/// What a stand-in camera does.
#[derive(Debug, Clone, Copy)]
enum Camera {
    /// RTSP asking for Basic, then a stream of interleaved packets.
    RtspBasic,
    /// RTSP asking for Digest, then a stream of interleaved packets.
    RtspDigest,
    /// RTSP asking for Digest; the first sign-in is answered stale with a new nonce.
    RtspDigestStale,
    /// RTSP asking for Digest, which it never accepts, and offering Basic, which it does.
    RtspDigestRefusedBasicTaken,
    /// RTSP offering Basic and Digest in one header line, its name in mixed case.
    RtspTwoInOneLine,
    /// RTSP asking for Digest and answering every sign-in stale with a new nonce.
    RtspAlwaysStale,
    /// RTSP asking for Digest without naming an algorithm, refusing any Authorization value
    /// that holds a field whose value is not in quotes.
    RtspQuotedOnly,
    /// RTSP asking for Digest; the first sign-in is refused with a new nonce, without stale.
    RtspNewNonce,
    /// RTSP asking for Digest with algorithm MD5 named, wanting it named in the answer.
    RtspNamedMd5,
    /// RTSP with Basic; two interleaved frames come before its PLAY answer.
    RtspFramesBeforePlay,
    /// RTSP with Basic; one interleaved frame comes before its SETUP answer.
    RtspFrameBeforeSetup,
    /// RTSP with Basic; an empty line comes before its SETUP answer.
    RtspBlankBeforeSetup,
    /// RTSP with Basic; PLAY is answered with something that is not RTSP.
    RtspPlayNeither,
    /// The framed form: after the right packet, JPEG pictures every `every`.
    Frames { every: Duration },
    /// The framed form: after the right packet, one 8-byte error reply, then it closes.
    FramesError,
    /// Takes the TCP connection and never answers.
    Silent,
    /// Takes the TCP connection and closes it at once.
    CloseAtOnce,
}

struct StandIn {
    port: u16,
    connections: Arc<AtomicUsize>,
    received: Arc<Mutex<Vec<u8>>>,
    sha256: String,
    authority_pem: String,
}

impl StandIn {
    fn start(camera: Camera) -> Self {
        Self::start_as(camera, SERIAL)
    }

    fn start_as(camera: Camera, common_name: &str) -> Self {
        let certificates = certificates(common_name);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(AtomicUsize::new(0));
        let received = Arc::new(Mutex::new(Vec::new()));
        let (count, record, config) = (
            Arc::clone(&connections),
            Arc::clone(&received),
            Arc::clone(&certificates.config),
        );
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(socket) = socket else { continue };
                count.fetch_add(1, Ordering::SeqCst);
                let (record, config) = (Arc::clone(&record), Arc::clone(&config));
                std::thread::spawn(move || serve(camera, socket, config, record));
            }
        });
        Self {
            port,
            connections,
            received,
            sha256: certificates.sha256,
            authority_pem: certificates.authority_pem,
        }
    }

    fn target(&self, form: Form) -> CameraTarget {
        CameraTarget::new(
            Ipv4Addr::LOCALHOST,
            self.port,
            Serial::new(SERIAL).unwrap(),
            form,
        )
        .unwrap()
    }

    fn pinned(&self) -> Trust {
        Trust::Pinned(self.sha256.clone())
    }

    fn received(&self) -> Vec<u8> {
        self.received.lock().unwrap().clone()
    }

    /// The RTSP methods it was sent, in order.
    fn methods(&self) -> Vec<String> {
        String::from_utf8_lossy(&self.received())
            .split("\r\n\r\n")
            .filter_map(|request| request.split_whitespace().next().map(str::to_owned))
            .collect()
    }
}

fn serve(
    camera: Camera,
    socket: TcpStream,
    config: Arc<ServerConfig>,
    record: Arc<Mutex<Vec<u8>>>,
) {
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    match camera {
        Camera::Silent => {
            std::thread::sleep(Duration::from_secs(10));
            return;
        }
        Camera::CloseAtOnce => return,
        _ => {}
    }
    let mut stream = StreamOwned::new(ServerConnection::new(config).unwrap(), socket);
    match camera {
        Camera::RtspBasic
        | Camera::RtspDigest
        | Camera::RtspDigestStale
        | Camera::RtspDigestRefusedBasicTaken
        | Camera::RtspTwoInOneLine
        | Camera::RtspAlwaysStale
        | Camera::RtspQuotedOnly
        | Camera::RtspNewNonce
        | Camera::RtspNamedMd5
        | Camera::RtspFramesBeforePlay
        | Camera::RtspFrameBeforeSetup
        | Camera::RtspBlankBeforeSetup
        | Camera::RtspPlayNeither => serve_rtsp(camera, &mut stream, &record),
        Camera::Frames { every } => serve_frames(every, &mut stream, &record),
        Camera::FramesError => serve_frames_error(&mut stream, &record),
        Camera::Silent | Camera::CloseAtOnce => {}
    }
}

/// Invented words of an error reply: an 8-byte reply whose first word is minus one.
const ERROR_HEADER: [u32; 4] = [8, 0x0001_0203, 0, 4];
const ERROR_CODE: [i32; 2] = [-1, 7];

fn serve_frames_error(
    stream: &mut StreamOwned<ServerConnection, TcpStream>,
    record: &Mutex<Vec<u8>>,
) {
    let mut packet = [0u8; 80];
    if stream.read_exact(&mut packet).is_err() {
        return;
    }
    record.lock().unwrap().extend_from_slice(&packet);
    let mut reply = Vec::new();
    for word in ERROR_HEADER {
        reply.extend_from_slice(&word.to_le_bytes());
    }
    for word in ERROR_CODE {
        reply.extend_from_slice(&word.to_le_bytes());
    }
    let _ = stream.write_all(&reply);
    let _ = stream.flush();
    stream.conn.send_close_notify();
    let _ = stream.flush();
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

fn quoted<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    let start = value.find(&format!("{name}=\""))? + name.len() + 2;
    value[start..].split('"').next()
}

fn signed_in(camera: Camera, request: &str, nonce: &str) -> bool {
    let Some(authorization) = header(request, "authorization") else {
        return false;
    };
    match camera {
        Camera::RtspBasic
        | Camera::RtspDigestRefusedBasicTaken
        | Camera::RtspFramesBeforePlay
        | Camera::RtspFrameBeforeSetup
        | Camera::RtspBlankBeforeSetup
        | Camera::RtspPlayNeither => authorization == BASIC,
        Camera::RtspQuotedOnly if !all_quoted(authorization) => false,
        Camera::RtspNamedMd5 if !authorization.ends_with(", algorithm=MD5") => false,
        Camera::RtspDigest
        | Camera::RtspDigestStale
        | Camera::RtspTwoInOneLine
        | Camera::RtspAlwaysStale
        | Camera::RtspQuotedOnly
        | Camera::RtspNewNonce
        | Camera::RtspNamedMd5 => {
            let mut words = request.split_whitespace();
            let method = words.next().unwrap_or_default();
            let target = words.next().unwrap_or_default();
            let uri = quoted(authorization, "uri").unwrap_or_default();
            let expected = digest_response("bblp", "cam", CODE, nonce, method, uri);
            // The uri signed is the request line's, as the same text.
            uri == target
                && quoted(authorization, "nonce") == Some(nonce)
                && quoted(authorization, "response") == Some(expected.as_str())
                && quoted(authorization, "username") == Some("bblp")
        }
        _ => false,
    }
}

/// Whether every field of a Digest value is `name="value"`, as a strict reader wants.
fn all_quoted(authorization: &str) -> bool {
    let Some(fields) = authorization.strip_prefix("Digest ") else {
        return false;
    };
    fields.split(", ").all(|field| {
        field.split_once('=').is_some_and(|(_, value)| {
            value.len() >= 2 && value.starts_with('"') && value.ends_with('"')
        })
    })
}

const SDP: &str = "v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=Stand-in\r\nm=video 0 RTP/AVP 96\r\n\
                   a=rtpmap:96 H264/90000\r\na=framesize:96 1280-720\r\na=control:track1\r\n";

fn serve_rtsp(camera: Camera, stream: &mut (impl Read + Write), record: &Mutex<Vec<u8>>) {
    let challenge = match camera {
        Camera::RtspBasic
        | Camera::RtspFramesBeforePlay
        | Camera::RtspFrameBeforeSetup
        | Camera::RtspBlankBeforeSetup
        | Camera::RtspPlayNeither => "Basic realm=\"cam\"",
        Camera::RtspNamedMd5 => "Digest realm=\"cam\", nonce=\"n0nce\", algorithm=MD5",
        _ => "Digest realm=\"cam\", nonce=\"n0nce\"",
    };
    let mut nonce = "n0nce".to_owned();
    let mut stales = 0;
    while let Some(request) = read_request(stream, record) {
        let sequence = header(&request, "cseq").unwrap_or("0").to_owned();
        let method = request.split_whitespace().next().unwrap_or_default();
        // A stale camera answers a sign-in stale even when it is right for the old nonce.
        let signed = header(&request, "authorization").is_some();
        let stale = signed
            && match camera {
                Camera::RtspDigestStale => stales == 0,
                Camera::RtspAlwaysStale => true,
                _ => false,
            };
        // A camera that gives a new nonce with every refusal, without saying stale.
        let renew = signed && matches!(camera, Camera::RtspNewNonce) && stales == 0;
        if stale || renew || !signed_in(camera, &request, &nonce) {
            let answer = if renew {
                stales += 1;
                nonce = format!("n0nce{stales}");
                format!(
                    "RTSP/1.0 401 Unauthorized\r\nCSeq: {sequence}\r\nWWW-Authenticate: Digest \
                     realm=\"cam\", nonce=\"{nonce}\"\r\n\r\n"
                )
            } else if stale {
                stales += 1;
                nonce = format!("n0nce{stales}");
                format!(
                    "RTSP/1.0 401 Unauthorized\r\nCSeq: {sequence}\r\nWWW-Authenticate: Digest \
                     realm=\"cam\", nonce=\"{nonce}\", stale=true\r\n\r\n"
                )
            } else if matches!(camera, Camera::RtspTwoInOneLine) {
                format!(
                    "RTSP/1.0 401 Unauthorized\r\nCSeq: {sequence}\r\nwww-AUTHENTICATE: Basic \
                     realm=\"cam\", Digest realm=\"cam\", nonce=\"n0nce\", algorithm=\"MD5\"\r\n\r\n"
                )
            } else {
                format!(
                    "RTSP/1.0 401 Unauthorized\r\nCSeq: {sequence}\r\nWWW-Authenticate: Basic \
                     realm=\"other\"\r\nWWW-Authenticate: {challenge}\r\n\r\n"
                )
            };
            if stream.write_all(answer.as_bytes()).is_err() {
                return;
            }
            continue;
        }
        let answer = match method {
            "DESCRIBE" => format!(
                "RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\nContent-Type: application/sdp\r\n\
                 Content-Length: {}\r\n\r\n{SDP}",
                SDP.len()
            ),
            "SETUP" => format!(
                "RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\nSession: 4242;timeout=60\r\n\
                 Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n\r\n"
            ),
            "PLAY" if header(&request, "session") == Some("4242") => {
                format!("RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\nSession: 4242\r\n\r\n")
            }
            _ => format!("RTSP/1.0 455 Method Not Valid\r\nCSeq: {sequence}\r\n\r\n"),
        };
        let answer = match (camera, method) {
            (Camera::RtspPlayNeither, "PLAY") => "HTTP/1.0 400 Bad Request\r\n\r\n".to_owned(),
            _ => answer,
        };
        // What some cameras put on the connection before an answer.
        let before: &[u8] = match (camera, method) {
            (Camera::RtspFramesBeforePlay, "PLAY") => {
                &[b'$', 0, 0, 4, 1, 2, 3, 4, b'$', 1, 0, 2, 9, 9]
            }
            (Camera::RtspFrameBeforeSetup, "SETUP") => &[b'$', 0, 0, 3, 1, 2, 3],
            (Camera::RtspBlankBeforeSetup, "SETUP") => b"\r\n",
            _ => &[],
        };
        if stream.write_all(before).is_err() {
            return;
        }
        if stream.write_all(answer.as_bytes()).is_err() {
            return;
        }
        if method == "PLAY" {
            // Interleaved packets of 1004 bytes until the client goes.
            let mut packet = vec![b'$', 0, 0x03, 0xE8];
            packet.extend_from_slice(&[0x80; 1000]);
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until && stream.write_all(&packet).is_ok() {
                std::thread::sleep(Duration::from_millis(2));
            }
            return;
        }
    }
}

/// A JPEG of 1280x720 as far as its frame header goes.
const JPEG: [u8; 20] = [
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x02, 0xD0, 0x05,
    0x00, 0x03, 0xFF, 0xD9,
];

fn serve_frames(every: Duration, stream: &mut (impl Read + Write), record: &Mutex<Vec<u8>>) {
    let mut packet = [0u8; 80];
    if stream.read_exact(&mut packet).is_err() {
        return;
    }
    record.lock().unwrap().extend_from_slice(&packet);
    let right = packet[..16] == [0x40, 0, 0, 0, 0, 0x30, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        && &packet[16..20] == b"bblp"
        && &packet[48..56] == CODE.as_bytes()
        && packet[56..].iter().all(|b| *b == 0);
    if !right {
        return;
    }
    // Pictures of 1 KiB until the client goes; anything it sends is recorded.
    let mut picture = JPEG.to_vec();
    picture.resize(1024, 0);
    let mut frame = (picture.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(&[0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    frame.extend_from_slice(&picture);
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until && stream.write_all(&frame).is_ok() {
        if !every.is_zero() {
            std::thread::sleep(every);
        }
    }
}

fn short() -> Limits {
    Limits {
        read_for: Duration::from_millis(600),
        ..Limits::default()
    }
}

/// Nothing that identifies the printer or the person is in the report.
fn holds_nothing_identifying(report: &PortReport, stand_in: &StandIn) {
    let text = report.lines().join("\n");
    for forbidden in [
        "127.0.0.1",
        SERIAL,
        CODE,
        &stand_in.sha256,
        "YmJscDp0M3N0YzBkZQ",
    ] {
        assert!(!text.contains(forbidden), "{forbidden} in:\n{text}");
    }
    assert!(!format!("{report:?}").contains(CODE));
}

#[test]
fn rtsp_with_basic_is_described_and_read_with_four_requests_on_one_connection() {
    let stand_in = StandIn::start(Camera::RtspBasic);
    let mut kept = Vec::new();
    let report = look(
        &stand_in.target(Form::Rtsp),
        &stand_in.pinned(),
        &code(),
        short(),
        Some(&mut kept),
    );
    assert_eq!(report.refusal, None, "{:#?}", report);
    assert!(report.connected);
    assert!(report.tls.is_some());
    assert_eq!(report.sign_in, Some("Basic"));
    assert_eq!(report.accepted, Some(true));
    assert_eq!(report.codec.as_deref(), Some("H264/90000"));
    assert_eq!(report.size, Some((1280, 720)));
    assert_eq!(
        report.stream,
        Some("RTSP, described in SDP; RTP carried on the connection")
    );
    assert!(report.bytes > 0 && !report.capped);
    assert_eq!(kept.len() as u64, report.bytes);
    assert_eq!(kept[0], b'$');
    assert!(
        report.read_ms >= 500 && report.read_ms < 2000,
        "{}",
        report.read_ms
    );
    assert_eq!(
        stand_in.methods(),
        ["DESCRIBE", "DESCRIBE", "SETUP", "PLAY"]
    );
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    let sent = String::from_utf8_lossy(&stand_in.received()).into_owned();
    assert!(sent.contains("/streaming/live/1/track1 RTSP/1.0"), "{sent}");
    assert!(
        sent.contains("Transport: RTP/AVP/TCP;unicast;interleaved=0-1"),
        "{sent}"
    );
    assert!(!sent.contains("TEARDOWN"), "{sent}");
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn rtsp_with_digest_signs_every_request_and_never_sends_the_code() {
    let stand_in = StandIn::start(Camera::RtspDigest);
    let authorities = Trust::Authorities(Issuers::from_pem(&stand_in.authority_pem).unwrap());
    let report = look(
        &stand_in.target(Form::Rtsp),
        &authorities,
        &code(),
        short(),
        None,
    );
    assert_eq!(report.refusal, None, "{:#?}", report);
    assert_eq!(report.sign_in, Some("Digest"));
    assert_eq!(report.accepted, Some(true));
    assert!(report.bytes > 0);
    assert_eq!(
        stand_in.methods(),
        ["DESCRIBE", "DESCRIBE", "SETUP", "PLAY"]
    );
    let sent = String::from_utf8_lossy(&stand_in.received()).into_owned();
    assert!(!sent.contains(CODE), "{sent}");
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn a_refused_code_on_rtsp_stops_after_the_second_describe() {
    let stand_in = StandIn::start(Camera::RtspBasic);
    let wrong = AccessCode::new("wr0ngc0de".to_owned()).unwrap();
    let report = look(
        &stand_in.target(Form::Rtsp),
        &stand_in.pinned(),
        &wrong,
        short(),
        None,
    );
    assert_eq!(report.refusal, Some(Refusal::NotAuthorised));
    assert_eq!(report.accepted, Some(false));
    assert_eq!(report.bytes, 0);
    assert_eq!(stand_in.methods(), ["DESCRIBE", "DESCRIBE"]);
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    assert!(
        report
            .lines()
            .join("\n")
            .contains("not authorised: the access code was not accepted")
    );
}

#[test]
fn another_certificate_is_left_before_anything_is_written() {
    let stand_in = StandIn::start(Camera::RtspBasic);
    let other = certificates(SERIAL).sha256;
    let report = look(
        &stand_in.target(Form::Rtsp),
        &Trust::Pinned(other),
        &code(),
        short(),
        None,
    );
    assert_eq!(report.refusal, Some(Refusal::OtherCertificate));
    assert!(report.connected && report.tls.is_none() && report.sign_in.is_none());
    // A certificate naming another serial, from the right authority.
    let named_other = StandIn::start_as(
        Camera::Frames {
            every: Duration::ZERO,
        },
        "20P0OTHER0000009",
    );
    let authorities = Trust::Authorities(Issuers::from_pem(&named_other.authority_pem).unwrap());
    let report_other = look(
        &named_other.target(Form::Frames),
        &authorities,
        &code(),
        short(),
        None,
    );
    assert_eq!(report_other.refusal, Some(Refusal::OtherCertificate));
    std::thread::sleep(Duration::from_millis(200));
    assert!(stand_in.received().is_empty());
    assert!(named_other.received().is_empty());
    let text = report.lines().join("\n");
    assert!(
        text.contains("stopped: another certificate than the linked one"),
        "{text}"
    );
    assert!(!report_other.lines().join("\n").contains("20P0OTHER"));
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn the_framed_form_sends_one_packet_and_reads_jpeg_pictures() {
    let stand_in = StandIn::start(Camera::Frames {
        every: Duration::from_millis(20),
    });
    let mut kept = Vec::new();
    let report = look(
        &stand_in.target(Form::Frames),
        &stand_in.pinned(),
        &code(),
        short(),
        Some(&mut kept),
    );
    assert_eq!(report.refusal, None, "{:#?}", report);
    assert_eq!(report.sign_in, Some("packet"));
    assert_eq!(report.accepted, Some(true));
    assert_eq!(report.codec.as_deref(), Some("JPEG"));
    assert_eq!(report.size, Some((1280, 720)));
    assert!(report.bytes >= 1040, "{}", report.bytes);
    assert_eq!(kept.len() as u64, report.bytes);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        stand_in.received().len(),
        80,
        "the sign-in packet and nothing else"
    );
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn a_refused_code_on_the_framed_form_is_a_close_after_the_sign_in() {
    let stand_in = StandIn::start(Camera::Frames {
        every: Duration::ZERO,
    });
    let wrong = AccessCode::new("wr0ngc0de".to_owned()).unwrap();
    let report = look(
        &stand_in.target(Form::Frames),
        &stand_in.pinned(),
        &wrong,
        short(),
        None,
    );
    assert_eq!(report.refusal, Some(Refusal::ClosedAfterSignIn));
    assert_eq!(report.accepted, None);
    assert_eq!(report.bytes, 0);
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn an_error_reply_on_the_framed_form_is_named_and_says_nothing_about_the_code() {
    let stand_in = StandIn::start(Camera::FramesError);
    let mut kept = Vec::new();
    let report = look(
        &stand_in.target(Form::Frames),
        &stand_in.pinned(),
        &code(),
        short(),
        Some(&mut kept),
    );
    assert_eq!(
        report.refusal,
        Some(Refusal::CameraError {
            header: ERROR_HEADER,
            code: ERROR_CODE,
        }),
        "{report:#?}"
    );
    assert_eq!(report.sign_in, Some("packet"));
    assert_eq!(report.accepted, None);
    assert_eq!(report.stream, None);
    assert_eq!(report.bytes, 24);
    assert_eq!(kept.len(), 24);
    let text = report.lines().join("\n");
    assert!(
        text.contains("the camera answered with an error: code words -1 and 7"),
        "{text}"
    );
    assert!(
        text.contains("access code: cannot be told (sign-in: packet)"),
        "{text}"
    );
    assert!(!text.contains("accepted"), "{text}");
    assert!(
        text.contains("hint: live view on the local network may be switched off"),
        "{text}"
    );
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn a_stream_that_sends_more_than_the_cap_is_cut_at_the_cap() {
    let stand_in = StandIn::start(Camera::Frames {
        every: Duration::ZERO,
    });
    let mut kept = Vec::new();
    let started = Instant::now();
    let report = look(
        &stand_in.target(Form::Frames),
        &stand_in.pinned(),
        &code(),
        Limits {
            max_bytes: 50_000,
            ..Limits::default()
        },
        Some(&mut kept),
    );
    assert_eq!(report.refusal, None, "{:#?}", report);
    assert!(report.capped);
    assert_eq!(report.bytes, 50_000);
    assert_eq!(kept.len(), 50_000);
    assert!(started.elapsed() < Duration::from_secs(4));
    assert!(
        report
            .lines()
            .join("\n")
            .contains("(stopped at the byte cap)")
    );
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn reading_stops_at_the_time_limit_and_never_past_five_seconds() {
    let stand_in = StandIn::start(Camera::Frames {
        every: Duration::from_millis(100),
    });
    let started = Instant::now();
    let report = look(
        &stand_in.target(Form::Frames),
        &stand_in.pinned(),
        &code(),
        Limits {
            read_for: Duration::from_secs(60),
            ..Limits::default()
        },
        None,
    );
    let took = started.elapsed();
    assert_eq!(report.refusal, None, "{:#?}", report);
    assert!(!report.capped && report.bytes > 0);
    assert!(
        (4900..6000).contains(&report.read_ms),
        "read for {} ms",
        report.read_ms
    );
    assert!(took < Duration::from_secs(7), "{took:?}");
}

#[test]
fn a_camera_that_never_answers_times_out_within_the_setup_limit() {
    let stand_in = StandIn::start(Camera::Silent);
    let started = Instant::now();
    let report = look(
        &stand_in.target(Form::Rtsp),
        &stand_in.pinned(),
        &code(),
        short(),
        None,
    );
    assert_eq!(report.refusal, Some(Refusal::TimedOut));
    assert!(report.connected && report.tls.is_none());
    assert!(started.elapsed() < Duration::from_secs(7));
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn a_port_closed_at_once_and_a_port_nobody_listens_on_are_told_apart() {
    let stand_in = StandIn::start(Camera::CloseAtOnce);
    let report = look(
        &stand_in.target(Form::Rtsp),
        &stand_in.pinned(),
        &code(),
        short(),
        None,
    );
    assert_eq!(report.refusal, Some(Refusal::ClosedAtOnce));
    assert!(report.connected);
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);

    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let target = CameraTarget::new(
        Ipv4Addr::LOCALHOST,
        port,
        Serial::new(SERIAL).unwrap(),
        Form::Frames,
    )
    .unwrap();
    let report = look(&target, &stand_in.pinned(), &code(), short(), None);
    assert_eq!(report.refusal, Some(Refusal::Refused));
    assert!(!report.connected);
    assert_eq!(
        report.lines(),
        [
            format!("port {port} (framed pictures over TLS)"),
            "  connection: not opened".to_owned(),
            "  stopped: refused: nothing listens on this port".to_owned(),
        ]
    );
}

#[test]
fn only_private_and_loopback_addresses_are_taken() {
    let serial = Serial::new(SERIAL).unwrap();
    assert!(CameraTarget::new(Ipv4Addr::new(8, 8, 8, 8), 322, serial.clone(), Form::Rtsp).is_err());
    assert!(CameraTarget::new(Ipv4Addr::new(192, 168, 1, 50), 322, serial, Form::Rtsp).is_ok());
}

fn rtsp_look(stand_in: &StandIn) -> PortReport {
    look(
        &stand_in.target(Form::Rtsp),
        &stand_in.pinned(),
        &code(),
        short(),
        None,
    )
}

/// A sign-in the camera took.
const fn taken(scheme: &'static str) -> SignInTry {
    SignInTry {
        scheme,
        accepted: true,
        stale: false,
        new_nonce: None,
    }
}

/// A Digest sign-in the camera refused.
const fn refused_digest(stale: bool, new_nonce: bool) -> SignInTry {
    SignInTry {
        scheme: "Digest",
        accepted: false,
        stale,
        new_nonce: Some(new_nonce),
    }
}

#[test]
fn a_stale_nonce_is_answered_once_more_with_the_new_one() {
    let stand_in = StandIn::start(Camera::RtspDigestStale);
    let report = rtsp_look(&stand_in);
    assert_eq!(report.refusal, None, "{report:#?}");
    assert_eq!(report.accepted, Some(true));
    assert_eq!(report.tries, [refused_digest(true, true), taken("Digest")]);
    assert_eq!(
        stand_in.methods(),
        ["DESCRIBE", "DESCRIBE", "DESCRIBE", "SETUP", "PLAY"]
    );
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    let text = report.lines().join("\n");
    assert!(
        text.contains(
            "sign-in try 1: Digest, not accepted, the camera said stale, the camera sent a new nonce"
        ),
        "{text}"
    );
    assert!(text.contains("sign-in try 2: Digest, accepted"), "{text}");
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn a_refused_digest_is_followed_by_basic_once_when_the_camera_offered_it() {
    let stand_in = StandIn::start(Camera::RtspDigestRefusedBasicTaken);
    let report = rtsp_look(&stand_in);
    assert_eq!(report.refusal, None, "{report:#?}");
    assert_eq!(report.sign_in, Some("Basic"));
    assert_eq!(report.accepted, Some(true));
    assert_eq!(report.tries, [refused_digest(false, false), taken("Basic")]);
    let schemes: Vec<&str> = report.offered.iter().map(|offer| offer.scheme).collect();
    assert_eq!(schemes, ["Basic", "Digest"]);
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    let text = report.lines().join("\n");
    assert!(
        text.contains("access code: accepted (sign-in: Basic)"),
        "{text}"
    );
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn two_challenges_in_one_header_line_are_both_read() {
    let stand_in = StandIn::start(Camera::RtspTwoInOneLine);
    let report = rtsp_look(&stand_in);
    assert_eq!(report.refusal, None, "{report:#?}");
    assert_eq!(report.sign_in, Some("Digest"));
    assert_eq!(report.tries, [taken("Digest")]);
    let schemes: Vec<&str> = report.offered.iter().map(|offer| offer.scheme).collect();
    assert_eq!(schemes, ["Basic", "Digest"]);
    assert_eq!(report.offered[1].algorithm.as_deref(), Some("MD5"));
    assert!(!report.offered[1].qop);
    assert_eq!(report.offered[1].realm, Some((3, true)));
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn at_most_three_sign_ins_are_sent_on_one_connection() {
    let stand_in = StandIn::start(Camera::RtspAlwaysStale);
    let report = rtsp_look(&stand_in);
    assert_eq!(report.refusal, Some(Refusal::NotAuthorised));
    assert_eq!(report.accepted, Some(false));
    assert_eq!(
        report.tries,
        [
            refused_digest(true, true),
            refused_digest(true, true),
            refused_digest(true, true)
        ]
    );
    assert_eq!(
        stand_in.methods(),
        ["DESCRIBE", "DESCRIBE", "DESCRIBE", "DESCRIBE"]
    );
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn an_unnamed_algorithm_is_not_named_in_the_answer_and_every_value_is_quoted() {
    let stand_in = StandIn::start(Camera::RtspQuotedOnly);
    let report = rtsp_look(&stand_in);
    assert_eq!(report.refusal, None, "{report:#?}");
    assert_eq!(report.tries, [taken("Digest")]);
    let sent = String::from_utf8_lossy(&stand_in.received()).into_owned();
    assert!(!sent.contains("algorithm="), "{sent}");
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn a_named_md5_is_named_in_the_answer() {
    let stand_in = StandIn::start(Camera::RtspNamedMd5);
    let report = rtsp_look(&stand_in);
    assert_eq!(report.refusal, None, "{report:#?}");
    assert_eq!(report.tries, [taken("Digest")]);
    let sent = String::from_utf8_lossy(&stand_in.received()).into_owned();
    assert!(sent.contains(", algorithm=MD5\r\n"), "{sent}");
}

#[test]
fn a_new_nonce_without_stale_is_answered_once_more() {
    let stand_in = StandIn::start(Camera::RtspNewNonce);
    let report = rtsp_look(&stand_in);
    assert_eq!(report.refusal, None, "{report:#?}");
    assert_eq!(report.tries, [refused_digest(false, true), taken("Digest")]);
    assert_eq!(
        stand_in.methods(),
        ["DESCRIBE", "DESCRIBE", "DESCRIBE", "SETUP", "PLAY"]
    );
    assert_eq!(stand_in.connections.load(Ordering::SeqCst), 1);
    let text = report.lines().join("\n");
    assert!(
        text.contains("sign-in try 1: Digest, not accepted, the camera sent a new nonce"),
        "{text}"
    );
    assert!(!text.contains("n0nce"), "{text}");
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn interleaved_frames_before_the_play_answer_are_read_past_and_counted() {
    let stand_in = StandIn::start(Camera::RtspFramesBeforePlay);
    let mut kept = Vec::new();
    let report = look(
        &stand_in.target(Form::Rtsp),
        &stand_in.pinned(),
        &code(),
        short(),
        Some(&mut kept),
    );
    assert_eq!(report.refusal, None, "{report:#?}");
    assert_eq!(
        report.transport,
        Some(Transport {
            interleaved: true,
            channels: Some((0, 1))
        })
    );
    // The two frames before the answer, then the stream's frames on channel 0.
    assert_eq!(report.frames[1], (1, 1), "{:?}", report.frames);
    assert!(
        report.frames[0].0 == 0 && report.frames[0].1 > 1,
        "{:?}",
        report.frames
    );
    assert!(!report.unframed);
    // They are received and kept like the stream.
    assert_eq!(
        &kept[..14],
        &[b'$', 0, 0, 4, 1, 2, 3, 4, b'$', 1, 0, 2, 9, 9]
    );
    assert_eq!(kept.len() as u64, report.bytes);
    assert_eq!(
        stand_in.methods(),
        ["DESCRIBE", "DESCRIBE", "SETUP", "PLAY"]
    );
    let text = report.lines().join("\n");
    assert!(
        text.contains("transport: interleaved on the connection, channels 0 and 1"),
        "{text}"
    );
    assert!(text.contains("interleaved frames: channel 0: "), "{text}");
    holds_nothing_identifying(&report, &stand_in);
}

#[test]
fn a_frame_or_an_empty_line_before_the_setup_answer_is_read_past() {
    for camera in [Camera::RtspFrameBeforeSetup, Camera::RtspBlankBeforeSetup] {
        let stand_in = StandIn::start(camera);
        let report = rtsp_look(&stand_in);
        assert_eq!(report.refusal, None, "{camera:?}: {report:#?}");
        assert!(report.bytes > 0, "{camera:?}");
        assert_eq!(
            stand_in.methods(),
            ["DESCRIBE", "DESCRIBE", "SETUP", "PLAY"]
        );
    }
}

#[test]
fn an_answer_that_is_not_rtsp_names_the_request_it_answered() {
    let stand_in = StandIn::start(Camera::RtspPlayNeither);
    let report = rtsp_look(&stand_in);
    assert!(
        matches!(
            report.refusal,
            Some(Refusal::NotRtsp {
                request: "PLAY",
                what: "other text",
                ..
            })
        ),
        "{report:#?}"
    );
    let text = report.lines().join("\n");
    assert!(
        text.contains("the answer to PLAY is not RTSP: other text came instead"),
        "{text}"
    );
    assert!(!text.contains("HTTP"), "{text}");
    holds_nothing_identifying(&report, &stand_in);
}
