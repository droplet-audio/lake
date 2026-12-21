#!/usr/bin/env node
/*
 * Draws Lake's app icon ("Echo": a moon over the lake whose reflection is a
 * sound wave) and writes every icon file the app ships:
 *
 *   apps/desktop/src-tauri/app-icon.png      1024 master, macOS proportions
 *   apps/desktop/src-tauri/icons/icon.icns   macOS
 *   apps/desktop/src-tauri/icons/icon.ico    Windows
 *   apps/desktop/src-tauri/icons/*.png       Linux and Windows Store tiles
 *   apps/desktop/src-tauri/icons/ios, android
 *   apps/desktop/public/favicon.svg          the dev page's tab icon
 *
 * This replaces `tauri icon`, which shrinks one picture to every size. Here
 * the small sizes are their own drawings (fewer, thicker bars), and macOS gets
 * Apple's margins while Windows and Linux get an icon that fills its tile.
 *
 * The drawing is the code below; there is no other source file. To change
 * the icon, edit it and run:
 *
 *   npm i --no-save playwright && npx playwright install chromium   (once)
 *   node scripts/icons/make-icons.cjs
 *
 * `--preview <file.png>` writes a contact sheet instead of the icon files.
 */
const fs = require('fs');
const path = require('path');
const { chromium } = require('playwright');

const ROOT = path.resolve(__dirname, '..', '..');
const TAURI = path.join(ROOT, 'apps', 'desktop', 'src-tauri');
const ICONS = path.join(TAURI, 'icons');

// Colours: the site's "night and brass" pond black and bone.
const SKY = ['#1d2b23', '#0f1713'];
const WATER = ['#0c130f', '#050807'];
const MOON = ['#f3eee0', '#cdc5ae'];
const BONE = '#ebe6d9';

/*
 * The picture, drawn on a 1024 square; sky and water run on past its edges,
 * so a shape that shows the picture smaller than its canvas has no seam. Three levels of detail:
 * the bars of the reflection merge into mush when small, so small sizes get
 * fewer and thicker ones and a larger moon.
 */
const DETAIL = {
  full:   { hy: 522, r: 211, rise: 35, bars: [410, 306, 360, 240, 286, 168, 196, 96], h: 25, pitch: 50, gap: 42 },
  medium: { hy: 516, r: 228, rise: 24, bars: [440, 310, 360, 210, 120], h: 40, pitch: 76, gap: 48 },
  small:  { hy: 512, r: 250, rise: 0,  bars: [470, 320, 170], h: 68, pitch: 124, gap: 56 },
  tiny:   { hy: 512, r: 280, rise: 0,  bars: [500, 280], h: 100, pitch: 180, gap: 76 },
};

function detailFor(px) {
  if (px <= 20) return 'tiny';
  if (px <= 40) return 'small';
  if (px <= 96) return 'medium';
  return 'full';
}

/*
 * `grid`, for sizes up to 64 pixels, is { px, k }: the output size and how many
 * pixels one unit of the drawing covers. The horizon and every bar are then
 * moved onto whole pixels, because a bar that straddles two rows turns grey.
 */
function art(detail, id, grid) {
  const d = DETAIL[detail];
  const { r, rise } = d;
  const fine = detail === 'full' || detail === 'medium';
  const len = (l) => (grid ? Math.max(1, Math.round(l * grid.k)) / grid.k : l);
  const pos = (y) => (grid ? 512 + (Math.round(grid.px / 2 + (y - 512) * grid.k) - grid.px / 2) / grid.k : y);
  const hy = pos(d.hy);
  const h = len(d.h), pitch = h + len(d.pitch - d.h), gap = len(d.gap);
  const round = grid && h * grid.k < 2.5 ? 0 : h / 2;
  let s = `<defs>
<linearGradient id="${id}sky" x1="0" y1="0" x2="0" y2="${hy}" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${SKY[0]}"/><stop offset="1" stop-color="${SKY[1]}"/></linearGradient>
<linearGradient id="${id}water" x1="0" y1="${hy}" x2="0" y2="1024" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${WATER[0]}"/><stop offset="1" stop-color="${WATER[1]}"/></linearGradient>
<linearGradient id="${id}moon" x1="${512 - r * 0.6}" y1="${hy - rise - r}" x2="${512 + r * 0.55}" y2="${hy}" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${MOON[0]}"/><stop offset="1" stop-color="${MOON[1]}"/></linearGradient>
<radialGradient id="${id}glow" cx="512" cy="${hy - rise}" r="${r * 2.3}" gradientUnits="userSpaceOnUse"><stop offset=".42" stop-color="${BONE}" stop-opacity=".13"/><stop offset="1" stop-color="${BONE}" stop-opacity="0"/></radialGradient>
<clipPath id="${id}above"><rect x="-1500" y="-1500" width="4024" height="${hy + 1500}"/></clipPath>
</defs>
<rect x="-1500" y="-1500" width="4024" height="${hy + 1500}" fill="url(#${id}sky)"/>
<rect x="-1500" y="${hy}" width="4024" height="2500" fill="url(#${id}water)"/>
<g clip-path="url(#${id}above)">`;
  if (fine) s += `<rect x="-1500" y="-1500" width="4024" height="${hy + 1500}" fill="url(#${id}glow)"/>`;
  s += `<circle cx="512" cy="${hy - rise}" r="${r}" fill="url(#${id}moon)"/></g>`;
  d.bars.forEach((bar, i) => {
    const w = grid ? (Math.max(1, Math.round((bar * grid.k) / 2)) * 2) / grid.k : bar;
    const y = hy + gap + i * pitch;
    const o = Math.max(0.3, 1 - i * (0.62 / d.bars.length));
    s += `<rect x="${512 - w / 2}" y="${y}" width="${w}" height="${h}" rx="${round}" fill="${BONE}" opacity="${o.toFixed(2)}"/>`;
  });
  return s;
}

// Apple's icon shape is close to a superellipse; a plain rounded rectangle looks pinched beside real ones.
function squircle(r, n = 5) {
  const pts = [];
  for (let i = 0; i < 360; i++) {
    const t = (2 * Math.PI * i) / 360;
    const c = Math.cos(t), s = Math.sin(t);
    pts.push(`${(512 + r * Math.sign(c) * Math.abs(c) ** (2 / n)).toFixed(2)},${(512 + r * Math.sign(s) * Math.abs(s) ** (2 / n)).toFixed(2)}`);
  }
  return `M${pts.join('L')}Z`;
}

/*
 * Shapes. `mac` is Apple's grid: an 824 body on a 1024 canvas with its shadow.
 * `tile` fills its canvas, for Windows and Linux, which add no margin.
 * `square` is the bare picture (iOS masks it itself), `round` an Android
 * legacy circle, `foreground` an Android adaptive layer with the picture
 * inside the safe zone.
 */
function svg(shape, px, id = 'i') {
  const detail = detailFor(shape === 'mac' ? px : px * 1.1);
  const open = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="${px}" height="${px}">`;
  const grid = (k) => (px <= 64 ? { px, k: (k * px) / 1024 } : null);
  const scaled = (k) => `<g transform="translate(512 512) scale(${k}) translate(-512 -512)">${art(detail, id, grid(k))}</g>`;
  if (shape === 'square') return `${open}${art(detail, id, grid(1))}</svg>`;
  if (shape === 'foreground') return `${open}${scaled(0.56)}</svg>`;
  if (shape === 'round') return `${open}<clipPath id="${id}c"><circle cx="512" cy="512" r="500"/></clipPath><g clip-path="url(#${id}c)">${scaled(0.8)}</g></svg>`;
  const r = shape === 'mac' ? 412 : 492;
  const body = squircle(r);
  const fine = px >= 64;
  const shadow = shape === 'mac'
    ? `<filter id="${id}blur" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="${fine ? 14 : 22}"/></filter><path d="${body}" transform="translate(0 ${fine ? 14 : 20})" fill="#000" opacity="${fine ? 0.3 : 0.4}" filter="url(#${id}blur)"/>`
    : '';
  // A hairline of light along the top edge, as on a physical tile; it is what separates a dark icon from a dark Dock.
  const rim = `<linearGradient id="${id}rim" x1="0" y1="${512 - r}" x2="0" y2="${512 + r}" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#fff" stop-opacity=".34"/><stop offset=".3" stop-color="#fff" stop-opacity=".07"/><stop offset="1" stop-color="#fff" stop-opacity=".03"/></linearGradient>
<path d="${body}" fill="none" stroke="url(#${id}rim)" stroke-width="${fine ? 6 : 1024 / px * 1.4}"/>`;
  return `${open}${shadow}<clipPath id="${id}body"><path d="${body}"/></clipPath><g clip-path="url(#${id}body)">${scaled(r / 512)}${rim}</g></svg>`;
}

function icns(pngBySize) {
  const types = [['icp4', 16], ['icp5', 32], ['ic07', 128], ['ic08', 256], ['ic09', 512], ['ic10', 1024], ['ic11', 32], ['ic12', 64], ['ic13', 256], ['ic14', 512]];
  const chunks = types.map(([t, px]) => {
    const head = Buffer.alloc(8);
    head.write(t, 0, 'ascii');
    head.writeUInt32BE(pngBySize[px].length + 8, 4);
    return Buffer.concat([head, pngBySize[px]]);
  });
  const body = Buffer.concat(chunks);
  const head = Buffer.alloc(8);
  head.write('icns', 0, 'ascii');
  head.writeUInt32BE(body.length + 8, 4);
  return Buffer.concat([head, body]);
}

function ico(pngBySize, sizes) {
  const head = Buffer.alloc(6);
  head.writeUInt16LE(1, 2);
  head.writeUInt16LE(sizes.length, 4);
  let offset = 6 + 16 * sizes.length;
  const entries = sizes.map((px) => {
    const e = Buffer.alloc(16);
    e.writeUInt8(px === 256 ? 0 : px, 0);
    e.writeUInt8(px === 256 ? 0 : px, 1);
    e.writeUInt16LE(1, 4);
    e.writeUInt16LE(32, 6);
    e.writeUInt32LE(pngBySize[px].length, 8);
    e.writeUInt32LE(offset, 12);
    offset += pngBySize[px].length;
    return e;
  });
  return Buffer.concat([head, ...entries, ...sizes.map((px) => pngBySize[px])]);
}

async function main() {
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: 1 });
  const png = async (shape, px, opaque = false) => {
    await page.setViewportSize({ width: Math.ceil(px), height: Math.ceil(px) });
    await page.setContent(`<body style="margin:0;background:${opaque ? WATER[1] : 'transparent'}">${svg(shape, px)}`);
    return page.screenshot({ omitBackground: !opaque, clip: { x: 0, y: 0, width: px, height: px } });
  };

  const preview = process.argv.indexOf('--preview');
  if (preview > 0) {
    const cell = (shape, px, bg) => `<div style="background:${bg};padding:18px;display:flex;align-items:flex-end;gap:18px">${[512, 256, 128, 64, 48, 32, 24, 16].map((p, i) => svg(shape, p, shape + bg.slice(1) + i)).join('')}</div>`;
    await page.setViewportSize({ width: 1340, height: 800 });
    await page.setContent(`<body style="margin:0">${cell('mac', 0, '#d9d6cc')}${cell('mac', 0, '#232528')}${cell('tile', 0, '#d9d6cc')}${cell('tile', 0, '#232528')}`);
    await page.screenshot({ path: process.argv[preview + 1], fullPage: true });
    await browser.close();
    return;
  }

  const write = (file, buf) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, buf); };

  // macOS
  const mac = {};
  for (const px of [16, 32, 64, 128, 256, 512, 1024]) mac[px] = await png('mac', px);
  write(path.join(ICONS, 'icon.icns'), icns(mac));
  write(path.join(TAURI, 'app-icon.png'), mac[1024]);

  // Windows
  const tile = {};
  const icoSizes = [32, 16, 24, 48, 64, 256];
  for (const px of [16, 24, 32, 48, 64, 128, 256, 512]) tile[px] = await png('tile', px);
  write(path.join(ICONS, 'icon.ico'), ico(tile, icoSizes));

  // Linux, and the PNGs Tauri reads for window icons
  write(path.join(ICONS, '32x32.png'), tile[32]);
  write(path.join(ICONS, '64x64.png'), tile[64]);
  write(path.join(ICONS, '128x128.png'), tile[128]);
  write(path.join(ICONS, '128x128@2x.png'), tile[256]);
  write(path.join(ICONS, 'icon.png'), tile[512]);

  // Windows Store tiles
  for (const px of [30, 44, 71, 89, 107, 142, 150, 284, 310]) write(path.join(ICONS, `Square${px}x${px}Logo.png`), await png('tile', px));
  write(path.join(ICONS, 'StoreLogo.png'), await png('tile', 50));

  // iOS: square and opaque, the system rounds it
  const ios = [['20x20@1x', 20], ['20x20@2x', 40], ['20x20@2x-1', 40], ['20x20@3x', 60], ['29x29@1x', 29], ['29x29@2x', 58], ['29x29@2x-1', 58], ['29x29@3x', 87],
    ['40x40@1x', 40], ['40x40@2x', 80], ['40x40@2x-1', 80], ['40x40@3x', 120], ['512@2x', 1024], ['60x60@2x', 120], ['60x60@3x', 180], ['76x76@1x', 76], ['76x76@2x', 152], ['83.5x83.5@2x', 167]];
  for (const [name, px] of ios) write(path.join(ICONS, 'ios', `AppIcon-${name}.png`), await png('square', px, true));

  // Android
  for (const [dpi, k] of [['mdpi', 1], ['hdpi', 1.5], ['xhdpi', 2], ['xxhdpi', 3], ['xxxhdpi', 4]]) {
    const dir = path.join(ICONS, 'android', `mipmap-${dpi}`);
    write(path.join(dir, 'ic_launcher.png'), await png('tile', 48 * k));
    write(path.join(dir, 'ic_launcher_round.png'), await png('round', 48 * k));
    write(path.join(dir, 'ic_launcher_foreground.png'), await png('foreground', 108 * k, true));
  }
  write(path.join(ICONS, 'android', 'values', 'ic_launcher_background.xml'),
    `<?xml version="1.0" encoding="utf-8"?>\n<resources>\n  <color name="ic_launcher_background">${WATER[1].toUpperCase()}</color>\n</resources>`);

  // The dev page's tab icon: the small drawing, in a plain rounded square.
  write(path.join(ROOT, 'apps', 'desktop', 'public', 'favicon.svg'),
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><clipPath id="f"><rect width="1024" height="1024" rx="230"/></clipPath><g clip-path="url(#f)">${art('small', 'f')}</g></svg>\n`);

  await browser.close();
}

main().catch((e) => { console.error(e); process.exit(1); });
