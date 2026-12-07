// The landing builds into ../site, which kuzyo pulls from main and serves as is (CI commits the build, see
// .github/workflows/site.yml). The tunnel routes only /, *.html and assets/ to it, so Astro's bundles go in
// assets/ too, and pages are files (privacy.html), not folders.
import { defineConfig } from 'astro/config'

export default defineConfig({
  site: 'https://commutator.freethinkel.dev',
  outDir: '../site',
  build: { assets: 'assets', format: 'file' },
})
