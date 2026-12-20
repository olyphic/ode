import { unified } from '@astrojs/markdown-remark';
import { defineConfig } from 'astro/config';
import { basePath } from './src/docs/guides.mjs';
import { remarkGuideLinks } from './src/docs/remark-guide-links.mjs';

export default defineConfig({
  site: 'https://olyphic.github.io',
  base: basePath,
  output: 'static',
  trailingSlash: 'always',
  markdown: { processor: unified({ remarkPlugins: [remarkGuideLinks] }) },
});
