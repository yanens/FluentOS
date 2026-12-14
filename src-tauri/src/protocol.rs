//! `fluent-asset://` custom protocol. On Windows WebView2 maps it to
//! `http://fluent-asset.localhost/{category}/{key}`. Binary assets never travel
//! as Base64 inside IPC JSON:
//! * `/icon/{id}-v{gen}-{ver}` — app icons (disk-backed, `win32::icons`);
//!   legacy `/icon/{id}-{ver}` keys are still accepted
//! * `/thumb/{hash}`   — context-overlay file thumbnails (RAM LRU, `asset_cache::thumb`)
//! * `/media/{16 hex}` — `mini-player` local audio / video, streamed from disk
//!   with HTTP `206 Partial Content` Range responses capped at [`MEDIA_CHUNK`]
//!   (multi-GB videos scrub with a few MB of RAM). Only ids registered in
//!   `media_registry` resolve; anything else is `404`.

use std::io::{Read, Seek, SeekFrom};
use tauri::http::{header, Method, Request, Response, StatusCode};

/// Largest slice served per media response (open-ended ranges included).
pub const MEDIA_CHUNK: u64 = 2 * 1024 * 1024;
/// v4.2-Step 2: a QuickLook image is served whole up to this (an `<img>`
/// never sends Range requests, so a 2 MiB partial would truncate it).
pub const IMAGE_CAP: u64 = 64 * 1024 * 1024;

/// What `/media/{id}` streams (a player track or a QuickLook preview).
struct Served {
    path: std::path::PathBuf,
    mime: &'static str,
}

/// Longest accepted asset key (64-char id + `-v` + 4 digits + `-` + 16 hex = 87).
const MAX_ASSET_LEN: usize = 96;
/// Longest accepted app id inside an asset key.
const MAX_ASSET_ID_LEN: usize = 64;

fn is_hex(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// v4.1-Polish 5: a safe app id inside an asset key — 1..=64 ASCII
/// alphanumerics, `-` or `_`, starting and ending alphanumeric (`sys-pwsh`,
/// `sys-custom-1234`, 16-hex catalog ids). `.`, `/`, `\`, `%`, `:` and
/// whitespace never pass, so the key is always a plain file name.
pub fn valid_asset_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= MAX_ASSET_ID_LEN
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_')
        && b[0].is_ascii_alphanumeric()
        && b[b.len() - 1].is_ascii_alphanumeric()
}

/// Valid icon asset keys: `{id}-v{1..=4 digits}-{1..=16 hex}` (cache
/// generation 2+, see `icons::CACHE_GEN`; parsed from the right so hyphenated
/// ids such as `sys-pwsh` work) or legacy `{16 hex}-{hex}`. Every part is
/// charset-checked, so `..`, `/`, `\` and percent-escapes never pass.
pub fn valid_asset(asset: &str) -> bool {
    if asset.is_empty() || asset.len() > MAX_ASSET_LEN {
        return false;
    }
    let current = asset.rsplit_once("-v").and_then(|(id, rest)| rest.split_once('-').map(|(gen, ver)| (id, gen, ver))).is_some_and(|(id, gen, ver)| {
        valid_asset_id(id) && !gen.is_empty() && gen.len() <= 4 && gen.bytes().all(|b| b.is_ascii_digit()) && is_hex(ver, 16)
    });
    let legacy = || asset.split_once('-').is_some_and(|(id, ver)| id.len() == 16 && is_hex(id, 16) && is_hex(ver, 16));
    current || legacy()
}

/// Extracts the asset id from `/icon/{asset}[.png]`.
pub fn icon_asset_from_path(path: &str) -> Option<&str> {
    let asset = path.strip_prefix("/icon/")?;
    let asset = asset.strip_suffix(".png").unwrap_or(asset);
    valid_asset(asset).then_some(asset)
}

/// Splits `/{category}/{key}` for the RAM-cached category (`/thumb/`, file thumbnails).
pub fn hashed_asset_from_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix('/')?;
    let (cat, key) = rest.split_once('/')?;
    let key = key.split_once('.').map(|(k, _)| k).unwrap_or(key);
    (cat == "thumb" && crate::asset_cache::valid_hash(key)).then_some((cat, key))
}

fn lookup(path: &str) -> Option<(&'static str, std::sync::Arc<Vec<u8>>)> {
    if let Some(a) = icon_asset_from_path(path) {
        return crate::win32::icons::cache().bytes(a).map(|b| ("image/png", b));
    }
    let (_, key) = hashed_asset_from_path(path)?;
    crate::asset_cache::thumb().get(key).map(|a| (a.mime, a.bytes))
}

/// `/media/{id}` → the id when it is exactly 16 hex chars.
pub fn media_id_from_path(path: &str) -> Option<&str> {
    let id = path.strip_prefix("/media/")?;
    crate::media_registry::valid_track_id(id).then_some(id)
}

/// What a media request resolves to for a file of `total` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangePlan {
    /// No (usable) `Range` header and the whole file fits one chunk: `200 OK`.
    Full,
    /// Inclusive byte span: `206 Partial Content`.
    Partial { start: u64, end: u64 },
    /// `416 Range Not Satisfiable`.
    Unsatisfiable,
}

/// Parses `Range` (`bytes=a-b`, `bytes=a-`, `bytes=-n`; only the first of a
/// list is honoured) against `total`, capping every span at `cap` bytes. A
/// missing or malformed header (other unit, garbage) is ignored as RFC 9110
/// allows: small files get `Full`, larger ones their first `cap` bytes as 206.
pub fn plan_range(range: Option<&str>, total: u64, cap: u64) -> RangePlan {
    let cap = cap.max(1);
    let whole = || if total <= cap { RangePlan::Full } else { RangePlan::Partial { start: 0, end: cap - 1 } };
    let Some(spec) = range.map(str::trim).and_then(|r| r.strip_prefix("bytes=")) else { return whole() };
    let first = spec.split(',').next().unwrap_or("").trim();
    let Some((a, b)) = first.split_once('-') else { return whole() };
    let (a, b) = (a.trim(), b.trim());
    let num = |s: &str| if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) { s.parse::<u64>().ok() } else { None };
    let (start, end) = match (a.is_empty(), b.is_empty()) {
        (true, true) => return whole(),
        // bytes=-n: the last n bytes.
        (true, false) => {
            let Some(n) = num(b) else { return whole() };
            if n == 0 || total == 0 {
                return RangePlan::Unsatisfiable;
            }
            (total.saturating_sub(n), total - 1)
        }
        // bytes=a-: from a to EOF.
        (false, true) => {
            let Some(s) = num(a) else { return whole() };
            if s >= total {
                return RangePlan::Unsatisfiable;
            }
            (s, total - 1)
        }
        (false, false) => {
            let (Some(s), Some(e)) = (num(a), num(b)) else { return whole() };
            if s > e {
                return whole(); // syntactically invalid → ignored
            }
            if s >= total {
                return RangePlan::Unsatisfiable;
            }
            (s, e.min(total - 1))
        }
    };
    RangePlan::Partial { start, end: end.min(start.saturating_add(cap - 1)) }
}

fn read_span(path: &std::path::Path, start: u64, len: u64) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; len as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

fn not_found() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(Vec::new())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

/// Streams a registered media file (blocking file I/O: the protocol runs on
/// the blocking pool, never on a UI thread).
pub fn serve_media(req: &Request<Vec<u8>>, id: &str) -> Response<Vec<u8>> {
    // Player tracks first, then v4.2-Step 2 QuickLook previews (images whole).
    let (path, mime, cap) = match crate::media_registry::registry().lookup(id) {
        Some(e) => (e.path, e.mime, MEDIA_CHUNK),
        None => match crate::media_registry::lookup_preview(id) {
            Some(p) => (p.path, p.mime, if p.image { IMAGE_CAP } else { MEDIA_CHUNK }),
            None => return not_found(),
        },
    };
    let entry = Served { path, mime };
    let Ok(total) = std::fs::metadata(&entry.path).map(|m| m.len()) else { return not_found() };
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok());
    let head = req.method() == Method::HEAD;
    let base = || {
        Response::builder()
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::CACHE_CONTROL, "no-cache")
    };
    let built = match plan_range(range, total, cap) {
        RangePlan::Unsatisfiable => base()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{total}"))
            .header(header::CONTENT_LENGTH, "0")
            .body(Vec::new()),
        RangePlan::Full => {
            let body = if head { Ok(Vec::new()) } else { read_span(&entry.path, 0, total) };
            match body {
                Ok(b) => base().status(StatusCode::OK).header(header::CONTENT_TYPE, entry.mime).header(header::CONTENT_LENGTH, total.to_string()).body(b),
                Err(e) => {
                    tracing::debug!("media {id}: read failed: {e}");
                    return not_found();
                }
            }
        }
        RangePlan::Partial { start, end } => {
            let len = end - start + 1;
            let body = if head { Ok(Vec::new()) } else { read_span(&entry.path, start, len) };
            match body {
                Ok(b) => base()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, entry.mime)
                    .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
                    .header(header::CONTENT_LENGTH, len.to_string())
                    .body(b),
                Err(e) => {
                    tracing::debug!("media {id}: read failed: {e}");
                    return not_found();
                }
            }
        }
    };
    built.unwrap_or_else(|_| Response::new(Vec::new()))
}

pub fn handle(req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    if let Some(id) = media_id_from_path(req.uri().path()) {
        return serve_media(req, id);
    }
    if req.uri().path().starts_with("/media/") {
        return not_found();
    }
    let built = match lookup(req.uri().path()) {
        Some((mime, b)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, mime)
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .body(b.as_ref().clone()),
        None => Response::builder().status(StatusCode::NOT_FOUND).header(header::CACHE_CONTROL, "no-store").body(Vec::new()),
    };
    built.unwrap_or_else(|_| Response::new(Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_icon_paths() {
        assert_eq!(icon_asset_from_path("/icon/0123456789abcdef-6512ab"), Some("0123456789abcdef-6512ab"));
        assert_eq!(icon_asset_from_path("/icon/0123456789abcdef-6512ab.png"), Some("0123456789abcdef-6512ab"));
        assert_eq!(icon_asset_from_path("/icon/../../etc/passwd"), None);
        assert_eq!(icon_asset_from_path("/icon/0123456789abcdef"), None);
        assert_eq!(icon_asset_from_path("/other/0123456789abcdef-1"), None);
    }

    #[test]
    fn parses_hashed_paths() {
        assert_eq!(hashed_asset_from_path("/media/0123456789abcdef"), None, "v1 album-art route is gone");
        assert_eq!(hashed_asset_from_path("/thumb/0123456789abcdef"), Some(("thumb", "0123456789abcdef")));
        assert_eq!(hashed_asset_from_path("/thumb/0123456789abcdef.png"), Some(("thumb", "0123456789abcdef")));
        for bad in ["/thumb/../x", "/thumb/..%2f..%2fetc", r"/thumb/0123456789abcde\f", "/thumb/0123456789abcdef0", "/thumb/", "/thumb/xyz"] {
            assert_eq!(hashed_asset_from_path(bad), None, "{bad}");
        }
        assert_eq!(hashed_asset_from_path("/other/0123456789abcdef"), None);
    }

    #[test]
    fn accepts_v2_cache_keys_and_rejects_bad_ones() {
        assert_eq!(icon_asset_from_path("/icon/0123456789abcdef-v2-6512ab"), Some("0123456789abcdef-v2-6512ab"));
        assert_eq!(icon_asset_from_path("/icon/0123456789abcdef-v2-0.png"), Some("0123456789abcdef-v2-0"));
        assert_eq!(icon_asset_from_path("/icon/0123456789ABCDEF-v12-ffff"), Some("0123456789ABCDEF-v12-ffff"));
        for bad in [
            "/icon/0123456789abcdef-v2-",          // empty version
            "/icon/0123456789abcdef-v-1",          // empty generation
            "/icon/0123456789abcdef-vx-1",         // non-digit generation
            "/icon/0123456789abcdef-v2-xyz",       // non-hex version
            "/icon/0123456789abcdef-v2-1-2",       // extra segment
            "/icon/0123456789abcdef-v2-..",        // traversal
            "/icon/0123456789abcdef-v2-..%2f..",   // escaped traversal
            "/icon/0123456789abcdef-v2-a/b",
            r"/icon/0123456789abcdef-v2-a\b",
            "/icon/0123456789abcdef-v99999-1",     // generation too long
            "/icon/0123456789abcdef-v2-00000000000000001", // 17-hex version
        ] {
            assert_eq!(icon_asset_from_path(bad), None, "{bad}");
        }
        assert!(!valid_asset(&format!("0123456789abcdef-v2-{}", "a".repeat(40))), "overlong key");
    }

    #[test]
    fn v4_1_polish5_valid_asset_accepts_every_safe_app_id() {
        for ok in [
            "0123456789abcdef-v2-6b03a2f1",
            "0123456789abcde-v2-1",
            "sys-pwsh-v2-674a1234",
            "sys-regedit-v2-0",
            "sys-custom-1234-v2-0",
            "sys-custom-0000abcd-v2-6af3bef2",
            "my_app-2-v2-ff",
            "0123456789abcdef-1a2b", // legacy
        ] {
            assert!(valid_asset(ok), "{ok}");
            assert_eq!(icon_asset_from_path(&format!("/icon/{ok}.png")), Some(ok));
        }
        let long_id = "a".repeat(64);
        assert!(valid_asset(&format!("{long_id}-v2-{}", "f".repeat(16))), "64-char id + 16-hex version fits");
        for bad in [
            "",
            "..",
            "../foo-v2-0",
            "a/b-v2-0",
            r"a\b-v2-0",
            "a.b-v2-0",
            "a%2fb-v2-0",
            "a b-v2-0",
            "path:c-v2-0",
            "-sys-v2-0",
            "sys--v2-0",
            "_x-v2-0",
            "-v2-0",
            "sys-pwsh-v2-",
            "sys-pwsh-v-0",
            "sys-pwsh-v12345-0",
            "sys-pwsh-v2-g1",
            "sys-pwsh",
        ] {
            assert!(!valid_asset(bad), "{bad:?}");
        }
        assert!(!valid_asset(&format!("{}-v2-0", "a".repeat(65))), "65-char id");
        assert!(!valid_asset(&"a".repeat(97)), "oversized key");
    }

    #[test]
    fn cached_v2_icon_is_served_with_200() {
        let asset = "fedcba9876543210-v2-1a2b";
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        crate::win32::icons::cache().seed_for_test(asset, png.clone());
        let req = Request::builder().uri(format!("http://fluent-asset.localhost/icon/{asset}.png")).body(Vec::new()).unwrap();
        let res = handle(&req);
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(res.body(), &png);
    }

    /// Live check against the real disk cache (`cargo test -- --ignored live_icon_cache`):
    /// every cached v2 PNG must be routable by the protocol.
    #[test]
    #[ignore]
    fn live_icon_cache_assets_are_routable() {
        let dir = crate::drawer_config::data_dir().join("cache").join("icons");
        let names: Vec<String> =
            std::fs::read_dir(&dir).unwrap().flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).filter(|n| n.ends_with(".png")).collect();
        assert!(!names.is_empty(), "no cached icons in {}", dir.display());
        for n in &names {
            assert!(icon_asset_from_path(&format!("/icon/{n}")).is_some(), "unroutable cached icon {n}");
        }
        println!("{} cached icon(s) routable, e.g. {}", names.len(), names[0]);
    }

    #[test]
    fn cached_thumb_is_served_and_unknown_is_404() {
        use crate::asset_cache::{thumb, thumb_key, Asset};
        let key = thumb_key(r"C:\test\protocol-thumb.png", 1, 2);
        let png = vec![0x89, b'P', b'N', b'G', 9];
        thumb().insert(&key, Asset { mime: "image/png", bytes: std::sync::Arc::new(png.clone()) });
        let req = Request::builder().uri(format!("http://fluent-asset.localhost/thumb/{key}")).body(Vec::new()).unwrap();
        let res = handle(&req);
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.body(), &png);
        let miss = Request::builder().uri("http://fluent-asset.localhost/thumb/ffffffffffffffff").body(Vec::new()).unwrap();
        assert_eq!(handle(&miss).status(), StatusCode::NOT_FOUND);
    }

    fn media_req(id: &str, range: Option<&str>) -> Request<Vec<u8>> {
        let mut b = Request::builder().uri(format!("http://fluent-asset.localhost/media/{id}"));
        if let Some(r) = range {
            b = b.header(header::RANGE, r);
        }
        b.body(Vec::new()).unwrap()
    }

    #[test]
    fn v4_2_step2_quicklook_images_are_served_whole_with_image_mime() {
        let dir = std::env::temp_dir().join(format!("fluentos-ql-proto-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (ext, mime) in [("svg", "image/svg+xml"), ("png", "image/png"), ("jpg", "image/jpeg"), ("webp", "image/webp"), ("gif", "image/gif"), ("ico", "image/x-icon")] {
            let f = dir.join(format!("pic.{ext}"));
            // Bigger than one media chunk: still one 200 with the whole body.
            let body: Vec<u8> = (0..(MEDIA_CHUNK as usize + 4096)).map(|i| (i % 253) as u8).collect();
            std::fs::write(&f, &body).unwrap();
            let id = crate::media_registry::register_preview(&f, true).unwrap();
            let res = handle(&media_req(&id, None));
            assert_eq!(res.status(), StatusCode::OK, "{ext}");
            assert_eq!(res.headers()[header::CONTENT_TYPE], mime, "{ext}");
            assert_eq!(res.body().len(), body.len(), "{ext}: whole image");
        }
        // A QuickLook clip still streams in 206 chunks.
        let clip = dir.join("ql.webm");
        std::fs::write(&clip, vec![1u8; MEDIA_CHUNK as usize * 2]).unwrap();
        let id = crate::media_registry::register_preview(&clip, false).unwrap();
        let res = handle(&media_req(&id, Some("bytes=0-")));
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(res.headers()[header::CONTENT_TYPE], "video/webm");
        assert_eq!(res.body().len() as u64, MEDIA_CHUNK);
        assert_eq!(handle(&media_req("00000000deadbeef", None)).status(), StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn range_planning() {
        const C: u64 = MEDIA_CHUNK;
        let big = 10 * C + 7;
        assert_eq!(plan_range(Some("bytes=0-99"), 1000, C), RangePlan::Partial { start: 0, end: 99 });
        assert_eq!(plan_range(Some("bytes=900-5000"), 1000, C), RangePlan::Partial { start: 900, end: 999 }, "end clamped to EOF");
        assert_eq!(plan_range(Some("bytes=10-"), 1000, C), RangePlan::Partial { start: 10, end: 999 });
        assert_eq!(plan_range(Some("bytes=0-"), big, C), RangePlan::Partial { start: 0, end: C - 1 }, "open-ended capped at 2 MiB");
        assert_eq!(plan_range(Some("bytes=5-"), big, C), RangePlan::Partial { start: 5, end: 5 + C - 1 });
        assert_eq!(plan_range(Some("bytes=0-99999999"), big, C), RangePlan::Partial { start: 0, end: C - 1 }, "bounded spans are capped too");
        assert_eq!(plan_range(Some("bytes=-100"), 1000, C), RangePlan::Partial { start: 900, end: 999 }, "suffix");
        assert_eq!(plan_range(Some("bytes=-5000"), 1000, C), RangePlan::Partial { start: 0, end: 999 }, "suffix longer than the file");
        assert_eq!(plan_range(Some("bytes=1000-"), 1000, C), RangePlan::Unsatisfiable);
        assert_eq!(plan_range(Some("bytes=2000-3000"), 1000, C), RangePlan::Unsatisfiable);
        assert_eq!(plan_range(Some("bytes=-0"), 1000, C), RangePlan::Unsatisfiable);
        assert_eq!(plan_range(Some("bytes=0-"), 0, C), RangePlan::Unsatisfiable, "empty file");
        assert_eq!(plan_range(Some("bytes=0-1, 5-6"), 1000, C), RangePlan::Partial { start: 0, end: 1 }, "first of a list");
        assert_eq!(plan_range(None, 1000, C), RangePlan::Full);
        assert_eq!(plan_range(None, big, C), RangePlan::Partial { start: 0, end: C - 1 });
        for junk in ["items=0-1", "bytes=a-b", "bytes=5-2", "bytes=-", "bytes=", "bytes=1-2-3", "bytes=+1-2"] {
            assert_eq!(plan_range(Some(junk), 1000, C), RangePlan::Full, "{junk} is ignored");
        }
    }

    #[test]
    fn media_streams_with_206_416_and_404() {
        let dir = std::env::temp_dir().join(format!("fluentos-media-proto-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip.mp4");
        let total = (MEDIA_CHUNK * 2 + 123) as usize;
        let data: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let e = crate::media_registry::registry().register(&path).unwrap();
        let get = |r: Option<&str>| handle(&media_req(&e.id, r));

        let res = get(Some("bytes=10-19"));
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(res.headers()[header::CONTENT_RANGE], format!("bytes 10-19/{total}").as_str());
        assert_eq!(res.headers()[header::CONTENT_LENGTH], "10");
        assert_eq!(res.headers()[header::ACCEPT_RANGES], "bytes");
        assert_eq!(res.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert_eq!(res.headers()[header::CONTENT_TYPE], "video/mp4");
        assert_eq!(res.body(), &data[10..20]);

        let res = get(Some("bytes=100-"));
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(res.body().len() as u64, MEDIA_CHUNK, "open-ended capped at 2 MiB");
        assert_eq!(res.headers()[header::CONTENT_RANGE], format!("bytes 100-{}/{total}", 100 + MEDIA_CHUNK - 1).as_str());
        assert_eq!(res.body()[..], data[100..100 + MEDIA_CHUNK as usize]);

        let res = get(Some("bytes=-50"));
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(res.body(), &data[total - 50..]);

        let res = get(Some(&format!("bytes={total}-")));
        assert_eq!(res.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(res.headers()[header::CONTENT_RANGE], format!("bytes */{total}").as_str());
        assert_eq!(res.headers()[header::ACCEPT_RANGES], "bytes");

        // No Range on a > 2 MiB file: first chunk as 206 (never the whole file in RAM).
        let res = get(None);
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(res.body().len() as u64, MEDIA_CHUNK);

        // Small file without Range: plain 200 with the full body.
        let small = dir.join("blip.mp3");
        std::fs::write(&small, b"ID3abc").unwrap();
        let s = crate::media_registry::registry().register(&small).unwrap();
        let res = handle(&media_req(&s.id, None));
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.body(), b"ID3abc");
        assert_eq!(res.headers()[header::CONTENT_TYPE], "audio/mpeg");
        assert_eq!(res.headers()[header::ACCEPT_RANGES], "bytes");

        // HEAD: headers only.
        let head = Request::builder().method(Method::HEAD).uri(format!("http://fluent-asset.localhost/media/{}", e.id)).header(header::RANGE, "bytes=0-9").body(Vec::new()).unwrap();
        let res = handle(&head);
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert!(res.body().is_empty());
        assert_eq!(res.headers()[header::CONTENT_LENGTH], "10");

        // Unknown / malformed / traversal keys → 404.
        for bad in ["ffffffffffffffff", "..%2f..%2fwindows", "../../etc/passwd", "0123", r"..\x", "0123456789abcdef0"] {
            assert_eq!(handle(&media_req(bad, Some("bytes=0-"))).status(), StatusCode::NOT_FOUND, "{bad}");
        }
        // Registered but deleted from disk → 404.
        std::fs::remove_file(&small).unwrap();
        assert_eq!(handle(&media_req(&s.id, None)).status(), StatusCode::NOT_FOUND);
        assert_eq!(media_id_from_path("/media/0123456789abcdef"), Some("0123456789abcdef"));
        assert_eq!(media_id_from_path("/thumb/0123456789abcdef"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_icon_is_404() {
        let req = Request::builder().uri("http://fluent-asset.localhost/icon/ffffffffffffffff-1").body(Vec::new()).unwrap();
        assert_eq!(handle(&req).status(), StatusCode::NOT_FOUND);
    }
}
