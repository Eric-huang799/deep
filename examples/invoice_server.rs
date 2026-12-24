//! Finite localhost demonstration. Only the documented HTTP/1.1 subset is
//! accepted, one message per connection. Use a maintained HTTP stack for
//! deployment. No network input selects a command, file, version or function.
use deep::Repository;
use std::{
    env,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    path::Path,
    time::{Duration, Instant},
};

const LIMIT: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(2);
type Request<T> = Result<T, u16>;

// Only a direct, non-browser client is supported. Require an explicit custom
// header, disallow browser origins and never answer cross-origin preflights.
fn headers(raw: &[u8], host: &str) -> Request<usize> {
    let mut lines = std::str::from_utf8(raw).map_err(|_| 400u16)?.split("\r\n");
    if lines.next() != Some("POST /invoice HTTP/1.1") {
        return Err(404);
    }
    let mut fields = std::collections::BTreeMap::new();
    for line in lines {
        if !line.bytes().all(|c| (32..=126).contains(&c)) {
            return Err(400);
        }
        let (key, value) = line.split_once(':').ok_or(400u16)?;
        let key = key.to_ascii_lowercase();
        match key.as_str() {
            "host" | "content-type" | "x-deep-client" | "content-length" | "accept"
            | "accept-encoding" | "user-agent" | "connection" => (),
            "origin" | "referer" => return Err(403),
            _ if key.starts_with("sec-fetch-") => return Err(403),
            _ => return Err(400),
        }
        if fields.insert(key, value.trim()).is_some() {
            return Err(400);
        }
    }
    if fields.get("host") != Some(&host) || fields.get("x-deep-client") != Some(&"invoice") {
        return Err(403);
    }
    if !fields
        .get("content-type")
        .is_some_and(|s| s.eq_ignore_ascii_case("text/plain; charset=utf-8"))
    {
        return Err(415);
    }
    let n = fields.get("content-length").ok_or(400u16)?;
    if !n.bytes().all(|c| c.is_ascii_digit()) || n.starts_with('0') {
        return Err(400);
    }
    match n.parse::<usize>() {
        Ok(n @ 1..=LIMIT) => Ok(n),
        _ => Err(413),
    }
}

fn request(stream: &mut TcpStream, host: &str) -> Request<String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut buf = [0u8; 2 * LIMIT];
    let mut n = 0;
    let mut boundary = None;
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(408u16)?;
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|_| 400u16)?;
        let before = n;
        n += match stream.read(&mut buf[n..]) {
            Ok(0) => return Err(400),
            Ok(bytes) => bytes,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                return Err(408)
            }
            Err(_) => return Err(400),
        };
        if boundary.is_none() {
            let start = before.saturating_sub(3);
            let Some(offset) = buf[start..n].windows(4).position(|s| s == b"\r\n\r\n") else {
                if n >= LIMIT {
                    return Err(413);
                }
                continue;
            };
            let end = start + offset + 4;
            if end > LIMIT {
                return Err(413);
            }
            let len = headers(&buf[..end - 4], host)?;
            boundary = Some((end, len));
        }
        if let Some((first, len)) = boundary {
            if n < first + len {
                continue;
            }
            if n != first + len {
                return Err(400);
            }
            let text = std::str::from_utf8(&buf[first..n]).map_err(|_| 400u16)?;
            if text.chars().any(char::is_control) {
                return Err(400);
            }
            return Ok(text.into());
        }
    }
}

fn respond(stream: &mut TcpStream, response: Request<String>) -> io::Result<()> {
    let (status, json) = match response {
        Ok(reply) => ("200 OK", reply),
        Err(code) => {
            let status = match code {
                403 => "403 Forbidden",
                404 => "404 Not Found",
                408 => "408 Request Timeout",
                413 => "413 Content Too Large",
                415 => "415 Unsupported Media Type",
                422 => "422 Unprocessable Content",
                _ => "400 Bad Request",
            };
            (status, format!(r#"{{"ok":false,"status":{code}}}"#))
        }
    };
    stream.set_write_timeout(Some(TIMEOUT))?;
    let response = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n{json}",
        json.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.shutdown(std::net::Shutdown::Write)?;
    if status != "200 OK" {
        // A rejected header can arrive separately from the body. Drain a
        // bounded amount after the FIN so Windows does not reset the response.
        stream.set_read_timeout(Some(Duration::from_millis(100)))?;
        let mut rest = [0u8; 2 * LIMIT];
        let _ = stream.read(&mut rest);
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [exe, root, pin, count] = args.as_slice() else {
        return Err("usage: invoice_server DEEP_EXE REPOSITORY PROJECT_ID REQUEST_COUNT".into());
    };
    let count = count
        .to_str()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| (1..=256).contains(n))
        .ok_or("expected a request count in 1..256")?;
    let mut repo = Repository::open_pinned(
        Path::new(root),
        Path::new(exe),
        pin.to_str().ok_or("invalid project id")?,
    )?;
    if repo.version() != "v0" {
        return Err("expected HEAD at v0".into());
    }
    repo.compact(true);
    repo.audit(Some("v0"))?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let local = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    println!(
        r#"{{"host":"127.0.0.1","port":{},"limit":{count},"version":"v0"}}"#,
        local.port()
    );
    io::stdout().flush()?;
    for _ in 0..count {
        let deadline = Instant::now() + Duration::from_secs(30);
        let (mut stream, peer) = loop {
            match listener.accept() {
                Ok(pair) => break pair,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    return Err("idle timeout".into())
                }
                Err(e) => return Err(e.into()),
            }
        };
        if peer.ip() != Ipv4Addr::LOCALHOST {
            continue;
        }
        stream.set_nonblocking(false)?;
        let reply = request(&mut stream, &local.to_string()).and_then(|body| {
            let text = format!("text:{body}");
            repo.invoke("v0", "app.invoice", &[&text]).map_err(|_| 422)
        });
        // The peer may disconnect before receiving a bounded response.
        let _ = respond(&mut stream, reply);
    }
    Ok(())
}
