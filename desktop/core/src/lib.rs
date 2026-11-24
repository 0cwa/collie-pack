//! Collie Pack desktop, the part without a window.
//!
//! * [`supervisor`] runs Collie Whistle and CollieSocket as child processes in a process of its own,
//!   restarts them, and answers a window over a Unix socket ([`proto`], [`client`]).
//! * [`kup`] reads and changes KUnifiedPush's provider over D-Bus.
//! * [`portal`] is the Flatpak/XDG portal calls: start the supervisor, ask to run in the background
//!   at login, choose a file.
//! * [`phone_link`] keeps the relay's VAPID key and builds the link Collie IM scans.
//! * [`enrollment`] stages a chosen enrollment file as a private copy and hands it to CollieSocket.

pub mod client;
pub mod enrollment;
pub mod kup;
pub mod paths;
pub mod phone_link;
pub mod portal;
pub mod proto;
pub mod sidecar;
pub mod supervisor;
