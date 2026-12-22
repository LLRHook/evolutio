use std::net::SocketAddr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

/// Starts a loopback HTTP proxy for the native webview that ONLY permits traffic to
/// Evolutio's own play and keeper listeners, refusing every non-loopback or other-port
/// request immediately without making any DNS query or outbound TCP connection.
pub async fn start_refusing_proxy(
    play_port: u16,
    keeper_port: u16,
    shutdown: CancellationToken,
) -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("failed binding local proxy: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("proxy local_addr: {e}"))?
        .port();

    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = shutdown.cancelled() => break,
                res = listener.accept() => res,
            };
            let Ok((stream, _)) = accepted else {
                continue;
            };
            tokio::spawn(async move {
                let _ = handle_proxy_conn(stream, play_port, keeper_port).await;
            });
        }
    });

    Ok(port)
}

async fn handle_proxy_conn(
    mut client: TcpStream,
    play_port: u16,
    keeper_port: u16,
) -> std::io::Result<()> {
    let mut buf = vec![0u8; 8192];
    let mut filled = 0usize;

    let header_end = loop {
        if filled >= buf.len() {
            send_forbidden(&mut client).await?;
            return Ok(());
        }
        let n = client.read(&mut buf[filled..]).await?;
        if n == 0 {
            return Ok(());
        }
        filled += n;
        if let Some(pos) = buf[..filled].windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]);
    let Some(first_line) = head.lines().next() else {
        send_forbidden(&mut client).await?;
        return Ok(());
    };
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some(upstream_addr) = allowed_host_port(target, play_port, keeper_port) else {
            send_forbidden(&mut client).await?;
            return Ok(());
        };
        let mut upstream = TcpStream::connect(upstream_addr).await?;
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if filled > header_end {
            upstream.write_all(&buf[header_end..filled]).await?;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return Ok(());
    }

    // Standard HTTP proxy request: `GET http://127.0.0.1:PORT/path HTTP/1.1`
    let Some((host_port, rel_path)) = parse_http_proxy_url(target) else {
        send_forbidden(&mut client).await?;
        return Ok(());
    };
    let Some(upstream_addr) = allowed_host_port(host_port, play_port, keeper_port) else {
        send_forbidden(&mut client).await?;
        return Ok(());
    };

    let mut upstream = TcpStream::connect(upstream_addr).await?;
    // Rewrite request line from absolute-form to origin-form, dropping Proxy-* headers.
    let mut rebuilt = format!("{method} {rel_path} {version}\r\n");
    for line in head.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:") || lower.starts_with("proxy-authorization:") {
            continue;
        }
        rebuilt.push_str(line);
        rebuilt.push_str("\r\n");
    }
    rebuilt.push_str("\r\n");

    upstream.write_all(rebuilt.as_bytes()).await?;
    if filled > header_end {
        upstream.write_all(&buf[header_end..filled]).await?;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

fn parse_http_proxy_url(target: &str) -> Option<(&str, &str)> {
    let rest = target.strip_prefix("http://")?;
    if let Some(slash) = rest.find('/') {
        Some((&rest[..slash], &rest[slash..]))
    } else {
        Some((rest, "/"))
    }
}

fn allowed_host_port(host_port: &str, play_port: u16, keeper_port: u16) -> Option<SocketAddr> {
    let (host, port_str) = host_port.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    let host_clean = host.trim_matches(['[', ']']);
    if host_clean == "127.0.0.1" && port == play_port {
        return Some(SocketAddr::from(([127, 0, 0, 1], play_port)));
    }
    if (host_clean.eq_ignore_ascii_case("localhost")
        || host_clean == "127.0.0.1"
        || host_clean == "::1")
        && port == keeper_port
    {
        return Some(SocketAddr::from(([127, 0, 0, 1], keeper_port)));
    }
    None
}

async fn send_forbidden(stream: &mut TcpStream) -> std::io::Result<()> {
    stream
        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await
}
