# Ode website

Use Node 24, then run these commands from the repository root.

```sh
npm --prefix site ci
npm --prefix site run dev
npm --prefix site run build
npm --prefix site run preview
```

Open the preview at `/ode/`. Astro writes the static files to `site/dist`.
The site renders the reader guides directly from `docs/guides/`. Edit that
Markdown to update both GitHub and Pages. The docs navigation and published
routes are in `site/src/docs/guides.mjs`. Links between published guides stay on
the site. References to files outside the published guides open on GitHub.

The Website workflow deploys to `https://olyphic.github.io/ode/`. Set the
repository's Pages source to GitHub Actions and dispatch **Website** from
`main` for the first deployment. Later changes to the site trigger the same
workflow. The repository needs Actions enabled to use this deployment path.
