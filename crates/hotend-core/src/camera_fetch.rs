//! Fetching the camera's video decoder from Cisco, on the person's own press.
//!
//! A client of its own, used for nothing else: it asks only Cisco's two fixed addresses
//! ([`LIBRARY_URL`], [`LICENCE_URL`]) over HTTPS, through no proxy, follows no redirect,
//! sends no cookie or key, and reads each answer under a byte cap. The packed library must
//! have the size and SHA-256 pinned here; it is unpacked (bzip2) under a cap of its own, and
//! the unpacked file's SHA-256 must be the one `crate::camera` pins, which decides, before
//! anything is written. Cisco's licence must be plain text (UTF-8, else Windows-1252) and is
//! kept exactly as served. Both files are then written whole (a new file renamed into place)
//! into `<data>/codecs/openh264/`, the licence first, so a library that is there has its
//! licence beside it; when the library cannot be written and none was there before, the
//! licence is taken away again, so nothing of that fetch is kept.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use crate::camera::{OPENH264_FILE, OPENH264_SHA256, decoder_dir};
use crate::paths::DataDir;
use crate::util::sha256_hex;

/// Cisco's packed build of the decoder for Linux x86-64, release 2.7.0.
pub const LIBRARY_URL: &str = "https://ciscobinary.openh264.org/libopenh264-2.7.0-linux64.8.so.bz2";
/// Cisco's licence of its binary build.
pub const LICENCE_URL: &str = "https://www.openh264.org/BINARY_LICENSE.txt";
/// The licence's file name beside the library.
pub const LICENCE_FILE: &str = "BINARY_LICENSE.txt";
/// The packed file's size and SHA-256 as Cisco serves it; any other answer is refused
/// before it is unpacked.
pub const PACKED_SIZE: u64 = 628_667;
pub const PACKED_SHA256: &str = "44ad0dd2c5af2bac84d26f89f2eb4e268708b8739323d15d33837f7221ce4980";
/// The most the unpacked library may be (the pinned file is 1,701,040 bytes; the core
/// hashes nothing larger than this).
pub const MAX_UNPACKED: u64 = 16 * 1024 * 1024;
/// The most the licence may be.
pub const MAX_LICENCE: u64 = 64 * 1024;
/// How long the client may take to connect, and to finish one answer.
const CONNECT_FOR: Duration = Duration::from_secs(20);
const ANSWER_FOR: Duration = Duration::from_secs(120);

/// Why the decoder was not fetched. Each says a plain sentence; none names a path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    #[error("no video decoder is available for this system yet")]
    NotAvailable,
    #[error("Cisco's server could not be reached")]
    Unreachable,
    #[error("Cisco's server answered with status {0}")]
    Status(u16),
    #[error("Cisco's server sent more than Hotend accepts")]
    TooLarge,
    #[error("Cisco's server sent a file that is not the one Hotend expects, so it was not kept")]
    Differs,
    #[error("the decoder could not be unpacked")]
    Unpack,
    #[error("Cisco's licence did not arrive as plain text")]
    Licence,
    #[error("the decoder could not be written to the data folder")]
    Write,
}

impl FetchError {
    /// What the person is told: the error's own sentence, with a capital and a full stop.
    pub fn sentence(&self) -> String {
        let text = self.to_string();
        let mut chars = text.chars();
        let first = chars
            .next()
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_default();
        format!("{first}{}.", chars.as_str())
    }
}

/// Where the two files are asked for, and what they must be.
struct Source {
    library: String,
    licence: String,
    https_only: bool,
    packed_size: u64,
    packed_sha256: String,
    library_sha256: String,
}

impl Source {
    /// Cisco's own addresses, HTTPS only, with the pinned values.
    fn cisco() -> Self {
        Self {
            library: LIBRARY_URL.to_owned(),
            licence: LICENCE_URL.to_owned(),
            https_only: true,
            packed_size: PACKED_SIZE,
            packed_sha256: PACKED_SHA256.to_owned(),
            library_sha256: OPENH264_SHA256.to_owned(),
        }
    }
}

/// Fetches the decoder and Cisco's licence from Cisco into the data folder.
pub async fn fetch_decoder(data: &DataDir) -> Result<(), FetchError> {
    if !crate::camera::available_here() {
        return Err(FetchError::NotAvailable);
    }
    fetch_from(data, Source::cisco()).await
}

async fn fetch_from(data: &DataDir, source: Source) -> Result<(), FetchError> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .https_only(source.https_only)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_FOR)
        .timeout(ANSWER_FOR)
        .build()
        .map_err(|_| FetchError::Unreachable)?;
    // Kept as served, byte for byte; read only to see that it is plain text.
    let licence = get(&client, &source.licence, MAX_LICENCE).await?;
    plain_text(&licence)?;
    let packed = get(&client, &source.library, source.packed_size).await?;
    if packed.len() as u64 != source.packed_size || sha256_hex(&packed) != source.packed_sha256 {
        return Err(FetchError::Differs);
    }
    let dir = decoder_dir(data);
    tokio::task::spawn_blocking(move || {
        let library = unpack(&packed)?;
        if sha256_hex(&library) != source.library_sha256 {
            return Err(FetchError::Differs);
        }
        std::fs::create_dir_all(&dir).map_err(|_| FetchError::Write)?;
        let had_library =
            std::fs::symlink_metadata(dir.join(OPENH264_FILE)).is_ok_and(|meta| meta.is_file());
        write_whole(&dir, LICENCE_FILE, &licence)?;
        let written = write_whole(&dir, OPENH264_FILE, &library);
        if written.is_err() && !had_library {
            let _ = std::fs::remove_file(dir.join(LICENCE_FILE));
        }
        written
    })
    .await
    .map_err(|_| FetchError::Write)?
}

/// One answer's body, at most `cap` bytes; a larger one is refused as it arrives.
async fn get(client: &reqwest::Client, url: &str, cap: u64) -> Result<Vec<u8>, FetchError> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| FetchError::Unreachable)?;
    let status = response.status();
    if !status.is_success() {
        return Err(FetchError::Status(status.as_u16()));
    }
    if response.content_length().is_some_and(|length| length > cap) {
        return Err(FetchError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| FetchError::Unreachable)?
    {
        if (body.len() + chunk.len()) as u64 > cap {
            return Err(FetchError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The packed library unpacked, at most [`MAX_UNPACKED`] bytes.
fn unpack(packed: &[u8]) -> Result<Vec<u8>, FetchError> {
    let mut library = Vec::new();
    bzip2::read::BzDecoder::new(packed)
        .take(MAX_UNPACKED + 1)
        .read_to_end(&mut library)
        .map_err(|_| FetchError::Unpack)?;
    if library.len() as u64 > MAX_UNPACKED {
        return Err(FetchError::TooLarge);
    }
    Ok(library)
}

/// The characters Windows-1252 puts at 0x80 to 0x9F where Latin-1 has control characters;
/// the five places it leaves empty stay controls, which plain text refuses.
const WINDOWS_1252: [char; 32] = [
    '\u{20AC}', '\u{81}', '\u{201A}', '\u{192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2C6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8D}', '\u{17D}', '\u{8F}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2DC}', '\u{2122}', '\u{161}', '\u{203A}', '\u{153}', '\u{9D}', '\u{17E}', '\u{178}',
];

/// Bytes read as Windows-1252: Latin-1 but for 0x80 to 0x9F.
fn from_windows_1252(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => WINDOWS_1252[usize::from(b - 0x80)],
            _ => char::from(b),
        })
        .collect()
}

/// The licence as text: UTF-8, else Windows-1252; not empty, not a web page, no control
/// characters but line breaks and tabs.
fn plain_text(bytes: &[u8]) -> Result<String, FetchError> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => from_windows_1252(bytes),
    };
    let plain = !text.trim().is_empty()
        && !text.trim_start().starts_with('<')
        && text
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'));
    if plain {
        Ok(text)
    } else {
        Err(FetchError::Licence)
    }
}

/// Writes `bytes` as `dir/name` whole: a new file in the same folder, renamed into place.
fn write_whole(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), FetchError> {
    let mut file = tempfile::Builder::new()
        .prefix(".fetch-")
        .tempfile_in(dir)
        .map_err(|_| FetchError::Write)?;
    file.write_all(bytes).map_err(|_| FetchError::Write)?;
    file.as_file().sync_all().map_err(|_| FetchError::Write)?;
    file.persist(dir.join(name))
        .map_err(|_| FetchError::Write)?;
    Ok(())
}

/// Cisco's licence as fetched beside the decoder, if it is there and plain text.
pub fn licence_text(data: &DataDir) -> Option<String> {
    let path = decoder_dir(data).join(LICENCE_FILE);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_LICENCE {
        return None;
    }
    plain_text(&std::fs::read(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::io::Write as _;
    use std::sync::{Arc, Mutex};

    use axum::http::{HeaderValue, StatusCode, header};
    use axum::response::{IntoResponse, Response};

    use super::*;

    const LICENCE: &str = "Terms a test stands in for\n\
                           Invented words, nobody's licence.\n";

    /// A file standing in for the library; not Cisco's, so the tests pin its own hash.
    fn library() -> Vec<u8> {
        (0..200_000u32).map(|i| (i % 251) as u8).collect()
    }

    fn packed(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    /// One answer of the stand-in server.
    #[derive(Clone)]
    struct Answer {
        status: u16,
        body: Vec<u8>,
        location: Option<String>,
    }

    impl Answer {
        fn ok(body: &[u8]) -> Self {
            Self {
                status: 200,
                body: body.to_vec(),
                location: None,
            }
        }

        fn redirect(to: &str) -> Self {
            Self {
                status: 302,
                body: Vec::new(),
                location: Some(to.to_owned()),
            }
        }

        fn response(&self) -> Response {
            let mut response = (
                StatusCode::from_u16(self.status).unwrap(),
                self.body.clone(),
            )
                .into_response();
            if let Some(to) = &self.location {
                response
                    .headers_mut()
                    .insert(header::LOCATION, HeaderValue::from_str(to).unwrap());
            }
            response
        }
    }

    /// A loopback HTTP server answering the library's and the licence's paths, and a third
    /// path a redirect may point to; it records every path asked for.
    struct Server {
        base: String,
        asked: Arc<Mutex<Vec<&'static str>>>,
    }

    async fn serve(library: Answer, licence: Answer) -> Server {
        let asked: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let route = |name: &'static str, answer: Answer| {
            let asked = asked.clone();
            axum::routing::get(move || {
                let asked = asked.clone();
                let answer = answer.clone();
                async move {
                    asked.lock().unwrap().push(name);
                    answer.response()
                }
            })
        };
        let app = axum::Router::new()
            .route(
                "/libopenh264-2.7.0-linux64.8.so.bz2",
                route("library", library),
            )
            .route("/BINARY_LICENSE.txt", route("licence", licence))
            .route("/elsewhere", route("elsewhere", Answer::ok(b"elsewhere")));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Server {
            base: format!("http://{address}"),
            asked,
        }
    }

    impl Server {
        /// The source for this server, pinned to the stand-in library packed as `packed`.
        fn source(&self, packed: &[u8]) -> Source {
            Source {
                library: format!("{}/libopenh264-2.7.0-linux64.8.so.bz2", self.base),
                licence: format!("{}/BINARY_LICENSE.txt", self.base),
                https_only: false,
                packed_size: packed.len() as u64,
                packed_sha256: sha256_hex(packed),
                library_sha256: sha256_hex(&library()),
            }
        }

        fn asked(&self) -> Vec<&'static str> {
            self.asked.lock().unwrap().clone()
        }
    }

    struct Setup {
        _tmp: tempfile::TempDir,
        data: DataDir,
    }

    fn setup() -> Setup {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::resolve(Some(&tmp.path().join("d"))).unwrap();
        Setup { _tmp: tmp, data }
    }

    /// The decoder folder's entries, sorted; none when it does not exist.
    fn entries(setup: &Setup) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(decoder_dir(&setup.data))
            .map(|dir| {
                dir.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn only_ciscos_two_addresses_over_https_with_the_pinned_values() {
        let source = Source::cisco();
        assert!(source.https_only);
        assert_eq!(
            source.library,
            "https://ciscobinary.openh264.org/libopenh264-2.7.0-linux64.8.so.bz2"
        );
        assert_eq!(
            source.licence,
            "https://www.openh264.org/BINARY_LICENSE.txt"
        );
        assert_eq!(
            source.library,
            format!("https://ciscobinary.openh264.org/{OPENH264_FILE}.bz2")
        );
        assert_eq!(source.library_sha256, OPENH264_SHA256);
        assert_eq!(source.packed_size, PACKED_SIZE);
    }

    #[tokio::test]
    async fn the_decoder_and_its_licence_are_written_whole_into_the_codecs_folder() {
        let setup = setup();
        let packed = packed(&library());
        let server = serve(Answer::ok(&packed), Answer::ok(LICENCE.as_bytes())).await;
        fetch_from(&setup.data, server.source(&packed))
            .await
            .unwrap();
        assert_eq!(server.asked(), ["licence", "library"]);
        assert_eq!(entries(&setup), [LICENCE_FILE, OPENH264_FILE]);
        let dir = decoder_dir(&setup.data);
        assert_eq!(std::fs::read(dir.join(OPENH264_FILE)).unwrap(), library());
        assert_eq!(licence_text(&setup.data).unwrap(), LICENCE);
        // The record the window reads carries the licence.
        let record = crate::camera::CameraDecoder::of(&setup.data);
        assert_eq!(record.licence.as_deref(), Some(LICENCE));
    }

    #[test]
    fn the_record_has_no_licence_while_nothing_is_fetched() {
        let setup = setup();
        assert_eq!(crate::camera::CameraDecoder::of(&setup.data).licence, None);
    }

    #[tokio::test]
    async fn a_fetch_again_replaces_the_files_whole() {
        let setup = setup();
        let dir = decoder_dir(&setup.data);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(OPENH264_FILE), b"an older file").unwrap();
        let packed = packed(&library());
        let server = serve(Answer::ok(&packed), Answer::ok(LICENCE.as_bytes())).await;
        fetch_from(&setup.data, server.source(&packed))
            .await
            .unwrap();
        assert_eq!(std::fs::read(dir.join(OPENH264_FILE)).unwrap(), library());
        assert_eq!(entries(&setup), [LICENCE_FILE, OPENH264_FILE]);
    }

    #[tokio::test]
    async fn an_unpacked_file_that_is_not_the_pinned_one_is_not_kept() {
        let setup = setup();
        let other = packed(b"a different library");
        let server = serve(Answer::ok(&other), Answer::ok(LICENCE.as_bytes())).await;
        // The packed pins match what is served; the unpacked hash does not.
        let source = server.source(&other);
        assert_eq!(
            fetch_from(&setup.data, source).await,
            Err(FetchError::Differs)
        );
        assert!(entries(&setup).is_empty());
    }

    #[tokio::test]
    async fn a_packed_file_that_is_not_the_pinned_one_is_not_unpacked() {
        let setup = setup();
        let packed = packed(&library());
        let mut changed = packed.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        let server = serve(Answer::ok(&changed), Answer::ok(LICENCE.as_bytes())).await;
        assert_eq!(
            fetch_from(&setup.data, server.source(&packed)).await,
            Err(FetchError::Differs)
        );
        assert!(entries(&setup).is_empty());
    }

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let setup = setup();
        let packed = packed(&library());
        let server = serve(
            Answer::redirect("/elsewhere"),
            Answer::ok(LICENCE.as_bytes()),
        )
        .await;
        assert_eq!(
            fetch_from(&setup.data, server.source(&packed)).await,
            Err(FetchError::Status(302))
        );
        assert_eq!(server.asked(), ["licence", "library"]);
        assert!(entries(&setup).is_empty());

        let server = serve(Answer::ok(&packed), Answer::redirect("/elsewhere")).await;
        assert_eq!(
            fetch_from(&setup.data, server.source(&packed)).await,
            Err(FetchError::Status(302))
        );
        assert_eq!(server.asked(), ["licence"]);
        assert!(entries(&setup).is_empty());
    }

    #[tokio::test]
    async fn an_answer_larger_than_its_cap_is_refused() {
        let setup = setup();
        let packed = packed(&library());
        let mut longer = packed.clone();
        longer.push(0);
        let server = serve(Answer::ok(&longer), Answer::ok(LICENCE.as_bytes())).await;
        assert_eq!(
            fetch_from(&setup.data, server.source(&packed)).await,
            Err(FetchError::TooLarge)
        );
        let long_licence = vec![b'a'; (MAX_LICENCE + 1) as usize];
        let server = serve(Answer::ok(&packed), Answer::ok(&long_licence)).await;
        assert_eq!(
            fetch_from(&setup.data, server.source(&packed)).await,
            Err(FetchError::TooLarge)
        );
        assert_eq!(server.asked(), ["licence"]);
        assert!(entries(&setup).is_empty());
    }

    #[tokio::test]
    async fn a_licence_that_is_not_plain_text_stops_the_fetch_before_the_library() {
        let setup = setup();
        let packed = packed(&library());
        let server = serve(Answer::ok(&packed), Answer::ok(b"<html>Moved</html>")).await;
        assert_eq!(
            fetch_from(&setup.data, server.source(&packed)).await,
            Err(FetchError::Licence)
        );
        assert_eq!(server.asked(), ["licence"]);
        assert!(entries(&setup).is_empty());
    }

    #[tokio::test]
    async fn an_error_status_is_said_and_nothing_is_written() {
        let setup = setup();
        let packed = packed(&library());
        let missing = Answer {
            status: 404,
            body: Vec::new(),
            location: None,
        };
        let server = serve(missing, Answer::ok(LICENCE.as_bytes())).await;
        assert_eq!(
            fetch_from(&setup.data, server.source(&packed)).await,
            Err(FetchError::Status(404))
        );
        assert!(entries(&setup).is_empty());
    }

    #[tokio::test]
    async fn the_cisco_client_refuses_an_address_that_is_not_https() {
        let setup = setup();
        let packed = packed(&library());
        let server = serve(Answer::ok(&packed), Answer::ok(LICENCE.as_bytes())).await;
        let source = Source {
            https_only: true,
            ..server.source(&packed)
        };
        assert_eq!(
            fetch_from(&setup.data, source).await,
            Err(FetchError::Unreachable)
        );
        assert!(server.asked().is_empty());
    }

    #[test]
    fn the_licence_must_be_plain_text() {
        assert!(plain_text(LICENCE.as_bytes()).is_ok());
        assert_eq!(plain_text(b""), Err(FetchError::Licence));
        assert_eq!(plain_text(b"  \n"), Err(FetchError::Licence));
        assert_eq!(plain_text(b"<html>moved</html>"), Err(FetchError::Licence));
        assert_eq!(plain_text(b"text\x00more"), Err(FetchError::Licence));
        // A place Windows-1252 leaves empty is a control character, as in Latin-1.
        assert_eq!(plain_text(b"text \x81 more"), Err(FetchError::Licence));
    }

    /// Invented words with curly quotes, a dash and a copyright sign.
    const CURLY: &str = "\u{2018}Ours\u{2019} \u{2014} \u{201C}made up\u{201D} \u{A9} 2026\n";

    #[test]
    fn a_licence_reads_as_utf_8_or_else_as_windows_1252() {
        assert_eq!(plain_text(CURLY.as_bytes()).unwrap(), CURLY);
        let windows: &[u8] = b"\x91Ours\x92 \x97 \x93made up\x94 \xA9 2026\n";
        assert_eq!(plain_text(windows).unwrap(), CURLY);
        assert_eq!(from_windows_1252(b"\x80\x9F\xE9"), "\u{20AC}\u{178}\u{E9}");
    }

    #[tokio::test]
    async fn a_licence_in_windows_1252_is_kept_byte_for_byte_and_shown_as_text() {
        let setup = setup();
        let packed = packed(&library());
        let windows: &[u8] = b"\x91Ours\x92 \x97 \x93made up\x94 \xA9 2026\n";
        let server = serve(Answer::ok(&packed), Answer::ok(windows)).await;
        fetch_from(&setup.data, server.source(&packed))
            .await
            .unwrap();
        let dir = decoder_dir(&setup.data);
        assert_eq!(std::fs::read(dir.join(LICENCE_FILE)).unwrap(), windows);
        assert_eq!(licence_text(&setup.data).unwrap(), CURLY);
    }

    #[tokio::test]
    async fn a_first_fetch_whose_library_cannot_be_written_keeps_no_licence() {
        let setup = setup();
        let dir = decoder_dir(&setup.data);
        // A folder where the library would go: the rename onto it fails.
        std::fs::create_dir_all(dir.join(OPENH264_FILE)).unwrap();
        let packed = packed(&library());
        let server = serve(Answer::ok(&packed), Answer::ok(LICENCE.as_bytes())).await;
        assert_eq!(
            fetch_from(&setup.data, server.source(&packed)).await,
            Err(FetchError::Write)
        );
        assert_eq!(entries(&setup), [OPENH264_FILE]);
        assert!(!dir.join(LICENCE_FILE).exists());
        assert_eq!(crate::camera::CameraDecoder::of(&setup.data).licence, None);
    }

    #[test]
    fn an_unpacked_file_over_its_cap_is_refused() {
        let big = vec![0u8; (MAX_UNPACKED + 1) as usize];
        assert_eq!(unpack(&packed(&big)), Err(FetchError::TooLarge));
        assert_eq!(unpack(b"not bzip2"), Err(FetchError::Unpack));
    }

    #[test]
    fn a_licence_reached_through_a_link_is_not_shown() {
        let setup = setup();
        let dir = decoder_dir(&setup.data);
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.txt");
        std::fs::write(&real, LICENCE).unwrap();
        std::os::unix::fs::symlink(&real, dir.join(LICENCE_FILE)).unwrap();
        assert_eq!(licence_text(&setup.data), None);
    }

    /// The files under the core's src/ whose text contains `needle`, sorted.
    fn files_naming(needle: &str) -> Vec<String> {
        fn walk(base: &Path, dir: &Path, needle: &str, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(base, &path, needle, out);
                } else if std::fs::read_to_string(&path).is_ok_and(|text| text.contains(needle)) {
                    let rel = path.strip_prefix(base).unwrap();
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = Vec::new();
        walk(&base, &base, needle, &mut out);
        out.sort();
        out
    }

    #[test]
    fn no_assistant_tool_and_no_review_path_reaches_the_fetch() {
        // No tool offered to the assistant is about the decoder.
        for spec in crate::gateway::tools::tool_specs() {
            for word in ["decoder", "openh264", "cisco"] {
                assert!(!spec.name.to_lowercase().contains(word), "{}", spec.name);
                assert!(
                    !spec.description.to_lowercase().contains(word),
                    "{}",
                    spec.name
                );
            }
        }
        // In the core only the window's op calls the fetch, and nothing calls that op: the
        // agent's tools (gateway), the review and the agent supervisor name neither.
        assert_eq!(
            files_naming("fetch_decoder("),
            ["camera_fetch.rs", "core/camera_ops.rs"]
        );
        assert_eq!(
            files_naming("camera_decoder_fetch("),
            ["camera_fetch.rs", "core/camera_ops.rs"]
        );
        assert_eq!(
            files_naming("camera_fetch::"),
            ["camera.rs", "camera_fetch.rs", "core/camera_ops.rs"]
        );
    }

    #[test]
    fn every_reason_reads_as_a_sentence() {
        assert_eq!(
            FetchError::Status(503).sentence(),
            "Cisco's server answered with status 503."
        );
        assert_eq!(
            FetchError::Differs.sentence(),
            "Cisco's server sent a file that is not the one Hotend expects, so it was not kept."
        );
    }
}
