//! WHAT: Pure domain models, brand constants, protocol codecs, and port traits.
//! WHY:  Zero-IO core keeps business logic fast to test and isolated from adapters.
//! FLOW: Value objects & Stalker rules -> Port contracts -> App/Infra/UI consumers.

pub mod brand;
pub mod chunk_planner;
pub mod device_profile;
pub mod download;
pub mod error;
pub mod hls;
pub mod player;
pub mod ports;
pub mod provider;
pub mod selection;
pub mod stalker_codec;
pub mod subtitle;
pub mod update;
pub mod value_objects;
pub mod vod;
