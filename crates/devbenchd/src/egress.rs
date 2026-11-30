//! An isolated session's way out to the network: an HTTP proxy of its own on loopback, where srt
//! sends the session's HTTP and HTTPS traffic (`network.httpProxyPort`). It passes CONNECT
//! tunnels and plain requests to the addresses on the session's list, without looking inside,
//! and answers every other one with 403 and reports it, so the refusal reaches the activity log
//! and the app. srt's own SOCKS proxy, for the rest, keeps the same list but reports nothing.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The longest request head read before giving up on a client.
const MAX_HEAD: usize = 64 * 1024;

/// Told each refused address, as `host:port`.
pub type OnRefused = Arc<dyn Fn(String) + Send + Sync>;

/// Whether `host` is on `list`: the same name, or under one written `*.example.com`.
pub fn allowed(host: &str, list: &[String]) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
    list.iter().any(|entry| {
        let entry = entry.trim().trim_end_matches('.').to_ascii_lowercase();
        match entry.strip_prefix("*.") {
            Some(domain) => host.len() > domain.len() + 1 && host.ends_with(&format!(".{domain}")),
            None => host == entry,
        }
    })
}

/// A listener on a free loopback port, and the port.
pub fn bind() -> Result<(std::net::TcpListener, u16)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").context("opening the session's network proxy")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    Ok((listener, port))
}

/// Serves `listener` until the task is aborted.
pub async fn serve(listener: std::net::TcpListener, list: Arc<Vec<String>>, on_refused: OnRefused) {
    let listener = match TcpListener::from_std(listener) {
        Ok(l) => l,
        Err(e) => return log::warn!("network proxy: {e}"),
    };
    loop {
        let Ok((client, _)) = listener.accept().await else { continue };
        let (list, on_refused) = (list.clone(), on_refused.clone());
        tokio::spawn(async move {
            if let Err(e) = handle(client, &list, &on_refused).await {
                log::debug!("network proxy: {e:#}");
            }
        });
    }
}

async fn handle(mut client: TcpStream, list: &[String], on_refused: &OnRefused) -> Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            bail!("request head too long");
        }
        let mut chunk = [0u8; 4096];
        let n = client.read(&mut chunk).await?;
        if n == 0 {
            bail!("closed before a request");
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let rest = buf[head_end..].to_vec();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut parts = first.split(' ');
    let (method, target, version) =
        (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = host_port(target, 443)?;
        if !allowed(&host, list) {
            return refuse(client, &host, port, on_refused).await;
        }
        let mut upstream = dial(&host, port).await?;
        client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await?;
        upstream.write_all(&rest).await?;
        tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
        return Ok(());
    }

    // A plain request names its server in an absolute URI: http://host[:port]/path.
    let Some(after) = target.strip_prefix("http://") else {
        client.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n").await?;
        return Ok(());
    };
    let (authority, path) = match after.find('/') {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, "/"),
    };
    let (host, port) = host_port(authority, 80)?;
    if !allowed(&host, list) {
        return refuse(client, &host, port, on_refused).await;
    }
    // One server per connection: the request goes on in origin form, and the connection ends
    // with it, so a second request cannot reach another server through it.
    let mut out = format!("{method} {path} {version}\r\n");
    for line in lines.filter(|l| !l.is_empty()) {
        let name = line.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        if !matches!(name.as_str(), "connection" | "proxy-connection" | "proxy-authorization" | "keep-alive") {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("Connection: close\r\n\r\n");
    let mut upstream = dial(&host, port).await?;
    upstream.write_all(out.as_bytes()).await?;
    upstream.write_all(&rest).await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

async fn refuse(mut client: TcpStream, host: &str, port: u16, on_refused: &OnRefused) -> Result<()> {
    on_refused(format!("{host}:{port}"));
    let body = format!(
        "DevBench's sandbox does not let this session reach {host}. Ask the user to add it to [sandbox] network in .devbench/project.toml.\n"
    );
    let answer = format!(
        "HTTP/1.1 403 Forbidden\r\nX-Proxy-Error: blocked-by-devbench\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    client.write_all(answer.as_bytes()).await?;
    Ok(())
}

async fn dial(host: &str, port: u16) -> Result<TcpStream> {
    // An IPv6 address goes in brackets.
    let addr = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let connect = TcpStream::connect(addr);
    tokio::time::timeout(Duration::from_secs(30), connect).await.context("no answer in time")?.context("connecting")
}

/// `host:port`, `[v6]:port` or a bare host.
fn host_port(s: &str, default: u16) -> Result<(String, u16)> {
    if let Some(rest) = s.strip_prefix('[') {
        let (host, after) = rest.split_once(']').context("an unclosed [")?;
        let port = after.strip_prefix(':').map(str::parse).transpose()?.unwrap_or(default);
        return Ok((host.to_string(), port));
    }
    match s.rsplit_once(':') {
        Some((h, p)) => Ok((h.to_string(), p.parse().context("a port")?)),
        None => Ok((s.to_string(), default)),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn names_and_wildcards() {
        let list: Vec<String> = ["crates.io", "*.anthropic.com"].iter().map(|s| s.to_string()).collect();
        assert!(allowed("crates.io", &list));
        assert!(allowed("Crates.IO.", &list));
        assert!(allowed("api.anthropic.com", &list));
        assert!(!allowed("anthropic.com", &list), "a wildcard is for names under it");
        assert!(!allowed("evilanthropic.com", &list));
        assert!(!allowed("crates.io.evil.example", &list));
        assert!(!allowed("example.com", &list));
    }

    #[test]
    fn hosts_and_ports() {
        assert_eq!(host_port("example.com:8443", 443).unwrap(), ("example.com".into(), 8443));
        assert_eq!(host_port("example.com", 80).unwrap(), ("example.com".into(), 80));
        assert_eq!(host_port("[::1]:443", 80).unwrap(), ("::1".into(), 443));
    }

    #[tokio::test]
    async fn tunnels_allowed_addresses_and_reports_the_others() {
        // A server that answers each connection with "hello".
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_port = server.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = server.accept().await {
                let _ = s.write_all(b"hello").await;
            }
        });
        let refused = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = refused.clone();
        let (listener, port) = bind().unwrap();
        let list = Arc::new(vec!["localhost".to_string()]);
        tokio::spawn(serve(listener, list, Arc::new(move |what| seen.lock().unwrap().push(what))));

        let ask = |request: String| async move {
            let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            c.write_all(request.as_bytes()).await.unwrap();
            let mut answer = Vec::new();
            let _ = tokio::time::timeout(Duration::from_secs(10), c.read_to_end(&mut answer)).await;
            String::from_utf8_lossy(&answer).into_owned()
        };
        let through = ask(format!("CONNECT localhost:{server_port} HTTP/1.1\r\nHost: localhost\r\n\r\n")).await;
        assert!(through.starts_with("HTTP/1.1 200") && through.ends_with("hello"), "{through:?}");

        let refused_answer = ask("CONNECT example.com:443 HTTP/1.1\r\n\r\n".into()).await;
        assert!(refused_answer.starts_with("HTTP/1.1 403"), "{refused_answer:?}");
        let plain = ask("GET http://example.org/x HTTP/1.1\r\nHost: example.org\r\n\r\n".into()).await;
        assert!(plain.starts_with("HTTP/1.1 403"), "{plain:?}");
        assert_eq!(*refused.lock().unwrap(), ["example.com:443", "example.org:80"]);
    }
}
