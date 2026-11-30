import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// 127.0.0.1 (not "localhost") so the Windows WebView reaches it via WSL2 localhost forwarding.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { host: "127.0.0.1", port: 5173, strictPort: true },
  test: { environment: "node" },
});
