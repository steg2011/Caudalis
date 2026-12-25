import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// `npx vite` serves the sources, with everything else from a running `just demo`.
const demo = "http://127.0.0.1:8080";

export default defineConfig({
  plugins: [react()],
  worker: { format: "es" },
  build: { chunkSizeWarningLimit: 2_000 },
  server: { proxy: { "/v1": demo, "/demo": demo, "/map.geojson": demo } },
});
