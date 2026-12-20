use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::{self, Write};

const ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Largest APC payload chunk. A multiple of 4, as the protocol requires
/// for all chunks but the last.
pub const CHUNK: usize = 4096;

/// Standard base64 encoding, with padding.
pub fn b64(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63]);
        out.push(ALPHABET[(n >> 12) as usize & 63]);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63]
        } else {
            b'='
        });
    }
    out
}

/// zlib-compresses pixel data for the protocol's `o=z`. The terminal
/// decompresses before decoding, so the compression is invisible to it.
pub fn zlib(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::with_capacity(data.len() / 4 + 64), Compression::fast());
    enc.write_all(data)?;
    enc.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64_known_vectors() {
        assert_eq!(b64(b""), b"");
        assert_eq!(b64(b"f"), b"Zg==");
        assert_eq!(b64(b"fo"), b"Zm8=");
        assert_eq!(b64(b"foo"), b"Zm9v");
        assert_eq!(b64(b"foob"), b"Zm9vYg==");
        assert_eq!(b64(b"foobar"), b"Zm9vYmFy");
    }

    #[test]
    fn b64_output_length_multiple_of_4() {
        for n in 0..200usize {
            assert_eq!(b64(&vec![0xa5; n]).len(), n.div_ceil(3) * 4);
        }
    }

    #[test]
    fn zlib_round_trip() {
        let data: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        let comp = zlib(&data).unwrap();
        assert_eq!(comp[0], 0x78, "zlib header byte");
        let mut dec = flate2::read::ZlibDecoder::new(&comp[..]);
        let mut back = Vec::new();
        io::Read::read_to_end(&mut dec, &mut back).unwrap();
        assert_eq!(back, data);
        assert!(comp.len() < data.len(), "periodic data must compress");
    }

    #[test]
    fn chunk_size_is_multiple_of_4() {
        assert_eq!(CHUNK % 4, 0);
    }
}