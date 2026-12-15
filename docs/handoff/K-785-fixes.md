# K-785 fix round

1. Crates by manifest directory (`source.rs`): `crates/*/Cargo.toml` and
   `fw/*/Cargo.toml` package names; a path package found in neither is an
   error. Tests: `crates_are_found_by_manifest_directory` (renamed
   directory hashed; missing one errors); `this_checkout` compares with
   the VCS list.
2. Links are examined before exclusion; a link that does not resolve is
   skipped (decision: hashed path or excluded, in checkout and package
   alike; git/jj store it as a link, the build never reads it). Link to a
   directory still an error. Test `dangling_links_are_left_out` (Emacs
   lock file, dangling `fw/target`, dangling crate `target`).
3. Choice: the checkout walk still hashes files on disk (no VCS needed at
   run time); untracked/ignored files count (false miss only), documented
   in `fw/README.md` and the proposal. `this_checkout` now asserts the
   hashed set equals `jj file list` (else `git ls-files`) for the same
   paths; the `.gitignore` test covers unanchored patterns.
4. `build-release-package.sh` writes the root `.cargo/config.toml` always
   (comment only under `--no-vendor`). Test
   `the_release_script_always_writes_the_root_cargo_config` is a text
   check of the script; no real package was built in this round.
Notes: finding 7 wording fixed ("same code"); 5, 6, 8 documented as
limitations in the proposal's as-built section.

Choice for the user: finding 3 keeps the checkout/package difference for
untracked or ignored files (a miss) instead of consulting the VCS.
