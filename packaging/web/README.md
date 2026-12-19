# Hosting StencilCraft for the web

`stencilcraft-web-<version>.zip` (from the GitHub release, or `packaging/web/package.sh`) holds a
static site in `stencilcraft-web-<version>/`:

| File | What it is |
|---|---|
| `index.html` | The page. It loads everything through relative URLs. |
| `stencilcraft-<hash>.js` | wasm-bindgen glue (generated, ES module) |
| `stencilcraft-<hash>_bg.wasm` | The app, compress when serving |
| `_headers` | Sample header rules for Netlify/Cloudflare Pages |

There is no server-side code. Serve the folder from a static host that supports the size of
each unpacked asset. The preview ships one WebAssembly file. Check its size before uploading:
[Cloudflare Pages](https://developers.cloudflare.com/pages/platform/limits/#file-size) and
[Workers Static Assets](https://developers.cloudflare.com/workers/platform/limits/#static-assets)
cap each asset at 25 MiB. If the Wasm file exceeds that limit, the ZIP's compressed size and
the sample `_headers` file do not make it deployable there. For a local preview, use the
loopback server below; no upload is needed.

## Any path works

All URLs in `index.html` are relative (`public_url = "./"` in `apps/stencilcraft/Trunk.toml`),
so the site works at a domain root (`https://example.com/`), under a prefix
(`https://example.com/tools/stencilcraft/`) and from a CDN bucket. The asset names carry a content
hash, so they can be cached forever. Only `index.html` needs revalidation.

## Required server settings

- **MIME type:** serve `.wasm` as `application/wasm`. Browsers refuse to stream-compile it under
  any other type, and the app then loads slowly or not at all. Serve `.js` as `text/javascript`.
  Most hosts already do both. For nginx, check that `mime.types` has `application/wasm wasm;`.
- **Compression:** turn on gzip or Brotli for `.wasm`, `.js` and `.html`. That takes the
  download size substantially. You can also precompress (`brotli -k *.wasm`) and let
  the server send `Content-Encoding: br`.
- **Caching:** `Cache-Control: public, max-age=31536000, immutable` on the hashed `.wasm` and
  `.js` files, and `no-cache` on `index.html`.
- **HTTPS:** WebGPU (and the clipboard) require a secure context, typically `https://`
  or `http://localhost`.
- **No special isolation headers:** StencilCraft doesn't use `SharedArrayBuffer`, so it doesn't
  need `Cross-Origin-Opener-Policy` or `Cross-Origin-Embedder-Policy`. If your site already sends
  COEP `require-corp`, also send `Cross-Origin-Resource-Policy: same-origin` (or `cross-origin`
  when the files live on a CDN) on the app's files.

nginx example:

```nginx
location /stencilcraft/ {
    types { application/wasm wasm; text/javascript js; text/html html; }
    gzip on;
    gzip_types application/wasm text/javascript text/html;
    location ~* \.(wasm|js)$ { add_header Cache-Control "public, max-age=31536000, immutable"; }
    location ~* index\.html$ { add_header Cache-Control "no-cache"; }
}
```

Local test: `python3 -m http.server 8765` inside the folder, then open http://localhost:8765/.

## Preview scope

The browser runs the same editor and document model as desktop. Open a `.stencilcraft`
file or import SVG/SVGZ. File → Download Document (Ctrl/Command+S) and SVG export
request a new copy, not an overwrite of the source file. The browser does not confirm
that the copy was written, so document downloads do not clear the unsaved-changes warning.
Check your downloads before closing the document.
This preview does not connect to a cutter. Desktop-only features such as the local design
library, paper printing and the automation listener are not available.

Build locally with a matching Rust toolchain and `wasm32-unknown-unknown` installed:

```sh
cd apps/stencilcraft
trunk serve --locked
```

## Embedding in a page (iframe)

```html
<iframe
  src="https://example.com/stencilcraft/"
  title="StencilCraft vector illustration app"
  style="width: 100%; height: 720px; border: 0;"
  allow="fullscreen; clipboard-read; clipboard-write"
  allowfullscreen>
</iframe>
```

- The app fills the iframe and follows its size, so size the iframe and not the app.
- Keyboard shortcuts go to the iframe after the user clicks into it, as with any embedded app.
- **Cross-origin embeds** work. Preferences are kept in the iframe's `localStorage`. Browsers
  that partition or block third-party storage may forget them between visits, and the app
  then starts with defaults.
- **Sandboxed iframes** need at least
  `sandbox="allow-scripts allow-same-origin allow-downloads allow-popups"`. Without
  `allow-same-origin` there's no storage. Without `allow-downloads`, Save and Export (browser
  downloads) are blocked.
- Don't send `X-Frame-Options: DENY` or a `frame-ancestors` CSP that excludes the embedding page.

## Renderer

The preview uses eframe's wgpu renderer. Use a browser with WebGPU enabled and
serve over HTTPS or localhost. This preview does not promise a WebGL or CPU fallback.
