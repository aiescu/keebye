//! Same SHA-256 for downloaded files and in-memory model graphs. Reuse
//! the accelerated implementation already shipped with the HTTP stack.

use ring::digest::{self, Context, SHA256};
use std::io::{self, Read};

pub(crate) fn start() -> Context {
    Context::new(&SHA256)
}

pub(crate) fn finish(context: Context) -> String {
    hex_lower(context.finish().as_ref())
}

pub(crate) fn bytes(data: &[u8]) -> String {
    hex_lower(digest::digest(&SHA256, data).as_ref())
}

/// Keep reading the same open file when resuming an interrupted download
/// or deriving a decoder. Never keep a second copy of the model in memory.
pub(crate) fn read(mut source: impl Read) -> io::Result<Context> {
    let mut context = start();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = match source.read(&mut buf) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            return Ok(context);
        }
        context.update(&buf[..n]);
    }
}

/// Lowercase hex encoding without pulling in an extra crate.
fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn in_memory_file_and_resumed_download_match_the_manifest_algorithm() {
        let data = (0..196_903).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        let expected = format!("{:x}", Sha256::digest(&data));
        assert_eq!(bytes(&data), expected);
        for at in [0, 1, 65535, 65536, 65537, data.len()] {
            let mut context = read(&data[..at]).unwrap();
            context.update(&data[at..]);
            assert_eq!(finish(context), expected);
        }
    }
}
