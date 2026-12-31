// The coders for added files.

use std::borrow::Cow;

use super::super::encode::Graph;
use super::super::header::{Coder, Feed, Folder, Streams};
use super::super::solid::Budget;
use super::super::stream::Shared;
use crate::Result;
use crate::formats::common::lzma::lzma2_dict_size;

const COPY: u64 = 0;
const LZMA2: u64 = 0x21;
const LZMA: u64 = 0x03_0101;
// Those and PPMd, Deflate, Deflate64, BZip2 and Zstandard. The rest are filters.
const METHODS: [u64; 7] = [
    LZMA2,
    LZMA,
    0x03_0401,
    0x04_0108,
    0x04_0109,
    0x04_0202,
    0x04F7_1101,
];
// For added files, if the archive has no larger one.
const DICTIONARY: u32 = 8 << 20;

pub(super) struct Method {
    graph: Graph,
    // Its dictionary if it is LZMA or LZMA2, which depends on the data.
    dictionary: Option<u32>,
}

impl Method {
    // The compression method of the largest folder that can be decoded, without
    // its filters, or else LZMA2.
    pub(super) fn of(data: &Shared<'_>, streams: &Streams, budget: &Budget) -> Result<Self> {
        let largest = streams
            .folders
            .iter()
            .filter(|folder| folder.parts > 0 && folder.obstacle().is_none())
            // The first of several.
            .rev()
            .max_by_key(|folder| folder.size());
        let Some(folder) = largest else {
            return Self::single(LZMA2, vec![0]);
        };
        let graph = Graph::like(folder, data, streams, &budget.stages)?;
        // The way of the data, which is that of the main stream after BCJ2.
        let mut at = graph.main;
        loop {
            let coder = &graph.coders[at];
            match graph.feeds[coder.inputs.start] {
                _ if METHODS.contains(&coder.id) => {}
                Feed::Coder(next) => {
                    at = usize::from(next);
                    continue;
                }
                Feed::Packed(_) => return Self::single(COPY, Vec::new()),
            }
            let mut coder = coder.clone();
            if matches!(coder.id, LZMA | LZMA2) {
                return Self::single(coder.id, coder.properties);
            }
            coder.inputs = 0..1;
            return Ok(Self {
                graph: Graph {
                    coders: vec![coder],
                    feeds: vec![Feed::Packed(0)],
                    main: 0,
                },
                dictionary: None,
            });
        }
    }

    fn single(method: u64, properties: Vec<u8>) -> Result<Self> {
        let dictionary = match (method, properties.as_slice()) {
            (LZMA, &[_, a, b, c, d, ..]) => Some(u32::from_le_bytes([a, b, c, d])),
            (LZMA2, &[code]) => Some(lzma2_dict_size(code)?),
            _ => None,
        };
        let coder = Coder {
            method,
            properties,
            size: 0,
            inputs: 0..1,
        };
        let graph = Graph::of(&Folder {
            coders: vec![coder],
            feeds: vec![Feed::Packed(0)],
            main: 0,
            is_cyclic: false,
            first_packed: 0,
            digest: None,
            parts: 1,
        })?;
        Ok(Self { graph, dictionary })
    }

    // For `size` bytes. An archive of small files has a small dictionary, so
    // larger data gets a larger one.
    pub(super) fn graph(&self, size: u64) -> Result<Cow<'_, Graph>> {
        let Some(dictionary) = self.dictionary else {
            return Ok(Cow::Borrowed(&self.graph));
        };
        let most = size.min(u64::from(dictionary.max(DICTIONARY)));
        let sizes = (0..=40).map_while(|code| Some((code, lzma2_dict_size(code).ok()?)));
        let (code, dictionary) = sizes
            .into_iter()
            .find(|(_, dictionary)| u64::from(*dictionary) >= most)
            .unwrap_or((0, 1 << 12));
        let coder = &self.graph.coders[0];
        let mut properties = coder.properties.clone();
        if coder.id == LZMA {
            properties.truncate(1);
            properties.extend_from_slice(&dictionary.to_le_bytes());
        } else {
            properties = vec![code];
        }
        Ok(Cow::Owned(Self::single(coder.id, properties)?.graph))
    }
}
