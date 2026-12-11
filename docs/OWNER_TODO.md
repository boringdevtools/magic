# Owner TODO

Actions only the repo owner can do:

- bosun: set up (skipped; owner action).
- hoist: secrets.toml and deploy secrets (skipped; owner action).
- Cloudflare: Pages project `magic` exists (magic-7zg.pages.dev); add GitHub secrets CLOUDFLARE_API_TOKEN (Pages:Edit) and CLOUDFLARE_ACCOUNT_ID, then merge to main to deploy. Delete the interim Worker `magic` (workers.dev) afterwards.
- Renovate: install the app on the repo.
- teach: create `boringdevtools/teach-docs` (public, CC0-1.0, branch ruleset, PR review) (`default` points there and fails until it exists) and move the seed marketplace `teach-docs/` (auth0, gcloud, kubectl, tsh) there with a subtree split of `teach-docs` pushed as its `main` (the index must sit at the repo root; there is no subdir option); then drop `teach-docs/` and `crates/magic/tests/it/teach_docs.rs` here or keep them as the source; decide whether to add the `magic teach agent` line to this repo's `AGENTS.md` seed.
