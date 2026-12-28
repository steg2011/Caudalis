use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// The way to a controller. A test puts something else in its place.
pub trait Line {
    /// Sends bytes, and connects first if it has to.
    fn send(&mut self, bytes: &[u8], within: Duration) -> io::Result<()>;

    /// What has come since the last call. Waits for something, and returns nothing if nothing came in time.
    fn receive(&mut self, within: Duration) -> io::Result<Vec<u8>>;

    /// Nobody knows any more what is on its way. The next bytes go over a new connection, if there is such a thing.
    fn reset(&mut self);

    /// Where the other end is, for people. Empty if there is nothing to say.
    fn place(&self) -> String {
        String::new()
    }
}

/// A controller, or a terminal server before it, on the network of the cabinet.
#[derive(Debug)]
pub struct TcpLine {
    server: SocketAddr,
    stream: Option<TcpStream>,
}

impl TcpLine {
    /// Connects when there is something to send.
    pub fn new(server: SocketAddr) -> Self {
        Self {
            server,
            stream: None,
        }
    }

    fn connected(&mut self, within: Duration) -> io::Result<&mut TcpStream> {
        // A time of zero means for ever there.
        let within = within.max(Duration::from_millis(1));
        let stream = match self.stream.take() {
            Some(stream) => stream,
            None => {
                let stream = TcpStream::connect_timeout(&self.server, within)?;
                stream.set_nodelay(true)?;
                stream
            }
        };
        stream.set_write_timeout(Some(within))?;
        stream.set_read_timeout(Some(within))?;
        Ok(self.stream.insert(stream))
    }

    fn unless_broken<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.stream = None;
        }
        result
    }
}

impl Line for TcpLine {
    fn place(&self) -> String {
        self.server.to_string()
    }

    fn send(&mut self, bytes: &[u8], within: Duration) -> io::Result<()> {
        let sent = self.connected(within).and_then(|to| to.write_all(bytes));
        self.unless_broken(sent)
    }

    fn receive(&mut self, within: Duration) -> io::Result<Vec<u8>> {
        if self.stream.is_none() {
            return Err(ErrorKind::NotConnected.into());
        }
        let mut bytes = vec![0; 4_096];
        let read = self
            .connected(within)
            .and_then(|from| from.read(&mut bytes));
        let read = match read {
            Ok(0) => Err(ErrorKind::ConnectionAborted.into()),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Ok(0)
            }
            other => other,
        };
        bytes.truncate(self.unless_broken(read)?);
        Ok(bytes)
    }

    fn reset(&mut self) {
        self.stream = None;
    }
}
