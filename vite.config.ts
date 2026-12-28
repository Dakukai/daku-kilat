import { defineConfig } from "vite";

export default defineConfig({
  clearScreen: false,
  server: {
    // Harus sama dengan devUrl di src-tauri/tauri.conf.json.
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
});
