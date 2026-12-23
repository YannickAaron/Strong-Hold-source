//! Reader for recorder logs (`.shcrec`, format: recorder/README.md). Yields every call in order.
use lz4_flex::frame::FrameDecoder;
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Read};

pub const MAGIC_V2: &[u8; 8] = b"SHCREC02";

struct Signature {
    name: String,
    scalars: u8,
    has_ret: bool,
}

/// One entry of the SHCREC02 save-section table, including its runtime address.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    pub type_id: i16,
    pub addr: u64,
    pub size: u32,
}

/// A call borrowing the reader's signature table and current payload. In particular,
/// the optional raw engine sections (RunTick blob 4) need no second copy.
#[derive(Debug)]
pub struct Record<'a> {
    pub id: u8,
    pub name: &'a str,
    pub tick: u32,
    pub scalars: Vec<i32>,
    pub ret: Option<i32>,
    pub blobs: Vec<&'a [u8]>,
}

impl<'a> Record<'a> {
    /// Missing optional blobs (e.g. selection data) are empty.
    pub fn blob(&self, index: usize) -> &'a [u8] {
        self.blobs.get(index).copied().unwrap_or_default()
    }

    fn into_owned(self) -> Call {
        let mut ints = self.scalars;
        ints.extend(self.ret);
        Call {
            name: self.name.to_owned(),
            tick: self.tick,
            ints,
            blobs: self.blobs.into_iter().map(<[u8]>::to_vec).collect(),
        }
    }
}

pub struct Reader<R: Read> {
    stream: FrameDecoder<R>,
    calls: Vec<Signature>,
    pub sections: Vec<Section>,
    payload: Vec<u8>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

fn u32le(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}

impl Reader<BufReader<File>> {
    pub fn open(path: impl AsRef<std::path::Path>) -> io::Result<Self> {
        Self::new(BufReader::new(File::open(path)?))
    }
}

impl<R: Read> Reader<R> {
    /// Read the header of an LZ4-framed recorder stream. Version 1 has no section table.
    pub fn new(input: R) -> io::Result<Self> {
        let mut stream = FrameDecoder::new(input);
        let mut h = [0; 12];
        stream.read_exact(&mut h)?;
        let v2 = &h[..8] == MAGIC_V2;
        if !v2 && &h[..8] != b"SHCREC01" {
            return Err(invalid("not a recorder log"));
        }
        let count = u32le(&h[8..]);
        if count > 256 {
            return Err(invalid("too many signatures for u8 call IDs"));
        }
        let mut calls = Vec::new();
        for _ in 0..count {
            let mut n = [0];
            stream.read_exact(&mut n)?;
            let mut name = vec![0; n[0] as usize];
            stream.read_exact(&mut name)?;
            let mut info = [0; 2];
            stream.read_exact(&mut info)?;
            calls.push(Signature {
                name: String::from_utf8_lossy(&name).into_owned(),
                scalars: info[0],
                has_ret: info[1] != 0,
            });
        }
        let mut sections = Vec::new();
        if v2 {
            let mut n = [0; 4];
            stream.read_exact(&mut n)?;
            for _ in 0..u32le(&n) {
                let mut e = [0; 14];
                stream.read_exact(&mut e)?;
                sections.push(Section {
                    type_id: i16::from_le_bytes([e[0], e[1]]),
                    addr: u64::from_le_bytes(e[2..10].try_into().unwrap()),
                    size: u32le(&e[10..]),
                });
            }
        }
        Ok(Self { stream, calls, sections, payload: Vec::new() })
    }

    pub fn call_name(&self, id: u8) -> Option<&str> {
        self.calls.get(id as usize).map(|s| s.name.as_str())
    }

    /// A crash can cut off the last record or LZ4 block. Keep all complete records;
    /// report malformed complete payloads and I/O errors other than unexpected EOF.
    pub fn next_record(&mut self) -> io::Result<Option<Record<'_>>> {
        let mut h = [0; 9];
        if let Err(e) = self.stream.read_exact(&mut h) {
            return if e.kind() == ErrorKind::UnexpectedEof { Ok(None) } else { Err(e) };
        }
        let len = u32le(&h[5..]) as usize;
        self.payload.clear();
        // Grow with bytes actually received, even if a truncated record claims a huge length.
        match self.stream.by_ref().take(len as u64).read_to_end(&mut self.payload) {
            Ok(n) if n < len => return Ok(None),
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        let sig = self.calls.get(h[0] as usize).ok_or_else(|| invalid("unknown recorder call ID"))?;
        let n = sig.scalars as usize + sig.has_ret as usize;
        let (ints, mut rest) = self.payload.split_at_checked(n * 4).ok_or_else(|| invalid("short recorder arguments"))?;
        let mut scalars: Vec<i32> = ints.chunks_exact(4).map(|b| u32le(b) as i32).collect();
        let ret = if sig.has_ret { scalars.pop() } else { None };
        let mut blobs = Vec::new();
        while !rest.is_empty() {
            let (size, data) = rest.split_at_checked(4).ok_or_else(|| invalid("short recorder blob length"))?;
            let (blob, tail) = data.split_at_checked(u32le(size) as usize).ok_or_else(|| invalid("short recorder blob"))?;
            blobs.push(blob);
            rest = tail;
        }
        Ok(Some(Record { id: h[0], name: &sig.name, tick: u32le(&h[1..]), scalars, ret, blobs }))
    }
}

/// RunTick blob 0. The return value can be negative, so use the captured bytes for the count.
pub fn draw_records(draw: &[u8]) -> impl Iterator<Item = [i16; 21]> + '_ {
    draw.chunks_exact(42).map(|c| std::array::from_fn(|k| i16::from_le_bytes([c[2 * k], c[2 * k + 1]])))
}

pub struct Call {
    pub name: String,
    pub tick: u32,
    pub ints: Vec<i32>,       // scalar args, then the return value if the call has one
    pub blobs: Vec<Vec<u8>>,
}

impl Call {
    /// `DLL_RunTick` draw list as 21-short records.
    pub fn draw_list(&self) -> Vec<[i16; 21]> {
        draw_records(&self.blobs[0]).collect()
    }
}

/// Collect a whole log for callers that need random access to calls and their blobs.
pub fn read(path: &str) -> io::Result<Vec<Call>> {
    let mut reader = Reader::open(path)?;
    let mut calls = vec![];
    while let Some(record) = reader.next_record()? {
        calls.push(record.into_owned());
    }
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lz4_flex::frame::FrameEncoder;
    use std::io::Write;

    // One scalar and a return value, followed by any number of blobs.
    const V1: &[u8] = b"SHCREC01\x01\0\0\0\x0bDLL_RunTick\x01\x01";

    fn record(payload: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0, 7, 0, 0, 0];
        bytes.extend((payload.len() as u32).to_le_bytes());
        bytes.extend(payload);
        bytes
    }

    fn frame(bytes: &[u8]) -> Vec<u8> {
        let mut enc = FrameEncoder::new(Vec::new());
        enc.write_all(bytes).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn both_versions_preserve_draws_returns_and_extra_blobs() {
        let mut draw = vec![0; 42];
        draw[40..].copy_from_slice(&(-1234i16).to_le_bytes());
        for v2 in [false, true] {
            let mut raw = V1.to_vec();
            let mut blobs: Vec<&[u8]> = vec![&draw, b"state", b""];
            if v2 {
                raw[7] = b'2';
                raw.extend(1u32.to_le_bytes());
                raw.extend((-9i16).to_le_bytes());
                raw.extend(0x183663ee8u64.to_le_bytes());
                raw.extend(4u32.to_le_bytes());
                blobs.extend([&b"hash data"[..], b"raw bytes", b"future"]);
            }
            let mut payload = i32::MIN.to_le_bytes().to_vec();
            payload.extend((-1i32).to_le_bytes());
            for b in &blobs {
                payload.extend((b.len() as u32).to_le_bytes());
                payload.extend_from_slice(b);
            }
            raw.extend(record(&payload));
            let z = frame(&raw);
            let mut rd = Reader::new(&z[..]).unwrap();
            if v2 {
                assert_eq!(rd.sections, [Section { type_id: -9, addr: 0x183663ee8, size: 4 }]);
            } else {
                assert!(rd.sections.is_empty());
            }
            let r = rd.next_record().unwrap().unwrap();
            assert_eq!((r.name, r.tick, r.ret), ("DLL_RunTick", 7, Some(-1)));
            assert_eq!(r.scalars, [i32::MIN]);
            assert_eq!(r.blobs, blobs);
            let owned = r.into_owned();
            assert!(rd.next_record().unwrap().is_none());
            assert_eq!(owned.ints, [i32::MIN, -1]);
            assert_eq!(owned.blobs, blobs);
            assert_eq!(owned.draw_list()[0][20], -1234);
        }
    }

    #[test]
    fn interrupted_record_or_compressed_block_keeps_the_complete_prefix() {
        let call = record(&[0; 8]);
        let prefix = [V1, &call].concat();
        let mut enc = FrameEncoder::new(Vec::new());
        enc.write_all(&prefix).unwrap();
        enc.flush().unwrap();
        enc.write_all(&call).unwrap();
        let mut cut_block = enc.finish().unwrap();
        cut_block.truncate(cut_block.len() - 5); // end marker and one byte of the last block
        for z in [frame(&[&prefix[..], &call[..5]].concat()), frame(&[&prefix[..], &call[..12]].concat()), cut_block] {
            let mut rd = Reader::new(&z[..]).unwrap();
            assert_eq!(rd.next_record().unwrap().unwrap().tick, 7);
            assert!(rd.next_record().unwrap().is_none());
        }
    }

    #[test]
    fn incomplete_headers_and_malformed_complete_records_are_errors() {
        assert!(Reader::new(&frame(&V1[..V1.len() - 1])[..]).is_err());
        let mut bad_id = record(&[0; 8]);
        bad_id[0] = 1;
        let mut bad_blob = vec![0; 8];
        bad_blob.extend(u32::MAX.to_le_bytes());
        for bad in [bad_id, record(&[0; 7]), record(&[0; 9]), record(&bad_blob)] {
            let z = frame(&[V1, &record(&[0; 8]), &bad].concat());
            let mut rd = Reader::new(&z[..]).unwrap();
            assert!(rd.next_record().unwrap().is_some());
            assert_eq!(rd.next_record().unwrap_err().kind(), ErrorKind::InvalidData);
        }
    }
}
