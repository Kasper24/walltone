//! Reads little-endian values from a slice without ever running past its end.

use crate::{Error, Result};

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    pub fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        if len > self.remaining() {
            return Err(Error::new(format!("file ends early: needs {len} bytes at {}", self.pos)));
        }
        let bytes = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(bytes)
    }

    /// Jumps to `pos`, which may only be ahead.
    pub fn skip_to(&mut self, pos: usize) -> Result<()> {
        let ahead = pos.checked_sub(self.pos);
        let ahead = ahead.ok_or_else(|| Error::new(format!("section overruns {pos}")))?;
        self.take(ahead).map(|_| ())
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("took N bytes"))
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Result<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Result<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn i32(&mut self) -> Result<i32> {
        self.array().map(i32::from_le_bytes)
    }

    pub fn u64(&mut self) -> Result<u64> {
        self.array().map(u64::from_le_bytes)
    }

    pub fn f32(&mut self) -> Result<f32> {
        self.array().map(f32::from_le_bytes)
    }

    pub fn f32s<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.f32()?;
        }
        Ok(out)
    }

    /// Text up to the next zero byte.
    pub fn text(&mut self) -> Result<String> {
        let len = self.data[self.pos..].iter().position(|&b| b == 0);
        let len = len.ok_or_else(|| Error::new(format!("text at {} never ends", self.pos)))?;
        let text = String::from_utf8_lossy(self.take(len)?).into_owned();
        self.take(1)?;
        Ok(text)
    }

    /// Bytes with their length in front.
    pub fn blob(&mut self) -> Result<&'a [u8]> {
        let len = self.u32()? as usize;
        self.take(len)
    }

    /// A count of items that each take at least `size` bytes. Checked before anything is
    /// allocated for them, so a broken file can't ask for all the memory.
    pub fn count(&mut self, size: usize) -> Result<usize> {
        let count = self.u32()? as usize;
        match count.checked_mul(size) {
            Some(len) if len <= self.remaining() => Ok(count),
            _ => Err(Error::new(format!("{count} items at {} don't fit in the file", self.pos))),
        }
    }

    /// The number in a tag such as `MDLV0023`, when the tag starts with `name`.
    pub fn version(&mut self, name: &str) -> Result<u32> {
        let tag = self.text()?;
        tag.strip_prefix(name)
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| Error::new(format!("expected a {name} section, found {tag:?}")))
    }
}

pub(crate) fn f32s(bytes: &[u8]) -> Vec<f32> {
    bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}
