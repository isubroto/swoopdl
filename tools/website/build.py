#!/usr/bin/env python3
"""Build the Swoopdl website with the latest stable GitHub release.

Only curated website content and approved assets are published. Optional production
URLs live in website/site.json. Use --offline to build without network access.
"""
from __future__ import annotations

import argparse
import functools
import hashlib
import html
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tomllib
from urllib.parse import urlsplit
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
WEB = ROOT / 'website'
OUT = ROOT / 'target/site'
sys.path.insert(0, str(Path(__file__).resolve().parent))
from content import FEATURES, FAQ, LEGAL
from developer import developer_pages
import localization
from pages import ARCHIVE_PREVIEW, BILIBILI_PREVIEW, HELP_GROUPS, LIVE_RECORDING_PREVIEW, THEMES, extra_pages, help_pages

SOURCE_VERSION = tomllib.loads((ROOT / 'Cargo.toml').read_text('utf-8'))['workspace']['package']['version']


def esc(value):
    return html.escape(str(value), quote=True)


def icon(name, cls=''):
    return f'<svg class="{esc(cls)}" aria-hidden="true"><use href="/assets/icons.svg#{esc(name)}"/></svg>'


def safe_url(value):
    if not value:
        return ''
    if not isinstance(value, str):
        raise ValueError('Website URLs must be strings')
    parts = urlsplit(value)
    if parts.scheme != 'https' or not parts.hostname or parts.username or parts.password or any(c.isspace() for c in value):
        raise ValueError('Website and download URLs must be absolute HTTPS URLs without credentials')
    return value


def package_metadata(asset, digest):
    match = re.fullmatch(r'sha256:([0-9a-f]{64})', digest) if isinstance(digest, str) else None
    size = asset.get('size')
    return {**({'size': size} if type(size) is int and size > 0 else {}),
            **({'sha256': match[1]} if match else {})}


def configuration(config):
    result = dict(config)
    base_path = result.get('base_path', '')
    if not isinstance(base_path, str):
        raise ValueError('base_path must be a URL path')
    base_path = base_path.rstrip('/')
    if base_path and (not re.fullmatch(r'(?:/[A-Za-z0-9_.-]+)+', base_path)
                      or any(part in ('.', '..') for part in base_path.split('/'))):
        raise ValueError('base_path must be a local URL path without traversal, queries or fragments')
    result['base_path'] = base_path
    result['site_url'] = safe_url(result.get('site_url', '')).rstrip('/')
    if result['site_url']:
        parts = urlsplit(result['site_url'])
        if parts.path or parts.query or parts.fragment or parts.port:
            raise ValueError('site_url must be an HTTPS origin without a path or port')
    result['repository'] = safe_url(result.get('repository', ''))
    release = result.get('release') or {}
    version = release.get('version', '')
    assets = release.get('assets') or {}
    if assets and not version:
        raise ValueError('Download assets require a published release version')
    if not isinstance(version, str) or any(c in version for c in '\r\n<>'):
        raise ValueError('Invalid release version')
    safe_url(release.get('checksums_url'))
    for system, asset in assets.items():
        if system not in {platform[0] for platform in PLATFORMS}:
            raise ValueError(f'Unknown release platform: {system}')
        if not isinstance(asset, dict) or not asset.get('url'):
            raise ValueError('Each release asset needs a URL')
        safe_url(asset['url'])
        alternatives = asset.get('alternatives', [])
        if not isinstance(alternatives, list):
            raise ValueError('Alternative download assets must be a list')
        for alternative in alternatives:
            if not isinstance(alternative, dict) or not alternative.get('url') or not alternative.get('label'):
                raise ValueError('Alternative download assets need a URL and label')
            safe_url(alternative['url'])
    winget_id = result.get('winget_id', '')
    if not isinstance(winget_id, str) or (winget_id and not re.fullmatch(r'[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+', winget_id)):
        raise ValueError('Invalid WinGet package ID')
    result['release'] = {**release, 'version': version, 'assets': assets}
    return result


def release_packages(repository, release):
    if not isinstance(release, dict):
        return None
    tag = release.get('tag_name', '')
    if not isinstance(tag, str) or not re.fullmatch(r'v[0-9]+\.[0-9]+\.[0-9]+', tag):
        return None
    if release.get('draft') or release.get('prerelease'):
        return None
    version = tag[1:]
    packages = {
        'windows': [
            ('setup.exe', 'Windows x64 (.exe)'),
            ('x64.msi', 'Windows x64 (.msi)'),
            ('portable.zip', 'Portable ZIP'),
            ('x64.zip', 'Plain ZIP'),
        ],
        'windows-arm64': [
            ('windows-arm64-setup.exe', 'Windows ARM64 (.exe)'),
            ('windows-arm64.msi', 'Windows ARM64 (.msi)'),
            ('windows-arm64-portable.zip', 'Portable ZIP'),
            ('windows-arm64.zip', 'Plain ZIP'),
        ],
        'linux': [
            ('linux-x86_64.AppImage', 'Linux x86-64 AppImage'),
            ('linux-x86_64.deb', 'Debian / Ubuntu (.deb)'),
            ('linux-x86_64.rpm', 'Fedora / openSUSE (.rpm)'),
            ('linux-x86_64.tar.gz', 'Portable archive (.tar.gz)'),
        ],
        'linux-arm64': [
            ('linux-aarch64.AppImage', 'Linux ARM64 AppImage'),
            ('linux-aarch64.deb', 'Debian / Ubuntu (.deb)'),
            ('linux-aarch64.rpm', 'Fedora / openSUSE (.rpm)'),
            ('linux-aarch64.tar.gz', 'Portable archive (.tar.gz)'),
        ],
        'macos': [('macos-arm64-experimental.dmg', 'Apple Silicon DMG')],
    }
    uploaded = {asset.get('name'): asset
                for asset in release.get('assets') or [] if asset.get('state') == 'uploaded'}
    assets = {}
    for platform, candidates in packages.items():
        matches = []
        for suffix, label in candidates:
            filename = f'Swoopdl-{version}-{suffix}'
            url = f'{repository}/releases/download/{tag}/{filename}'
            if (item := uploaded.get(filename)) and item.get('browser_download_url') == url:
                matches.append({'url': url, 'label': label, **package_metadata(item, item.get('digest'))})
        if matches:
            primary, *alternatives = matches
            if alternatives:
                primary['alternatives'] = alternatives
            assets[platform] = primary
    checksums_url = f'{repository}/releases/download/{tag}/SHA256SUMS.txt'
    checksums = uploaded.get('SHA256SUMS.txt', {}).get('browser_download_url') == checksums_url
    return {'version': version, 'assets': assets,
            **({'checksums_url': checksums_url} if checksums else {})} if assets else None


def github_release(repository):
    parts = urlsplit(repository)
    if (parts.netloc != 'github.com' or parts.query or parts.fragment
            or not re.fullmatch(r'/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+', parts.path)):
        raise ValueError('--github-release requires a GitHub repository URL')
    headers = {'Accept': 'application/vnd.github+json', 'User-Agent': 'Swoopdl website builder'}
    if token := os.environ.get('GH_TOKEN'):
        headers['Authorization'] = 'Bearer ' + token
    request = Request(f'https://api.github.com/repos{parts.path}/releases/latest', headers=headers)
    try:
        with urlopen(request, timeout=15) as response:
            packages = release_packages(repository, json.load(response))
    except HTTPError as error:
        if error.code == 404:
            return {'version': '', 'assets': {}}
        raise
    if packages is None:
        raise ValueError('The latest GitHub release has no supported, uploaded Swoopdl packages.')
    return packages


def github_stars(repository):
    headers = {'Accept': 'application/vnd.github+json', 'User-Agent': 'Swoopdl website builder'}
    if token := os.environ.get('GH_TOKEN'):
        headers['Authorization'] = 'Bearer ' + token
    request = Request('https://api.github.com/repos' + urlsplit(repository).path, headers=headers)
    try:
        with urlopen(request, timeout=10) as response:
            stars = json.load(response).get('stargazers_count')
            return stars if type(stars) is int and stars >= 0 else None
    except (URLError, TimeoutError, ValueError):
        return None


def prefix_urls(text, base_path):
    """Mount generated HTML, CSS and script URL literals below a project path.

    Source templates use root-relative URLs. Leave external, protocol-relative,
    data and fragment URLs intact; localization runs after HTML URLs are mounted.
    """
    if not base_path:
        return text
    text = re.sub(r'''(["'])/(?!/)''', lambda match: match[1] + base_path + '/', text)
    return re.sub(r'(url=)/(?!/)', lambda match: match[1] + base_path + '/', text)


def faq_html(items=FAQ):
    return '<div class="faq-list">' + ''.join(
        f'<details><summary>{esc(q)}{icon("plus")}</summary><p>{esc(a)}</p></details>' for q, a in items
    ) + '</div>'


def version_tuple(version):
    return tuple(map(int, version.split('.'))) if re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+', version) else ()


def feature_cards(items=FEATURES, release_version=''):
    def status(slug):
        if slug == 'systems':
            return '<p class="feature-status">Experimental on macOS</p>'
        if slug == 'browser-extension':
            return '<p class="feature-status">Manual browser setup</p>'
        if version_tuple(release_version) >= (0, 2, 1):
            return f'<p class="feature-status">Available in <span translate="no">v{esc(release_version)}</span></p>'
        return ''

    return '<div class="feature-grid">' + ''.join(
        f'<article class="feature-card"><div class="feature-card-content">'
        f'<span class="feature-icon">{icon(mark)}</span><h3><a href="/features/{slug}.html">{esc(title)}</a></h3>'
        f'<p>{esc(summary)}</p>{status(slug) if release_version else ""}</div></article>'
        for slug, title, summary, mark, detail in items
    ) + '</div>'


FEATURE_GROUPS = {
    'Core downloads': 'acceleration torrents video batch archives',
    'Organization': 'categories scheduler link-grabber galleries rss',
    'Network': 'speed-limiter dns-proxies network-adapter debrid',
    'Automation': 'browser-extension remote server command-line ai-assistants',
    'Desktop and safety': 'themes languages accessibility tray systems checksums crash-reports',
}


def grouped_features(release_version):
    by_slug = {feature[0]: feature for feature in FEATURES}
    groups = ''.join(f'<section class="feature-group"><h2>{group}</h2>'
                     + feature_cards((by_slug[slug] for slug in slugs.split()), release_version) + '</section>'
                     for group, slugs in FEATURE_GROUPS.items())
    published = version_tuple(release_version)
    if SOURCE_VERSION == '0.2.2' and published and published < version_tuple(SOURCE_VERSION):
        groups += (f'<section class="feature-group"><h2>Source only <span translate="no">({SOURCE_VERSION})</span></h2>'
                   '<p>Resumable eD2k downloads and verified GitHub mirrors are in the development source.</p>'
                   '<p><a class="text-link" href="/news.html">See development status</a></p></section>')
    return groups


def package_size(asset):
    size = asset.get('size')
    return f'{size / 1024**2:.1f} MiB' if type(size) is int and size > 0 else ''


def package_details(asset):
    size = package_size(asset)
    sha = asset.get('sha256', '')
    details = f'<span class="package-size" translate="no">{size}</span>' if size else ''
    if isinstance(sha, str) and re.fullmatch(r'[0-9a-f]{64}', sha):
        details += f'<details class="package-checksum"><summary>SHA-256</summary><code translate="no">{sha}</code></details>'
    return details


PLATFORMS = [('windows', 'Windows', 'Windows 10 & 11 · x64', 'windows'),
             ('windows-arm64', 'Windows ARM64', 'Windows 11 on Arm', 'windows'),
             ('linux', 'Linux', 'x86-64', 'terminal'),
             ('linux-arm64', 'Linux ARM64', 'AArch64', 'terminal'),
             ('macos', 'macOS', 'Apple Silicon (experimental)', 'apple')]


def hero_downloads(config):
    release = config['release']
    links = ['<a class="button button-large" data-download-default href="/download.html">Download Swoopdl'
             + icon('download') + '</a>']
    for system, name, _, _ in PLATFORMS:
        if asset := release['assets'].get(system):
            version = 'v' + release['version']
            suffix = Path(urlsplit(asset['url']).path).suffix.lower()
            format_label = suffix if suffix in ('.exe', '.msi') else ''
            package = ' · '.join(filter(None, (format_label, version, package_size(asset))))
            links.append(f'<a class="button button-large" data-download-for="{system}" href="{esc(asset["url"])}" hidden>'
                         f'<span>Download for {name}<span class="recommendation">Recommended for this device</span></span>'
                         f'<span class="hero-package-meta" translate="no">{esc(package)}</span>'
                         f'{icon("download")}</a>')
    if config['repository']:
        links.append(f'<a class="button button-quiet button-large" href="{esc(config["repository"])}">View on GitHub{icon("arrow")}</a>')
    return ''.join(links)


def downloads(config):
    release = config['release']
    available = bool(release['assets'])
    if available:
        notice = f'<div class="release-notice"><span class="status-dot"></span><div><strong>Published release <span translate="no">{esc(release["version"])}</span></strong><p>Choose an available package below.</p></div></div>'
    elif config['repository']:
        notice = '<div class="release-notice"><div><strong>Check GitHub for published packages.</strong></div></div>'
    else:
        notice = '<div class="release-notice"><span class="status-dot"></span><div><strong>Public downloads are not available yet.</strong><p>Swoopdl is under development. Official packages will appear here when they are published.</p></div></div>'
    rows = []
    for system, name, sub, mark in PLATFORMS:
        asset = release['assets'].get(system)
        if system.endswith('-arm64') and not asset:
            continue
        action = (f'<a class="button" data-package href="{esc(asset["url"])}">{icon("download")}'
                  f'<span>{esc(asset.get("label", "Download for " + name))}'
                  '<span class="recommendation" data-recommended hidden>Recommended for this device</span></span></a>'
                  if asset else f'<p class="package-unavailable">No public package is available for {name} yet.</p><span class="availability-pill">Not published yet</span>')
        extras = package_details(asset) if asset else ''
        if asset and asset.get('alternatives'):
            extras += '<ul class="platform-links">' + ''.join(
                f'<li><a href="{esc(other["url"])}">{esc(other["label"])}</a>{package_details(other)}</li>'
                for other in asset['alternatives']) + '</ul>'
        if system == 'windows' and (winget_id := config.get('winget_id')):
            extras += ('<div class="platform-links"><p>Check WinGet availability</p>'
                      f'<p><code translate="no">winget search --id {esc(winget_id)} --exact --source winget</code></p>'
                      '<p><a href="https://learn.microsoft.com/windows/package-manager/winget/search">WinGet search guide</a></p></div>')
        if system in ('windows', 'windows-arm64') and asset:
            extras += ('<p class="small-note">Windows may warn about an unrecognized installer or an untrusted signing certificate. '
                       'Check the digital signature and compare the SHA-256 before opening it.</p>')
        rows.append(f'<article class="platform-card" id="{system}"><span class="platform-icon">{icon(mark)}</span><h2>{name}</h2><p class="platform-sub">{sub}</p>{action}{extras}</article>')
    releases = ''
    if config['repository']:
        releases = f'<p class="source-version"><a href="{esc(config["repository"].rstrip("/") + "/releases")}">All releases and package formats</a></p>'
        if not available:
            releases = f'<p><a class="button" href="{esc(latest_release_url(config))}">Latest release on GitHub</a></p>' + releases
    if checksum_url := safe_url(release.get('checksums_url')):
        releases += f'<p class="source-version"><a href="{esc(checksum_url)}">Download SHA256SUMS.txt</a></p>'
    platform_grid = '<div class="platform-grid">' + ''.join(rows) + '</div>'
    return notice + (platform_grid if available or not config['repository'] else '') + releases


def latest_release_url(config):
    return config['repository'].rstrip('/') + '/releases/latest'


def documentation_directory(title, intro, groups, search_label, empty_message, *, featured='', attrs=''):
    return (f'<section class="container page-hero docs-directory"{attrs}><h1>{esc(title)}</h1>'
            f'<p class="lead">{esc(intro)}</p></section>'
            f'<div class="container section-bottom docs-directory"{attrs}>'
            f'<div data-directory><label class="directory-search" hidden>{esc(search_label)}'
            '<input type="search" data-directory-search></label>'
            f'<p role="status" data-directory-empty hidden>{esc(empty_message)}</p>{featured}'
            f'{groups}</div></div>')


def documentation_article(title, body, toc, navigation_label, navigation, *, intro='', attrs=''):
    lead = f'<p class="lead">{esc(intro)}</p>' if intro else ''
    contents = f'<nav class="help-toc" aria-label="On this page">{toc}</nav>' if toc else ''
    sidebar = (f'<details class="help-navigation" data-help-navigation><summary>{esc(navigation_label)}</summary>'
               f'<nav aria-label="{esc(navigation_label)}">{navigation}</nav></details>')
    return (f'<div class="container help-layout section-bottom"{attrs}>'
            f'<article class="help-content"><h1>{esc(title)}</h1>{lead}{contents}{body}</article>{sidebar}</div>')


def article(title, intro, blocks, label='Help', extra='', help_slug=None, figures=None):
    sections = []
    for index, (heading, copy, *anchor) in enumerate(blocks):
        heading_id = f' id="{esc(anchor[0])}"' if anchor else ''
        figure = (figures or {}).get(heading, '')
        sections.append(f'<section id="section-{index}"><h2{heading_id}>{esc(heading)}</h2><p>{esc(copy)}</p>{figure}</section>')
    body = ''.join(sections)
    parent = {'Help': '/help/', 'Features': '/features/'}.get(label, '/')
    marker = next((row[3] for row in FEATURES if row[1] == title), 'shield' if label == 'Swoopdl' else 'folder')
    toc = ''.join(f'<a href="#section-{index}">{esc(block[0])}</a>' for index, block in enumerate(blocks))
    if help_slug is not None:
        return documentation_article(title, f'<div class="article-body">{body}{extra}</div>',
                                     toc, 'Help topics', help_navigation(help_slug), intro=intro)
    return (f'<section class="page-hero container article-hero"><div><a class="back-link" href="{parent}">{icon("arrow")} {esc(label)}</a>'
            f'<h1>{esc(title)}</h1><p class="lead">{esc(intro)}</p></div>'
            f'<div class="topic-art" aria-hidden="true"><span class="topic-orbit orbit-one"></span><span class="topic-orbit orbit-two"></span><span class="topic-symbol">{icon(marker)}</span><i></i><i></i></div></section>'
            f'<div class="container article-layout"><aside class="article-sidebar"><span class="section-kicker">On this page</span><nav aria-label="On this page">{toc}</nav><a class="sidebar-help" href="/help/">{icon("browser")} Help center {icon("arrow")}</a></aside>'
            f'<div class="article-body">{body}{extra}<aside class="article-next"><h2>Keep exploring.</h2><p>Find your next step in the Swoopdl help center.</p><a class="text-link" href="/help/">Browse help {icon("arrow")}</a></aside></div></div>')


def help_navigation(current=None):
    def link(slug, label):
        href = help_url(slug)
        active = ' aria-current="page"' if slug == current else ''
        return f'<li><a href="{href}"{active}>{esc(label)}</a></li>'

    groups = ''.join(f'<h2>{esc(group)}</h2><ul>' + ''.join(link(*item) for item in items) + '</ul>'
                     for group, items in HELP_GROUPS)
    return '<ul>' + link(None, 'Help center') + '</ul>' + groups


def help_url(slug):
    if slug is None:
        return '/help/'
    if slug in ('themes', 'languages'):
        return f'/{slug}.html'
    return f'/help/{slug}.html'


HELP_VISUALS = {
    'getting-started': ('first-add-url', 'The Add URL dialog in Swoopdl'),
    'guide-first-download': ('first-file-info', 'The Download File Info dialog in Swoopdl'),
    'browser-integration': ('browser-offer', 'Swoopdl’s browser download offer'),
    'guide-catch-browser-downloads': ('catch-file-info', 'A browser download in Swoopdl’s Download File Info dialog'),
    'acceleration': ('options-connection', 'Connection settings in Swoopdl'),
}


def help_visual(slug):
    name, alt = HELP_VISUALS[slug]
    return (f'<figure class="guide-screenshot"><picture><source media="(prefers-color-scheme: dark)" '
            f'srcset="/assets/help/{name}-dark.webp"><img src="/assets/help/{name}.webp" '
            f'alt="{esc(alt)}" loading="lazy"></picture></figure>')


def browser_setup_figures():
    mozilla_credit = ('<figcaption><a href="https://extensionworkshop.com/documentation/develop/temporary-installation-in-firefox/">'
                      'Mozilla and Extension Workshop contributors</a> · <a href="https://creativecommons.org/licenses/by-sa/3.0/">'
                      'CC BY-SA 3.0</a></figcaption>')
    return {
        'Chromium browsers': ('<figure class="guide-screenshot"><img src="/assets/chromium-extensions.png" width="900" height="122" '
                              'alt="Chrome extensions page with Developer mode on and Load unpacked visible" loading="lazy"></figure>'),
        'Firefox': ('<figure class="guide-screenshot"><img src="/assets/firefox-extensions.png" width="1060" height="672" '
                    f'alt="Firefox debugging page showing the Load Temporary Add-on button" loading="lazy">{mozilla_credit}</figure>'),
        'Verify the connection': help_visual('browser-integration'),
    }


def metadata(title, description, path, config):
    page_title = title if path == '/' else f'{title} — Swoopdl'
    bits = [f'<title>{esc(page_title)}</title>', f'<meta name="description" content="{esc(description)}">',
            f'<meta property="og:title" content="{esc(page_title)}">', f'<meta property="og:description" content="{esc(description)}">',
            '<meta property="og:type" content="website"><meta property="og:site_name" content="Swoopdl">']
    if config['site_url']:
        url = config['site_url'] + config['base_path'] + path
        bits.extend([f'<link rel="canonical" href="{esc(url)}">', f'<meta property="og:url" content="{esc(url)}">',
                     f'<meta property="og:image" content="{esc(config["site_url"] + config["base_path"])}/assets/social.png">',
                     '<meta property="og:image:width" content="1200"><meta property="og:image:height" content="630">',
                     '<meta property="og:image:alt" content="Swoopdl. Big downloads. Small effort.">',
                     '<meta name="twitter:card" content="summary_large_image">'])
    if path == '/':
        application = {'@context': 'https://schema.org', '@type': 'SoftwareApplication', 'name': 'Swoopdl',
                       'applicationCategory': 'UtilitiesApplication', 'operatingSystem': 'Windows, Linux, macOS (experimental)',
                       'license': 'https://www.gnu.org/licenses/gpl-3.0.html',
                       'offers': {'@type': 'Offer', 'price': 0, 'priceCurrency': 'USD'}}
        if config['release']['assets']:
            application['softwareVersion'] = config['release']['version']
        bits.append('<script type="application/ld+json">' + json.dumps(application).replace('<', '\\u003c') + '</script>')
    return '\n  '.join(bits)


def shell(body):
    return '''<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
  [[META]]
  <meta name="color-scheme" content="light dark"><meta name="theme-color" content="#F8FAFC" media="(prefers-color-scheme: light)"><meta name="theme-color" content="#101722" media="(prefers-color-scheme: dark)">
  <link rel="icon" href="/assets/swoopdl.png" type="image/png"><link rel="apple-touch-icon" href="/assets/swoopdl.png">
  <link rel="manifest" href="/site.webmanifest"><link rel="stylesheet" href="/styles.css">[[THEME]]<script src="/main.js" defer></script>
</head><body>[[HEADER]]<main id="main">''' + body + '</main>[[FOOTER]]</body></html>'


THEME = '''<script>(function(){try{var t=localStorage.getItem('swoopdl-theme');if(t==='light'||t==='dark')document.documentElement.dataset.theme=t;}catch(e){}})();</script>'''


def build(output=OUT, config=None, *, base_path=None):
    output = Path(output).resolve()
    # Never clear an arbitrary directory: only this builder's output or an empty destination.
    if output == ROOT.resolve() or output == WEB.resolve() or output in ROOT.resolve().parents:
        raise ValueError('Refusing to build into a source directory')
    if config is None:
        config = json.loads((WEB / 'site.json').read_text('utf-8-sig'))
    if base_path is not None:
        config = {**config, 'base_path': base_path}
    config = configuration(config)
    if output.exists():
        if output != OUT.resolve() and any(output.iterdir()) and not (output / '.swoopdl-site').exists():
            raise ValueError('Output directory is not a Swoopdl website build')
        shutil.rmtree(output)
    output.mkdir(parents=True)
    (output / '.swoopdl-site').write_text('Generated by tools/website/build.py\n', 'utf-8')
    (output / 'assets').mkdir()
    (output / 'vendor').mkdir()
    for name in ('swoopdl.png', 'icons.svg', 'social.png', 'flow-art.svg', 'download-graffiti.svg',
                 'chromium-extensions.png', 'firefox-extensions.png'):
        shutil.copy2(WEB / 'assets' / name, output / 'assets' / name)
    theme_assets = output / 'assets/themes'
    theme_assets.mkdir()
    for slug, _ in THEMES:
        for mode in ('light', 'dark'):
            name = f'{slug}-{mode}.webp'
            shutil.copy2(WEB / 'assets/themes' / name, theme_assets / name)
    help_assets = output / 'assets/help'
    help_assets.mkdir()
    for name, _ in HELP_VISUALS.values():
        for suffix in ('', '-dark'):
            filename = f'{name}{suffix}.webp'
            shutil.copy2(ROOT / 'docs/images/help' / filename, help_assets / filename)
    shutil.copytree(WEB / 'vendor/plus-jakarta-sans', output / 'vendor/plus-jakarta-sans')
    for name in ('styles.css', 'main.js', 'localize.js'):
        text = (WEB / name).read_text('utf-8')
        (output / name).write_text(prefix_urls(text, config['base_path']), 'utf-8')
    font_path = '/vendor/plus-jakarta-sans/plus-jakarta-sans-latin.ttf'
    def asset_url(path):
        digest = hashlib.sha256((output / path.lstrip('/')).read_bytes()).hexdigest()[:10]
        return path + '?v=' + digest
    font_url = asset_url(font_path)
    stylesheet = output / 'styles.css'
    stylesheet.write_text(stylesheet.read_text('utf-8').replace(font_path, font_url), 'utf-8')
    versioned_assets = {path: asset_url(path) for path in ('/styles.css', '/main.js', '/localize.js')}
    versioned_assets[font_path] = font_url
    shutil.copy2(ROOT / 'LICENSE', output / 'LICENSE.txt')
    shutil.copy2(WEB / 'content/third-party.tsv', output / 'third-party.tsv')
    pages = []
    published = bool(config['release']['assets'])
    published_version = config['release']['version']
    release_fallback = ('Check GitHub for published packages.' if config['repository']
                        else 'Public packages are not available yet.')
    package_help = ('Published release [[PUBLISHED_VERSION]] is available.' if published else release_fallback)
    feature_note = 'See development status for upcoming features.'
    if not published:
        feature_note += ' ' + release_fallback
    download_answer = ('Release [[PUBLISHED_VERSION]] is available. Visit the download page for published packages and setup instructions.' if published else release_fallback)
    download_answer += (' The source repository is linked in the footer.' if config['repository'] else ' There is no connected public repository on this website yet.')
    header = (WEB / 'partials/header.html').read_text('utf-8')
    footer = (WEB / 'partials/footer.html').read_text('utf-8')
    github_link = ''
    if config['repository']:
        repository = esc(config['repository'])
        star_count = ''
        if type(stars := config.get('github_stars')) is int and stars >= 0:
            star_count = f' <span translate="no">★ {stars:,}</span>'
        github_link = f'<a href="{repository}">GitHub{star_count}</a>'
        footer = footer.replace('[[SUPPORT_LINKS]]', f'<a href="{repository}/issues/new?template=bug.yml">Report a bug</a><a href="/help/troubleshooting.html">Get support</a><a href="{repository}">Source repository</a>')
    footer = footer.replace('[[SUPPORT_LINKS]]', '')
    navigation = ('<a href="/features/">Features</a><a href="/themes.html">Themes</a>'
                  '<a href="/download.html">Download</a><a href="/help/">Help</a><a href="/developers/">Developers</a><a href="/faq/">FAQ</a>' + github_link)
    header = header.replace('[[NAVIGATION]]', navigation)

    def write(path, title, description, body=None, template=None, canonical=None):
        text = (WEB / template).read_text('utf-8') if template else shell(body)
        kind = 'home' if path == '/' else 'help' if path.startswith('/help') else 'features' if path.startswith('/features') else 'inner'
        text = text.replace('<body>', f'<body class="page-{kind}">')
        text = text.replace('</head>', '<script src="/localize.js" defer></script></head>')
        replacements = {'META': metadata(title, description, canonical or path, config), 'HEADER': header, 'FOOTER': footer,
                        'THEME': THEME, 'VERSION': f'<span translate="no">{esc(SOURCE_VERSION)}</span>', 'DOWNLOADS': downloads(config),
                        'FAQ': faq_html(), 'FEATURES': feature_cards(FEATURES[:9]), 'HERO_DOWNLOADS': hero_downloads(config),
                        'RELEASES_LINK': f'<a href="{esc(latest_release_url(config))}">Latest release on GitHub</a>' if config['repository'] else '',
                        'RELEASE_NOTE': ('Published release [[PUBLISHED_VERSION]]. Choose an available package.' if published else release_fallback),
                        'DOWNLOAD_ANSWER': esc(download_answer), 'PACKAGE_HELP': esc(package_help),
                        'PUBLISHED_VERSION': f'<span translate="no">{esc(published_version)}</span>'}
        for key, value in replacements.items():
            text = text.replace('[[' + key + ']]', value)
        for asset_path, versioned in versioned_assets.items():
            text = text.replace('"' + asset_path + '"', '"' + versioned + '"')
        target = output / (path.lstrip('/') + ('index.html' if path.endswith('/') else ''))
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, 'utf-8', newline='\n')
        if path != '/404.html':
            pages.append(path)

    write('/', 'Swoopdl — Free, open-source download manager for Windows and Linux', 'Swoopdl is a free, open-source desktop download manager for files, torrents, and video links.', template='index.html')
    write('/download.html', 'Get Swoopdl', 'Check Swoopdl package availability and learn how to set up the application and browser integration.', template='download.html')
    write('/404.html', 'Page not found', 'Find your way back to Swoopdl.', template='404.html')
    write('/features/', 'A place for every download', 'Explore Swoopdl download, organization, connection, and desktop features.',
          '<section class="page-hero container"><h1>Features</h1><p class="lead">Download files, videos, and torrents from one desktop app.</p><p class="development-note">' + esc(feature_note) + '</p></section><section class="container section-bottom">' + grouped_features(published_version) + '</section>')
    for slug, title, summary, mark, detail in FEATURES:
        blocks = [('How it works', detail), ('Get started', 'Visit the download page for package availability and setup information.')]
        extra = '<a class="button" href="/download.html">Get Swoopdl ' + icon('download') + '</a>'
        if slug == 'acceleration':
            blocks = [blocks[0], ('Connection limits', 'Swoopdl uses 8 connections by default. Set 1 to 32 in Options → Connection, or enable Allow more than 32 connections to use up to 128. Servers can impose lower limits.'),
                      ('When extra connections help', 'Extra connections can help when the server limits each connection separately. Speed is still limited by your network and any cap the server applies to the whole download.')]
            extra = help_visual(slug) + '<p><a class="text-link" href="/help/connections-and-speed.html">Read the connections and speed guide</a></p>'
        if slug == 'video':
            blocks.insert(1, ('Live recording in 0.2.3', 'Record supported unencrypted HLS streams to MKV. Set a time limit or use Stop and save to finish early. Recording requires FFmpeg and a stream that carries video and audio together.'))
            blocks.insert(2, LIVE_RECORDING_PREVIEW)
            blocks.insert(3, BILIBILI_PREVIEW)
            extra = '<p><a class="text-link" href="/help/video.html">Read the video and live recording guide</a></p>' + extra
        if slug == 'archives':
            blocks.insert(1, ARCHIVE_PREVIEW)
        write(f'/features/{slug}.html', title, summary, article(title, summary, blocks, label='Features', extra=extra))
    help_topics = help_pages()
    help_labels = {slug: label for _, items in HELP_GROUPS for slug, label in items}
    help_sections = []
    for group, items in HELP_GROUPS:
        anchor = ' id="tutorials"' if group == 'Step-by-step guides' else ''
        links = ''.join(f'<li><a href="{help_url(slug)}">{esc(label)}</a></li>' for slug, label in items)
        help_sections.append(f'<section class="help-index-group"{anchor}><h2>{esc(group)}</h2><ul>{links}</ul></section>')
    write('/help/', 'Help center', 'Get started with Swoopdl, set up browser integration, and find download help.',
          documentation_directory('Help center', 'Find setup instructions, download guides, and troubleshooting.',
                                  ''.join(help_sections), 'Search help topics', 'No matching help topics.',
                                  featured='<section class="directory-shortcuts"><h2>Common tasks</h2>'
                                  '<ul><li><a href="/help/guide-first-download.html">Start a first download</a></li>'
                                  '<li><a href="/help/browser-integration.html">Connect a browser</a></li>'
                                  '<li><a href="/help/troubleshooting.html">Troubleshoot a download</a></li></ul></section>'))
    for slug, (title, intro, blocks) in help_topics.items():
        title = help_labels.get(slug, title)
        figures = browser_setup_figures() if slug == 'browser-integration' else None
        extra = help_visual(slug) if slug in HELP_VISUALS and not figures else ''
        if slug == 'getting-started':
            extra += '<p><a class="text-link" href="/help/guide-first-download.html">Follow the first download guide</a></p>'
        write(f'/help/{slug}.html', title, intro, article(title, intro, blocks, extra=extra, help_slug=slug, figures=figures))
    write('/faq/', 'Good questions. Straight answers.', 'Answers about Swoopdl pricing, platform support, browser integration, and downloads.', '<section class="page-hero container narrow faq-index"><h1>Good questions.<br>Straight answers.</h1><p class="lead">A few things you might want to know.</p></section><section class="container narrow faq-index section-bottom">' + faq_html() + '</section>')
    for slug, (title, label, blocks) in LEGAL.items():
        write(f'/{slug}.html', label, title, article(title, label, blocks, label='Swoopdl'))
    license_extra = '<p><a class="text-link" href="/LICENSE.txt">Read the complete software license</a></p><p><a class="text-link" href="/third-party.tsv">Third-party software and license list</a></p><p><a class="text-link" href="/vendor/plus-jakarta-sans/OFL.txt">Plus Jakarta Sans font license</a></p>'
    write('/license.html', 'Open-source licenses', 'Swoopdl software and website license information.', article('Free software. Shared foundations.', 'Open-source licenses', [
        ('Swoopdl', 'The application is licensed under the GNU General Public License, version 3 or later. Existing copyright notices and third-party obligations apply. The complete license is provided below.'),
        ('Copyright and credits', 'Copyright © 2026 Ahmed Nefzaoui and contributors. Modified distributions retain existing authorship and license notices. The approved Swoopdl visual identity is provided in the source checkout.'),
        ('This website', 'The website uses Plus Jakarta Sans by Tokotype under the SIL Open Font License 1.1. Fonts are self-hosted.')], label='Swoopdl', extra=license_extra))
    extra_pages(write, article, icon, esc)
    developer_pages(ROOT, write, documentation_article, documentation_directory, config['repository'], {
        f'docs/{slug}.md': f'/help/{slug}.html' for slug in help_topics
    })

    # Keep useful old routes working without publishing old copy or screenshots.
    aliases = {'/benchmark.html': '/features/acceleration.html', '/idm-alternative.html': '/features/',
               '/features/import-idm.html': '/features/', '/faq.html': '/faq/',
               '/help/themes.html': '/themes.html', '/help/languages.html': '/languages.html',
               '/help/theme-reference.html': '/developers/theme-reference.html',
               '/help/ARCHITECTURE.html': '/developers/architecture.html',
               '/help/SOURCE_GUIDE.html': '/developers/source-guide.html'}
    for doc in (ROOT / 'docs').glob('*.md'):
        route = '/help/' + doc.stem + '.html'
        if route not in pages and route not in aliases:
            aliases[route] = f'{config["repository"]}/blob/HEAD/docs/{doc.name}' if config['repository'] else '/help/'
    for path, destination in aliases.items():
        write(path, 'Find your next step', 'This page has moved within the Swoopdl website.', '<section class="container narrow page-hero"><h1>Find your next step.</h1><p class="lead">This page has a new home.</p><a class="button" href="' + destination + '">Continue ' + icon('arrow') + '</a></section>',
              canonical=destination if destination.startswith('/') else path)
        target = output / path.lstrip('/')
        text = target.read_text('utf-8').replace('<meta name="color-scheme"', '<meta name="robots" content="noindex"><meta http-equiv="refresh" content="0;url=' + destination + '"><meta name="color-scheme"')
        target.write_text(text, 'utf-8')
    (output / 'site.webmanifest').write_text(json.dumps({'name': 'Swoopdl', 'short_name': 'Swoopdl', 'start_url': config['base_path'] + '/', 'display': 'browser', 'background_color': '#F8FAFC', 'theme_color': '#2563EB', 'icons': [{'src': config['base_path'] + '/assets/swoopdl.png', 'sizes': '1024x1024', 'type': 'image/png'}]}, indent=2), 'utf-8')
    robots = 'User-agent: *\nAllow: /\n'
    if config['site_url']:
        (output / 'CNAME').write_text(urlsplit(config['site_url']).hostname + '\n', 'utf-8')
        sitemap = ET.Element('urlset', xmlns='http://www.sitemaps.org/schemas/sitemap/0.9')
        for path in pages:
            if path in aliases:
                continue
            ET.SubElement(ET.SubElement(sitemap, 'url'), 'loc').text = config['site_url'] + config['base_path'] + path
        ET.ElementTree(sitemap).write(output / 'sitemap.xml', encoding='utf-8', xml_declaration=True)
        robots += '\nSitemap: ' + config['site_url'] + config['base_path'] + '/sitemap.xml\n'
    (output / 'robots.txt').write_text(robots, 'utf-8')
    (output / '.nojekyll').write_text('', 'utf-8')
    download_answer = download_answer.replace('[[PUBLISHED_VERSION]]', published_version)
    (output / 'llms.txt').write_text(('# Swoopdl\n\nFree, open-source desktop download manager. ' + download_answer + '\n\n- Features: /features/\n- Availability and setup: /download.html\n- Help: /help/\n- Developer documentation: /developers/\n- License: /license.html\n').replace(': /', ': ' + config['base_path'] + '/'), 'utf-8')
    # Rewrite before collecting translation marks so localized links keep the same mount.
    for page in output.rglob('*.html'):
        page.write_text(prefix_urls(page.read_text('utf-8'), config['base_path']), 'utf-8')
    localization.publish(output)
    print(f'Built {len(pages)} pages -> {output}')
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serve', action='store_true', help='Serve the generated website locally')
    parser.add_argument('--port', type=int, default=8765)
    parser.add_argument('--base-path', help='URL prefix for project hosting, for example /swoopdl')
    release_mode = parser.add_mutually_exclusive_group()
    release_mode.add_argument('--github-release', action='store_true', help='Require a successful GitHub release lookup')
    release_mode.add_argument('--offline', action='store_true', help='Build without looking up GitHub metadata')
    args = parser.parse_args()
    config = json.loads((WEB / 'site.json').read_text('utf-8-sig'))
    if args.base_path is not None:
        config['base_path'] = args.base_path
    config = configuration(config)
    repository = config['repository']
    if args.github_release and not repository:
        parser.error('--github-release requires a configured repository')
    if repository and not args.offline:
        try:
            config['release'] = github_release(repository)
        except (URLError, TimeoutError, ValueError) as error:
            message = f'Could not load the latest GitHub release: {error}'
            if args.github_release:
                parser.exit(1, message + '\n')
            print(message + '. Using the GitHub releases link.', file=sys.stderr)
        else:
            config['github_stars'] = github_stars(repository)
    build(config=config)
    if args.serve:
        handler = functools.partial(PreviewHandler, directory=str(OUT), base_path=config['base_path'])
        print(f'Preview: http://127.0.0.1:{args.port}{config["base_path"]}/', flush=True)
        http.server.ThreadingHTTPServer(('127.0.0.1', args.port), handler).serve_forever()


class PreviewHandler(http.server.SimpleHTTPRequestHandler):
    """Always show current build output instead of an older browser-cached page."""

    def __init__(self, *args, base_path='', **kwargs):
        self.base_path = base_path
        super().__init__(*args, **kwargs)

    def send_head(self):
        if self.base_path:
            path = urlsplit(self.path).path
            if path == self.base_path:
                self.send_response(301)
                self.send_header('Location', self.base_path + '/')
                self.end_headers()
                return None
            if not path.startswith(self.base_path + '/'):
                self.send_error(404)
                return None
        return super().send_head()

    def translate_path(self, path):
        return super().translate_path(path[len(self.base_path):])

    def end_headers(self):
        self.send_header('Cache-Control', 'no-store')
        super().end_headers()


if __name__ == '__main__':
    main()
