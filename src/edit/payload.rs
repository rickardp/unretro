use std::{
    cell::RefCell,
    io::{self, Read, Seek, SeekFrom, Write},
    ops::Range,
    rc::Rc,
};

use tempfile::SpooledTempFile;

#[derive(Clone)]
pub(crate) enum Payload<'a> {
    Slice(&'a [u8]),
    Spool {
        file: Rc<RefCell<SpooledTempFile>>,
        range: Range<usize>,
    },
}

impl Payload<'_> {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Slice(bytes) => bytes.len(),
            Self::Spool { range, .. } => range.len(),
        }
    }

    #[cfg(feature = "game")]
    pub(crate) fn starts_with<const N: usize>(&self, prefix: &[u8; N]) -> io::Result<bool> {
        match self {
            Self::Slice(bytes) => Ok(bytes.starts_with(prefix)),
            Self::Spool { file, range } => {
                if range.len() < N {
                    return Ok(false);
                }
                let mut spool = file.borrow_mut();
                spool.seek(SeekFrom::Start(range.start as u64))?;
                let mut head = [0; N];
                spool.read_exact(&mut head)?;
                Ok(head == *prefix)
            }
        }
    }

    #[cfg(any(
        feature = "lisa",
        feature = "game",
        feature = "xz",
        feature = "common",
        feature = "amiga",
        feature = "dos",
        feature = "macintosh"
    ))]
    pub(crate) fn part(&self, local: Range<usize>) -> Self {
        match self {
            Self::Slice(bytes) => Self::Slice(&bytes[local]),
            Self::Spool { file, range } => Self::Spool {
                file: file.clone(),
                range: range.start + local.start..range.start + local.end,
            },
        }
    }

    #[cfg(any(
        feature = "amiga",
        feature = "dos",
        feature = "macintosh",
        feature = "game",
        feature = "xz",
        feature = "common"
    ))]
    pub(crate) fn bytes(&self) -> io::Result<std::borrow::Cow<'_, [u8]>> {
        match self {
            Self::Slice(data) => Ok(std::borrow::Cow::Borrowed(data)),
            Self::Spool { range, .. } => {
                let mut data = Vec::new();
                data.try_reserve_exact(range.len())
                    .map_err(io::Error::other)?;
                self.write_to(&mut data)?;
                Ok(std::borrow::Cow::Owned(data))
            }
        }
    }

    pub(crate) fn write_to(&self, out: &mut dyn Write) -> io::Result<()> {
        match self {
            Self::Slice(bytes) => out.write_all(bytes),
            Self::Spool { file, range } => {
                let mut spool = file.borrow_mut();
                spool.seek(SeekFrom::Start(range.start as u64))?;
                let size = range.len() as u64;
                if io::copy(&mut (&mut *spool).take(size), out)? != size {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                Ok(())
            }
        }
    }

    #[cfg(any(feature = "common", feature = "dos"))]
    pub(crate) fn crc32(&self) -> io::Result<u32> {
        use crate::formats::common::crc32::{crc32, crc32_update};
        if let Self::Slice(bytes) = self {
            return Ok(crc32(bytes));
        }
        struct Checksum(u32);
        impl Write for Checksum {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0 = crc32_update(self.0, bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut checksum = Checksum(u32::MAX);
        self.write_to(&mut checksum)?;
        Ok(!checksum.0)
    }
}
