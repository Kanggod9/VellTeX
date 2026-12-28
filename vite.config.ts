import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri expects a fixed port and no screen clearing.
export default defineConfig({
  plugins: [
    react(),
    {
      name: "pdfjs-cmaps",
      apply: "build",
      async buildStart() {
        // PDF.js requests packed maps by their original names. Keep them out
        // of the JS bundle and include Adobe's distribution notice with them.
        const license = await this.resolve("pdfjs-dist/cmaps/LICENSE");
        if (!license) this.error("Missing PDF.js CMaps");
        const dir = license.id.slice(0, -"LICENSE".length);
        for (const name of await this.fs.readdir(dir)) {
          if (name !== "LICENSE" && !name.endsWith(".bcmap")) continue;
          this.emitFile({ type: "asset", fileName: "pdf-cmaps/" + name, source: await this.fs.readFile(dir + name) });
        }
      },
    },
  ],
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**", "**/texlive/**", "**/bench/**"] } },
  envPrefix: ["VITE_", "TAURI_ENV_*"],
  build: {
    target: "es2022",
    sourcemap: false,
    chunkSizeWarningLimit: 4000,
  },
  optimizeDeps: { exclude: ["pdfjs-dist"] },
});
