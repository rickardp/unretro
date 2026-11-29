use crate::formats::common::{
    bzip2::encode::{StreamLayout, decode_exact},
    wrapper_decode_error,
};
use crate::{
    Result,
    edit::{ArchiveEditor, Payload, SingleMember, WrapperCodec, budget::Budget},
};
use std::io::Write;

pub(crate) fn open_limited(
    bytes: &[u8],
    name: &str,
    budget: &mut Budget,
) -> Result<impl ArchiveEditor + use<>> {
    budget.check_members(1)?;
    let (layout, _) = StreamLayout::parse(bytes, budget.remaining_retained(), |n| {
        budget.check_members(n)
    })
    .map_err(wrapper_decode_error)?;
    // SingleMember charges the first stream.
    budget.charge(layout.len() - 1, 0, 0)?;
    let stored_name = crate::loader::decompressed_name(name);
    let canonical = crate::sanitize_path_component(&stored_name);
    let lossless = canonical == stored_name;
    SingleMember::new(canonical, lossless, layout, budget)
}

impl WrapperCodec for StreamLayout {
    fn decode(&self, bytes: &[u8], limit: u64) -> Result<Vec<u8>> {
        decode_exact(bytes, limit).map_err(wrapper_decode_error)
    }

    fn encode(&self, _: &[u8], payload: &Payload<'_>, out: &mut dyn Write) -> Result<()> {
        self.encode(payload, out)
    }
}
