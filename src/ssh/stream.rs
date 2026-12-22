//! The byte stream under an SSH connection, with writes that do not hold up
//! reading.
//!
//! russh waits for each write to finish before it reads again. When both
//! directions are busy (a large paste that is echoed), and the other end
//! does the same, both wait for the other to read and the connection hangs
//! for good. Here, what the network does not take at once is kept, and sent
//! while russh reads.

use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::Notify;

/// Kept at most. A server grants a channel about 2 MB before it must read,
/// so this is reached only by a server that grants far more.
const LIMIT: usize = 8 * 1024 * 1024;

/// How much is waiting to be sent on a connection.
#[derive(Clone, Default)]
pub struct Backlog(Arc<(AtomicUsize, Notify)>);

impl Backlog {
    fn set(&self, bytes: usize) {
        self.0 .0.store(bytes, Ordering::Release);
        self.0 .1.notify_waiters();
    }

    /// Waits until at most `bytes` are waiting.
    pub async fn at_most(&self, bytes: usize) {
        loop {
            // Created before the check, so no change is missed.
            let changed = self.0 .1.notified();
            if self.0 .0.load(Ordering::Acquire) <= bytes {
                return;
            }
            changed.await;
        }
    }
}

pub struct Buffered<S> {
    inner: S,
    pending: Vec<u8>,
    /// Bytes at the start of `pending` that were sent.
    sent: usize,
    limit: usize,
    backlog: Backlog,
}

impl<S: AsyncWrite + Unpin> Buffered<S> {
    pub fn new(inner: S) -> (Self, Backlog) {
        let backlog = Backlog::default();
        let s = Self {
            inner,
            pending: Vec::new(),
            sent: 0,
            limit: LIMIT,
            backlog: backlog.clone(),
        };
        (s, backlog)
    }

    /// Sends what is waiting, as far as the network takes it.
    fn poll_drain(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let before = self.sent;
        let result = loop {
            if self.sent == self.pending.len() {
                break Poll::Ready(Ok(()));
            }
            match Pin::new(&mut self.inner).poll_write(cx, &self.pending[self.sent..]) {
                Poll::Ready(Ok(0)) => break Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                Poll::Ready(Ok(n)) => self.sent += n,
                Poll::Ready(Err(e)) => break Poll::Ready(Err(e)),
                Poll::Pending => break Poll::Pending,
            }
        };
        if self.sent == self.pending.len() {
            self.pending.clear();
            self.sent = 0;
        } else if self.sent > self.pending.len() / 2 {
            self.pending.drain(..self.sent);
            self.sent = 0;
        }
        if self.sent != before || self.pending.is_empty() {
            self.backlog.set(self.pending.len() - self.sent);
        }
        result
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for Buffered<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        // A failed write shows up at the next write; what the other end
        // still sent is read first.
        let _ = self.poll_drain(cx);
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Buffered<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if let Poll::Ready(Err(e)) = self.poll_drain(cx) {
            return Poll::Ready(Err(e));
        }
        if self.pending.len() - self.sent >= self.limit {
            return Poll::Pending;
        }
        self.pending.extend_from_slice(buf);
        // An error is reported by the next write.
        let _ = self.poll_drain(cx);
        self.backlog.set(self.pending.len() - self.sent);
        Poll::Ready(Ok(buf.len()))
    }

    /// Does not wait for the data to leave: that is the point of this type.
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.poll_drain(cx) {
            Poll::Ready(Ok(())) => Pin::new(&mut self.inner).poll_flush(cx),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.poll_drain(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl<S> Drop for Buffered<S> {
    fn drop(&mut self) {
        // Nobody waits for a connection that is gone.
        self.backlog.0 .0.store(0, Ordering::Release);
        self.backlog.0 .1.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// One end of a connection that, like russh, does not read while it writes.
    async fn write_then_read(mut s: impl AsyncRead + AsyncWrite + Unpin, n: usize) -> Vec<u8> {
        let data: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
        s.write_all(&data).await.unwrap();
        s.flush().await.unwrap();
        let mut got = vec![0; n];
        s.read_exact(&mut got).await.unwrap();
        s.shutdown().await.unwrap();
        got
    }

    #[tokio::test]
    async fn both_ends_can_write_first() {
        const N: usize = 1_000_000;
        let limit = Duration::from_secs(5);
        // Unwrapped, the two ends wait for each other.
        let (a, b) = tokio::io::duplex(4096);
        let stuck = async { tokio::join!(write_then_read(a, N), write_then_read(b, N)) };
        assert!(tokio::time::timeout(Duration::from_millis(300), stuck)
            .await
            .is_err());
        // One buffered end is enough.
        let (a, b) = tokio::io::duplex(4096);
        let (a, backlog) = Buffered::new(a);
        let both = async { tokio::join!(write_then_read(a, N), write_then_read(b, N)) };
        let (x, y) = tokio::time::timeout(limit, both).await.expect("no hang");
        assert!(x == y && x.len() == N && x[250] == 250 && x[251] == 0);
        backlog.at_most(0).await;
    }

    #[tokio::test]
    async fn the_backlog_is_reported_and_limited() {
        let (a, mut b) = tokio::io::duplex(16);
        let (mut a, backlog) = Buffered::new(a);
        a.limit = 100;
        a.write_all(&[1; 116]).await.unwrap();
        let short = Duration::from_millis(50);
        assert!(tokio::time::timeout(short, backlog.at_most(10))
            .await
            .is_err());
        assert!(tokio::time::timeout(short, a.write_all(&[2]))
            .await
            .is_err());
        let reader = tokio::spawn(async move {
            let mut got = Vec::new();
            b.read_to_end(&mut got).await.unwrap();
            got
        });
        a.shutdown().await.unwrap();
        backlog.at_most(0).await;
        drop(a);
        assert_eq!(reader.await.unwrap(), vec![1; 116]);
    }
}
