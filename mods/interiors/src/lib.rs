//! Building Interiors (README.md): Lionbanner's rooms inside the game's buildings, as a package of its own.
mod pack;
mod rooms;
mod sets;
mod source;

pub use pack::{Art, Pack};
pub use rooms::{Look, Picture, Piece, Rooms, Tile, World};
use std::path::Path;

/// His release this package was made for: file, size, SHA-256, where it is.
pub const FILE: &str = "CrusaderInteriors-2.5.zip";
pub const SIZE: u64 = 67_896_987;
pub const SHA256: &str = "bd2b1e3271a14b0dc2a780d42f2495b057f16ad2263e696b42cd8e4a8c478ccc";
pub const URL: &str = "https://github.com/adilqayyum/CrusaderDE-Enhanced/releases/download/interiors-2.5/CrusaderInteriors-2.5.zip";

/// His website, linked on the Mods page.
pub const WEBSITE: &str = "https://zoltron-tech.github.io/lionbanner/";

/// Is this his Interiors zip (any version)?
pub fn is_ours(zip: &[u8]) -> bool { source::dll(zip).is_ok() }

/// Converts his zip into `dir` (replacing what is there).
pub fn install(zip: &[u8], dir: &Path) -> Result<(), String> { pack::build(&source::open(zip)?)?.save(dir) }
