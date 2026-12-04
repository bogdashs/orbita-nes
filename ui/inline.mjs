import fs from "node:fs";
import path from "node:path";

const dist = path.resolve("dist");
const indexPath = path.join(dist, "index.html");
let html = fs.readFileSync(indexPath, "utf8");

html = html.replace(/<script[^>]*src="([^"]+)"[^>]*><\/script>/g, (_, src) => {
  const file = path.join(dist, src.replace(/^\.\//, ""));
  const js = fs.readFileSync(file, "utf8").replace(/<\/script/gi, "<\\/script");
  return `<script type="module">${js}</script>`;
});

html = html.replace(/<link[^>]*rel="stylesheet"[^>]*>/g, (tag) => {
  const match = tag.match(/href="([^"]+)"/);
  if (!match) return tag;
  const file = path.join(dist, match[1].replace(/^\.\//, ""));
  const css = fs.readFileSync(file, "utf8");
  return `<style>${css}</style>`;
});

fs.writeFileSync(indexPath, html);
console.log(`inline: ${indexPath} (${(html.length / 1024).toFixed(1)} KiB)`);
