# ADR 0013: Damage-Driven Capture Sessions and Stable Toplevel Ids

- **Status:**Superseded
- **Date:**post-v1.4.0 wave (continuation of ADR 0012)
- **Deciders:**ultranix-mcp maintainers
- **Related:**ADR 0004 (capture ladder), ADR 0012 (wlroots toplevel rung)

## Summary

This ADR recorded the damage-driven **streaming** capture sessions
(`StreamCapture`, the full-screen `ext-image-copy-capture` /
`copy_with_damage` session machinery), the stable toplevel ids via
`ext_foreign_toplevel_list_v1`, and the per-frame `notify` server
notifications.

## Superseded

The streaming capture machinery this ADR records was **removed** from the
product, together with the tools that used it:

- the full-screen damage-driven streaming capture session
  (`copy_with_damage`, `ext-image-copy-capture` full-screen session),
- the `screen_stream` tool (continuous live capture with
  `start`/`stop`/`status`/`pause`, `notify` per-frame notices, `window`
  scoping, and a `stream-<ulid>` dir),
- the `screen_record` tool (bounded burst + `manifest.json` in a
  `rec-<ulid>` dir),
- the `notify` / server-initiated per-frame notification path, and
- the `ulid` dependency (the `rec-<ulid>` / `stream-<ulid>` dir naming).

## What remains

- `screenshot` still uses per-call wlr-screencopy frames; `screenshot
  {window}` still captures a single toplevel frame via
  ext-image-copy-capture (`ext-foreign-toplevel-image-capture-source`),
  with no `notify` and no streaming session.
- `screen_info`, `screen_highlight`, `color_at`, `set_spatial_focus`
  remain.
- The `<state>/captures/` dir remains as the screenshot/grim scratch dir
  (single-shot `capture-<rand>` dirs, unlinked after use).
- Stable toplevel ids via `ext_foreign_toplevel_list_v1` remain in the
  window rung (`wlr-toplevel-<identifier>`), independent of the removed
  streaming session.
