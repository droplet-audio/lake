# titler (vendored)

The engine of the [titler](https://huggingface.co/Cyronius/titler) title model: tokenizer, beam
search, title cleanup (`core`), the Llama forward pass in pure Rust (`cpu`) and the small facade
Lake calls (`titler`). Copyright (c) 2026 Cyrus Attoun, MIT OR Apache-2.0 (see the two licence
files).

Copied unchanged from `titler/app/{core,cpu,titler}/src` of
https://github.com/Cyronius/model-experiments at commit
`12464d309c379b8d2f4c21356821033dae6b241d`. Only the three `Cargo.toml` files differ: the
workspace-inherited fields are written out and the dev-dependencies (golden tests, not copied)
are gone.

It lives here, and not as a git dependency, because that repository holds file paths too long
for a Windows checkout. To update: copy the three `src` folders again and change the commit above.
