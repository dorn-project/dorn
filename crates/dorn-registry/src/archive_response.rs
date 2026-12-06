use std::io::{Cursor, Read};

use ureq::{
    Body,
    http::{Response, header::CONTENT_TYPE},
};

use crate::Error;

pub(crate) fn reader(response: Response<Body>, url: &str) -> Result<impl Read, Error> {
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    let unexpected = |received: &str| Error::UnexpectedArchiveResponse {
        url: url.into(),
        received: received.into(),
    };
    if matches!(content_type.as_str(), "text/html" | "application/xhtml+xml") {
        return Err(unexpected("HTML"));
    }

    let mut body = response.into_body().into_reader();
    let mut prefix = Vec::new();
    (&mut body).take(512).read_to_end(&mut prefix)?;
    let start = prefix
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(&prefix)
        .trim_ascii_start();
    if [b"<!doctype html".as_slice(), b"<html", b"<!--"]
        .iter()
        .any(|tag| {
            start
                .get(..tag.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(tag))
        })
    {
        return Err(unexpected("HTML"));
    }
    if content_type.starts_with("text/")
        || matches!(
            content_type.as_str(),
            "application/json" | "application/xml"
        )
        || content_type.ends_with("+json")
        || content_type.ends_with("+xml")
    {
        return Err(unexpected(&content_type));
    }
    Ok(Cursor::new(prefix).chain(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://example.invalid/source.tar.gz";

    fn response(content_type: Option<&str>, body: &[u8]) -> Response<Body> {
        let mut response = Response::builder();
        if let Some(content_type) = content_type {
            response = response.header(CONTENT_TYPE, content_type);
        }
        response.body(Body::builder().data(body.to_vec())).unwrap()
    }

    #[test]
    fn rejects_html_by_header_or_body_and_reports_other_text_types() {
        for (content_type, body, received) in [
            (
                Some("Text/HTML; charset=UTF-8"),
                b"blocked".as_slice(),
                "HTML",
            ),
            (Some("application/xhtml+xml"), b"blocked", "HTML"),
            (
                Some("application/octet-stream"),
                b" \r\n<!DoCtYpE HTML>",
                "HTML",
            ),
            (None, b"\xef\xbb\xbf\t<HtMl>", "HTML"),
            (Some("text/plain"), b"\n<!-- challenge -->", "HTML"),
            (Some("text/plain; charset=utf-8"), b"blocked", "text/plain"),
            (Some("text/xml"), b"<?xml", "text/xml"),
        ] {
            let Err(error) = reader(response(content_type, body), URL) else {
                panic!("accepted unexpected archive response");
            };
            assert_eq!(
                error.to_string(),
                format!("expected an archive, got {received} from {URL}")
            );
        }
    }

    #[test]
    fn preserves_archive_bytes_with_archive_or_generic_content_types() {
        let archive = [b"PK\x03\x04".as_slice(), &[0; 600]].concat();
        for content_type in [
            None,
            Some("application/zip"),
            Some("application/octet-stream"),
            Some("binary/octet-stream"),
        ] {
            let mut actual = Vec::new();
            reader(response(content_type, &archive), URL)
                .unwrap()
                .read_to_end(&mut actual)
                .unwrap();
            assert_eq!(actual, archive);
        }
    }
}
