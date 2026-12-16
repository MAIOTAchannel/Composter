//! Connection encryption: AES-128 in CFB8 mode, key and IV both the 16-byte shared secret
//! (`Crypt.getCipher`: `AES/CFB8/NoPadding`). One cipher instance per direction; each keeps its
//! feedback state across calls, so the byte stream may be chopped at arbitrary places.
//!
//! The cipher sits below everything in [`crate::frame`]: it is applied to the raw socket bytes
//! (decrypt after reading, encrypt before writing), so framing and compression see plain data.

use aes::Aes128;
use aes::cipher::KeyIvInit;

/// Length of the shared secret (AES-128 key).
pub const SECRET_LEN: usize = 16;

/// Encrypts the bytes sent to the peer.
pub struct Encrypter(cfb8::Encryptor<Aes128>);

/// Decrypts the bytes received from the peer.
pub struct Decrypter(cfb8::Decryptor<Aes128>);

impl Encrypter {
    pub fn new(secret: &[u8; SECRET_LEN]) -> Self {
        Self(cfb8::Encryptor::new(secret.into(), secret.into()))
    }

    /// Encrypts `buf` in place and advances the stream position.
    pub fn apply(&mut self, buf: &mut [u8]) {
        self.0.encrypt(buf);
    }
}

impl Decrypter {
    pub fn new(secret: &[u8; SECRET_LEN]) -> Self {
        Self(cfb8::Decryptor::new(secret.into(), secret.into()))
    }

    /// Decrypts `buf` in place and advances the stream position.
    pub fn apply(&mut self, buf: &mut [u8]) {
        self.0.decrypt(buf);
    }
}

// Deliberately opaque: the state is derived from the secret.
impl std::fmt::Debug for Encrypter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Encrypter")
    }
}
impl std::fmt::Debug for Decrypter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Decrypter")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Key = IV = 0x42 * 16, as in the protocol. The vector below was produced outside this
    /// code base with `openssl enc -aes-128-cfb8 -K 42..42 -iv 42..42`.
    const PLAIN: &[u8] = b"hello world! this is my plaintext.";

    #[test]
    fn matches_an_independent_implementation() {
        let secret = [0x42u8; SECRET_LEN];
        let mut buf = PLAIN.to_vec();
        Encrypter::new(&secret).apply(&mut buf);
        assert_eq!(hex(&buf), KNOWN_CIPHERTEXT);
        Decrypter::new(&secret).apply(&mut buf);
        assert_eq!(buf, PLAIN);
    }

    // OpenSSL and Python `cryptography` agree on this value.
    const KNOWN_CIPHERTEXT: &str =
        "3ef879f40cb7c42b766bcdbcb53cb0abd9b7d7f1e231ee1d232d6ddacc4294d70049";

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn chunking_does_not_matter() {
        let secret = *b"0123456789abcdef";
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 + 3) as u8).collect();
        let mut whole = data.clone();
        Encrypter::new(&secret).apply(&mut whole);
        let mut pieces = data.clone();
        let mut enc = Encrypter::new(&secret);
        for chunk in pieces.chunks_mut(37) {
            enc.apply(chunk);
        }
        assert_eq!(whole, pieces);
        let mut dec = Decrypter::new(&secret);
        for chunk in pieces.chunks_mut(5) {
            dec.apply(chunk);
        }
        assert_eq!(pieces, data);
    }
}
