pub mod activity;
pub mod agent;
pub mod callbacks;
pub mod clock;
pub mod copilot;
pub mod llm;
pub mod matching;
pub mod mcp_client;
pub mod penguin;
pub mod reserves;
pub mod rules;
pub mod stall;
pub mod store;
pub mod switch;
pub mod timeline;
pub mod tools;
pub mod worker;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
