//! Importers into the `kerux-core` model (Postman v2.1, cURL) and cURL
//! export. No I/O: they turn text into the model and back.

pub mod curl;
mod media;
pub mod postman;
mod template;
