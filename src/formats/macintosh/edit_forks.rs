use crate::edit::{MemberName, budget::Budget};
use crate::{EditErrorKind, Error, Result};

pub(super) struct ForkNames {
    pub data: String,
    pub resource: String,
}
impl ForkNames {
    pub fn new(name: &str, budget: &mut Budget) -> Result<Self> {
        let resource = format!("{name}/..namedfork/rsrc");
        budget.charge(2, name.len() + resource.len(), 0)?;
        Ok(Self {
            data: name.to_owned(),
            resource,
        })
    }
    pub fn members(&self) -> impl Iterator<Item = MemberName<'_>> {
        [&self.data, &self.resource]
            .into_iter()
            .map(|path| MemberName {
                path,
                alternate: None,
                directory: false,
                lossless: true,
            })
    }
}

/// Refuse a folder whose path names a resource fork.
pub(super) fn check_no_fork(path: &str) -> Result<()> {
    if path
        .split('/')
        .any(|name| name.eq_ignore_ascii_case("..namedfork"))
    {
        return Err(Error::edit(
            EditErrorKind::InvalidPath,
            path,
            "reserved fork path",
        ));
    }
    Ok(())
}

pub(super) fn validate_name(path: &str) -> Result<()> {
    if path.is_empty()
        || path.len() > 31
        || !path.is_ascii()
        || path.contains(['/', ':', '\\'])
        || path.eq_ignore_ascii_case("..namedfork")
        || crate::sanitize_path_component(path) != path
    {
        return Err(Error::edit(
            EditErrorKind::InvalidPath,
            path,
            "expected a flat Mac filename of 1 to 31 ASCII bytes",
        ));
    }
    Ok(())
}
