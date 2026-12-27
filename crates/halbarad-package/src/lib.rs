//! Package registry, manifest validation, Git fetching, and immutable store
//! materialization. Script/package runtime orchestration lives in
//! `halbarad-script`.

mod error;
mod git;
mod manager;
mod manifest;
mod path;
mod registry;
mod source;

pub use error::{BoxError, ContextExt, Result};
pub use git::{GitBackend, SystemGit};
pub use manager::{
    PackageKind, PackageManager, PackagePaths, PreparedAddGit, PreparedAddLocal, PreparedUpdate,
    ResolvedPackage, UpdateCheck, UpdateOutcome,
};
pub use manifest::{MANIFEST_FILE, PackageManifest, PackageScript, parse_manifest, read_manifest};
pub use path::validate_relative_path;
pub use registry::{GitEntry, LocalEntry, Registry};
pub use source::{
    derive_alias_from_local, derive_alias_from_source, is_full_commit, normalize_https_source,
    source_id, validate_alias, validate_commit,
};
