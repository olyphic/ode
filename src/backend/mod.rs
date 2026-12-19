//! Matrix commands, projections, and bounded background services.
//!
//! Production modules publish through a renderer-neutral sink. OpenTUI adapters and native
//! pictures belong to the frontend; domain state and worker ownership remain shared below it.
pub(crate) mod attachments;
pub(crate) mod audio;
mod audio_process;
pub(crate) mod command_queue;
mod context;
pub(crate) mod direct_messages;
pub(crate) mod event_policy;
pub(crate) mod formatted;
mod image_cache;
pub(crate) mod location;
pub(crate) mod logout_backend;
pub(crate) mod media;
pub(crate) mod model;
pub(crate) mod publish;
mod recovery_backend;
pub(crate) mod rich_text;
pub(crate) mod runtime;
pub(crate) mod upload_limits;
pub(crate) mod video;
mod video_poster;
