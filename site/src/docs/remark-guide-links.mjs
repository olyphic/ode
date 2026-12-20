import { resolve, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { basePath, guides, repository } from './guides.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const guideDirectory = resolve(root, 'docs/guides');
const routes = new Map([
  ['README.md', `${basePath}/docs/`],
  ...guides.map(({ file, slug }) => [file, `${basePath}/docs/${slug}/`]),
]);

export function remarkGuideLinks() {
  return (tree, file) => {
    if (!file.path || !file.path.startsWith(guideDirectory + sep)) return;

    function rewrite(node) {
      if (['link', 'definition', 'image'].includes(node.type) && node.url) {
        const url = node.url;
        if (!/^(?:[a-z][a-z\d+.-]*:|\/|#)/i.test(url)) {
          const marker = url.search(/[?#]/);
          const target = marker === -1 ? url : url.slice(0, marker);
          const suffix = marker === -1 ? '' : url.slice(marker);
          const path = resolve(guideDirectory, decodeURI(target));
          const route = routes.get(relative(guideDirectory, path));
          if (route && node.type !== 'image') {
            node.url = route + suffix;
          } else {
            const repoPath = relative(root, path);
            if (repoPath === '..' || repoPath.startsWith('..' + sep)) {
              throw new Error(`Guide link leaves repository: ${url}`);
            }
            const encoded = repoPath.split(sep).map(encodeURIComponent).join('/');
            const origin = node.type === 'image'
              ? 'https://raw.githubusercontent.com/olyphic/ode/main'
              : repository + '/blob/main';
            node.url = `${origin}/${encoded}${suffix}`;
          }
        }
      }
      for (const child of node.children ?? []) rewrite(child);
    }
    rewrite(tree);
  };
}
