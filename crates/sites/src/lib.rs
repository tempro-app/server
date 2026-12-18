//! Rendering adapter for business websites.
//!
//! Business sites are rendered from MiniJinja templates contributed to the
//! templates repository. The server never trusts those templates, so a page
//! goes through three independent layers before it is served:
//!
//! 1. [`SiteRenderer`]: a sandboxed template environment. Templates come from
//!    an in-memory [`TemplateSet`] (no filesystem loader, so `include`,
//!    `extends` and `import` only reach templates of the same set), HTML
//!    autoescaping is forced for every template, only an allowlist of
//!    filters, tests and functions is registered (no `safe`, no `debug`) and
//!    fuel, recursion, output size, tag count and nesting limits bound CPU
//!    time and the sanitizer's input. Template sources are size-capped and
//!    compiled on a large dedicated stack, so deeply nested expressions
//!    cannot overflow the caller's stack. Memory is bounded only indirectly (see
//!    [`Limits`]), so a memory-capped worker is still advised.
//! 2. [`sanitize_fragment`]: every rendered body passes through an allowlist
//!    HTML sanitizer (ammonia). It is the security boundary: whatever markup a
//!    template manages to produce, only allowlisted tags, attributes and URL
//!    schemes survive.
//! 3. [`SECURITY_HEADERS`]: a strict Content-Security-Policy and related
//!    headers that the HTTP adapter sends with every site response, so a
//!    browser would refuse scripts, inline styles and third-party resources
//!    even if both layers above failed.
//!
//! The `<head>` of a page is built by trusted server code ([`PageHead`]); the
//! template only contributes the body.

mod error;
mod headers;
mod page;
mod renderer;
mod sanitize;
mod template_set;
mod theme;

pub use error::SiteError;
pub use headers::{CONTENT_SECURITY_POLICY, SECURITY_HEADERS};
pub use page::PageHead;
pub use renderer::{Limits, SiteRenderer, safe_url};
pub use sanitize::sanitize_fragment;
pub use template_set::{MAX_TEMPLATE_NAME_LEN, TemplateSet};
pub use theme::theme_css;
