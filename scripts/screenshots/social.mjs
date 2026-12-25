// The picture GitHub shows for links to the repository: docs/screenshots/social-preview.png, 1280×640,
// made from the README screenshots. Upload by hand: Settings → General → Social preview (there is no API for it).
//   node scripts/screenshots/social.mjs
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";

const root = fileURLToPath(new URL("../../", import.meta.url));
const data = (file, type) => `data:${type};base64,${readFileSync(root + file).toString("base64")}`;
const icon = data("static/icon.svg", "image/svg+xml");
const library = data("docs/screenshots/en/library-dark.png", "image/png");
const phone = data("docs/screenshots/en/phone-discover.png", "image/png");

const html = `<!doctype html><meta charset="utf-8"><style>
  * { box-sizing: border-box; margin: 0; }
  body { width: 1280px; height: 640px; overflow: hidden; position: relative; color: #f4ead5;
    background: linear-gradient(120deg, #1d6b64 0%, #14504b 48%, #0c302d 100%); font-family: Inter, "Liberation Sans", sans-serif; }
  .text { position: absolute; left: 72px; top: 0; width: 500px; height: 100%; display: flex; flex-direction: column; justify-content: center; }
  .icon { width: 104px; height: 104px; border-radius: 25px; box-shadow: 0 0 0 2px #f4ead533, 0 14px 34px #0006; }
  h1 { font: 700 100px/1 Caladea, "Bitstream Charter", "Liberation Serif", serif; letter-spacing: -.02em; margin: 30px 0 20px; }
  p { font-size: 35px; line-height: 1.3; font-weight: 500; }
  .for { margin-top: 26px; font-size: 24px; color: #f2c879; }
  .shot { position: absolute; border-radius: 16px; box-shadow: 0 0 0 1px #f4ead526, 0 30px 70px #000a; }
  .library { left: 628px; top: 74px; width: 900px; }
  .phone { left: 1022px; top: 150px; width: 212px; border-radius: 28px; box-shadow: 0 0 0 7px #0b0a08, 0 0 0 8px #f4ead540, 0 30px 60px #000c; }
</style>
<img class="shot library" src="${library}"><img class="shot phone" src="${phone}">
<div class="text"><img class="icon" src="${icon}"><h1>Hörwerk</h1>
  <p>Your audiobooks,<br>tidy at last.</p><p class="for">For Audiobookshelf and Plex</p></div>`;

const browser = await chromium.launch(process.env.PW_CHROMIUM ? { executablePath: process.env.PW_CHROMIUM } : {});
const page = await browser.newPage({ viewport: { width: 1280, height: 640 } });
await page.setContent(html, { waitUntil: "load" });
await page.evaluate(() => document.fonts.ready);
await page.screenshot({ path: `${root}docs/screenshots/social-preview.png` });
await browser.close();
