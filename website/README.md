# Swoopdl website

The website uses static HTML, CSS, and JavaScript. Its builder requires Python 3.11 or later and only the Python standard library. No GitHub connection, token, package installation, or network access is required to build it.

From the repository root:

```powershell
python tools/website/build.py --serve
```

Open **http://127.0.0.1:8765/**. Build output is written to `target/site`. To use another port, add `--port 8766`. Run the command again after editing source files to rebuild the website.

To reproduce GitHub project hosting, run `python tools/website/build.py --serve --base-path /swoopdl`
and open **http://127.0.0.1:8765/swoopdl/**. Assets, navigation, and language catalogs follow that
prefix. The production workflow builds at the root of `https://sdl.isubroto.com.bd`.

```powershell
python -m unittest discover -s tools/website -p test_build.py -v
node --check website/main.js
```

## Source layout

- `index.html`, `download.html`, and `404.html`: page templates.
- `partials/`: shared navigation, footer, and the social artwork source.
- `styles.css` and `main.js`: shared visual styles and interactions.
- `assets/`: approved Swoopdl artwork and original website assets.
- `vendor/plus-jakarta-sans/`: local variable font and its license.
- `site.json`: optional deployment and release configuration.
- `tools/website/content.py`: curated feature, help, FAQ, and information pages.

The homepage and theme gallery use Windows captures of the Swoopdl desktop app with sample downloads. To refresh them, capture the themes from **View → Theme** using `tools/lab/docs-shots.ps1` with `-Show <name>=theme:<id>+@main`. Repeat with `-Dark` and replace the corresponding WebP files in `website/assets/themes/`.

## Configure a real release

The Pages workflow uses `--github-release` to load the latest stable release and link to uploaded
installers. Configure the custom domain under the repository's **Settings → Pages** and point
`sdl.isubroto.com.bd` to `isubroto.github.io` with a DNS CNAME.

Local builds use the verified release links in `website/site.json`. The same links serve as a
fallback when GitHub release metadata is unavailable. Update this snapshot when publishing a
new release. Run `python tools/website/build.py --github-release` to preview the latest metadata.
The builder accepts an optional `GH_TOKEN` and always links to the GitHub release archive.
It highlights an available package when the browser exposes a compatible desktop platform and
architecture. Visitors choose when to download.

Each optional release asset is keyed by `windows`, `linux`, or `macos` and has an absolute HTTPS `url` and a `label`. Include `size` in bytes and `sha256` from the published release. Additional formats use the same fields under `alternatives`. A nonempty asset list requires `release.version`. Set `release.checksums_url` to link to the published checksum manifest. Set `winget_id` to show a catalog lookup on the Windows card. Set `site_url` to an HTTPS origin without a path to enable canonical URLs, social metadata, a sitemap, and CNAME output. `repository` links to the source repository. The builder validates the configuration before replacing existing output.

Only the builder's asset allowlist is published. Retired website content and assets are backed up locally under `target/website-redesign-backup`; those files are not shipped. Themes, languages, status, contribution information, and help guides have dedicated pages. Retired comparison URLs redirect to useful current destinations.

## Languages

The language directory and searchable picker use the application's 86-language list in `i18n/languages.tsv`. Language choice is remembered locally and preserved in page links with `?lang=<code>`. Arabic, Persian, Hebrew, Urdu, and Uyghur use right-to-left layout. Switching languages requires JavaScript; English reading and navigation remain available without it.

The builder compiles local catalogs from `website/locales/`, exact matching existing site translations, and matching application UI translations. It never calls a translation service. The runtime loads only local JSON files. Text that lacks a translation remains explicitly marked as English, with a notice on the page. Translation coverage varies by language; the generated `locales/index.json` reports exact coverage. Translations should be reviewed by native speakers before publication.

Edit `website/locales/<code>.json` using the `translations` map. Keys are exact English source segments. Preserve `<gN>`, `</gN>`, and `<xN/>` placeholders, technical names, and filenames. The build validates placeholders and excludes obsolete branding. License explanations can be translated; the complete GPL license remains available unchanged in English.

The site includes no analytics. Theme preference stays in browser local storage.
