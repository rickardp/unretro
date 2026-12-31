// Filters that keep the length of the data.

use super::input::{Decode, Stage, reserve};
use super::stream::{Boxed, Stream};
use crate::compat::Vec;
use crate::error::Result;

struct InPlace<'a, F> {
    stream: Boxed<'a>,
    convert: F,
    // Not final until more data follows, or the end.
    rest: Vec<u8>,
}

// `convert` returns how many leading bytes are final. It gets the others, which
// it must not have changed, again with what follows them; at the end they stay.
pub(super) fn in_place<'a>(
    stream: Boxed<'a>,
    convert: impl FnMut(&mut [u8]) -> usize + Send + 'a,
) -> impl Stream + 'a {
    Stage::new(InPlace {
        stream,
        convert,
        rest: Vec::new(),
    })
}

impl<F: FnMut(&mut [u8]) -> usize + Send> Decode for InPlace<'_, F> {
    fn fill(&mut self, out: &mut Vec<u8>) -> Result<()> {
        loop {
            let result = self.stream.next(out);
            let ends = !matches!(result, Ok(true));
            reserve(out, self.rest.len())?;
            out.splice(..0, self.rest.drain(..));
            let done = (self.convert)(out);
            if !ends {
                reserve(&mut self.rest, out.len() - done)?;
                self.rest.extend_from_slice(&out[done..]);
                out.truncate(done);
            }
            if ends || !out.is_empty() {
                return result.map(drop);
            }
        }
    }
}
