pub mod activity;
pub mod agent;
pub mod tools;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
