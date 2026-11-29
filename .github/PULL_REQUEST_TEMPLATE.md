<!-- Thanks for contributing! Keep pull requests small and focused on one change. -->

## What and why

<!-- What does this change, and which problem does it solve? Link the issue: "Closes #123". -->

## How it was tested

<!-- Commands you ran and their result, plus manual checks (screenshots for UI changes). -->

## Checklist

- [ ] `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass.
- [ ] `cargo test` passes, with `TEST_DATABASE_URL` set for store or API changes.
- [ ] New or changed env vars are in `.env.example`, the README table and `syncbay.json` (if users set them).
- [ ] `docs/spec.md` and the README still describe the behaviour.
- [ ] `CHANGELOG.md` has an entry under `## [Unreleased]` for user-visible changes.
- [ ] No secrets, tokens or personal data in code, logs, fixtures or screenshots.
- [ ] Commit messages follow Conventional Commits (`feat:`, `fix:`, `docs:` ...).
