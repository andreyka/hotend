//! A stand-in camera on loopback that keeps streaming, for the tests of the held stream (this
//! crate's) and of the watch view (`hotend-core`'s). It speaks RTSP over TLS with a made-up
//! certificate, sends key pictures at a steady interval with dependent pictures between them,
//! answers OPTIONS or not, and can stall, send garbage or close. It counts its connections.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hotend_printer::AccessCode;
use hotend_printer::ident::Serial;
use hotend_printer::lan::Trust;
use hotend_printer::lan::camera::{CameraTarget, Form};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

use super::h264::{Moving, Rtp, Size, high_sps, idr_picture, interleaved, non_idr_slice, pps, sps};
use super::stand_in::{BASIC, CODE, SERIAL, certificate, header, read_request};

pub const SIZE: Size = Size {
    width_mbs: 8,
    height_mbs: 4,
};

/// What the camera answers to OPTIONS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Options {
    Accept,
    /// With this status.
    Refuse(u16),
    Silent,
}

/// What happens to the stream, and when after PLAY.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Streams,
    /// Nothing more is sent; the connection stays.
    Stalls(Duration),
    /// Bytes that are neither frames nor an answer.
    Garbage(Duration),
    Closes(Duration),
    /// Dependent pictures only, as fast as they go.
    Floods,
}

#[derive(Debug, Clone, Copy)]
pub struct Plan {
    pub key_every: Duration,
    /// The SETUP answer's Session header.
    pub session: &'static str,
    /// Closes when no OPTIONS came for this long.
    pub expires: Option<Duration>,
    pub options: Options,
    pub fate: Fate,
    /// A stream that decodes ([`Moving`]): a key picture every 30 pictures, whatever
    /// `key_every` says.
    pub moving: bool,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            key_every: Duration::from_millis(100),
            session: "77",
            expires: None,
            options: Options::Accept,
            fate: Fate::Streams,
            moving: false,
        }
    }
}

/// What the camera saw.
#[derive(Debug, Default)]
pub struct Seen {
    pub connections: AtomicUsize,
    pub open: AtomicUsize,
    pub most_open: AtomicUsize,
    pub requests: Mutex<Vec<String>>,
    /// Pictures sent over all connections.
    pub pictures: AtomicUsize,
}

pub struct LiveCamera {
    pub port: u16,
    pub seen: Arc<Seen>,
    /// The plan of the next connection.
    pub plan: Arc<Mutex<Plan>>,
    sha256: String,
}

impl LiveCamera {
    pub fn start(plan: Plan) -> Self {
        let (config, sha256) = certificate();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Seen::default());
        let plan = Arc::new(Mutex::new(plan));
        let (record, plans) = (Arc::clone(&seen), Arc::clone(&plan));
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(socket) = socket else { continue };
                record.connections.fetch_add(1, Ordering::SeqCst);
                // A connection the client closed is noticed here a moment later. The client
                // waits for this one's first answer meanwhile, so one it still holds open
                // stays open through the wait and is counted.
                let noticed = Instant::now() + Duration::from_millis(200);
                while record.open.load(Ordering::SeqCst) > 0 && Instant::now() < noticed {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let open = record.open.fetch_add(1, Ordering::SeqCst) + 1;
                record.most_open.fetch_max(open, Ordering::SeqCst);
                let plan = *plans.lock().unwrap();
                let (record, config) = (Arc::clone(&record), Arc::clone(&config));
                std::thread::spawn(move || {
                    serve(plan, socket, config, &record);
                    record.open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Self {
            port,
            seen,
            plan,
            sha256,
        }
    }

    pub fn target(&self) -> CameraTarget {
        CameraTarget::new(
            Ipv4Addr::LOCALHOST,
            self.port,
            Serial::new(SERIAL).unwrap(),
            Form::Rtsp,
        )
        .unwrap()
    }

    pub fn trust(&self) -> Trust {
        Trust::Pinned(self.sha256.clone())
    }

    pub fn code(&self) -> AccessCode {
        AccessCode::new(CODE.to_owned()).unwrap()
    }

    pub fn connections(&self) -> usize {
        self.seen.connections.load(Ordering::SeqCst)
    }

    pub fn most_open(&self) -> usize {
        self.seen.most_open.load(Ordering::SeqCst)
    }

    pub fn requests(&self, method: &str) -> Vec<String> {
        let all = self.seen.requests.lock().unwrap();
        all.iter()
            .filter(|r| r.split_whitespace().next() == Some(method))
            .cloned()
            .collect()
    }

    /// Whether every connection is gone within `wait`.
    pub fn gone_within(&self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if self.seen.open.load(Ordering::SeqCst) == 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}

fn serve(plan: Plan, socket: TcpStream, config: Arc<ServerConfig>, seen: &Seen) {
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), socket);
    let record = Mutex::new(Vec::new());
    loop {
        let Some(request) = read_request(&mut tls, &record) else {
            return;
        };
        seen.requests.lock().unwrap().push(request.clone());
        let sequence = header(&request, "cseq").unwrap_or("0").to_owned();
        let method = request.split_whitespace().next().unwrap_or_default();
        let ok = format!("RTSP/1.0 200 OK\r\nCSeq: {sequence}\r\n");
        let answer = if header(&request, "authorization") != Some(BASIC) {
            format!(
                "RTSP/1.0 401 Unauthorized\r\nCSeq: {sequence}\r\nWWW-Authenticate: Basic \
                 realm=\"cam\"\r\n\r\n"
            )
        } else {
            match method {
                "DESCRIBE" => {
                    let sdp = "v=0\r\nm=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n\
                               a=control:track1\r\n";
                    format!(
                        "{ok}Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{sdp}",
                        sdp.len()
                    )
                }
                "SETUP" => format!(
                    "{ok}Session: {}\r\nTransport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n\r\n",
                    plan.session
                ),
                "PLAY" => format!("{ok}Session: 77\r\n\r\n"),
                _ => format!("RTSP/1.0 455 Method Not Valid\r\nCSeq: {sequence}\r\n\r\n"),
            }
        };
        if tls.write_all(answer.as_bytes()).is_err() {
            return;
        }
        if method == "PLAY" && answer.contains("200 OK") {
            stream(plan, &mut tls, seen);
            return;
        }
    }
}

type Tls = StreamOwned<ServerConnection, TcpStream>;

fn frames(packets: &[Vec<u8>]) -> Vec<u8> {
    packets.iter().flat_map(|p| interleaved(0, p)).collect()
}

fn stream(plan: Plan, tls: &mut Tls, seen: &Seen) {
    tls.sock
        .set_read_timeout(Some(Duration::from_millis(10)))
        .unwrap();
    let started = Instant::now();
    let mut asked = started;
    let mut next_key = started;
    let (mut rtp, mut timestamp, mut id) = (Rtp::default(), 9000u32, 0u32);
    let mut moving = Moving::new(SIZE, 30, 2);
    let mut incoming = Vec::new();
    loop {
        let mut send = true;
        match plan.fate {
            Fate::Closes(after) if started.elapsed() >= after => return,
            Fate::Stalls(after) if started.elapsed() >= after => send = false,
            Fate::Garbage(after) if started.elapsed() >= after => {
                let _ = tls.write_all(b"this is no frame");
                send = false;
            }
            _ => {}
        }
        if plan.expires.is_some_and(|after| asked.elapsed() >= after) {
            return;
        }
        if send {
            timestamp = timestamp.wrapping_add(3000);
            let packets = if plan.fate == Fate::Floods {
                rtp.picture(timestamp, &[non_idr_slice(0, 60_000)])
            } else if plan.moving {
                let (units, key) = moving.next_picture();
                let mut packets = Vec::new();
                if key {
                    packets.push(rtp.stap_a(timestamp, &[&high_sps(SIZE), &pps()], false));
                }
                packets.extend(rtp.picture(timestamp, &units));
                packets
            } else if Instant::now() >= next_key {
                next_key += plan.key_every;
                id += 1;
                let mut packets = vec![rtp.stap_a(timestamp, &[&sps(SIZE), &pps()], false)];
                packets.extend(rtp.picture(timestamp, &idr_picture(SIZE, id % 8, 3)));
                packets
            } else {
                rtp.picture(timestamp, &[non_idr_slice(0, 2000)])
            };
            if tls.write_all(&frames(&packets)).is_err() {
                return;
            }
            seen.pictures.fetch_add(1, Ordering::SeqCst);
        }
        if plan.fate == Fate::Floods {
            continue;
        }
        let mut buf = [0u8; 1024];
        match tls.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => incoming.extend_from_slice(&buf[..n]),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
        while let Some(end) = incoming.windows(4).position(|w| w == b"\r\n\r\n") {
            let request = String::from_utf8_lossy(&incoming[..end + 4]).into_owned();
            incoming.drain(..end + 4);
            asked = Instant::now();
            let sequence = header(&request, "cseq").unwrap_or("0").to_owned();
            seen.requests.lock().unwrap().push(request);
            let status = match plan.options {
                Options::Accept => "200 OK".to_owned(),
                Options::Refuse(code) => format!("{code} No"),
                Options::Silent => continue,
            };
            let answer = format!("RTSP/1.0 {status}\r\nCSeq: {sequence}\r\n\r\n");
            if tls.write_all(answer.as_bytes()).is_err() {
                return;
            }
        }
    }
}
