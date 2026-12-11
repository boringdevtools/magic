# Owner TODO

Actions only the repo owner can do:

- bosun: set up (skipped; owner action).
- hoist: secrets.toml and deploy secrets (skipped; owner action).
- Cloudflare: Pages project `magic` exists (magic-7zg.pages.dev); add GitHub secrets CLOUDFLARE_API_TOKEN (Pages:Edit) and CLOUDFLARE_ACCOUNT_ID, then merge to main to deploy. Delete the interim Worker `magic` (workers.dev) afterwards.
- Renovate: install the app on the repo.
- teach: in `boringdevtools/teach-docs`, merge the seed PR, add a branch ruleset (PR review, `check` required); decide whether to add the `magic teach agent` line to this repo's `AGENTS.md` seed.
- drive: install rclone >= 1.76 in CI (workflows are template-owned) so the `drive_real` tests run instead of skipping.
- drive: run the T0 spike on rclone >= 1.76 (items 2, 4, 5, 6 and the lock exit code) and record the results in `docs/plans/drive-3-plan.md`.
- drive: write provider recipes (Hetzner Storage Box via sftp, Backblaze B2) and try them on a real account.
