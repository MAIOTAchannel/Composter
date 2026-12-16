//! The remote console (RCON): the Source RCON protocol the vanilla server speaks (`enable-rcon`,
//! `rcon.port`, `rcon.password` in `server.properties`; here the `[rcon]` table of `server.toml`).
//!
//! A packet is `i32 length` (of what follows), `i32 request id`, `i32 type`, the body and two NUL bytes, all
//! little endian. A client logs in with type 3 (`SERVERDATA_AUTH`); the answer has type 2 and the request id,
//! or id -1 when the password is wrong. Type 2 (`SERVERDATA_EXECCOMMAND`) runs a command and is answered with
//! type 0 packets that carry the output (4096 bytes at most per packet; one empty packet when there is none).
//! Anything else is answered with `Unknown request <hex type>`. A client that has not logged in gets id -1.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

const TYPE_RESPONSE: i32 = 0;
const TYPE_COMMAND: i32 = 2;
const TYPE_LOGIN: i32 = 3;
/// The sizes the vanilla server accepts for `length`.
const MIN_LENGTH: i32 = 10;
const MAX_LENGTH: i32 = 1460;
const MAX_CHUNK: usize = 4096;
/// A client that says nothing for this long is dropped.
const IDLE: Duration = Duration::from_secs(60);
/// What a wrong password costs, against guessing.
const LOGIN_FAILURE_DELAY: Duration = Duration::from_millis(250);

/// Runs a command line and returns what it printed (`None`: the server has stopped).
pub type Executor = Arc<dyn Fn(String) -> Option<String> + Send + Sync>;

/// Listens on `bind`; each connection is served by its own thread. Returns the address in use.
pub fn spawn(bind: SocketAddr, password: String, exec: Executor) -> io::Result<SocketAddr> {
    let listener = TcpListener::bind(bind)?;
    let local = listener.local_addr()?;
    std::thread::Builder::new().name("composter-rcon".to_owned()).spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let (password, exec) = (password.clone(), Arc::clone(&exec));
            let _ = std::thread::Builder::new().name("composter-rcon-client".to_owned()).spawn(move || {
                let peer = stream.peer_addr().ok();
                if let Err(error) = serve(stream, &password, &exec)
                    && error.kind() != io::ErrorKind::UnexpectedEof
                {
                    tracing::debug!(?peer, "rcon connection ended: {error}");
                }
            });
        }
    })?;
    Ok(local)
}

fn serve(mut stream: TcpStream, password: &str, exec: &Executor) -> io::Result<()> {
    stream.set_read_timeout(Some(IDLE))?;
    stream.set_nodelay(true)?;
    let mut logged_in = false;
    loop {
        let Some((id, kind, body)) = read_packet(&mut stream, MAX_LENGTH)? else { return Ok(()) };
        match kind {
            TYPE_LOGIN => {
                if body == password {
                    logged_in = true;
                    write_packet(&mut stream, id, TYPE_COMMAND, "")?;
                } else {
                    logged_in = false;
                    std::thread::sleep(LOGIN_FAILURE_DELAY);
                    write_packet(&mut stream, -1, TYPE_COMMAND, "")?;
                }
            }
            TYPE_COMMAND if logged_in => {
                let output = exec(body).unwrap_or_default();
                let bytes = output.as_bytes();
                if bytes.is_empty() {
                    write_packet(&mut stream, id, TYPE_RESPONSE, "")?;
                }
                for chunk in chunks(&output) {
                    write_packet(&mut stream, id, TYPE_RESPONSE, chunk)?;
                }
            }
            TYPE_COMMAND => write_packet(&mut stream, -1, TYPE_COMMAND, "")?,
            other => write_packet(&mut stream, id, TYPE_RESPONSE, &format!("Unknown request {other:x}"))?,
        }
    }
}

/// `text` in pieces of at most [`MAX_CHUNK`] bytes that end on a character boundary.
fn chunks(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = rest.len().min(MAX_CHUNK);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        out.push(&rest[..end]);
        rest = &rest[end..];
    }
    out
}

/// One packet: `(request id, type, body)`; `None` when the peer closed the connection between packets.
fn read_packet(stream: &mut impl Read, max_length: i32) -> io::Result<Option<(i32, i32, String)>> {
    let mut head = [0u8; 4];
    match stream.read_exact(&mut head) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let length = i32::from_le_bytes(head);
    if !(MIN_LENGTH..=max_length).contains(&length) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("bad rcon packet length {length}")));
    }
    let mut rest = vec![0u8; length as usize];
    stream.read_exact(&mut rest)?;
    let id = i32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]);
    let kind = i32::from_le_bytes([rest[4], rest[5], rest[6], rest[7]]);
    let body = &rest[8..];
    let end = body.iter().position(|b| *b == 0).unwrap_or(body.len());
    Ok(Some((id, kind, String::from_utf8_lossy(&body[..end]).into_owned())))
}

fn write_packet(stream: &mut impl Write, id: i32, kind: i32, body: &str) -> io::Result<()> {
    let length = i32::try_from(body.len() + 10).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut packet = Vec::with_capacity(body.len() + 14);
    packet.extend_from_slice(&length.to_le_bytes());
    packet.extend_from_slice(&id.to_le_bytes());
    packet.extend_from_slice(&kind.to_le_bytes());
    packet.extend_from_slice(body.as_bytes());
    packet.extend_from_slice(&[0, 0]);
    stream.write_all(&packet)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(password: &str) -> TcpStream {
        let exec: Executor = Arc::new(|line| {
            Some(match line.as_str() {
                "none" => String::new(),
                "long" => "x".repeat(MAX_CHUNK + 10),
                "stop" => return None,
                other => format!("ran {other}"),
            })
        });
        let addr = spawn("127.0.0.1:0".parse().unwrap(), password.to_owned(), exec).unwrap();
        let stream = TcpStream::connect(addr).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream
    }

    fn ask(stream: &mut TcpStream, id: i32, kind: i32, body: &str) -> (i32, i32, String) {
        write_packet(stream, id, kind, body).unwrap();
        read_packet(stream, 8192).unwrap().unwrap()
    }

    #[test]
    fn a_packet_round_trips() {
        let mut bytes = Vec::new();
        write_packet(&mut bytes, 7, TYPE_COMMAND, "list").unwrap();
        assert_eq!(&bytes[..4], &14i32.to_le_bytes());
        assert_eq!(read_packet(&mut bytes.as_slice(), MAX_LENGTH).unwrap(), Some((7, TYPE_COMMAND, "list".to_owned())));
        assert!(read_packet(&mut [0u8; 0].as_slice(), MAX_LENGTH).unwrap().is_none());
        assert!(read_packet(&mut 5i32.to_le_bytes().as_slice(), MAX_LENGTH).is_err(), "too short");
        assert!(read_packet(&mut 100_000i32.to_le_bytes().as_slice(), MAX_LENGTH).is_err(), "too long");
    }

    #[test]
    fn the_right_password_logs_in_and_commands_run() {
        let mut s = start("secret");
        assert_eq!(ask(&mut s, 1, TYPE_LOGIN, "secret"), (1, TYPE_COMMAND, String::new()));
        assert_eq!(ask(&mut s, 2, TYPE_COMMAND, "list"), (2, TYPE_RESPONSE, "ran list".to_owned()));
        assert_eq!(ask(&mut s, 3, TYPE_COMMAND, "none"), (3, TYPE_RESPONSE, String::new()), "an empty answer is one empty packet");
        assert_eq!(ask(&mut s, 4, 9, ""), (4, TYPE_RESPONSE, "Unknown request 9".to_owned()));
    }

    #[test]
    fn a_wrong_password_or_no_login_runs_nothing() {
        let mut s = start("secret");
        assert_eq!(ask(&mut s, 5, TYPE_COMMAND, "list"), (-1, TYPE_COMMAND, String::new()), "not logged in");
        assert_eq!(ask(&mut s, 6, TYPE_LOGIN, "wrong"), (-1, TYPE_COMMAND, String::new()));
        assert_eq!(ask(&mut s, 7, TYPE_COMMAND, "list"), (-1, TYPE_COMMAND, String::new()), "still not logged in");
        assert_eq!(ask(&mut s, 8, TYPE_LOGIN, "secret").0, 8, "a later right password works");
    }

    #[test]
    fn long_output_is_split_into_4096_byte_packets() {
        let mut s = start("p");
        ask(&mut s, 1, TYPE_LOGIN, "p");
        write_packet(&mut s, 2, TYPE_COMMAND, "long").unwrap();
        let first = read_packet(&mut s, 8192).unwrap().unwrap();
        let second = read_packet(&mut s, 8192).unwrap().unwrap();
        assert_eq!((first.0, first.2.len()), (2, MAX_CHUNK));
        assert_eq!((second.0, second.2.len()), (2, 10));
    }

    #[test]
    fn chunks_never_split_a_character() {
        let text = "あ".repeat(2000); // 6000 bytes
        let pieces = chunks(&text);
        assert!(pieces.iter().all(|p| p.len() <= MAX_CHUNK));
        assert_eq!(pieces.concat(), text);
    }
}
