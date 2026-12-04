---
# ksk-g7en
title: 'GitHub Pages: build and deploy the guides site from an Actions workflow instead of the gh-pages branch'
status: completed
type: task
priority: normal
created_at: 2026-12-04T18:19:24Z
updated_at: 2026-12-04T18:26:37Z
---

Replace the hand-refreshed gh-pages bookmark with .github/workflows/pages.yml: on a push to main that touches docs/user, docs/dev, the site generator (docs/tools, docs/build-html.sh) or the workflow, build with docs/build-html.sh and deploy with actions/deploy-pages. Requested by the user 2026-12-04.

- [x] workflow file
- [x] docs/tools/README.md Publishing section
- [x] user: repository Settings > Pages > Source set to GitHub Actions
- [x] gh-pages bookmark deleted (local and origin) once a deploy has succeeded

## Summary of Changes

`.github/workflows/pages.yml` builds the guides site with `docs/build-html.sh` and deploys it with `actions/deploy-pages` on a push to `main` that touches `docs/dev`, `docs/user`, `docs/tools`, `docs/build-html.sh` or the workflow, and on manual dispatch. The repository Pages source was set to GitHub Actions (2026-12-04), the first run deployed successfully, and the `gh-pages` bookmark was deleted locally and on origin. `docs/tools/README.md` "Publishing" describes the workflow.
