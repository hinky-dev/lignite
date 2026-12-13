import { defineConfig } from 'vite';
import solid from 'vite-plugin-solid';

// `npm run dev` serves the console and forwards API calls to a local daemon
// (for example `lignite daemon --demo`), which uses a self-signed certificate.
export default defineConfig({
  plugins: [solid()],
  build: { chunkSizeWarningLimit: 900 },
  server: {
    proxy: {
      '/api': { target: 'https://127.0.0.1:8443', secure: false, changeOrigin: true },
    },
  },
});
