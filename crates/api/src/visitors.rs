use std::collections::BTreeMap;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::Sleep;

/// How many connections of operators there may be.
const KNOWN: usize = 512;
/// How many may be open that have not shown a valid token. The next one takes the place of the
/// oldest, so that nobody can keep operators out by coming often.
const STRANGERS: usize = 256;
/// How long a stranger may stay.
const INTRODUCTION: Duration = Duration::from_secs(5);
/// How long somebody may take nothing of what is sent to them.
const STALLS: Duration = Duration::from_secs(10);

/// Who is connected (spec 008, A14).
pub(crate) struct Visitors {
    known: Arc<Semaphore>,
    strangers: Arc<Mutex<Strangers>>,
}

#[derive(Default)]
struct Strangers {
    last: u64,
    /// The oldest first. Taking one out sends it away, unless it is known by then.
    places: BTreeMap<u64, oneshot::Sender<()>>,
}

/// One connection.
pub(crate) struct Visitor {
    number: u64,
    known: Arc<Semaphore>,
    place: OnceLock<OwnedSemaphorePermit>,
    strangers: Arc<Mutex<Strangers>>,
}

fn locked(strangers: &Mutex<Strangers>) -> MutexGuard<'_, Strangers> {
    // Nothing that is done under the lock can leave it half done.
    strangers.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Visitors {
    pub fn new() -> Self {
        Self {
            known: Arc::new(Semaphore::new(KNOWN)),
            strangers: Arc::default(),
        }
    }

    /// A new connection, and what ends when it has to go.
    pub fn enter(&self) -> (Arc<Visitor>, impl Future<Output = ()> + Send + 'static) {
        let (stays, gone) = oneshot::channel();
        let mut strangers = locked(&self.strangers);
        if strangers.places.len() >= STRANGERS {
            strangers.places.pop_first();
        }
        strangers.last += 1;
        let number = strangers.last;
        strangers.places.insert(number, stays);
        drop(strangers);
        let visitor = Arc::new(Visitor {
            number,
            known: self.known.clone(),
            place: OnceLock::new(),
            strangers: self.strangers.clone(),
        });
        let who = Arc::downgrade(&visitor);
        let sent_away = async move {
            let _ = tokio::time::timeout(INTRODUCTION, gone).await;
            if who.upgrade().is_none_or(|who| who.place.get().is_some()) {
                std::future::pending::<()>().await;
            }
        };
        (visitor, sent_away)
    }
}

impl Visitor {
    /// The visitor has shown a valid token. Fails if there are too many who have.
    pub fn is_known(&self) -> Result<(), ()> {
        if self.place.get().is_none() {
            let place = self.known.clone().try_acquire_owned().map_err(drop)?;
            // One connection has one request at a time, so nobody else has set it.
            let _ = self.place.set(place);
            locked(&self.strangers).places.remove(&self.number);
        }
        Ok(())
    }
}

impl Drop for Visitor {
    fn drop(&mut self) {
        locked(&self.strangers).places.remove(&self.number);
    }
}

/// A connection that fails when the other side takes nothing for too long.
pub(crate) struct Patient<S> {
    stream: S,
    stalled: Option<Pin<Box<Sleep>>>,
}

impl<S> Patient<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            stalled: None,
        }
    }

    fn wait<T>(
        &mut self,
        context: &mut Context<'_>,
        done: Poll<io::Result<T>>,
    ) -> Poll<io::Result<T>> {
        if done.is_ready() {
            self.stalled = None;
            return done;
        }
        let sleep = || Box::pin(tokio::time::sleep(STALLS));
        let stalled = self.stalled.get_or_insert_with(sleep);
        stalled
            .as_mut()
            .poll(context)
            .map(|()| Err(io::ErrorKind::TimedOut.into()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Patient<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(context, buffer)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Patient<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let done = Pin::new(&mut self.stream).poll_write(context, bytes);
        self.wait(context, done)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        slices: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let done = Pin::new(&mut self.stream).poll_write_vectored(context, slices);
        self.wait(context, done)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let done = Pin::new(&mut self.stream).poll_flush(context);
        self.wait(context, done)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let done = Pin::new(&mut self.stream).poll_shutdown(context);
        self.wait(context, done)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    async fn stays(sent_away: impl Future<Output = ()>, during: Duration) -> bool {
        tokio::time::timeout(during, sent_away).await.is_err()
    }

    #[tokio::test(start_paused = true)]
    async fn strangers_leave_and_the_known_stay() {
        let visitors = Visitors::new();
        let (operator, away) = visitors.enter();
        operator.is_known().unwrap();
        operator.is_known().unwrap();
        // However many come, whoever is known stays, and the latest strangers do for a while.
        let mut others: Vec<_> = (0..STRANGERS + 2).map(|_| visitors.enter()).collect();
        let short = Duration::from_millis(1);
        assert!(!stays(others.remove(0).1, short).await);
        assert!(!stays(others.remove(0).1, short).await);
        let (_last, last_away) = others.pop().unwrap();
        let (_first, first_away) = others.remove(0);
        assert!(stays(first_away, INTRODUCTION / 2).await);
        assert!(!stays(last_away, INTRODUCTION * 2).await);
        assert!(stays(away, INTRODUCTION * 100).await);
        drop(others);
        assert_eq!(locked(&visitors.strangers).places.len(), 2);
    }

    #[tokio::test]
    async fn there_is_a_limit_for_the_known_too() {
        let visitors = Visitors::new();
        let known: Vec<_> = (0..KNOWN).map(|_| visitors.enter().0).collect();
        assert!(known.iter().all(|visitor| visitor.is_known().is_ok()));
        let (one_more, _away) = visitors.enter();
        assert_eq!(one_more.is_known(), Err(()));
        drop(known);
        assert_eq!(one_more.is_known(), Ok(()));
    }

    #[tokio::test(start_paused = true)]
    async fn who_takes_nothing_is_given_up() {
        let (ours, _theirs) = tokio::io::duplex(10);
        let mut ours = Patient::new(ours);
        ours.write_all(&[0; 10]).await.unwrap();
        let error = ours.write_all(&[0; 10]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }
}
