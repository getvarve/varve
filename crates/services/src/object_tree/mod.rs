//! The object browser: the tree of databases, schemas and objects under
//! each connection in the sidebar, its menus, and the overview of a
//! database or schema.
//!
//! Moved out of the Vue UI so every interface browses the same way; see
//! each module for the file it came from.

pub mod browser;
pub mod menu;
pub mod nodes;
pub mod overview;
pub mod sidebar;

#[cfg(test)]
mod tests;
