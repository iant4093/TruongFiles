use super::{source::BLOCK, Kind, Previews};
use tauri::{
    http::{header, Method, Request, Response, StatusCode},
    Manager,
};

/// RFC single byte range -> (offset, byte count). Bound partial reads even for
/// open-ended media requests. Multi-range and malformed headers get 416.
fn range(value: &str, size: u64) -> Option<(u64, u64)> {
    if size == 0 {
        return None;
    }
    let (a, b) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    let number = |s: &str| {
        if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<u64>().ok()
    };
    if a.is_empty() {
        let len = number(b)?.min(size);
        return (len > 0).then_some((size - len, len.min(BLOCK)));
    }
    let start = number(a)?;
    let end = if b.is_empty() {
        size - 1
    } else {
        number(b)?.min(size - 1)
    };
    if start > end {
        return None;
    }
    Some((start, (end - start + 1).min(BLOCK)))
}
fn error(status: StatusCode) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Vec::new())
        .unwrap()
}
fn serve(service: &Previews, label: &str, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let head = request.method() == Method::HEAD;
    if !head && request.method() != Method::GET {
        return error(StatusCode::METHOD_NOT_ALLOWED);
    }
    let Some(id) = request.uri().path().strip_prefix('/') else {
        return error(StatusCode::NOT_FOUND);
    };
    let Ok(asset) = service.lookup(label, id) else {
        return error(StatusCode::NOT_FOUND);
    };
    if !matches!(asset.kind, Kind::Image | Kind::Video | Kind::Audio) {
        return error(StatusCode::NOT_FOUND);
    }
    let size = asset.input.size;
    let selected = if let Some(value) = request.headers().get(header::RANGE) {
        let Some(part) = value.to_str().ok().and_then(|s| range(s, size)) else {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Vec::new())
                .unwrap();
        };
        Some(part)
    } else if !head && asset.kind != Kind::Image && size > BLOCK {
        Some((0, BLOCK))
    } else {
        None
    };
    let (start, count) = selected.unwrap_or((0, size));
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, asset.mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; sandbox",
        )
        .header(header::CONTENT_LENGTH, count);
    if selected.is_some() {
        builder = builder.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{size}", start + count - 1),
        );
    }
    let body = if head {
        Vec::new()
    } else {
        match asset.input.read(start, count) {
            Ok(bytes) => bytes,
            Err(_) => return error(StatusCode::GONE),
        }
    };
    builder.body(body).unwrap()
}
pub(crate) fn respond(
    ctx: tauri::UriSchemeContext<'_, tauri::Wry>,
    request: Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let service = ctx.app_handle().state::<Previews>().inner().clone();
    let label = ctx.webview_label().to_string();
    tauri::async_runtime::spawn_blocking(move || {
        responder.respond(serve(&service, &label, request))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Asset, Content, Input};
    #[test]
    fn bounded_ranges_include_last_byte_and_handle_bad_numbers() {
        assert_eq!(range("bytes=0-0", 17), Some((0, 1)));
        assert_eq!(range("bytes=2-99", 17), Some((2, 15)));
        assert_eq!(range("bytes=-5", 17), Some((12, 5)));
        assert_eq!(range("bytes=8-", 17), Some((8, 9)));
        assert_eq!(range("bytes=1-", u64::MAX), Some((1, BLOCK)));
        for r in [
            "bytes=1-0",
            "bytes=-0",
            "words=0-",
            "bytes=17-",
            "bytes=two-",
            "bytes=1-3,6-9",
            "bytes=--",
            "bytes=+2-3",
        ] {
            assert_eq!(range(r, 17), None)
        }
        assert_eq!(range("bytes=0-", 0), None);
    }
    #[test]
    fn preview_scope_head_seek_cleanup_and_request_reuse() {
        let service = Previews::default();
        let key = ("main".to_owned(), 123);
        let (id, cancel) = service.start(&key).unwrap();
        assert!(service.start(&key).is_err());
        let data = Input::memory(b"0123456789".to_vec(), cancel.clone());
        service
            .publish(
                &key,
                id.clone(),
                Content::File(Asset {
                    input: data,
                    mime: "video/mp4",
                    kind: Kind::Video,
                    raw: false,
                }),
            )
            .unwrap();
        let req = || Request::builder().uri(format!("tfmedia://localhost/{id}"));
        let send = |name: &str, builder: tauri::http::request::Builder| {
            serve(&service, name, builder.body(Vec::new()).unwrap())
        };
        assert_eq!(send("other", req()).status(), 404);
        assert_eq!(send("main", req().method("POST")).status(), 405);
        let head = send("main", req().method("HEAD"));
        assert_eq!(head.headers()[header::CONTENT_LENGTH], "10");
        assert!(head.body().is_empty());
        let res = send("main", req().header(header::RANGE, "bytes=3-7"));
        assert_eq!(res.status(), 206);
        assert_eq!(res.headers()[header::CONTENT_RANGE], "bytes 3-7/10");
        assert_eq!(res.body(), b"34567");
        assert_eq!(
            send("main", req().header(header::RANGE, "bytes=10-")).status(),
            416
        );
        service.finish(&key, None);
        assert!(cancel.is_cancelled());
        assert_eq!(send("main", req()).status(), 404);
        let (id2, _) = service.start(&key).unwrap();
        assert_ne!(id, id2);
        assert!(service
            .publish(&key, id, Content::Text(String::new(), false))
            .is_err());
        assert!(service
            .publish(&key, id2, Content::Text(String::new(), false))
            .is_ok());
        assert!(service.tickets.lock().active.is_empty());
    }

    #[test]
    fn close_before_start_is_window_specific_and_does_not_take_a_slot() {
        let service = Previews::default();
        for n in 1..=180 {
            service.finish(&("main".to_string(), n), None);
        }
        assert_eq!(service.tickets.lock().cancelled["main"].len(), 128);
        let closed = ("main".to_owned(), 180);
        assert!(service.start(&closed).is_err());
        assert!(service.tickets.lock().active.is_empty());
        let separate = ("other".to_owned(), 180);
        service.start(&separate).unwrap();
        service.finish(&separate, None);
        service.stop("main");
        assert!(service.tickets.lock().cancelled.is_empty());
        assert!(service.start(&closed).is_ok());
    }
}
