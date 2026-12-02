# YTDugem website

The landing page published at <https://tazakin.github.io/YTDugem/>. Plain HTML, CSS and JavaScript, no build tools.

- `index.html`, `styles.css`, `main.js`: the page.
- `build.sh`: copies the page plus the icon and screenshots from `assets/` and `docs/images/` into a deployable folder.

Preview locally from the repository root:

```sh
bash website/build.sh _site
python -m http.server -d _site 8000
```

`.github/workflows/pages.yml` runs the same script and deploys to GitHub Pages whenever `website/`, `docs/images/` or `assets/icon.png` change on `main`.
