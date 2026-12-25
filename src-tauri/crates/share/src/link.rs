//! An encrypted connection between two PCs. It comes about only if both have the same key: Noise's NNpsk0
//! pattern, which also makes new keys for each connection.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use snow::{Builder, StatelessTransportState};

use crate::key::Key;
use crate::wire::Message;

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
/// From when this was a part of Cast 0.6.0, which still understands it.
const PROLOGUE: &[u8] = b"cast share 1";
/// What the encryption adds to each message.
const TAG: usize = 16;
const LARGEST: usize = 65_535;
/// For each step of coming about.
const PATIENCE: Duration = Duration::from_secs(4);
/// A connection that is silent for longer is dead: there is something every second.
pub const SILENCE: Duration = Duration::from_secs(4);

pub struct Reader {
    stream: TcpStream,
    state: Arc<StatelessTransportState>,
    count: u64,
    buffer: Vec<u8>,
}

pub struct Writer {
    stream: TcpStream,
    state: Arc<StatelessTransportState>,
    count: u64,
    out: Vec<u8>,
}

fn broken(e: snow::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

fn write_frame(stream: &mut TcpStream, frame: &[u8]) -> io::Result<()> {
    let mut bytes = (frame.len() as u16).to_be_bytes().to_vec();
    bytes.extend(frame);
    stream.write_all(&bytes)
}

fn read_frame(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> io::Result<()> {
    let mut length = [0; 2];
    stream.read_exact(&mut length)?;
    buffer.resize(u16::from_be_bytes(length).into(), 0);
    stream.read_exact(buffer)
}

/// `calls` is whether this PC began the connection. The other one is known to have the key once the first
/// message of it has been read: what came before may be a recording.
pub fn open(mut stream: TcpStream, key: &Key, calls: bool) -> io::Result<(Reader, Writer)> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let psk = key.for_links();
    let params = PATTERN.parse().map_err(broken)?;
    let builder = Builder::new(params).prologue(PROLOGUE).map_err(broken)?;
    let builder = builder.psk(0, &psk).map_err(broken)?;
    let mut state = if calls {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(broken)?;
    let mut buffer = Vec::new();
    let mut out = [0; 256];
    for turn in [calls, !calls] {
        if turn {
            let length = state.write_message(&[], &mut out).map_err(broken)?;
            write_frame(&mut stream, &out[..length])?;
        } else {
            read_frame(&mut stream, &mut buffer)?;
            state.read_message(&buffer, &mut out).map_err(broken)?;
        }
    }
    let state = Arc::new(state.into_stateless_transport_mode().map_err(broken)?);
    stream.set_read_timeout(Some(SILENCE))?;
    let reader = Reader {
        stream: stream.try_clone()?,
        state: state.clone(),
        count: 0,
        buffer,
    };
    let writer = Writer {
        stream,
        state,
        count: 0,
        out: Vec::new(),
    };
    Ok((reader, writer))
}

impl Reader {
    /// The next message that this version knows.
    pub fn read(&mut self) -> io::Result<Message> {
        let mut plain = vec![0; LARGEST];
        loop {
            read_frame(&mut self.stream, &mut self.buffer)?;
            let read = self
                .state
                .read_message(self.count, &self.buffer, &mut plain);
            let length = read.map_err(broken)?;
            self.count += 1;
            if let Some(message) = Message::decode(&plain[..length]) {
                return Ok(message);
            }
        }
    }
}

impl Writer {
    /// All at once, so that they do not wait for each other.
    pub fn write(&mut self, messages: &[Message]) -> io::Result<()> {
        self.out.clear();
        let mut sealed = vec![0; LARGEST];
        for message in messages {
            let plain = message.encode();
            debug_assert!(plain.len() + TAG <= LARGEST);
            let written = self.state.write_message(self.count, &plain, &mut sealed);
            let length = written.map_err(broken)?;
            self.count += 1;
            self.out.extend((length as u16).to_be_bytes());
            self.out.extend(&sealed[..length]);
        }
        self.stream.write_all(&self.out)
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    type Opened = io::Result<(Reader, Writer)>;

    fn pair(ours: Key, theirs: Key) -> (Opened, Opened) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let to = listener.local_addr().unwrap();
        let other = thread::spawn(move || open(TcpStream::connect(to)?, &theirs, true));
        let ours = open(listener.accept().unwrap().0, &ours, false);
        (ours, other.join().unwrap())
    }

    #[test]
    fn two_with_the_same_key_understand_each_other() {
        let key = Key::random().unwrap();
        let (ours, theirs) = pair(key.clone(), key);
        let ((mut our_reader, mut our_writer), (mut reader, mut writer)) =
            (ours.unwrap(), theirs.unwrap());
        let text = Message::Copied {
            text: "ก".repeat(20_000),
            last: true,
        };
        writer.write(&[Message::Leave, text.clone()]).unwrap();
        assert_eq!(our_reader.read().unwrap(), Message::Leave);
        assert_eq!(our_reader.read().unwrap(), text);
        our_writer.write(&[Message::Alive]).unwrap();
        assert_eq!(reader.read().unwrap(), Message::Alive);
        drop((reader, writer));
        assert!(our_reader.read().is_err());
    }

    #[test]
    fn another_key_gets_nowhere() {
        let (ours, theirs) = pair(Key::random().unwrap(), Key::random().unwrap());
        assert!(ours.is_err() && theirs.is_err());
    }
}
