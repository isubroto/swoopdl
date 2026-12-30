"""Integration checks for the public website and its release configuration."""
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from html.parser import HTMLParser
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[2]


class References(HTMLParser):
    def __init__(self):
        super().__init__()
        self.urls = []

    def handle_starttag(self, tag, attrs):
        self.urls.extend(value for key, value in attrs if key in ('src', 'href') and value)


class WebsiteBuildTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location('website_builder', ROOT / 'tools/website/build.py')
        cls.builder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.builder)

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.output = Path(self.temp.name) / 'site'

    def test_unfinished_download_instructions_are_published_and_translated(self):
        self.builder.build(self.output)
        from content import UNFINISHED_DOWNLOAD_PREVIEW, TRANSFER_OPTIONS
        title, steps = UNFINISHED_DOWNLOAD_PREVIEW
        guide = (self.output / 'help/connections-and-speed.html').read_text('utf-8')
        self.assertIn('compatibility export writes unencrypted packages', guide)
        self.assertIn('Only verified pieces transfer', guide)
        for page in ('news.html', 'help/connections-and-speed.html'):
            html = (self.output / page).read_text('utf-8')
            self.assertIn(title, html)
            self.assertIn('.sdlpart', html)
            self.assertIn('Tasks → Import → Unfinished download', html)
        for code in ('bn', 'ar', 'fr'):
            catalog = json.loads((self.output / 'locales' / f'{code}.json').read_text('utf-8'))
            self.assertIn(title, catalog['translations'])
            self.assertIn('.sdlpart', catalog['translations'][steps])
            self.assertIn(TRANSFER_OPTIONS[0], catalog['translations'])
            self.assertIn('.sdlpart', catalog['translations'][TRANSFER_OPTIONS[1]])

    def test_offline_build_links_to_latest_release(self):
        self.builder.build(self.output)
        download = (self.output / 'download.html').read_text('utf-8')
        self.assertIn('https://github.com/isubroto/swoopdl/releases/latest', download)
        self.assertNotIn('data-package', download)
        self.assertNotIn('Not published yet', download)
        self.assertEqual((self.output / 'CNAME').read_text().strip(), 'sdl.isubroto.com.bd')

    def test_latest_release_replaces_package_data_across_the_site(self):
        repository = 'https://github.com/isubroto/swoopdl'
        api_url = 'https://api.github.com/repos/isubroto/swoopdl/releases/latest'
        for version in ('2.3.4', '2.3.5'):
            with self.subTest(version=version):
                prefix = f'{repository}/releases/download/v{version}/'
                filename = f'Swoopdl-{version}-setup.exe'
                response = {'tag_name': 'v' + version, 'assets': [
                    {'name': filename, 'state': 'uploaded', 'browser_download_url': prefix + filename,
                     'size': 3 * 2**20, 'digest': 'sha256:' + 'a' * 64},
                    {'name': 'SHA256SUMS.txt', 'state': 'uploaded', 'browser_download_url': prefix + 'SHA256SUMS.txt'},
                ]}
                with patch.object(self.builder, 'urlopen', return_value=io.BytesIO(json.dumps(response).encode())) as request:
                    release = self.builder.github_release(repository)
                self.assertEqual(request.call_args.args[0].full_url, api_url)
                self.builder.build(self.output, {'repository': repository, 'release': release,
                                                 'winget_id': 'SubrotoSaha.sdl'})
                home = (self.output / 'index.html').read_text('utf-8')
                self.assertIn('data-download-for="windows"', home)
                self.assertIn(prefix + filename, home)
                self.assertIn('"softwareVersion": "' + version + '"', home)
                download = (self.output / 'download.html').read_text('utf-8')
                self.assertEqual(download.count('data-package'), 1)
                self.assertIn('3.0 MiB', download)
                self.assertIn('a' * 64, download)
                self.assertIn(prefix + 'SHA256SUMS.txt', download)
                self.assertIn('winget search --id SubrotoSaha.sdl --exact --source winget', download)
                for path in ('faq/index.html', 'help/getting-started.html', 'news.html', 'llms.txt'):
                    self.assertIn(version, (self.output / path).read_text('utf-8'), path)
        self.assertNotIn('2.3.4', home)

    def test_github_release_distinguishes_no_release_from_lookup_error(self):
        repository = 'https://github.com/isubroto/swoopdl'
        url = 'https://api.github.com/repos/isubroto/swoopdl/releases/latest'
        with patch.object(self.builder, 'urlopen', side_effect=HTTPError(url, 404, 'Not Found', {}, None)):
            self.assertEqual(self.builder.github_release(repository), {'version': '', 'assets': {}})
        with patch.object(self.builder, 'urlopen', side_effect=HTTPError(url, 403, 'Rate limited', {}, None)):
            with self.assertRaises(HTTPError):
                self.builder.github_release(repository)

    def test_generated_pages_have_no_inherited_branding_or_external_tracking(self):
        self.builder.build(self.output)
        forbidden = ('mister download', 'misterdownload', 'master download', 'mdm', 'statcounter',
                     'anefzaoui', 'ejoleppdfgjdndddcjoehopknmlglojp', '5.4×', 'caa200c')
        for file in self.output.rglob('*'):
            if file.suffix not in ('.html', '.css', '.js', '.json', '.xml', '.txt', '.svg'):
                continue
            text = file.read_text('utf-8').lower()
            for value in forbidden:
                self.assertNotIn(value, text, str(file))
        self.assertFalse((self.output / 'assets/screens').exists())

    def test_all_internal_links_and_images_exist(self):
        self.builder.build(self.output)
        for page in self.output.rglob('*.html'):
            parser = References()
            parser.feed(page.read_text('utf-8'))
            for url in parser.urls:
                parts = urlsplit(url)
                if parts.scheme or parts.netloc or not parts.path:
                    continue
                path = (self.output / unquote(parts.path).lstrip('/')) if parts.path.startswith('/') else page.parent / unquote(parts.path)
                if parts.path.endswith('/'):
                    path = path / 'index.html'
                self.assertTrue(path.exists(), f'{page.relative_to(self.output)}: {url}')

    def test_developer_manuals_publish_full_docs_and_cross_links(self):
        self.builder.build(self.output, base_path='/swoopdl')
        index = (self.output / 'developers/index.html').read_text('utf-8')
        help_index = (self.output / 'help/index.html').read_text('utf-8')
        for directory in (index, help_index):
            self.assertIn('class="container page-hero docs-directory"', directory)
            self.assertIn('data-directory-search', directory)
            self.assertEqual(directory.count('<section class="help-index-group"'), 4)
        self.assertIn('href="/swoopdl/contributing.html"', index)
        self.assertIn('href="/swoopdl/developers/architecture.html"', index)
        self.assertIn('href="/swoopdl/developers/website.html"', index)
        guide = (self.output / 'developers/themes.html').read_text('utf-8')
        self.assertIn('href="/swoopdl/developers/theme-reference.html"', guide)
        self.assertIn('href="#share-it"', guide)
        self.assertIn('id="share-it"', guide)
        self.assertIn('<pre dir="ltr" translate="no"><code>', guide)
        reference = (self.output / 'developers/theme-reference.html').read_text('utf-8')
        self.assertIn('<table><thead>', reference)
        self.assertIn('<th scope="col">', reference)
        self.assertIn('class="table-token">workspace-accent</code>', reference)
        self.assertIn('class="developer-table-hint" hidden', reference)
        self.assertIn('speed.plot-height</code>', reference)
        self.assertIn('workspace-accent</code>', reference)
        contributing = (self.output / 'contributing.html').read_text('utf-8')
        self.assertIn('cargo clippy --workspace --all-targets --locked -- -D warnings', contributing)
        getting_started = (self.output / 'help/getting-started.html').read_text('utf-8')
        for page in (contributing, getting_started):
            self.assertIn('class="container help-layout section-bottom"', page)
            self.assertIn('<article class="help-content">', page)
            self.assertIn('class="help-toc" aria-label="On this page"', page)
            self.assertIn('class="help-navigation" data-help-navigation', page)
        self.assertIn('aria-current="page">Build and contribute</a>', contributing)
        self.assertIn('href="/swoopdl/help/getting-started.html" aria-current="page"', getting_started)

    def test_project_pages_keep_assets_navigation_and_locales_under_the_base_path(self):
        import json
        self.builder.build(self.output, {'base_path': '/swoopdl/'})
        for page in self.output.rglob('*.html'):
            parser = References()
            parser.feed(page.read_text('utf-8'))
            for url in parser.urls:
                parts = urlsplit(url)
                if parts.scheme or parts.netloc or not parts.path:
                    continue
                self.assertTrue(parts.path.startswith('/swoopdl/'), f'{page.name}: {url}')
                path = self.output / unquote(parts.path.removeprefix('/swoopdl/'))
                if parts.path.endswith('/'):
                    path = path / 'index.html'
                self.assertTrue(path.exists(), f'{page.name}: {url}')
        css = (self.output / 'styles.css').read_text('utf-8')
        self.assertIn("url('/swoopdl/vendor/", css)
        self.assertIn("url('/swoopdl/assets/flow-art.svg')", css)
        runtime = (self.output / 'localize.js').read_text('utf-8')
        self.assertIn("fetch('/swoopdl/locales/index.json'", runtime)
        self.assertIn("fetch('/swoopdl/locales/'", runtime)
        self.assertIn("'/swoopdl/assets/icons.svg#'", (self.output / 'main.js').read_text('utf-8'))
        manifest = json.loads((self.output / 'site.webmanifest').read_text('utf-8'))
        self.assertEqual(manifest['start_url'], '/swoopdl/')
        self.assertEqual(manifest['icons'][0]['src'], '/swoopdl/assets/swoopdl.png')
        alias = (self.output / 'faq.html').read_text('utf-8')
        self.assertIn('url=/swoopdl/faq/', alias)
        self.assertIn('/swoopdl/features/', (self.output / 'llms.txt').read_text('utf-8'))

    def test_base_path_rejects_external_urls_and_traversal(self):
        for path in ('//example.test', 'https://example.test', '/../escape', '/a/../b', '/a?x=1', '/a#b', '/a\\b'):
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.builder.configuration({'base_path': path})

    def test_configured_release_and_site_metadata_use_only_configured_values(self):
        config = {'site_url': 'https://downloads.example.test', 'repository': '',
                  'release': {'version': '1.2.3', 'assets': {
                      'windows': {'url': 'https://downloads.example.test/Swoopdl-setup.exe', 'label': 'Windows installer'}
                  }}}
        self.builder.build(self.output, config)
        home = (self.output / 'index.html').read_text('utf-8')
        download = (self.output / 'download.html').read_text('utf-8')
        self.assertIn('https://downloads.example.test/', home)
        self.assertIn('https://downloads.example.test/Swoopdl-setup.exe', download)
        self.assertIn('1.2.3', download)
        self.assertIn('No public package is available for Linux yet', download)
        self.assertEqual((self.output / 'CNAME').read_text().strip(), 'downloads.example.test')

    def test_github_release_uses_only_uploaded_official_installers(self):
        repository = 'https://github.com/isubroto/swoopdl'
        tag = 'v1.2.3'
        prefix = f'{repository}/releases/download/{tag}/'
        release = {'tag_name': tag, 'assets': [
            {'name': 'Swoopdl-1.2.3-setup.exe', 'state': 'uploaded', 'size': 2**20,
             'digest': 'sha256:' + 'a' * 64,
             'browser_download_url': prefix + 'Swoopdl-1.2.3-setup.exe'},
            {'name': 'Swoopdl-1.2.3-linux-x86_64.AppImage', 'state': 'new',
             'browser_download_url': prefix + 'Swoopdl-1.2.3-linux-x86_64.AppImage'},
            {'name': 'Swoopdl-1.2.3-macos-arm64-experimental.dmg', 'state': 'uploaded',
             'browser_download_url': 'https://example.test/masquerading.dmg'},
        ]}
        packages = self.builder.release_packages(repository, release)
        self.assertEqual(packages['version'], '1.2.3')
        self.assertEqual(list(packages['assets']), ['windows'])
        self.assertIsNone(self.builder.release_packages(repository, {**release, 'prerelease': True}))
        self.assertIsNone(self.builder.release_packages(repository, {**release, 'draft': True}))
        page = self.builder.downloads({'repository': repository, 'release': packages})
        self.assertEqual(page.count('data-package'), 1)
        self.assertIn(prefix + 'Swoopdl-1.2.3-setup.exe', page)
        self.assertIn('1.0 MiB', page)
        self.assertIn('a' * 64, page)
        self.assertIn(repository + '/releases', page)

    def test_github_release_lists_uploaded_linux_formats_without_appimage(self):
        repository = 'https://github.com/isubroto/swoopdl'
        prefix = repository + '/releases/download/v1.2.3/Swoopdl-1.2.3-linux-x86_64.'
        release = {'tag_name': 'v1.2.3', 'assets': [
            {'name': f'Swoopdl-1.2.3-linux-x86_64.{extension}', 'state': 'uploaded',
             'browser_download_url': prefix + extension}
            for extension in ('deb', 'rpm', 'tar.gz')
        ]}
        packages = self.builder.release_packages(repository, release)
        linux = packages['assets']['linux']
        self.assertEqual(linux['url'], prefix + 'deb')
        self.assertEqual([asset['url'] for asset in linux['alternatives']],
                         [prefix + 'rpm', prefix + 'tar.gz'])

    def test_arm64_packages_have_their_own_cards_and_hero_links(self):
        repository = 'https://github.com/isubroto/swoopdl'
        prefix = repository + '/releases/download/v1.2.3/'
        release = {'tag_name': 'v1.2.3', 'assets': [
            {'name': f'Swoopdl-1.2.3-{suffix}', 'state': 'uploaded',
             'browser_download_url': f'{prefix}Swoopdl-1.2.3-{suffix}'}
            for suffix in ('setup.exe', 'x64.msi', 'windows-arm64-setup.exe', 'windows-arm64.msi', 'windows-arm64-portable.zip',
                           'windows-arm64.zip', 'linux-x86_64.AppImage', 'linux-aarch64.AppImage',
                           'linux-aarch64.deb', 'linux-aarch64.rpm', 'linux-aarch64.tar.gz')
        ]}
        packages = self.builder.release_packages(repository, release)
        config = self.builder.configuration({'repository': repository, 'release': packages})
        home = self.builder.hero_downloads(config)
        page = self.builder.downloads(config)
        for system, primary, alternatives in (
            ('windows', 'setup.exe', ('x64.msi',)),
            ('windows-arm64', 'windows-arm64-setup.exe', ('windows-arm64.msi', 'windows-arm64-portable.zip', 'windows-arm64.zip')),
            ('linux-arm64', 'linux-aarch64.AppImage', ('linux-aarch64.deb', 'linux-aarch64.rpm', 'linux-aarch64.tar.gz')),
        ):
            url = f'{prefix}Swoopdl-1.2.3-{primary}'
            self.assertIn(f'data-download-for="{system}" href="{url}"', home)
            card = page.split(f'id="{system}"', 1)[1].split('</article>', 1)[0]
            self.assertIn(f'data-package href="{url}"', card)
            for button in (home, card):
                self.assertIn('Recommended for this device', button.split(f'href="{url}"')[1].split('</a>')[0])
            for suffix in alternatives:
                self.assertIn(f'{prefix}Swoopdl-1.2.3-{suffix}', card)

    def test_release_status_is_consistent_across_pages_and_machine_readable_copy(self):
        config = {'repository': 'https://example.test/project', 'release': {
            'version': '1.2.3', 'assets': {'windows': {'url': 'https://example.test/setup.exe'}}}}
        self.builder.build(self.output, config)
        for name in ('index.html', 'faq/index.html', 'features/index.html',
                     'features/acceleration.html', 'help/getting-started.html', 'llms.txt'):
            text = (self.output / name).read_text('utf-8')
            self.assertNotIn('Public downloads coming later', text, name)
            self.assertNotIn('Public packages are not published', text, name)
            self.assertNotIn('no connected public repository', text, name)
            self.assertNotIn('Public packages are not available yet', text, name)
        self.assertIn('1.2.3', (self.output / 'index.html').read_text('utf-8'))

    def test_configured_site_has_a_local_social_preview(self):
        self.builder.build(self.output, {'site_url': 'https://example.test'})
        text = (self.output / 'index.html').read_text('utf-8')
        self.assertIn('property="og:image" content="https://example.test/assets/social.png"', text)
        self.assertTrue((self.output / 'assets/social.png').is_file())

    def test_unsafe_release_url_is_rejected(self):
        config = {'release': {'version': '1.0', 'assets': {'windows': {
            'url': 'javascript:alert(1)', 'label': 'Installer'}}}}
        with self.assertRaises(ValueError):
            self.builder.build(self.output, config)

    def test_stale_files_are_removed_on_rebuild(self):
        self.builder.build(self.output)
        (self.output / 'obsolete.html').write_text('Old content')
        self.builder.build(self.output)
        self.assertFalse((self.output / 'obsolete.html').exists())

    def test_assets_are_versioned_and_templates_are_fully_rendered(self):
        self.builder.build(self.output)
        home = (self.output / 'index.html').read_text('utf-8')
        self.assertTrue('/styles.css?v=' in home)
        self.assertTrue('/main.js?v=' in home)
        for page in self.output.rglob('*.html'):
            self.assertTrue('[[' not in page.read_text('utf-8'), str(page))

    def test_all_page_families_have_real_content_and_shared_artwork(self):
        self.builder.build(self.output)
        for name in ('themes.html', 'languages.html', 'news.html', 'contributing.html',
                     'help/guide-first-download.html', 'features/torrents.html'):
            text = (self.output / name).read_text('utf-8')
            self.assertTrue('http-equiv="refresh"' not in text, name)
            self.assertTrue('page-translations' in text, name)
            self.assertTrue('data-language-open' in text, name)
        self.assertTrue((self.output / 'assets/flow-art.svg').is_file())
        faq = (self.output / 'faq/index.html').read_text('utf-8')
        self.assertIn('Is Swoopdl free?', faq)
        self.assertNotIn('http-equiv="refresh"', faq)
        self.assertNotIn('content="noindex"', faq)
        help_index = (self.output / 'help/index.html').read_text('utf-8')
        self.assertNotIn('Project documentation', help_index)
        docs_alias = (self.output / 'help/FEATURE_GAPS.html').read_text('utf-8')
        self.assertIn('url=https://github.com/isubroto/swoopdl/blob/HEAD/docs/FEATURE_GAPS.md', docs_alias)
        sitemap = (self.output / 'sitemap.xml').read_text('utf-8')
        for alias in ('/faq.html', '/help/themes.html', '/help/languages.html', '/help/FEATURE_GAPS.html'):
            self.assertNotIn(alias, sitemap)

    def test_language_manifest_matches_app_and_includes_rtl_locales(self):
        import json
        self.builder.build(self.output)
        manifest = json.loads((self.output / 'locales/index.json').read_text('utf-8'))
        expected = {line.split('\t')[0] for line in (ROOT / 'i18n/languages.tsv').read_text('utf-8').splitlines() if line and not line.startswith('#')}
        self.assertEqual({item['code'] for item in manifest['languages']}, expected)
        self.assertEqual(next(item['dir'] for item in manifest['languages'] if item['code'] == 'ar'), 'rtl')
        self.assertEqual(next(item['dir'] for item in manifest['languages'] if item['code'] == 'he'), 'rtl')
        for code in expected - {'en'}:
            self.assertTrue((self.output / f'locales/{code}.json').is_file(), code)

    def test_primary_language_catalogs_cover_current_source(self):
        import json
        self.builder.build(self.output)
        manifest = json.loads((self.output / 'locales/index.json').read_text('utf-8'))
        for code in ('bn', 'ar', 'fr'):
            coverage = manifest['coverage'][code]
            self.assertGreaterEqual(coverage['translated'] / coverage['total'], .99, code)

    def test_primary_catalogs_cover_site_grabber_release_copy(self):
        import json
        from unittest.mock import patch

        with patch.object(self.builder, 'SOURCE_VERSION', '0.1.7'):
            self.builder.build(self.output)
        manifest = json.loads((self.output / 'locales/index.json').read_text('utf-8'))
        for code in ('bn', 'ar', 'fr'):
            coverage = manifest['coverage'][code]
            self.assertGreaterEqual(coverage['translated'] / coverage['total'], .99, code)


if __name__ == '__main__':
    unittest.main()
