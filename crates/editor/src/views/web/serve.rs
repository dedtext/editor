//! The answers to a webview's requests for a site's files.
//!
//! A file is addressed by its absolute path under the origin of [`SCHEME`], so a page's relative links reach the
//! files in its folder. The editor's own files are under [`ASSETS`] instead.

use std::borrow::Cow;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;

use wry::RequestAsyncResponder;
use wry::http::{Request, Response, StatusCode, header};

use super::{SCHEME, Site};
use crate::system::work::{Work, lock};
use crate::workspace::FilePath;
use crate::workspace::paths;

/// The folder of the origin under which the editor's own files are served.
const ASSETS: &str = "/.ded/";

/// The policy of a page that is not trusted.
const UNTRUSTED: &str = "default-src 'self' data: blob:; script-src 'none'; object-src 'none'; \
    style-src 'self' 'unsafe-inline' data:; form-action 'none'";

/// The most bytes that one answer to a request for a range carries, so that a player streams a large file.
pub(super) const SLICE: u64 = 4 << 20;

/// Returns the editor's origin.
fn origin() -> String {
    match cfg!(target_os = "windows") {
        true => format!("http://{SCHEME}.localhost"),
        false => format!("{SCHEME}://localhost"),
    }
}

/// Addresses the file at the absolute path `path` on the editor's origin.
pub(crate) fn address(path: &Path) -> String {
    let path = FilePath::from(path).to_string();
    let path = if path.starts_with('/') { path } else { format!("/{path}") };
    format!("{}{}", origin(), encode(&path))
}

/// Addresses the editor's own file called `name`.
pub(crate) fn asset_url(name: &str) -> String {
    format!("{}{ASSETS}{}", origin(), encode(name))
}

/// Whether `url` is on the origin of the editor's pages.
pub(crate) fn on_editor_origin(url: &str) -> bool {
    url.strip_prefix(&origin()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether `url` is an address on the web or of mail.
pub(crate) fn web(url: &str) -> bool {
    let scheme = url.split_once(':').map(|(scheme, _)| scheme.to_ascii_lowercase());
    matches!(scheme.as_deref(), Some("http" | "https" | "mailto")) && !on_editor_origin(url)
}

/// Percent-encodes each byte of `path` that may not stand bare in an address's path.
pub(crate) fn encode(path: &str) -> String {
    escaped(path, b"/-._~:@!$&'()*+,;=")
}

/// Percent-encodes each byte of `value` that may not stand bare in a value of an address's query.
pub(crate) fn encode_query(value: &str) -> String {
    escaped(value, b"-._~")
}

/// Percent-encodes each byte of `text` that is not a letter or digit and not in `bare`.
fn escaped(text: &str, bare: &[u8]) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b.is_ascii_alphanumeric() || bare.contains(&b) {
            true => out.push(b.into()),
            false => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decodes the percent-encoded bytes of `path`.
pub(crate) fn decode(path: &str) -> Option<String> {
    String::from_utf8(paths::unescaped(path)).ok()
}

/// Finds the file at the path of an address.
pub(crate) fn local_file(path: &str) -> Option<PathBuf> {
    let path = decode(path)?;
    // Windows names a drive after the slash, as in `/C:/Users`.
    let path = match cfg!(target_os = "windows") {
        true => PathBuf::from(path.trim_start_matches('/')),
        false => PathBuf::from(path),
    };
    let climbs = path.components().any(|part| matches!(part, Component::ParentDir));
    (path.is_absolute() && !climbs).then_some(path)
}

/// Responds to the request of a page of `site` with a file or the overlaid text.
pub(super) fn respond(
    site: &std::sync::Arc<Site>,
    request: Request<Vec<u8>>,
    responder: RequestAsyncResponder,
) {
    if site.browses {
        return responder.respond(status(StatusCode::FORBIDDEN));
    }
    let path = request.uri().path().to_string();
    if let Some(name) = path.strip_prefix(ASSETS) {
        let name = decode(name).unwrap_or_default();
        let response = match asset(site.assets, &name) {
            Some((bytes, true)) => {
                let mime = mime(&name);
                let unpack = Work::start_for(&site.waker, None, move |_| {
                    let response = match unbrotli(bytes) {
                        Ok(body) => ok(mime, Cow::Owned(body), None),
                        Err(_) => status(StatusCode::INTERNAL_SERVER_ERROR),
                    };
                    responder.respond(response);
                    Ok(())
                });
                lock(&site.reads).push(unpack);
                return;
            }
            Some((bytes, false)) => ok(mime(&name), Cow::Borrowed(bytes), None),
            None => status(StatusCode::NOT_FOUND),
        };
        return responder.respond(response);
    }
    let policy = (!site.trusted.load(Ordering::Relaxed)).then_some(UNTRUSTED);
    let Some(file) = local_file(&path).filter(|file| file.starts_with(&site.root)) else {
        return responder.respond(status(StatusCode::FORBIDDEN));
    };
    let range = request.headers().get(header::RANGE).and_then(|range| range.to_str().ok());
    let range = range.map(str::to_string);
    // The handler runs on the main thread, so it only clones a pointer to the text, and `Work` copies it or reads.
    let text =
        lock(&site.text).as_ref().filter(|(at, _)| *at == file).map(|(_, text)| text.clone());
    let read = Work::start_for(&site.waker, None, move |_| {
        let response = match text {
            Some(text) => slice(text.as_bytes(), range.as_deref(), mime(&path), policy),
            None => read_file(&file, range.as_deref(), mime(&path), policy),
        };
        responder.respond(response);
        Ok(())
    });
    lock(&site.reads).push(read);
}

/// The part of a file that a request asks for.
#[derive(Debug, PartialEq)]
pub(super) enum Span {
    Whole,
    Part(Range<u64>),
    /// A range that starts past the end of the file.
    Unsatisfiable,
}

/// Reads the `Range` header of a request for a file of `len` bytes.
///
/// Only the first range of a list is served, and a part is at most [`SLICE`] bytes. A header that does not parse asks
/// for the whole file.
pub(super) fn span(range: Option<&str>, len: u64) -> Span {
    let Some(first) = range.and_then(|range| range.trim().strip_prefix("bytes=")) else {
        return Span::Whole;
    };
    let first = first.split(',').next().unwrap_or_default().trim();
    let Some((start, end)) = first.split_once('-') else { return Span::Whole };
    let (start, end) = (start.trim(), end.trim());
    let number = |text: &str| text.parse::<u64>().ok();
    let (start, end) = match (start.is_empty(), end.is_empty()) {
        (true, true) => return Span::Whole,
        (true, false) => {
            let Some(suffix) = number(end) else { return Span::Whole };
            if suffix == 0 {
                return Span::Unsatisfiable;
            }
            (len.saturating_sub(suffix), len)
        }
        (false, _) => {
            let Some(start) = number(start) else { return Span::Whole };
            let end = match end.is_empty() {
                true => len,
                false => match number(end) {
                    Some(end) if end >= start => end.saturating_add(1).min(len),
                    _ => return Span::Whole,
                },
            };
            (start, end)
        }
    };
    match start < len {
        true => Span::Part(start..end.min(start.saturating_add(SLICE))),
        false => Span::Unsatisfiable,
    }
}

/// Responds with the part of `bytes` that `range` asks for.
pub(super) fn slice(
    bytes: &[u8],
    range: Option<&str>,
    mime: &str,
    policy: Option<&str>,
) -> Response<Cow<'static, [u8]>> {
    let len = bytes.len() as u64;
    match span(range, len) {
        Span::Whole => ok(mime, Cow::Owned(bytes.to_vec()), policy),
        Span::Part(part) => {
            let body = bytes[part.start as usize..part.end as usize].to_vec();
            partial(mime, part, len, body, policy)
        }
        Span::Unsatisfiable => unsatisfiable(len),
    }
}

/// Responds with the part of the file at `file` that `range` asks for, reading only that part.
pub(super) fn read_file(
    file: &Path,
    range: Option<&str>,
    mime: &str,
    policy: Option<&str>,
) -> Response<Cow<'static, [u8]>> {
    let read = || -> std::io::Result<Response<Cow<'static, [u8]>>> {
        let mut opened = std::fs::File::open(file)?;
        let len = opened.metadata()?.len();
        Ok(match span(range, len) {
            Span::Whole => {
                let mut body = Vec::new();
                opened.read_to_end(&mut body)?;
                ok(mime, Cow::Owned(body), policy)
            }
            Span::Part(part) => {
                opened.seek(SeekFrom::Start(part.start))?;
                let mut body = Vec::new();
                opened.take(part.end - part.start).read_to_end(&mut body)?;
                let part = part.start..part.start + body.len() as u64;
                partial(mime, part, len, body, policy)
            }
            Span::Unsatisfiable => unsatisfiable(len),
        })
    };
    read().unwrap_or_else(|_| status(StatusCode::NOT_FOUND))
}

/// Finds the asset that is served as `name`, and whether brotli compressed it.
pub(crate) fn asset(
    assets: &'static [(&'static str, &'static [u8])],
    name: &str,
) -> Option<(&'static [u8], bool)> {
    assets.iter().find_map(|&(asset, bytes)| match asset.strip_suffix(".br") {
        Some(plain) => (plain == name).then_some((bytes, true)),
        None => (asset == name).then_some((bytes, false)),
    })
}

pub(crate) fn unbrotli(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut body = Vec::new();
    brotli_decompressor::Decompressor::new(bytes, 4096).read_to_end(&mut body)?;
    Ok(body)
}

/// Responds with `body` as `mime`.
fn ok(mime: &str, body: Cow<'static, [u8]>, policy: Option<&str>) -> Response<Cow<'static, [u8]>> {
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes");
    if let Some(policy) = policy {
        response = response.header(header::CONTENT_SECURITY_POLICY, policy);
    }
    response.body(body).unwrap_or_else(|_| status(StatusCode::INTERNAL_SERVER_ERROR))
}

/// Responds with `body` as the bytes `part` of a file of `len` bytes.
fn partial(
    mime: &str,
    part: Range<u64>,
    len: u64,
    body: Vec<u8>,
    policy: Option<&str>,
) -> Response<Cow<'static, [u8]>> {
    let mut response = ok(mime, Cow::Owned(body), policy);
    *response.status_mut() = StatusCode::PARTIAL_CONTENT;
    let last = part.end.saturating_sub(1);
    let range = format!("bytes {}-{last}/{len}", part.start);
    let headers = response.headers_mut();
    headers.extend(header::HeaderValue::from_str(&range).map(|v| (header::CONTENT_RANGE, v)));
    headers.insert(header::CONTENT_LENGTH, (part.end - part.start).into());
    response
}

/// Responds that a range starts past the end of a file of `len` bytes.
fn unsatisfiable(len: u64) -> Response<Cow<'static, [u8]>> {
    let mut response = ok("text/plain", Cow::Borrowed(&[][..]), None);
    *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
    let range = format!("bytes */{len}");
    let headers = response.headers_mut();
    headers.extend(header::HeaderValue::from_str(&range).map(|v| (header::CONTENT_RANGE, v)));
    response
}

/// Responds with `code` and no body.
fn status(code: StatusCode) -> Response<Cow<'static, [u8]>> {
    let mut response = Response::new(Cow::Borrowed(&[][..]));
    *response.status_mut() = code;
    response
}

/// Picks a file's media type by the extension of its path.
pub(crate) fn mime(path: &str) -> &'static str {
    match paths::extension(path).unwrap_or_default().as_str() {
        "html" | "htm" | "xhtml" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "txt" | "md" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "aif" | "aiff" => "audio/aiff",
        "caf" => "audio/x-caf",
        "weba" => "audio/webm",
        _ => "application/octet-stream",
    }
}
