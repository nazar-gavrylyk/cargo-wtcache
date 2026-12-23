//! FNV-1a instead of std's `DefaultHasher`, whose output may change between Rust
//! versions: keys name cache folders and must stay stable.

use std::path::Path;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(FNV_PRIME)
    })
}

/// The exact encoding, not lossy text: paths differing only in invalid bytes must not share a key.
pub fn hash_path(path: &Path) -> String {
    format!("{:016x}", fnv1a64(path.as_os_str().as_encoded_bytes()))
}

pub fn repo_key(main_clone: &Path) -> String {
    let hash = hash_path(main_clone);
    match main_clone.file_name() {
        Some(name) => format!("{}-{hash}", name.to_string_lossy()),
        None => hash,
    }
}

/// Matches what `repo_key` and `standalone_key` produce.
pub fn is_repo_key(name: &str) -> bool {
    let is_hash = |s: &str| {
        s.len() == 16
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    match name.rsplit_once('-') {
        Some((_, hash)) => is_hash(hash),
        None => is_hash(name),
    }
}

pub fn worktree_id(worktree_root: &Path) -> String {
    hash_path(worktree_root)
}

pub fn standalone_key(dir: &Path) -> String {
    hash_path(dir)
}
