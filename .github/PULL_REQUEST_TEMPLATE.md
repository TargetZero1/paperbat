## Summary

Briefly describe what this PR changes and why.

## Related issue

Closes #

## Testing

List the commands you ran and what you verified manually (OS, PDF type, CLI or UI flow).

## Checklist

- [ ] Keeps `#![forbid(unsafe_code)]` across all crates
- [ ] Works offline with no hidden network calls or telemetry
- [ ] Avoids unnecessary dependencies to keep the desktop installer compact
- [ ] `cargo test --workspace` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes (or note any pre-existing issues)
- [ ] Changes stay focused and follow existing project style
