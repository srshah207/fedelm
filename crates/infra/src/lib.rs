//! WHAT: Concrete IO adapters (`paths`, `sqlite_store`, `secret_store`, `stalker_http`, downloaders).
//! WHY:  Isolates external libraries and OS boundaries behind domain port traits.
//! FLOW: Port trait calls -> External IO/network/DB -> Domain models or errors.

pub mod adaptive_limiter;
mod download_io;
pub mod ffmpeg_muxer;
pub mod media_downloader;
pub mod opensubtitles_http;
pub mod paths;
pub mod player_launcher;
pub mod secret_store;
pub mod sqlite_store;
pub mod stalker_http;
pub mod updater;
