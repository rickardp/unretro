//! Small compatibility layer for `std`/`no_std` builds.
//!
//! This keeps shared parsing code readable while allowing graceful
//! degradation of std-dependent backends.

#[cfg(all(feature = "no_std", not(feature = "std")))]
#[allow(unused_imports)]
pub use alloc::{
    borrow::{Cow, ToOwned},
    boxed::Box,
    string::{String, ToString},
    vec::Vec,
};

#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
#[allow(unused_imports)]
pub use std::{
    borrow::{Cow, ToOwned},
    boxed::Box,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};

// Targets without atomic pointers, such as thumbv6m, have no `alloc::sync`;
// `Rc` would make containers neither `Send` nor `Sync`.
#[cfg(all(
    feature = "no_std",
    not(feature = "std"),
    not(target_has_atomic = "ptr")
))]
#[allow(unused_imports)]
pub use alloc::boxed::Box as Arc;
#[cfg(all(feature = "no_std", not(feature = "std"), target_has_atomic = "ptr"))]
#[allow(unused_imports)]
pub use alloc::sync::Arc;

#[cfg(all(feature = "no_std", not(feature = "std")))]
#[allow(unused_imports)]
pub use alloc::{format, vec};

#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
#[allow(unused_imports)]
pub use std::{format, vec};

#[cfg(not(all(feature = "no_std", not(feature = "std"))))]
#[allow(dead_code)]
pub type FastMap<K, V> = std::collections::HashMap<K, V>;

#[cfg(all(feature = "no_std", not(feature = "std")))]
#[allow(dead_code)]
pub type FastMap<K, V> = alloc::collections::BTreeMap<K, V>;
