import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// No SSR, no runtime: the Rust server serves this build and inlines the first
// page's data as a data attribute on #app. Vite fingerprints every asset, which
// is what lets axum mark them immutable for a year.
export default defineConfig({
  plugins: [svelte()],
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022',
  },
});
