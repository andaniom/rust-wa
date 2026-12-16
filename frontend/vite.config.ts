import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';

const backendTarget = process.env.VITE_BACKEND_URL || 'http://127.0.0.1:3000';

const apiPrefixes = [
  '/health',
  '/app',
  '/devices',
  '/send',
  '/message',
  '/user',
  '/chat',
  '/chats',
  '/group',
  '/newsletter',
  '/webhooks',
  '/swagger-ui',
  '/openapi.json',
  '/mcp',
  '/metrics',
];

const proxy: Record<string, { target: string; changeOrigin: boolean; ws?: boolean }> = {};
for (const prefix of apiPrefixes) {
  proxy[prefix] = {
    target: backendTarget,
    changeOrigin: true,
  };
}
proxy['/ws'] = {
  target: backendTarget,
  changeOrigin: true,
  ws: true,
};

export default defineConfig({
  base: '/',
  plugins: [tailwindcss(), svelte()],
  server: {
    port: 5173,
    proxy,
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    sourcemap: false,
  },
});
