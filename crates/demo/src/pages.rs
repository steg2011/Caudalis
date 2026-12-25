use std::io;
use std::path::Path;

use axum::Router;
use axum::extract::Path as Named;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderName};
use axum::routing::{MethodFilter, on};
use bytes::Bytes;
use caudalis_proto::DeviceId;

use crate::Demo;

/// The lines of the corridors, for the map (spec 028, A4).
const MAP: &str = include_str!("../../../data/sef/map.geojson");

/// What a page may load: its own files, and the street map (spec 028, A5).
const POLICY: &str = "default-src 'self'; img-src 'self' data: blob: https://tile.openstreetmap.org; \
    connect-src 'self' https://tile.openstreetmap.org; worker-src 'self' blob:; \
    style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'";

/// Serves the files of the interface as they are now, the map, and the switches that make a sign
/// fail.
pub fn pages(demo: Demo, interface: &Path) -> io::Result<Router> {
    let mut router = Router::new();
    let mut found = Vec::new();
    files(interface, "", &mut found)?;
    if !found.iter().any(|(path, _)| path == "/index.html") {
        let missing = format!("{}: no index.html. Run `just ui`", interface.display());
        return Err(io::Error::new(io::ErrorKind::NotFound, missing));
    }
    found.push((
        "/map.geojson".to_owned(),
        Bytes::from_static(MAP.as_bytes()),
    ));
    for (path, content) in found {
        if path == "/index.html" {
            router = router.route("/", file(&path, content.clone()));
        }
        router = router.route(&path, file(&path, content));
    }
    let set = |failed: bool| {
        let demo = demo.clone();
        move |Named(sign): Named<String>| {
            let demo = demo.clone();
            async move {
                match demo.set_failed(DeviceId::new(sign), failed).await {
                    Ok(true) => StatusCode::NO_CONTENT,
                    Ok(false) => StatusCode::NOT_FOUND,
                    Err(_) => StatusCode::SERVICE_UNAVAILABLE,
                }
            }
        }
    };
    let fail = on(MethodFilter::PUT, set(true)).on(MethodFilter::DELETE, set(false));
    // Tells the interface that it can offer them.
    let router = router.route(
        "/demo",
        on(MethodFilter::GET, async || StatusCode::NO_CONTENT),
    );
    Ok(router.route("/demo/failed/{sign}", fail))
}

/// A route that always gives the same.
fn file(path: &str, content: Bytes) -> axum::routing::MethodRouter {
    let kind = match path.rsplit_once('.').map(|(_, ending)| ending) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("geojson" | "json" | "map") => "application/json",
        _ => "application/octet-stream",
    };
    let headers: [(HeaderName, &str); 3] = [
        (CONTENT_TYPE, kind),
        (CACHE_CONTROL, "no-cache"),
        (CONTENT_SECURITY_POLICY, POLICY),
    ];
    on(MethodFilter::GET, move || async move { (headers, content) })
}

/// Every file under a directory, with the path it is served at.
fn files(directory: &Path, at: &str, found: &mut Vec<(String, Bytes)>) -> io::Result<()> {
    let named = |error: io::Error| {
        let message = format!("{}: {error}. Run `just ui`", directory.display());
        io::Error::new(error.kind(), message)
    };
    for entry in std::fs::read_dir(directory).map_err(named)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let path = format!("{at}/{name}");
        if entry.file_type()?.is_dir() {
            files(&entry.path(), &path, found)?;
        } else {
            found.push((path, std::fs::read(entry.path())?.into()));
        }
    }
    Ok(())
}
