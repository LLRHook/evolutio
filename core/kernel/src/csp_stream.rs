use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::Router;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tower::Service;

use crate::security::{KEEPER_CSP, OriginKind, PLAY_CSP};

/// Serves an Axum router over one or more loopback listeners while guaranteeing
/// that NO HTTP/1.x response (including hyper-generated 400/413/414/431 errors)
/// can leave the socket without the origin's exact security headers.
pub async fn serve_with_csp(
    listeners: Vec<TcpListener>,
    router: Router,
    kind: OriginKind,
    shutdown: CancellationToken,
) {
    let mut handles = Vec::with_capacity(listeners.len());
    for listener in listeners {
        let router_c = router.clone();
        let shutdown_c = shutdown.clone();
        handles.push(tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    _ = shutdown_c.cancelled() => break,
                    res = listener.accept() => res,
                };
                let Ok((stream, _peer)) = accepted else {
                    continue;
                };
                let svc_router = router_c.clone();
                let conn_shutdown = shutdown_c.clone();
                tokio::spawn(async move {
                    let wrapped = CspEnforcingStream::new(stream, kind);
                    let io = TokioIo::new(wrapped);
                    let service =
                        hyper::service::service_fn(move |req: hyper::Request<Incoming>| {
                            let mut r = svc_router.clone();
                            async move { r.call(req).await }
                        });
                    let conn = http1::Builder::new()
                        .keep_alive(true)
                        .serve_connection(io, service);
                    tokio::pin!(conn);
                    tokio::select! {
                        _ = conn_shutdown.cancelled() => {
                            conn.as_mut().graceful_shutdown();
                        }
                        _ = &mut conn => {}
                    }
                });
            }
        }));
    }
    for h in handles {
        let _ = h.await;
    }
}

/// AsyncWrite wrapper that inspects the head of every HTTP/1.x response written by hyper
/// and injects the origin's CSP/security headers if missing (e.g. hyper's 400/414/431 responses).
/// On Play 431 (cookie flood), also injects `Clear-Site-Data: "cookies"` so the browser recovers.
struct CspEnforcingStream {
    inner: TcpStream,
    kind: OriginKind,
    pending_out: Vec<u8>,
    written_pos: usize,
}

impl CspEnforcingStream {
    fn new(inner: TcpStream, kind: OriginKind) -> Self {
        Self {
            inner,
            kind,
            pending_out: Vec::new(),
            written_pos: 0,
        }
    }

    fn maybe_patch_response(&self, buf: &[u8]) -> Option<Vec<u8>> {
        if !buf.starts_with(b"HTTP/1.") {
            return None;
        }
        let header_end = find_crlf_crlf(buf)?;
        let header_block = &buf[..header_end];
        let header_lower = String::from_utf8_lossy(header_block).to_ascii_lowercase();
        if header_lower.contains("\r\ncontent-security-policy:") {
            return None;
        }

        let mut extra = String::new();
        match self.kind {
            OriginKind::Play => {
                extra.push_str("\r\ncontent-security-policy: ");
                extra.push_str(PLAY_CSP);
                extra.push_str("\r\nx-content-type-options: nosniff");
                if buf.starts_with(b"HTTP/1.1 431") || buf.starts_with(b"HTTP/1.0 431") {
                    extra.push_str("\r\nclear-site-data: \"cookies\"");
                }
            }
            OriginKind::Keeper => {
                extra.push_str("\r\ncontent-security-policy: ");
                extra.push_str(KEEPER_CSP);
                extra.push_str("\r\nx-frame-options: DENY");
                extra.push_str("\r\nreferrer-policy: no-referrer");
                extra.push_str("\r\ncache-control: no-store");
                extra.push_str("\r\nx-content-type-options: nosniff");
            }
        }

        let mut out = Vec::with_capacity(buf.len() + extra.len());
        out.extend_from_slice(&buf[..header_end]);
        out.extend_from_slice(extra.as_bytes());
        out.extend_from_slice(&buf[header_end..]);
        Some(out)
    }
}

fn find_crlf_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

impl AsyncRead for CspEnforcingStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for CspEnforcingStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        while this.written_pos < this.pending_out.len() {
            let remaining = &this.pending_out[this.written_pos..];
            match Pin::new(&mut this.inner).poll_write(cx, remaining) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "write zero",
                    )));
                }
                Poll::Ready(Ok(n)) => this.written_pos += n,
            }
        }
        this.pending_out.clear();
        this.written_pos = 0;

        if let Some(patched) = this.maybe_patch_response(buf) {
            this.pending_out = patched;
            this.written_pos = 0;
            while this.written_pos < this.pending_out.len() {
                let remaining = &this.pending_out[this.written_pos..];
                match Pin::new(&mut this.inner).poll_write(cx, remaining) {
                    Poll::Pending => return Poll::Ready(Ok(buf.len())),
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Ready(Ok(0)) => {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "write zero",
                        )));
                    }
                    Poll::Ready(Ok(n)) => this.written_pos += n,
                }
            }
            this.pending_out.clear();
            this.written_pos = 0;
            return Poll::Ready(Ok(buf.len()));
        }

        Pin::new(&mut this.inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        while this.written_pos < this.pending_out.len() {
            let remaining = &this.pending_out[this.written_pos..];
            match Pin::new(&mut this.inner).poll_write(cx, remaining) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "write zero",
                    )));
                }
                Poll::Ready(Ok(n)) => this.written_pos += n,
            }
        }
        this.pending_out.clear();
        this.written_pos = 0;
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.as_mut().poll_flush(cx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
            Poll::Ready(Ok(())) => {}
        }
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
