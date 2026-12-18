# Test fixtures

`classic-barber/` is a verbatim copy of `templates/classic-barber` from the
[tempro templates repository](https://github.com/tempro-app/templates)
(commit `a1894a2cf28d6456ce504f0031b5da2f8ae01ee8`, 2026-12-18). It is used to
check that a real template still renders through the sandboxed renderer and the
sanitizer with its expected structure.

The template is licensed under AGPL-3.0-only (see its `template.toml`), the
same licence as this server, so copying it here is compatible. Update the copy
when the upstream template changes in a way the server must support.
