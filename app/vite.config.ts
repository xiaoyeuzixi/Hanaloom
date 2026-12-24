import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

const product = JSON.parse(
  readFileSync(new URL("./src-tauri/tauri.conf.json", import.meta.url), "utf8"),
);

export default defineConfig({
  root: fileURLToPath(new URL(".", import.meta.url)),
  plugins: [react()],
  define: {
    __MACOS__: JSON.stringify(process.platform === "darwin"),
    __APP_NAME__: JSON.stringify(product.productName),
    __APP_VERSION__: JSON.stringify(product.version),
    __APP_RELEASE_NOTES__: JSON.stringify(process.env.HANALOOM_BUNDLED_NOTES ?? ""),
  },
  clearScreen: false,
  server: { host: "127.0.0.1", port: 1420, strictPort: true },
  build: { target: "es2022", outDir: "dist", emptyOutDir: true },
});
