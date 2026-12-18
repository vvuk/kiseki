# Licence texts the crates do not ship

`scripts/third-party-notices.py` copies each third-party crate's licence
files from its source as published on crates.io. A few crates publish
none. Their texts are kept here, one directory per crate and version
(`<name>-<version>/`), taken from the crate's own repository at the
commit its published package was made from (the package's
`.cargo_vcs_info.json`). The script uses a directory here only when the
crate's source has no licence file, and it fails for a crate that has
neither: a new version of one of these crates needs its texts added
here, from its repository at that version.

| crate | licence | taken from (repository, commit, files) |
|---|---|---|
| lyon_algorithms 1.0.22 | MIT OR Apache-2.0 | github.com/nical/lyon at db98d26a1a90076a7a894262dcb51117eef643c8: LICENSE-MIT, LICENSE-APACHE |
| lyon_geom 1.0.20 | MIT OR Apache-2.0 | github.com/nical/lyon at db98d26a1a90076a7a894262dcb51117eef643c8: LICENSE-MIT, LICENSE-APACHE |
| lyon_extra 1.1.0 | MIT OR Apache-2.0 | github.com/nical/lyon at 56219c95c658d4f39de7b190d98e57d5773ba241: LICENSE-MIT, LICENSE-APACHE |
| lyon_path 1.0.19 | MIT OR Apache-2.0 | github.com/nical/lyon at 56219c95c658d4f39de7b190d98e57d5773ba241: LICENSE-MIT, LICENSE-APACHE |
| rspolib 0.1.2 | MIT | github.com/mondeja/rspolib at 8170d99ebad29d894712ccb3dc6d0be2198d3055: LICENSE |
| taffy 0.15.1 | MIT | github.com/DioxusLabs/taffy at 0064bd54cbe38bf1d8bcd6ec6ab0704d45fb048a: LICENSE |
| postcard-rpc 0.12.1 | MIT OR Apache-2.0 | github.com/jamesmunns/postcard-rpc at 4ba78eed94d47eb17f5ecb4c5f0adc52b07bdd35: LICENSE-MIT, LICENSE-APACHE |

| block2 0.6.2 | MIT | github.com/madsmtm/objc2 at b4167b582b2f75f9a1be75495c41b765344fd03c: LICENSE.md |
| dispatch2 0.3.1 | Zlib OR Apache-2.0 OR MIT | github.com/madsmtm/objc2 at 8852b424193ca41602281b3d7540d7c8ed51e49a: LICENSE.md |
| objc2 0.6.5 | MIT | github.com/madsmtm/objc2 at d7d2fa23ceaa5e6096c923b081040e5d81b3b9df: LICENSE.md |
| objc2-encode 4.1.0 | MIT | github.com/madsmtm/objc2 at 8d214f5477365ffcbcbb7de058c86ed9a518efb7: LICENSE.md |

The objc2 crates (in the macOS programs only) have one `LICENSE.md` for
the whole repository, which names the licences but holds no licence
text. Beside it, `LICENSE-MIT` is the MIT License's standard terms
(the licence each names), with no copyright line, as the repository
gives none.

lyon's `LICENSE-APACHE` is the Apache-2.0 notice that points to the
licence's text, as the repository has it; the crates are offered under
MIT or Apache-2.0, and the MIT text beside it is complete.
