import { defineConfig, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import fs from 'node:fs';
import path from 'node:path';

const target = process.env.PLATEN_API ?? 'http://localhost:8480';

/**
 * Writes `third-party-licenses.txt` next to the bundle: name, version, license and license text
 * of every npm package whose code ends up in it (MIT and friends require shipping the notice).
 * The daemon (platend) embeds web/dist, so the notices travel with the binary.
 */
function thirdPartyLicenses(): Plugin {
  return {
    name: 'platen-third-party-licenses',
    apply: 'build',
    generateBundle(_opts, bundle) {
      const dirs = new Set<string>();
      for (const chunk of Object.values(bundle)) {
        if (chunk.type !== 'chunk') continue;
        for (const id of Object.keys(chunk.modules)) {
          const m = id.replace(/\\/g, '/').match(/^(.*\/node_modules\/(?:@[^/]+\/)?[^/]+)\//);
          if (m) dirs.add(m[1]);
          // helpers vite injects itself (module preload polyfill, preload helper)
          else if (id.startsWith('\0vite/')) dirs.add(path.resolve('node_modules/vite'));
        }
      }
      const parts = [...dirs].sort().map((dir) => {
        const pkg = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
        const file = fs.readdirSync(dir).find((f) => /^(licen[cs]e|copying)(\.|$)/i.test(f));
        let text = file ? fs.readFileSync(path.join(dir, file), 'utf8').trim() : `License: ${pkg.license}`;
        // vite's LICENSE.md continues with the licenses of its own build-time dependencies,
        // which are not in the bundle: keep only the first section
        if (text.startsWith('# ')) text = text.split(/\n# /)[0].trim();
        return `${pkg.name} ${pkg.version} (${pkg.license})\n${'-'.repeat(60)}\n${text}\n`;
      });
      this.emitFile({
        type: 'asset',
        fileName: 'third-party-licenses.txt',
        source:
          'Third-party software bundled in the platen web UI\n' +
          '=================================================\n\n' +
          parts.join('\n'),
      });
    },
  };
}

export default defineConfig({
  plugins: [svelte(), thirdPartyLicenses()],
  build: { outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 600 },
  server: {
    port: 5173,
    proxy: {
      '/api': { target, changeOrigin: true },
      '/files': { target, changeOrigin: true },
    },
  },
  preview: {
    proxy: {
      '/api': { target, changeOrigin: true },
      '/files': { target, changeOrigin: true },
    },
  },
});
