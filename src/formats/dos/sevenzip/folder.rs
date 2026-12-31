// Method IDs, and the graph of coders of a folder as one stream.

use crate::compat::{Box, String, ToString, Vec, format};
use crate::error::{Error, Result};
use crate::formats::common::bcj::{Arch, Bcj};
use crate::formats::common::bzip2::{BunzipStream, MAX_BLOCK_INPUT};
use crate::formats::common::inflate::Variant;
use crate::formats::common::lzma::{
    Lzma2Stream, LzmaProps, LzmaStream, lzma_parse_props, lzma2_dict_size,
};
use crate::formats::common::zstd::stream::{MAX_HISTORY, ZstdStream};

use super::bcj2::bcj2;
use super::deflate::deflate;
use super::delta::delta;
use super::header::{Coder, Feed, Folder, Streams};
use super::in_place::in_place;
use super::ppmd::{PpmdProperties, ppmd};
use super::stream::{Boxed, Decoding, Meter, NO_MEMORY, Shared, Sized, Slice, Source, TRUNCATED};
use super::swap::{Width, swap};

// Dictionaries and models of one folder together. The windows of LZMA are up to
// a quarter larger.
pub(super) const MAX_MEMORY: u64 = 1 << 32;
// A bzip2 block, its expansion of runs included, and its input.
const BZIP2_MEMORY: u64 = (52 * 900_000) + 2 * MAX_BLOCK_INPUT as u64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Method {
    Copy,
    Lzma { props: LzmaProps, dictionary: u32 },
    Lzma2 { dictionary: u32 },
    Ppmd(PpmdProperties),
    Bzip2,
    Deflate,
    Deflate64,
    Zstandard,
    Bcj2,
    Swap(Width),
    Delta { distance: usize },
    // With the address of the first byte.
    Branch(Arch, u32),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Obstacle {
    Encrypted(String),
    Unsupported(String),
    Cyclic,
}

// Methods that are only known by name.
fn other_name(id: u64) -> Option<&'static str> {
    Some(match id {
        0x0303_0301 => "alpha",
        0x0303_0605 => "m68k",
        0x04_0101 => "shrink",
        0x04_0106 => "implode",
        0x04_015D => "zstd",
        0x04_015F => "xz",
        0x04F7_1001 => "lzham",
        0x04F7_1102 => "brotli",
        0x04F7_1104 => "lz4",
        0x04F7_1105 => "lz5",
        0x04F7_1106 => "lizard",
        0x06F1_0101 => "zipcrypto",
        0x06F1_0303 => "rar3-aes",
        0x06F1_0701 => "aes-256",
        0x06F1_0702 | 0x06F1_0703 => "xchacha20",
        0x06F1_0704..=0x06F1_0706 => "aes-256-ctr",
        _ => return None,
    })
}

// Short names, as used for `Metadata::compression_method`.
pub(super) fn name(id: u64) -> String {
    let known = match id {
        0x00 => "stored",
        0x03 => "delta",
        0x0A => "arm64",
        0x0B => "riscv",
        0x21 => "lzma2",
        0x02_0302 => "swap2",
        0x02_0304 => "swap4",
        0x03_0101 => "lzma",
        0x0303_0103 => "bcj",
        0x0303_011B => "bcj2",
        0x0303_0205 => "ppc",
        0x0303_0401 => "ia64",
        0x0303_0501 => "arm",
        0x0303_0701 => "armt",
        0x0303_0805 => "sparc",
        0x03_0401 => "ppmd",
        0x04_0108 => "deflate",
        0x04_0109 => "deflate64",
        0x04_0202 => "bzip2",
        0x04F7_1101 => "zstd",
        _ => match other_name(id) {
            Some(name) => name,
            None => return format!("{id:06x}"),
        },
    };
    known.to_string()
}

// Encryption methods are those whose ID begins with 06.
const fn is_encryption(id: u64) -> bool {
    id != 0 && id >> ((id.ilog2() / 8) * 8) == 0x06 && id > 0xFF
}

pub(super) fn method(coder: &Coder) -> core::result::Result<Method, Obstacle> {
    let id = coder.method;
    if is_encryption(id) {
        return Err(Obstacle::Encrypted(name(id)));
    }
    let properties = coder.properties.as_slice();
    let relocated = |arch: Arch| {
        let start = match properties {
            [] => 0,
            &[a, b, c, d] => u32::from_le_bytes([a, b, c, d]),
            _ => return None,
        };
        (start % arch.alignment() == 0).then_some(Method::Branch(arch, start))
    };
    let bare = |method: Method| properties.is_empty().then_some(method);
    let method = match id {
        0x00 => bare(Method::Copy),
        0x03 => match properties {
            &[distance] => Some(Method::Delta {
                distance: usize::from(distance) + 1,
            }),
            _ => None,
        },
        0x0A => relocated(Arch::Arm64),
        0x0B => relocated(Arch::RiscV),
        0x21 => match properties {
            &[size] => lzma2_dict_size(size)
                .ok()
                .map(|dictionary| Method::Lzma2 { dictionary }),
            _ => None,
        },
        0x02_0302 => bare(Method::Swap(Width::Two)),
        0x02_0304 => bare(Method::Swap(Width::Four)),
        0x03_0101 => lzma_parse_props(properties)
            .ok()
            .map(|(props, dictionary)| Method::Lzma { props, dictionary }),
        0x0303_0103 => bare(Method::Branch(Arch::X86, 0)),
        0x0303_011B => bare(Method::Bcj2),
        0x0303_0205 => bare(Method::Branch(Arch::PowerPc, 0)),
        0x0303_0401 => bare(Method::Branch(Arch::Ia64, 0)),
        0x0303_0501 => bare(Method::Branch(Arch::Arm, 0)),
        0x0303_0701 => bare(Method::Branch(Arch::ArmThumb, 0)),
        0x0303_0805 => bare(Method::Branch(Arch::Sparc, 0)),
        0x03_0401 => PpmdProperties::parse(properties).ok().map(Method::Ppmd),
        0x04_0108 => bare(Method::Deflate),
        0x04_0109 => bare(Method::Deflate64),
        0x04_0202 => bare(Method::Bzip2),
        // The properties only name the encoder.
        0x04F7_1101 => Some(Method::Zstandard),
        _ => None,
    };
    let inputs = if method == Some(Method::Bcj2) { 4 } else { 1 };
    method
        .filter(|_| coder.inputs.len() == inputs)
        .ok_or_else(|| Obstacle::Unsupported(name(id)))
}

// Memory that a coder needs for its history or model.
pub(super) fn memory(method: Method, size: u64) -> u64 {
    match method {
        Method::Lzma { dictionary, .. } | Method::Lzma2 { dictionary } => {
            size.min(u64::from(dictionary))
        }
        Method::Ppmd(properties) => u64::from(properties.memory),
        Method::Bzip2 => size.min(BZIP2_MEMORY),
        Method::Zstandard => size.min(MAX_HISTORY as u64),
        _ => 0,
    }
}

impl Folder {
    // Why the folder cannot be decoded.
    pub(super) fn obstacle(&self) -> Option<Obstacle> {
        let mut first = self.is_cyclic.then_some(Obstacle::Cyclic);
        for coder in &self.coders {
            match method(coder) {
                Err(encrypted @ Obstacle::Encrypted(_)) => return Some(encrypted),
                Err(other) => first = first.or(Some(other)),
                Ok(_) => {}
            }
        }
        first
    }

    // The coders in the order in which data passed through them when it was
    // packed, each name once.
    pub(super) fn method_name(&self) -> String {
        let mut names: Vec<String> = Vec::new();
        let mut waiting = Vec::from([self.main]);
        while let Some(index) = waiting.pop() {
            let coder = &self.coders[index];
            let name = name(coder.method);
            // Storing says nothing beside other methods.
            if (coder.method != 0 || self.coders.len() == 1) && !names.contains(&name) {
                names.push(name);
            }
            for feed in self.feeds[coder.inputs.clone()].iter().rev() {
                if let Feed::Coder(coder) = feed {
                    waiting.push(usize::from(*coder));
                }
            }
        }
        if names.is_empty() {
            return name(0);
        }
        names.join("+")
    }

    // Output of all coders but the last.
    pub(super) fn inner_size(&self) -> u64 {
        let all = self
            .coders
            .iter()
            .fold(0u64, |sum, coder| sum.saturating_add(coder.size));
        all - self.size()
    }

    // The archive's own bytes, if the folder is only stored.
    pub(super) fn stored<'a>(&self, data: &Shared<'a>, streams: &Streams) -> Option<Slice<'a>> {
        (self.coders.len() == 1 && method(&self.coders[0]) == Ok(Method::Copy)).then(|| Slice {
            data: data.clone(),
            range: streams.packed[self.first_packed].clone(),
        })
    }

    // Decodes to `size` bytes, or fails. What the coders do is charged to `meter`.
    pub(super) fn open<'a>(
        &self,
        data: &Shared<'a>,
        streams: &Streams,
        meter: &Meter,
    ) -> Result<Boxed<'a>> {
        let needed = self.coders.iter().fold(0u64, |sum, coder| {
            let needed = method(coder).map_or(0, |method| memory(method, coder.size));
            sum.saturating_add(needed)
        });
        if needed > MAX_MEMORY {
            return Err(Error::decompression(NO_MEMORY));
        }
        self.coder(self.main, data, streams, meter)
    }

    fn source<'a>(
        &self,
        input: usize,
        data: &Shared<'a>,
        streams: &Streams,
        meter: &Meter,
    ) -> Result<Source<'a>> {
        match self.feeds[input] {
            Feed::Coder(index) => self
                .coder(usize::from(index), data, streams, meter)
                .map(Source::Stream),
            Feed::Packed(index) => Ok(Source::Slice(Slice {
                data: data.clone(),
                range: streams.packed[self.first_packed + usize::from(index)].clone(),
            })),
        }
    }

    // What a coder reads.
    #[cfg(feature = "edit")]
    pub(super) fn feed<'a>(
        &self,
        input: usize,
        data: &Shared<'a>,
        streams: &Streams,
        meter: &Meter,
    ) -> Result<Boxed<'a>> {
        self.source(input, data, streams, meter).map(Source::boxed)
    }

    // The graph is a tree of few coders, so this ends.
    fn coder<'a>(
        &self,
        index: usize,
        data: &Shared<'a>,
        streams: &Streams,
        meter: &Meter,
    ) -> Result<Boxed<'a>> {
        let coder = &self.coders[index];
        let mut sources = coder
            .inputs
            .clone()
            .map(|input| self.source(input, data, streams, meter));
        let mut source = || {
            sources
                .next()
                .unwrap_or_else(|| Err(Error::decompression(TRUNCATED)))
        };
        let size = coder.size;
        let Ok(method) = method(coder) else {
            return Err(Error::unsupported(name(coder.method)));
        };
        let stream: Boxed<'a> = match method {
            Method::Copy => source()?.boxed(),
            Method::Lzma { props, dictionary } => {
                let dictionary = u64::from(dictionary).min(size);
                let decoder = LzmaStream::new(props, dictionary, Some(size))?;
                Box::new(Decoding::new(source()?, decoder, meter.clone()))
            }
            Method::Lzma2 { dictionary } => {
                let dictionary = u64::from(dictionary).min(size) as u32;
                let decoder = Lzma2Stream::new(dictionary);
                Box::new(Decoding::new(source()?, decoder, meter.clone()))
            }
            Method::Bzip2 => {
                let decoder = BunzipStream::new();
                Box::new(Decoding::new(source()?, decoder, meter.clone()))
            }
            Method::Zstandard => {
                let decoder = ZstdStream::new();
                Box::new(Decoding::new(source()?, decoder, meter.clone()))
            }
            Method::Deflate | Method::Deflate64 => {
                let variant = if method == Method::Deflate {
                    Variant::Deflate
                } else {
                    Variant::Deflate64
                };
                Box::new(deflate(source()?.boxed(), variant, size, meter.clone()))
            }
            Method::Ppmd(properties) => {
                Box::new(ppmd(source()?.boxed(), properties, MAX_MEMORY, size))
            }
            Method::Bcj2 => {
                let mut next = || source().map(Source::boxed);
                Box::new(bcj2([next()?, next()?, next()?, next()?], size))
            }
            Method::Swap(width) => Box::new(swap(source()?.boxed(), width)),
            Method::Delta { distance } => Box::new(delta(source()?.boxed(), distance)),
            Method::Branch(arch, start) => {
                let mut filter = Bcj::decoder(arch, start);
                Box::new(in_place(source()?.boxed(), move |data| filter.run(data)))
            }
        };
        Ok(Box::new(Sized::new(stream, size)))
    }
}
