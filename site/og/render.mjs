// Renders og.html to ../public/og.png (1200x630): node site/og/render.mjs
import { chromium } from 'playwright';
import { fileURLToPath } from 'node:url';
const here = new URL('.', import.meta.url);
const b = await chromium.launch({ executablePath: process.env.CHROME || undefined });
const p = await b.newPage({ viewport: { width: 1200, height: 630 } });
await p.goto(new URL('og.html', here).href, { waitUntil: 'networkidle' });
await p.screenshot({ path: fileURLToPath(new URL('../public/og.png', here)) });
await b.close();
