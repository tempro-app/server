//! Errors of the site rendering adapter.

/// Everything that can go wrong while preparing or rendering a business site.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SiteError {
    /// A template name is empty, too long, absolute or escapes the set.
    #[error("invalid template name {0:?}")]
    InvalidTemplateName(String),
    /// Two templates of the same set share a name.
    #[error("duplicate template name {0:?}")]
    DuplicateTemplate(String),
    /// The template failed to compile or to render (syntax error, undefined
    /// value, missing include, exhausted fuel, recursion limit, ...).
    #[error("template error: {0}")]
    Template(#[from] minijinja::Error),
    /// A template source is larger than the configured limit.
    #[error("template {name:?} exceeds {limit} bytes")]
    TemplateTooLarge {
        /// Name of the template.
        name: String,
        /// Configured maximum size in bytes.
        limit: usize,
    },
    /// The template compilation thread could not be started or panicked.
    #[error("template compilation thread failed: {0}")]
    CompileThread(#[source] std::io::Error),
    /// The rendered output grew beyond the configured limit.
    #[error("rendered output exceeds {limit} bytes")]
    OutputTooLarge {
        /// Configured maximum size in bytes.
        limit: usize,
    },
    /// The rendered markup nests elements deeper than the configured limit.
    #[error("rendered markup nests elements deeper than {limit} levels")]
    MarkupTooDeep {
        /// Configured maximum nesting depth.
        limit: usize,
    },
    /// The rendered markup has more tags than the configured limit.
    #[error("rendered markup has more than {limit} tags")]
    TooManyTags {
        /// Configured maximum number of tags.
        limit: usize,
    },
    /// A field of [`PageHead`](crate::PageHead) is not acceptable.
    #[error("invalid page head: {0}")]
    InvalidHead(&'static str),
    /// A theme property name or value is not acceptable.
    #[error("invalid theme value {0:?}")]
    InvalidTheme(String),
}
