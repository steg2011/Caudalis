use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until};

/// Two machines, in alphabetical order.
type Pair = (String, String);

fn pair(a: &str, b: &str) -> Pair {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    (a.to_owned(), b.to_owned())
}

/// Every connection between the machines of an installation.
///
/// A cut link carries nothing and closes nothing: both ends just hear no more. When it is
/// mended, what was under way arrives, as TCP would send it again.
#[derive(Clone)]
pub struct Links {
    cut: watch::Sender<BTreeSet<Pair>>,
    /// How often the connections on a link were closed.
    closed: watch::Sender<BTreeMap<Pair, u64>>,
    /// Where each machine's containers are now.
    addresses: Arc<Mutex<BTreeMap<String, String>>>,
}

impl Default for Links {
    fn default() -> Self {
        Self {
            cut: watch::Sender::new(BTreeSet::new()),
            closed: watch::Sender::new(BTreeMap::new()),
            addresses: Arc::default(),
        }
    }
}

impl Links {
    /// Cuts or mends every link between two groups of machines.
    pub fn set_cut(&self, left: &[&str], right: &[&str], cut: bool) {
        self.cut.send_modify(|pairs| {
            for a in left {
                for b in right.iter().filter(|b| *b != a) {
                    if cut {
                        pairs.insert(pair(a, b));
                    } else {
                        pairs.remove(&pair(a, b));
                    }
                }
            }
        });
    }

    /// Closes every connection between two groups of machines, with all that was under way, and
    /// mends the links.
    pub fn close(&self, left: &[&str], right: &[&str]) {
        self.closed.send_modify(|closed| {
            for (a, b) in left.iter().flat_map(|a| right.iter().map(move |b| (a, b))) {
                *closed.entry(pair(a, b)).or_default() += 1;
            }
        });
        self.set_cut(left, right, false);
    }

    async fn closed(&self, link: &Pair) {
        let mut closed = self.closed.subscribe();
        let before = closed.borrow().get(link).copied();
        let _ = (closed.wait_for(|closed| closed.get(link).copied() != before)).await;
    }

    /// Says where a container is, by a name such as `etcd-a1`.
    pub fn set_address(&self, container: &str, address: String) {
        let mut addresses = self.addresses.lock().unwrap();
        addresses.insert(container.to_owned(), address);
    }

    fn address(&self, container: &str) -> Option<String> {
        self.addresses.lock().unwrap().get(container).cloned()
    }

    fn container_at(&self, address: IpAddr) -> Option<String> {
        let addresses = self.addresses.lock().unwrap();
        let mut found = addresses.iter();
        let (name, _) = found.find(|(_, a)| **a == address.to_string())?;
        Some(name.clone())
    }

    /// Opens a way from one machine to a port of a container on another. Returns the
    /// address to connect to.
    pub async fn proxy(&self, from: &str, to: &str, container: &str, port: u16) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let from = from.to_owned();
        self.serve(
            listener,
            move |_, _| Some(from.clone()),
            to,
            container,
            port,
        );
        address
    }

    /// Opens a way to an etcd member for the other members, each of which is told from the
    /// rest by its address.
    pub async fn proxy_for_containers(
        &self,
        gateway: &str,
        to: &str,
        container: &str,
        port: u16,
    ) -> SocketAddr {
        let listener = TcpListener::bind((gateway, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let machine = |links: &Self, peer: SocketAddr| {
            let container = links.container_at(peer.ip())?;
            Some(container.split_once('-')?.1.to_owned())
        };
        self.serve(listener, machine, to, container, port);
        address
    }

    fn serve(
        &self,
        listener: TcpListener,
        from: impl Fn(&Self, SocketAddr) -> Option<String> + Send + 'static,
        to: &str,
        container: &str,
        port: u16,
    ) {
        let (links, to, container) = (self.clone(), to.to_owned(), container.to_owned());
        tokio::spawn(async move {
            loop {
                let Ok((client, peer)) = listener.accept().await else {
                    continue;
                };
                let Some(from) = from(&links, peer) else {
                    continue;
                };
                let link = pair(&from, &to);
                let (links, container) = (links.clone(), container.clone());
                tokio::spawn(async move {
                    links.connect(client, link, &container, port).await;
                });
            }
        });
    }

    async fn whole(&self, link: &Pair) {
        let mut cut = self.cut.subscribe();
        let _ = cut.wait_for(|cut| !cut.contains(link)).await;
    }

    async fn connect(&self, client: TcpStream, link: Pair, container: &str, port: u16) {
        self.whole(&link).await;
        let Some(address) = self.address(container) else {
            return;
        };
        let Ok(server) = TcpStream::connect(format!("{address}:{port}")).await else {
            return;
        };
        for stream in [&client, &server] {
            let _ = stream.set_nodelay(true);
        }
        let delay = delay(&link);
        let (from_client, to_client) = client.into_split();
        let (from_server, to_server) = server.into_split();
        tokio::select! {
            () = self.closed(&link) => return,
            () = self.forward(&link, delay, from_client, to_server) => {}
            () = self.forward(&link, delay, from_server, to_client) => {}
        }
        // One end closed the connection. The other hears of it only if the link is whole.
        self.whole(&link).await;
    }

    async fn forward(
        &self,
        link: &Pair,
        delay: Duration,
        mut from: OwnedReadHalf,
        mut to: OwnedWriteHalf,
    ) {
        let (sender, mut receiver) = mpsc::channel::<(Instant, Vec<u8>)>(64);
        let read = async move {
            let mut buffer = vec![0; 16 * 1_024];
            while let Ok(length @ 1..) = from.read(&mut buffer).await {
                let at = now() + delay;
                if sender.send((at, buffer[..length].to_vec())).await.is_err() {
                    return;
                }
            }
        };
        let write = async {
            while let Some((at, bytes)) = receiver.recv().await {
                sleep_until(at).await;
                self.whole(link).await;
                if to.write_all(&bytes).await.is_err() {
                    return;
                }
            }
        };
        tokio::join!(read, write);
    }
}

#[allow(clippy::disallowed_methods)] // The network keeps its own time.
fn now() -> Instant {
    Instant::now()
}

/// Between two sites, 5 ms each way.
fn delay((a, b): &Pair) -> Duration {
    let site = |machine: &str| machine.as_bytes().first().copied();
    if site(a) == site(b) {
        Duration::ZERO
    } else {
        Duration::from_millis(5)
    }
}
