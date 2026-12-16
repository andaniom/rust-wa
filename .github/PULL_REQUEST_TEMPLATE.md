## Summary

<!-- Describe what this PR changes and why. -->

## Checklist

- [ ] `cargo test --workspace --all-targets` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `npm --prefix frontend run check && npm --prefix frontend run build` passes (if `frontend/` changed)
- [ ] OpenAPI schemas / MCP tools / docs updated if API surface changed
