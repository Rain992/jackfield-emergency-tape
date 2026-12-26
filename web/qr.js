"use strict";
// Draws a QR code, for setting up an authenticator app. Made here because the page may load nothing from
// the internet, and the secret in it must never be sent anywhere. Bytes only, up to 230 of them (version 1
// to 9, error correction L), following ISO/IEC 18004.
//
// The steps, in the order they are done below: turn the text into bytes, add check bytes, draw the fixed
// patterns, fill in the bytes, choose a mask, and make an SVG of it. A 1 is a dark square and a 0 a light one.
// The numbers in it are from the standard. Nothing here needs changing unless the text gets longer than 230.
function qr(text) {
  // One row for each version: bytes of data, check bytes in a block, and how many blocks
  const data = [...new TextEncoder().encode(text)],
    V = [
      [19, 7, 1],
      [34, 10, 1],
      [55, 15, 1],
      [80, 20, 1],
      [108, 26, 1],
      [136, 18, 2],
      [156, 20, 2],
      [194, 24, 2],
      [232, 30, 2],
    ];
  // The smallest version with room. `n` is how many squares there are along each side.
  const v = V.findIndex((x) => data.length + 2 <= x[0]) + 1;
  if (!v) throw new Error("Too long for a QR code");
  const [room, ec, blocks] = V[v - 1],
    n = v * 4 + 17;
  // The bytes: a heading (0100 means bytes, and then how many), the text, and then filling
  let bits =
    "0100" +
    data.length.toString(2).padStart(8, "0") +
    data.map((b) => b.toString(2).padStart(8, "0")).join("");
  bits += "0".repeat(Math.min(4, room * 8 - bits.length));
  bits += "0".repeat(-bits.length & 7);
  const bytes = bits.match(/.{8}/g).map((b) => parseInt(b, 2));
  for (let f = 0xec; bytes.length < room; f ^= 0xec ^ 0x11) bytes.push(f);
  // Check bytes (Reed-Solomon), so that a camera can read it with some of it missing. `mul` multiplies in the
  // field of 256 numbers that the standard uses.
  const mul = (a, b) => {
    let r = 0;
    for (; b; b >>= 1) {
      if (b & 1) r ^= a;
      a = (a << 1) ^ (a & 128 ? 0x11d : 0);
    }
    return r;
  };
  let gen = [1],
    root = 1;
  for (let i = 0; i < ec; i++) {
    const g = [...gen, 0];
    gen.forEach((c, k) => (g[k + 1] ^= mul(c, root)));
    gen = g;
    root = mul(root, 2);
  }
  // Longer codes are cut into blocks, each with its own check bytes. The last `long` blocks have one byte more.
  const size = Math.floor(room / blocks),
    long = room % blocks,
    D = [],
    E = [];
  let at = 0;
  for (let b = 0; b < blocks; b++) {
    const d = bytes.slice(at, (at += size + (b >= blocks - long ? 1 : 0))),
      r = [...d, ...Array(ec).fill(0)];
    for (let i = 0; i < d.length; i++) {
      const f = r[i];
      gen.forEach((g, k) => (r[i + k] ^= mul(g, f)));
    }
    D.push(d);
    E.push(r.slice(d.length));
  }
  // The blocks are mixed, so that a dirty mark damages a little of each and not all of one
  const out = [];
  for (let i = 0; i <= size; i++) for (const d of D) if (i < d.length) out.push(d[i]);
  for (let i = 0; i < ec; i++) for (const e of E) out.push(e[i]);
  // The fixed patterns. A square that is still null has not been used. First the three big corner squares.
  const m = Array.from({ length: n }, () => Array(n).fill(null)),
    put = (y, x, c) => {
      if (y >= 0 && x >= 0 && y < n && x < n) m[y][x] = c;
    };
  for (const [y, x] of [
    [3, 3],
    [3, n - 4],
    [n - 4, 3],
  ])
    for (let i = -4; i <= 4; i++)
      for (let j = -4; j <= 4; j++) {
        const d = Math.max(Math.abs(i), Math.abs(j));
        put(y + i, x + j, d !== 2 && d !== 4 ? 1 : 0);
      }
  // The two dotted lines between them, and the small squares that larger versions have
  for (let i = 8; i < n - 8; i++) m[6][i] = m[i][6] = i % 2 ? 0 : 1;
  const P = v === 1 ? [] : v < 7 ? [6, n - 7] : [6, (n - 1) / 2, n - 7];
  for (const y of P)
    for (const x of P)
      if (!((y === 6 && x === 6) || (y === 6 && x === n - 7) || (y === n - 7 && x === 6)))
        for (let i = -2; i <= 2; i++)
          for (let j = -2; j <= 2; j++) m[y + i][x + j] = Math.max(Math.abs(i), Math.abs(j)) !== 1 ? 1 : 0;
  // Protects a small number with check bits of its own (a BCH code)
  const code = (d, g, len, k) => {
    let r = d << len;
    for (let i = k - 1; i >= 0; i--) if ((r >> (i + len)) & 1) r ^= g << i;
    return (d << len) | r;
  };
  // Which mask is used, written twice beside the corner squares
  const format = (k) => {
    const f = code((1 << 3) | k, 0x537, 10, 5) ^ 0x5412,
      b = (i) => (f >> i) & 1; // 1 = level L
    for (let i = 0; i < 6; i++) m[i][8] = b(i);
    m[7][8] = b(6);
    m[8][8] = b(7);
    m[8][7] = b(8);
    for (let i = 9; i < 15; i++) m[8][14 - i] = b(i);
    for (let i = 0; i < 8; i++) m[8][n - 1 - i] = b(i);
    for (let i = 8; i < 15; i++) m[n - 15 + i][8] = b(i);
    m[n - 8][8] = 1;
  };
  format(0);
  // Versions 7 and up also say which version they are
  if (v > 6) {
    const f = code(v, 0x1f25, 12, 6);
    for (let i = 0; i < 18; i++) {
      const y = Math.floor(i / 3),
        x = n - 11 + (i % 3);
      m[y][x] = m[x][y] = (f >> i) & 1;
    }
  }
  // The bytes, in a zigzag from the bottom right, two columns at a time, going round what is fixed
  const free = m.map((r) => r.map((c) => c === null));
  let k = 0;
  for (let r = n - 1; r > 0; r -= 2) {
    if (r === 6) r = 5;
    for (let i = 0; i < n; i++)
      for (const x of [r, r - 1]) {
        const y = ((r + 1) & 2) === 0 ? n - 1 - i : i;
        if (free[y][x]) {
          m[y][x] = k < out.length * 8 ? (out[k >> 3] >> (7 - (k & 7))) & 1 : 0;
          k++;
        }
      }
  }
  // A mask turns some squares over, so that there are no large patches of one colour. All eight are tried, and
  // the one that is easiest for a camera to read is kept.
  const M = [
    (y, x) => (y + x) % 2,
    (y, x) => y % 2,
    (y, x) => x % 3,
    (y, x) => (y + x) % 3,
    (y, x) => (Math.floor(y / 2) + Math.floor(x / 3)) % 2,
    (y, x) => ((y * x) % 2) + ((y * x) % 3),
    (y, x) => (((y * x) % 2) + ((y * x) % 3)) % 2,
    (y, x) => (((y + x) % 2) + ((y * x) % 3)) % 2,
  ];
  const flip = (k) => {
    for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (free[y][x] && M[k](y, x) === 0) m[y][x] ^= 1;
    format(k);
  };
  // How hard it is to read: long lines, solid blocks, shapes like a corner square, and too much of one colour
  const score = () => {
    let s = 0,
      dark = 0;
    for (let y = 0; y < n; y++) {
      let a = "",
        b = "";
      for (let x = 0; x < n; x++) {
        a += m[y][x];
        b += m[x][y];
        dark += m[y][x];
        if (y && x && m[y][x] === m[y - 1][x] && m[y][x] === m[y][x - 1] && m[y][x] === m[y - 1][x - 1])
          s += 3;
      }
      for (const l of [a, b]) {
        for (const r of l.match(/0{5,}|1{5,}/g) || []) s += r.length - 2;
        s += 40 * ((l.match(/(?=10111010000)/g) || []).length + (l.match(/(?=00001011101)/g) || []).length);
      }
    }
    return s + 10 * Math.floor(Math.abs(dark * 20 - n * n * 10) / (n * n));
  };
  let best = 0,
    low = 1 / 0;
  for (let i = 0; i < 8; i++) {
    flip(i);
    const s = score();
    if (s < low) {
      low = s;
      best = i;
    }
    flip(i);
  }
  flip(best);
  // One small square for each dark one, with the clear edge of four that the standard asks for
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg"),
    p = document.createElementNS("http://www.w3.org/2000/svg", "path");
  let d = "";
  m.forEach((r, y) =>
    r.forEach((c, x) => {
      if (c) d += `M${x + 4} ${y + 4}h1v1h-1z`;
    }),
  );
  svg.setAttribute("viewBox", `0 0 ${n + 8} ${n + 8}`);
  svg.setAttribute("shape-rendering", "crispEdges");
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", "QR code for an authenticator app");
  p.setAttribute("d", d);
  p.setAttribute("fill", "#000");
  svg.append(p);
  return svg;
}
