//! OS resources and persistence owned by the local instance.
pub(crate) mod acp;
mod agent_version;
pub(crate) mod agy;
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod coding;
pub(crate) mod grok;
pub(crate) mod history;
pub(crate) mod login;
pub(crate) mod mock;
pub(crate) mod models;
pub(crate) mod pi;
pub(crate) mod rpi;
pub(crate) mod supervisor;

pub(crate) mod admin;
pub(crate) mod control;
pub(crate) mod data;
pub(crate) mod database;
pub(crate) mod roots;

#[cfg(target_os = "linux")]
pub(crate) mod worker;
