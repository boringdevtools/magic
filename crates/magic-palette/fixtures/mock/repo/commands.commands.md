# Commands

## Tail a service #systemd

Follow the journal of a user unit.

```sh
journalctl --user -u {{unit}} -f
```

## Who listens on a port #network

```sh
ss -ltnp 'sport = :{{port}}'
```

## Disk usage top ten #disk

Largest directories below the given path.

```sh
du -xh {{path}} 2>/dev/null | sort -rh | head -10
```

## Git: undo last commit, keep changes #git

```sh
git reset --soft HEAD~1
```

## Git: prune merged branches #git

Deletes local branches already merged into main.

```sh
git branch --merged main | grep -v '^\*\|main' | xargs -r git branch -d
```

## Docker: clean unused #docker

```sh
docker system prune --volumes
```

## Find big files #disk

```sh
find {{path}} -type f -size +100M -exec ls -lh {} +
```

## Copy a file over ssh #ssh

```sh
scp {{file}} {{host}}:{{dest}}
```

## Rsync a folder #ssh #backup

Dry run first, then drop -n.

```sh
rsync -avn --delete {{src}}/ {{host}}:{{dest}}/
```

## Convert HEIC to JPG #images

```sh
magick mogrify -format jpg *.heic
```

## Make a QR code #images

```sh
qrencode -o qr.png '{{text}}'
```

## Show my public IP #network

```sh
curl -s https://ifconfig.me
```
