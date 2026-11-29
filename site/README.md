# magic site

Landing page and docs for magic, built with [cascivo-web](https://cascivo.com/docs/guides/using-cascivo-web).

```sh
cascivo-web dev     # http://127.0.0.1:4321 with live reload
cascivo-web build   # render to dist/
node og/render.mjs  # redraw public/og.png from og/og.html (needs playwright)
```

- `pages/index.html` landing, `pages/docs.md` reference; `layouts/icons.html` holds the logo and tool glyphs.
- UI comes from cascivo components (`cv()` and their `cv-*` classes); `public/site.css` is layout glue on cascivo tokens.
- Dark mode: `theme_script()` picks `light`/`dark` from the OS; `public/cascivo-dark.css` is cascivo's dark theme, unchanged.
