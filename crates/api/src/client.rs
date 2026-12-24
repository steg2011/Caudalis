use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use caudalis_host::client_trusting;
use caudalis_proto::api::{Error, WatchMessage, watch_message::Message as Seen};
use futures_util::StreamExt;
use http_body_util::{BodyExt, Full};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HOST, HeaderValue};
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use prost::{Message, Name};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::json::from_newer_json;
use crate::to_json;

/// How long to wait for an answer. Longer than the server itself waits.
const PATIENCE: Duration = Duration::from_secs(8);

/// A request brought no answer, or a refusal.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The server refused, for this reason.
    #[error("{}: {}", .1.code, .1.message)]
    Refused(u16, Error),
    /// There was no answer. A request that changes something may have been carried out.
    #[error("no answer: {0}")]
    NoAnswer(String),
}

fn lost(error: impl ToString) -> ClientError {
    ClientError::NoAnswer(error.to_string())
}

/// Talks to the operator API of one node.
#[derive(Clone, Debug)]
pub struct Client {
    server: String,
    token: String,
    authorities: Option<PathBuf>,
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

impl Client {
    /// A client for the node at `host:port`.
    pub fn new(server: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            server: server.into(),
            token: token.into(),
            authorities: None,
        }
    }

    /// Uses TLS, and believes a server that has a certificate of one of the authorities in this
    /// file.
    pub fn trusting(self, authorities: impl Into<PathBuf>) -> Self {
        Self {
            authorities: Some(authorities.into()),
            ..self
        }
    }

    async fn connect(&self) -> Result<Box<dyn Stream>, ClientError> {
        let stream = TcpStream::connect(&self.server).await.map_err(lost)?;
        let Some(authorities) = &self.authorities else {
            return Ok(Box::new(stream));
        };
        let host = self.server.rsplit_once(':').map_or("", |(host, _)| host);
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let name = ServerName::try_from(host.to_owned()).map_err(lost)?;
        let connector = TlsConnector::from(Arc::new(client_trusting(authorities).map_err(lost)?));
        Ok(Box::new(
            connector.connect(name, stream).await.map_err(lost)?,
        ))
    }

    fn bearer(&self) -> Result<HeaderValue, ClientError> {
        HeaderValue::from_str(&format!("Bearer {}", self.token)).map_err(lost)
    }

    /// Reads something.
    pub async fn get<A: Message + Name + Default>(&self, path: &str) -> Result<A, ClientError> {
        self.ask(Method::GET, path, Bytes::new()).await
    }

    /// Removes something.
    pub async fn delete<A: Message + Name + Default>(&self, path: &str) -> Result<A, ClientError> {
        self.ask(Method::DELETE, path, Bytes::new()).await
    }

    /// Asks for something to be done.
    pub async fn post<A: Message + Name + Default>(
        &self,
        path: &str,
        body: &impl Name,
    ) -> Result<A, ClientError> {
        let body = to_json(body).map_err(lost)?;
        self.ask(Method::POST, path, body.into()).await
    }

    /// Sets something.
    pub async fn put<A: Message + Name + Default>(
        &self,
        path: &str,
        body: &impl Name,
    ) -> Result<A, ClientError> {
        let body = to_json(body).map_err(lost)?;
        self.ask(Method::PUT, path, body.into()).await
    }

    async fn ask<A: Message + Name + Default>(
        &self,
        method: Method,
        path: &str,
        body: Bytes,
    ) -> Result<A, ClientError> {
        let asked = tokio::time::timeout(PATIENCE, self.exchange(method, path, body));
        let (status, body) = asked.await.map_err(lost)??;
        if (200..300).contains(&status) {
            from_newer_json(&body).map_err(lost)
        } else {
            let error = from_newer_json(&body).map_err(lost)?;
            Err(ClientError::Refused(status, error))
        }
    }

    async fn exchange(
        &self,
        method: Method,
        path: &str,
        body: Bytes,
    ) -> Result<(u16, Bytes), ClientError> {
        let stream = self.connect().await?;
        let connected = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await;
        let (mut sender, connection) = connected.map_err(lost)?;
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(HOST, &self.server)
            .header(AUTHORIZATION, self.bearer()?)
            .header(CONTENT_TYPE, "application/json")
            .body(Full::new(body))
            .map_err(lost)?;
        let answer = async {
            let response = sender.send_request(request).await.map_err(lost)?;
            let status = response.status().as_u16();
            let body = response.into_body().collect().await.map_err(lost)?;
            Ok((status, body.to_bytes()))
        };
        // The connection has to be driven for as long as the answer takes. Its own errors
        // reach the answer.
        let driven = async {
            let _ = connection.await;
            std::future::pending::<()>().await;
        };
        tokio::select! {
            answer = answer => answer,
            () = driven => Err(lost("connection closed")),
        }
    }

    /// Follows everything that changes.
    pub async fn watch(&self) -> Result<Watch, ClientError> {
        let url = format!("ws://{}/v1/watch", self.server);
        let mut request = url.into_client_request().map_err(lost)?;
        request.headers_mut().insert(AUTHORIZATION, self.bearer()?);
        let stream = self.connect().await?;
        let opened = tokio_tungstenite::client_async(request, stream).await;
        Ok(Watch(opened.map_err(lost)?.0))
    }
}

/// A connection that tells what changes.
pub struct Watch(WebSocketStream<Box<dyn Stream>>);

impl Watch {
    /// The next message. The first is a snapshot.
    pub async fn next(&mut self) -> Result<Seen, ClientError> {
        loop {
            let frame = self.0.next().await;
            let frame = frame.ok_or_else(|| lost("connection closed"))?;
            let frame = frame.map_err(lost)?;
            if let Ok(text) = frame.to_text()
                && frame.is_text()
            {
                let message: WatchMessage = from_newer_json(text.as_bytes()).map_err(lost)?;
                // Something that only a later release knows.
                if let Some(message) = message.message {
                    return Ok(message);
                }
            } else if frame.is_close() {
                return Err(lost("connection closed"));
            }
        }
    }
}
