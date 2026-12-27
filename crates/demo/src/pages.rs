use std::io;
use std::path::Path;

use axum::Router;
use axum::extract::{Path as Named, RawQuery};
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderName};
use axum::routing::{MethodFilter, on};
use bytes::Bytes;
use caudalis_api::to_json;
use caudalis_proto::DeviceId;

use crate::{Demo, NotDone};

/// The lines of the corridors, for the map (spec 028, A4).
const MAP: &str = include_str!("../../../data/adelaide/map.geojson");

/// What a page may load: its own files, and the street map (spec 028, A5).
const POLICY: &str = "default-src 'self'; img-src 'self' data: blob: https://tile.openstreetmap.org; \
    connect-src 'self' https://tile.openstreetmap.org; worker-src 'self' blob:; \
    style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'";

/// Serves the files of the interface as they are now, the map, and the switches that break the
/// simulation.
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
    let set = |broken: bool| {
        let demo = demo.clone();
        move |Named((part, fault)): Named<(String, String)>| {
            let demo = demo.clone();
            async move {
                match demo.set_fault(part, fault, broken).await {
                    Ok(Ok(())) => StatusCode::NO_CONTENT,
                    Ok(Err(NotDone::Unknown)) => StatusCode::NOT_FOUND,
                    Ok(Err(NotDone::CabinetOff)) => StatusCode::CONFLICT,
                    Err(_) => StatusCode::SERVICE_UNAVAILABLE,
                }
            }
        }
    };
    let answer = |done: Result<Result<(), NotDone>, _>| match done {
        Ok(Ok(())) => StatusCode::NO_CONTENT,
        Ok(Err(NotDone::Unknown)) => StatusCode::NOT_FOUND,
        Ok(Err(NotDone::CabinetOff)) => StatusCode::CONFLICT,
        Err(caudalis_node::Stopped) => StatusCode::SERVICE_UNAVAILABLE,
    };
    let camera = |on: bool| {
        let demo = demo.clone();
        move |Named((camera, what)): Named<(String, String)>, RawQuery(query): RawQuery| {
            let demo = demo.clone();
            async move {
                let lanes = query
                    .as_deref()
                    .and_then(|query| query.strip_prefix("lanes="));
                let lanes = lanes
                    .unwrap_or_default()
                    .split(',')
                    .filter(|lane| !lane.is_empty());
                match lanes.map(str::parse).collect() {
                    Ok(lanes) => answer(demo.set_camera(camera, what, lanes, on).await),
                    Err(_) => StatusCode::BAD_REQUEST,
                }
            }
        }
    };
    let camera = on(MethodFilter::PUT, camera(true)).on(MethodFilter::DELETE, camera(false));
    let loops = |broken: bool| {
        let demo = demo.clone();
        move |Named((station, fault)): Named<(String, String)>| {
            let demo = demo.clone();
            async move { answer(demo.set_loops(station, fault, broken).await) }
        }
    };
    let loops = on(MethodFilter::PUT, loops(true)).on(MethodFilter::DELETE, loops(false));
    let traffic = {
        let demo = demo.clone();
        async move || {
            let shown = demo.traffic().await.ok();
            let json = shown.and_then(|shown| to_json(&shown).ok());
            json.map(|json| ([(CONTENT_TYPE, "application/json")], json))
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)
        }
    };
    let fault = on(MethodFilter::PUT, set(true)).on(MethodFilter::DELETE, set(false));
    let repair = {
        let demo = demo.clone();
        async move || match demo.repair().await {
            Ok(()) => StatusCode::NO_CONTENT,
            Err(_) => StatusCode::SERVICE_UNAVAILABLE,
        }
    };
    let face = {
        let demo = demo.clone();
        async move |Named(sign): Named<String>| {
            let shown = demo.sign_face(DeviceId::new(sign)).await;
            let shown = shown.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            let json = to_json(&shown.ok_or(StatusCode::NOT_FOUND)?);
            let json = json.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            Ok::<_, StatusCode>(([(CONTENT_TYPE, "application/json")], json))
        }
    };
    let simulation = async move || {
        let shown = demo.simulation().await.ok();
        let json = shown.and_then(|shown| to_json(&shown).ok());
        json.map(|json| ([(CONTENT_TYPE, "application/json")], json))
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)
    };
    // Tells the interface that it can offer them.
    let router = router.route(
        "/demo",
        on(MethodFilter::GET, async || StatusCode::NO_CONTENT),
    );
    let router = router.route("/demo/traffic", on(MethodFilter::GET, traffic));
    let router = router.route("/demo/cameras/{camera}/{what}", camera);
    let router = router.route("/demo/loops/{station}/{fault}", loops);
    let router = router.route("/demo/simulation", on(MethodFilter::GET, simulation));
    let router = router.route("/demo/signs/{sign}", on(MethodFilter::GET, face));
    let router = router.route("/demo/faults", on(MethodFilter::DELETE, repair));
    Ok(router.route("/demo/faults/{part}/{fault}", fault))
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
