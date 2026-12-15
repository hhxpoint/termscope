// Generates TermScope's pixel-art icons (PNG + multi-size ICO) with zero
// dependencies, so the repository stays reproducible without binary blobs
// checked in by hand. Run: node scripts/gen-icons.mjs
import { deflateSync } from 'node:zlib';
import { writeFileSync, mkdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const outDir = join(root, 'src-tauri', 'icons');
mkdirSync(outDir, { recursive: true });

// ---- tiny PNG encoder -------------------------------------------------------
function crc32(buffer) {
  let crc = 0xffffffff;
  for (let n = 0; n < buffer.length; n++) {
    let c = (crc ^ buffer[n]) & 0xff;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    crc = (crc >>> 8) ^ c;
  }
  return (crc ^ 0xffffffff) >>> 0;
}
function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const tag = Buffer.from(type, 'ascii');
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([tag, data])), 0);
  return Buffer.concat([len, tag, data, crc]);
}
function encodePng(width, height, rgba) {
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  const stride = width * 4 + 1;
  const raw = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y++) {
    raw[y * stride] = 0; // filter: none
    rgba.copy(raw, y * stride + 1, y * width * 4, (y + 1) * width * 4);
  }
  const idat = deflateSync(raw, { level: 9 });
  return Buffer.concat([
    signature,
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', idat),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

// ---- 16x16 pixel-art design -------------------------------------------------
const GRID = 16;
const COLORS = {
  bgTop: [14, 23, 38],
  bgBottom: [8, 13, 23],
  border: [30, 51, 78],
  chevron: [45, 212, 191],
  cursor: [251, 191, 36],
  status: [52, 211, 153],
};
const chevronPixels = [
  [3, 4], [4, 5], [5, 6], [6, 7], [7, 8],
  [3, 11], [4, 10], [5, 9], [6, 8], [7, 8],
];
const cursorPixels = [[9, 11], [10, 11], [11, 11], [12, 11]];
const statusPixels = [[12, 4], [13, 4], [12, 5], [13, 5]];

function logicalPixel(x, y) {
  const corner =
    (x <= 0 || x >= GRID - 1) && (y <= 0 || y >= GRID - 1);
  if (corner) return null; // transparent rounded corner
  const isEdge = x === 0 || x === GRID - 1 || y === 0 || y === GRID - 1;
  if (isEdge) return COLORS.border;
  for (const [px, py] of chevronPixels) if (px === x && py === y) return COLORS.chevron;
  for (const [px, py] of cursorPixels) if (px === x && py === y) return COLORS.cursor;
  for (const [px, py] of statusPixels) if (px === x && py === y) return COLORS.status;
  const t = y / (GRID - 1);
  return [
    Math.round(COLORS.bgTop[0] + (COLORS.bgBottom[0] - COLORS.bgTop[0]) * t),
    Math.round(COLORS.bgTop[1] + (COLORS.bgBottom[1] - COLORS.bgTop[1]) * t),
    Math.round(COLORS.bgTop[2] + (COLORS.bgBottom[2] - COLORS.bgTop[2]) * t),
  ];
}

function renderIcon(size) {
  const rgba = Buffer.alloc(size * size * 4);
  const scale = size / GRID;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const color = logicalPixel(Math.floor(x / scale), Math.floor(y / scale));
      const offset = (y * size + x) * 4;
      if (color) {
        rgba[offset] = color[0];
        rgba[offset + 1] = color[1];
        rgba[offset + 2] = color[2];
        rgba[offset + 3] = 255;
      }
    }
  }
  return rgba;
}

function pngAt(size) {
  return encodePng(size, size, renderIcon(size));
}

function writePng(name, size) {
  writeFileSync(join(outDir, name), pngAt(size));
}

writePng('icon.png', 256);
writePng('128x128.png', 128);
writePng('128x128@2x.png', 256);
writePng('32x32.png', 32);
writePng('Square30x30Logo.png', 32);
writePng('Square44x44Logo.png', 48);
writePng('Square71x71Logo.png', 64);
writePng('Square89x89Logo.png', 96);
writePng('Square107x107Logo.png', 128);
writePng('Square142x142Logo.png', 144);
writePng('Square150x150Logo.png', 160);
writePng('Square284x284Logo.png', 256);
writePng('Square310x310Logo.png', 256);
writePng('StoreLogo.png', 64);

// ---- multi-size ICO (PNG-compressed entries, supported since Vista) --------
const icoSizes = [16, 32, 48, 64, 128, 256];
const payloads = icoSizes.map((size) => pngAt(size));
const header = Buffer.alloc(6);
header.writeUInt16LE(0, 0); // reserved
header.writeUInt16LE(1, 2); // type: icon
header.writeUInt16LE(icoSizes.length, 4);
const entries = [];
let offset = 6 + 16 * icoSizes.length;
icoSizes.forEach((size, index) => {
  const entry = Buffer.alloc(16);
  entry[0] = size === 256 ? 0 : size;
  entry[1] = size === 256 ? 0 : size;
  entry[2] = 0; // palette
  entry[3] = 0; // reserved
  entry.writeUInt16LE(1, 4); // planes
  entry.writeUInt16LE(32, 6); // bit depth
  entry.writeUInt32LE(payloads[index].length, 8);
  entry.writeUInt32LE(offset, 12);
  offset += payloads[index].length;
  entries.push(entry);
});
writeFileSync(join(outDir, 'icon.ico'), Buffer.concat([header, ...entries, ...payloads]));

console.log(`icons written to ${outDir}: ${icoSizes.join('/')}px ico + PNG variants`);
