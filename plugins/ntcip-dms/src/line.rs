use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

/// The way to a sign. A test puts something else in its place.
pub trait Line {
    /// Sends one datagram.
    fn send(&mut self, datagram: &[u8]) -> io::Result<()>;

    /// The next datagram from the sign. Returns nothing if none came in time.
    fn receive(&mut self, within: Duration) -> io::Result<Option<Vec<u8>>>;

    /// The driver's own address, which a sign keeps with the message that it shows.
    fn address(&self) -> Ipv4Addr;

    /// Where the other end is, for people. Empty if there is nothing to say.
    fn place(&self) -> String {
        String::new()
    }
}

/// A sign on the network of the cabinet.
#[derive(Debug)]
pub struct UdpLine {
    sign: SocketAddr,
    socket: Option<UdpSocket>,
    buffer: Vec<u8>,
}

impl UdpLine {
    /// Opens a port when there is something to send.
    pub fn new(sign: SocketAddr) -> Self {
        Self {
            sign,
            socket: None,
            buffer: vec![0; 65_535],
        }
    }

    fn socket(&mut self) -> io::Result<&UdpSocket> {
        let socket = match self.socket.take() {
            Some(socket) => socket,
            None => {
                let any = if self.sign.is_ipv4() {
                    "0.0.0.0:0"
                } else {
                    "[::]:0"
                };
                let socket = UdpSocket::bind(any)?;
                // Datagrams from anybody else do not reach it then.
                socket.connect(self.sign)?;
                socket
            }
        };
        Ok(self.socket.insert(socket))
    }
}

impl Line for UdpLine {
    fn place(&self) -> String {
        self.sign.to_string()
    }

    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        let sent = self.socket()?.send(datagram);
        if sent.is_err() {
            // The network may have changed.
            self.socket = None;
        }
        sent.map(drop)
    }

    fn receive(&mut self, within: Duration) -> io::Result<Option<Vec<u8>>> {
        let Some(socket) = &self.socket else {
            return Err(ErrorKind::NotConnected.into());
        };
        // A time of zero means for ever there.
        socket.set_read_timeout(Some(within.max(Duration::from_millis(1))))?;
        match socket.recv(&mut self.buffer) {
            Ok(length) => Ok(self.buffer.get(..length).map(<[u8]>::to_vec)),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn address(&self) -> Ipv4Addr {
        let address = self.socket.as_ref().and_then(|s| s.local_addr().ok());
        match address.map(|address| address.ip()) {
            Some(IpAddr::V4(address)) => address,
            _ => Ipv4Addr::UNSPECIFIED,
        }
    }
}
