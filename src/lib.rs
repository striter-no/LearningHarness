//! Learning Harness — a lightweight LLM-powered learning app.
//!
//! Library parts (config, storage, the tutor engine, the OpenAI client, markdown and LaTeX
//! rendering, dictation) are independent of the GUI so they can be tested headlessly.

pub mod agent;
pub mod audio;
pub mod config;
pub mod doc_export;
pub mod lang;
pub mod llm;
pub mod markdown;
pub mod mock;
pub mod pdfread;
pub mod rag;
pub mod research;
pub mod store;
pub mod svg;
pub mod tex;
pub mod ui;
pub mod wiki;

/// Serialises library tests that temporarily replace the process-wide `HOME`.
#[cfg(test)]
pub(crate) static TEST_HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
