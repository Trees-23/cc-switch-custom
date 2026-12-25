// Compile the upstream field definitions and format-preserving patchers directly.
// This prototype does not duplicate or replace the production Tauri switch service.
#[path = "../../../src-tauri/src/live/floor.rs"]
pub mod floor;
#[path = "../../../src-tauri/src/live/patch/mod.rs"]
pub mod patch;

pub mod engine {
    use sha2::{Digest, Sha256};
    pub fn digest(bytes: Option<&[u8]>) -> Option<String> {
        bytes.map(|b| format!("{:x}", Sha256::digest(b)))
    }
}
