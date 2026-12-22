import { mkdirSync, copyFileSync } from "node:fs";
const dest = "../src-tauri/icons/";
mkdirSync(dest, { recursive: true });
copyFileSync("public/oneup.svg", dest + "oneup.svg");
for (const file of [
  "32x32.png",
  "128x128.png",
  "128x128@2x.png",
  "icon.png",
  "icon.ico",
]) {
  copyFileSync("../target/generated-icons/" + file, dest + file);
}
