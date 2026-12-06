//! Mimicord core: everything that talks to Discord, shared by the terminal
//! client (`Mimicord`) and the desktop client (`mimicord-gui`).

pub mod boosts;
pub mod bot_form;
pub mod client;
pub mod format;
pub mod gateway;
pub mod group_dm;
pub mod http;
pub mod model;
pub mod server_admin;
pub mod store;
pub mod update;
