# Deploy

## Build the site #site

```sh
pnpm --filter site build
```

## Preview the site #site

```sh
pnpm --filter site preview --port {{port}}
```

## Release notes since tag #git

```sh
git log {{tag}}..HEAD --oneline --no-merges
```

## Check certificate expiry #network

```sh
echo | openssl s_client -connect {{host}}:443 2>/dev/null | openssl x509 -noout -enddate
```
