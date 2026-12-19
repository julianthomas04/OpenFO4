use super::error::{PexError, PexErrorKind};
use super::name::Name;

/// A bounds-checked little-endian cursor over the bytes of a compiled script.
pub(super) struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }

    pub fn error(&self, kind: PexErrorKind) -> PexError {
        PexError::new(self.position, kind)
    }

    fn take(&mut self, count: usize, expected: &'static str) -> Result<&'a [u8], PexError> {
        if count > self.remaining() {
            return Err(self.error(PexErrorKind::Truncated { expected }));
        }
        let taken = &self.bytes[self.position..self.position + count];
        self.position += count;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self, expected: &'static str) -> Result<[u8; N], PexError> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N, expected)?);
        Ok(out)
    }

    pub fn u8(&mut self, expected: &'static str) -> Result<u8, PexError> {
        Ok(self.array::<1>(expected)?[0])
    }

    pub fn u16(&mut self, expected: &'static str) -> Result<u16, PexError> {
        Ok(u16::from_le_bytes(self.array(expected)?))
    }

    pub fn u32(&mut self, expected: &'static str) -> Result<u32, PexError> {
        Ok(u32::from_le_bytes(self.array(expected)?))
    }

    pub fn u64(&mut self, expected: &'static str) -> Result<u64, PexError> {
        Ok(u64::from_le_bytes(self.array(expected)?))
    }

    pub fn i32(&mut self, expected: &'static str) -> Result<i32, PexError> {
        Ok(i32::from_le_bytes(self.array(expected)?))
    }

    pub fn f32(&mut self, expected: &'static str) -> Result<f32, PexError> {
        Ok(f32::from_le_bytes(self.array(expected)?))
    }

    /// A u16 length followed by that many bytes of text.
    pub fn string(&mut self, expected: &'static str) -> Result<String, PexError> {
        let length = usize::from(self.u16(expected)?);
        let start = self.position;
        let bytes = self.take(length, expected)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| PexError::new(start, PexErrorKind::InvalidUtf8 { expected }))
    }

    /// A u16 count followed by that many elements read by `read_element`.
    pub fn list<T>(
        &mut self,
        expected: &'static str,
        mut read_element: impl FnMut(&mut Self) -> Result<T, PexError>,
    ) -> Result<Vec<T>, PexError> {
        let count = usize::from(self.u16(expected)?);
        // Every element takes at least one byte, so the data bounds the preallocation.
        let mut elements = Vec::with_capacity(count.min(self.remaining()));
        for _ in 0..count {
            elements.push(read_element(self)?);
        }
        Ok(elements)
    }
}

/// The string table of a script; every reference in the file is an index into it.
pub(super) struct StringTable(Vec<Name>);

impl StringTable {
    pub fn new(strings: &[String]) -> Self {
        Self(strings.iter().map(|text| Name::new(text)).collect())
    }

    /// Reads a u16 index and resolves it.
    pub fn name(&self, reader: &mut Reader<'_>, expected: &'static str) -> Result<Name, PexError> {
        let offset = reader.position();
        let index = reader.u16(expected)?;
        self.0.get(usize::from(index)).cloned().ok_or_else(|| {
            PexError::new(
                offset,
                PexErrorKind::StringIndexOutOfRange {
                    index,
                    count: self.0.len(),
                },
            )
        })
    }

    /// Reads a u16 index and resolves it to its text.
    pub fn text(
        &self,
        reader: &mut Reader<'_>,
        expected: &'static str,
    ) -> Result<String, PexError> {
        Ok(self.name(reader, expected)?.as_str().to_owned())
    }
}
