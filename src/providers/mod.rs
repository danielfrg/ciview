//! The provider clients: every request the app makes to GitHub or Forgejo, and nothing else
//! does. Requests are bounded GETs that stay inside the configured instance, and what a
//! provider answers never reaches an error message.

mod discovery;
pub mod forgejo;
pub mod github;
pub mod rest;
mod workflow_files;
mod workflow_names;

pub use rest::{Http, Transport};
pub use workflow_names::{workflow_title, workflow_url};
