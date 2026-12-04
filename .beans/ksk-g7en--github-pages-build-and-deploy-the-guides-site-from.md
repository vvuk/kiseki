---
# ksk-g7en
title: 'GitHub Pages: build and deploy the guides site from an Actions workflow instead of the gh-pages branch'
status: in-progress
type: task
created_at: 2026-12-04T18:19:24Z
updated_at: 2026-12-04T18:19:24Z
---

Replace the hand-refreshed gh-pages bookmark with .github/workflows/pages.yml: on a push to main that touches docs/user, docs/dev, the site generator (docs/tools, docs/build-html.sh) or the workflow, build with docs/build-html.sh and deploy with actions/deploy-pages. Requested by the user 2026-12-04.

- [x] workflow file
- [x] docs/tools/README.md Publishing section
- [ ] user: repository Settings > Pages > Source set to GitHub Actions
- [ ] gh-pages bookmark deleted (local and origin) once a deploy has succeeded
