# Owner TODO

Actions only the repo owner can do:

- bosun: set up (skipped; owner action).
- hoist: secrets.toml and deploy secrets (skipped; owner action).
- Cloudflare: Pages project `magic` exists (magic-7zg.pages.dev); add GitHub secrets CLOUDFLARE_API_TOKEN (Pages:Edit) and CLOUDFLARE_ACCOUNT_ID, then merge to main to deploy. Delete the interim Worker `magic` (workers.dev) afterwards.
- Renovate: install the app on the repo.
