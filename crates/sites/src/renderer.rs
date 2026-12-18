//! Sandboxed MiniJinja environment for business site templates.
//!
//! Undefined values use [`UndefinedBehavior::SemiStrict`]: printing, iterating
//! or reading attributes of a missing value is an error (typos fail loudly
//! instead of rendering an empty page), while truthiness checks such as
//! `{% if member.photo_url %}` and the `default` filter keep working for
//! optional fields. The server builds the context with every documented key.
//!
//! The environment starts empty and only registers an allowlist of filters,
//! tests and functions (see [`SiteRenderer::with_limits`]); `safe`, `debug`,
//! `dict`, `namespace`, `format`, `indent` and the rest are not available.

use std::fmt::{self, Write as _};
use std::io;

use minijinja::value::{Kwargs, StringInput};
use minijinja::{
    AutoEscape, Environment, Error, ErrorKind, State, UndefinedBehavior, Value, filters, functions,
};
use serde::Serialize;

use crate::page::{PageHead, document};
use crate::sanitize::{check_markup, sanitize_fragment};
use crate::template_set::validate_name;
use crate::{SiteError, TemplateSet};

/// Resource limits applied to every render.
///
/// What is bounded: MiniJinja fuel charges instructions plus the bytes of
/// strings built by operators (`~`, `*`), literals, filter inputs and results
/// and the items visited by filters, and checks known allocation sizes before
/// performing them; `join` (whose builtin skips that check for an empty
/// separator) is replaced by a version that fails once its result would exceed
/// `max_output_bytes`. Before sanitizing, the output is checked against
/// `max_output_bytes`, `max_tags` and `max_nesting_depth`, which bounds the
/// cost of the HTML parser (its work grows quadratically with nesting).
///
/// Known gaps: the nesting check counts written tags, so the HTML tree builder
/// can still nest deeper through elements it creates itself (implied table
/// elements, reconstructed formatting elements, misnested end tags); only the
/// tag limit bounds that case. Peak memory of a render is a multiple of the
/// fuel budget (one fuel pays for 64 bytes) rather than a hard cap, so
/// rendering should still run in a memory-bounded worker once sites are served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// MiniJinja fuel: roughly the number of instructions one render may run.
    pub fuel: u64,
    /// Maximum nesting of includes, macro calls and recursive loops.
    pub recursion: usize,
    /// Maximum size of the raw rendered output (and of a `join` result), in
    /// bytes.
    pub max_output_bytes: usize,
    /// Maximum nesting depth of non-void elements written in the rendered
    /// markup. End tags only close elements that are open; self-closing
    /// syntax on non-void elements still opens them, as in HTML.
    pub max_nesting_depth: usize,
    /// Maximum number of tags (start, end, comment and doctype) in the
    /// rendered markup.
    pub max_tags: usize,
    /// Maximum size of one template source, in bytes. Together with
    /// [`COMPILE_STACK_BYTES`] it keeps compiling deeply nested expressions
    /// (MiniJinja's parser and compiler recurse per nesting level) from
    /// overflowing the stack.
    pub max_template_bytes: usize,
}

/// Stack of the thread that compiles a template set. Measured worst case for
/// a 16 KiB template (one level per byte: `{{ ----...1 }}`): 8 MiB in release
/// and 24 MiB in debug builds; `.a`, `[0]`, `(1)`, `not`, `+`, `~`, `and`,
/// `is` and filter chains need less. 64 MiB leaves more than 2x margin; it is
/// only reserved, not committed, until used.
const COMPILE_STACK_BYTES: usize = 64 * 1024 * 1024;

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel: 500_000,
            recursion: 32,
            max_output_bytes: 256 * 1024,
            max_nesting_depth: 128,
            max_tags: 20_000,
            max_template_bytes: 16 * 1024,
        }
    }
}

/// Renders business pages from an untrusted [`TemplateSet`].
#[derive(Debug)]
pub struct SiteRenderer {
    env: Environment<'static>,
    limits: Limits,
}

impl SiteRenderer {
    /// Compiles every template of the set with the default [`Limits`].
    ///
    /// # Errors
    ///
    /// Fails when a template does not compile.
    pub fn new(templates: TemplateSet) -> Result<Self, SiteError> {
        Self::with_limits(templates, Limits::default())
    }

    /// Compiles every template of the set with custom limits.
    ///
    /// Available filters: `default`, `escape`, `length`, `first`, `last`,
    /// `lower`, `upper`, `title`, `capitalize`, `trim`, `replace`, `join` and
    /// `safe_url`. Tests: `defined`, `undefined`, `none`, `true`, `false`,
    /// `string`, `number`, `sequence`, `mapping`, `odd`, `even`,
    /// `startingwith`, `endingwith`, `in`, `eq` and `ne`. Functions: `range`.
    ///
    /// Templates are compiled on a dedicated thread with a large stack, so the
    /// caller's stack size does not matter.
    ///
    /// # Errors
    ///
    /// Fails when a template is larger than `max_template_bytes` or does not
    /// compile.
    pub fn with_limits(templates: TemplateSet, limits: Limits) -> Result<Self, SiteError> {
        // Compiling recurses per expression nesting level, so it runs on a
        // big stack; the environment is built (and dropped on failure) there.
        // Compiled templates are flat bytecode: rendering does not recurse
        // per expression level.
        std::thread::Builder::new()
            .name("site-template-compile".into())
            .stack_size(COMPILE_STACK_BYTES)
            .spawn(move || Self::compile(templates, limits))
            .map_err(SiteError::CompileThread)?
            .join()
            .map_err(|_| SiteError::CompileThread(io::Error::other("compile thread panicked")))?
    }

    fn compile(templates: TemplateSet, limits: Limits) -> Result<Self, SiteError> {
        // An empty environment: no `safe` (it would switch escaping off for a
        // value), no `debug` (it dumps the whole context) and no filter that
        // can grow a string without a size check. No loader is installed:
        // templates can only come from the set.
        let mut env = Environment::empty();
        env.set_auto_escape_callback(|_| AutoEscape::Html);
        env.set_undefined_behavior(UndefinedBehavior::SemiStrict);
        env.set_fuel(Some(limits.fuel));
        env.set_recursion_limit(limits.recursion);
        register_builtins(&mut env, limits.max_output_bytes);
        env.add_filter("safe_url", safe_url);
        for (name, source) in templates.into_sources() {
            if source.len() > limits.max_template_bytes {
                let limit = limits.max_template_bytes;
                return Err(SiteError::TemplateTooLarge { name, limit });
            }
            env.add_template_owned(name, source)?;
        }
        Ok(Self { env, limits })
    }

    /// Renders a template and sanitizes the result as a body fragment.
    ///
    /// # Errors
    ///
    /// Fails when the name is unknown or invalid, when rendering fails or when
    /// a limit is exceeded.
    pub fn render_body<C: Serialize>(&self, name: &str, context: &C) -> Result<String, SiteError> {
        let raw = self.render_raw(name, context)?;
        check_markup(&raw, self.limits.max_nesting_depth, self.limits.max_tags)?;
        Ok(sanitize_fragment(&raw))
    }

    /// Renders a full HTML document: the trusted `head` plus the sanitized body.
    ///
    /// # Errors
    ///
    /// Same as [`render_body`](Self::render_body), plus an invalid `head`.
    pub fn render_page<C: Serialize>(
        &self,
        name: &str,
        context: &C,
        head: &PageHead,
    ) -> Result<String, SiteError> {
        let body = self.render_body(name, context)?;
        document(head, &body)
    }

    fn render_raw<C: Serialize>(&self, name: &str, context: &C) -> Result<String, SiteError> {
        validate_name(name)?;
        let template = self.env.get_template(name)?;
        let mut output = LimitedWriter {
            buffer: Vec::new(),
            limit: self.limits.max_output_bytes,
            exceeded: false,
        };
        let context = minijinja::Value::from(minijinja::value::Serde(context));
        let result = template.render_captured_to(context, &mut output);
        if output.exceeded {
            return Err(SiteError::OutputTooLarge {
                limit: self.limits.max_output_bytes,
            });
        }
        result?;
        Ok(String::from_utf8_lossy(&output.buffer).into_owned())
    }
}

/// Collects rendered output and fails once it grows beyond `limit` bytes.
struct LimitedWriter {
    buffer: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl io::Write for LimitedWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buffer.len() + data.len() > self.limit {
            self.exceeded = true;
            return Err(io::Error::other("rendered output too large"));
        }
        self.buffer.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Registers the allowlisted builtin filters, tests and functions. Every kept
/// filter either preserves the size of its input or checks the size of its
/// result (`replace` against fuel, `join` against `max_join_bytes`).
fn register_builtins(env: &mut Environment<'static>, max_join_bytes: usize) {
    env.add_filter("default", filters::default);
    env.add_filter("escape", filters::escape);
    env.add_filter("length", |v: &Value| {
        defined(v).and_then(|()| filters::length(v))
    });
    env.add_filter("first", |v: &Value| {
        defined(v).and_then(|()| filters::first(v))
    });
    env.add_filter("last", |v: Value| {
        defined(&v).and_then(|()| filters::last(v))
    });
    env.add_filter("lower", filters::lower);
    env.add_filter("upper", filters::upper);
    env.add_filter("title", filters::title);
    env.add_filter("capitalize", filters::capitalize);
    env.add_filter("trim", filters::trim);
    env.add_filter("replace", filters::replace);
    env.add_filter(
        "join",
        move |state: &mut State, value: &Value, joiner: Option<StringInput<'_>>| {
            bounded_join(state, value, joiner, max_join_bytes)
        },
    );
    env.add_test("defined", minijinja::tests::is_defined);
    env.add_test("undefined", minijinja::tests::is_undefined);
    env.add_test("none", minijinja::tests::is_none);
    env.add_test("true", minijinja::tests::is_true);
    env.add_test("false", minijinja::tests::is_false);
    env.add_test("string", minijinja::tests::is_string);
    env.add_test("number", minijinja::tests::is_number);
    env.add_test("sequence", minijinja::tests::is_sequence);
    env.add_test("mapping", minijinja::tests::is_mapping);
    env.add_test("odd", minijinja::tests::is_odd);
    env.add_test("even", minijinja::tests::is_even);
    env.add_test("startingwith", minijinja::tests::is_startingwith);
    env.add_test("endingwith", minijinja::tests::is_endingwith);
    env.add_test("in", minijinja::tests::is_in);
    env.add_test("eq", minijinja::tests::is_eq);
    env.add_test("ne", minijinja::tests::is_ne);
    env.add_function("range", functions::range);
}

/// Keeps `length`, `first` and `last` strict about missing values, like the
/// builtin registrations under [`UndefinedBehavior::SemiStrict`].
fn defined(value: &Value) -> Result<(), Error> {
    if value.is_undefined() {
        Err(Error::from(ErrorKind::UndefinedError))
    } else {
        Ok(())
    }
}

/// The builtin `join`, after checking that the unescaped result fits in
/// `limit` bytes. Escaping can still make the result a few times larger; the
/// output limit catches that when it is printed.
fn bounded_join(
    state: &mut State,
    value: &Value,
    joiner: Option<StringInput<'_>>,
    limit: usize,
) -> Result<Value, Error> {
    if let Ok(items) = value.try_iter() {
        let separator = joiner.as_ref().map_or("", StringInput::as_str);
        let mut budget = ByteBudget(limit);
        for (index, item) in items.enumerate() {
            let fits = (index == 0 || budget.write_str(separator).is_ok())
                && write!(budget, "{item}").is_ok();
            if !fits {
                return Err(Error::new(
                    ErrorKind::InvalidOperation,
                    format!("join result exceeds {limit} bytes"),
                ));
            }
        }
    }
    filters::join(
        state,
        value,
        joiner,
        None,
        std::iter::empty::<(String, Value)>().collect::<Kwargs>(),
    )
}

/// Counts bytes written without storing them; fails once the budget is spent.
struct ByteBudget(usize);

impl fmt::Write for ByteBudget {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0 = self.0.checked_sub(text.len()).ok_or(fmt::Error)?;
        Ok(())
    }
}

/// Template filter returning the value only when it is a URL safe to put in an
/// `href`/`src` attribute: `https:`, `tel:`, `mailto:`, a fragment (`#main`) or
/// a same-site relative URL. Anything else yields an empty string.
///
/// Template authors may use it as an extra check; the sanitizer enforces the
/// same rules regardless.
#[must_use]
pub fn safe_url(value: &str) -> String {
    let unsafe_char = |c: char| c.is_whitespace() || c.is_control() || c == '\\';
    if value.is_empty() || value.chars().any(unsafe_char) || value.starts_with("//") {
        return String::new();
    }
    let scheme_end = value.find([':', '/', '?', '#']);
    let allowed = match scheme_end {
        Some(index) if value[index..].starts_with(':') => {
            let scheme = &value[..index];
            ["https", "tel", "mailto"]
                .iter()
                .any(|allowed| scheme.eq_ignore_ascii_case(allowed))
        }
        // No scheme: a relative URL or a fragment.
        _ => true,
    };
    if allowed {
        value.to_owned()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_url_keeps_safe_urls() {
        for url in [
            "https://maps.example.com/?q=1",
            "HTTPS://example.com",
            "tel:+34600123456",
            "mailto:hola@example.com",
            "#main",
            "/book",
            "booking?x=1",
            "?page=2",
        ] {
            assert_eq!(safe_url(url), url, "{url}");
        }
    }

    #[test]
    fn safe_url_drops_unsafe_urls() {
        for url in [
            "",
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            " javascript:alert(1)",
            "\tjavascript:alert(1)",
            "java\tscript:alert(1)",
            "java\nscript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "http://example.com",
            "//evil.example/",
            "/\\evil.example/",
            "\\\\evil.example/",
            "ftp://example.com",
            "\u{0}javascript:alert(1)",
        ] {
            assert_eq!(safe_url(url), "", "{url:?}");
        }
    }
}
