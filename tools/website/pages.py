"""Additional first-class website pages and practical help guides."""
from content import FEATURES, HELP, UNFINISHED_DOWNLOAD_PREVIEW
from localization import languages

LIVE_RECORDING_PREVIEW = (
    'Expanded live recording in development',
    'The development build can record live DASH, HLS with separate audio and video, byte-range HLS, and supported direct HTTP(S) streams to MKV. Set a time limit or click Stop and save. Advanced playlist controls apply to single HLS playlists.',
)
SMOOTH_STREAMING_PREVIEW = (
    'Resumable Smooth Streaming in development',
    'Open Media on this page in the browser extension and select an MSS entry, or paste the manifest URL into Download video from page. The development build resumes unencrypted on-demand Microsoft Smooth Streaming with H.264 video or AAC audio. Install FFmpeg to join video and audio into MP4 without re-encoding.',
)
MANIFEST_AUDIO_PREVIEW = (
    'Choose manifest audio in development',
    'Install FFmpeg and look up an on-demand HLS, DASH, or Smooth Streaming manifest with separate tracks. Pick a video quality, then use Audio track to keep the automatic choice, pick one track, keep all listed tracks, or save without audio. Picking one track or keeping all tracks saves one MKV.',
)


ARXIV_PREVIEW = (
    'Download arXiv papers in development',
    'Paste an arXiv abstract, HTML, or PDF link into Add URL. Select the PDF, source archive, or BibTeX citation and choose a folder. Use Download Now or Later. An explicit article version in the link applies to all selected files. Source availability depends on the paper.',
)
BILIBILI_PREVIEW = (
    'Save Bilibili danmaku in development',
    'Look up a Bilibili video or a specific part in Download video from a page. When timed comments are available, select Save Bilibili danmaku (XML) to save them beside the full video. The XML appears as a separate download with its own progress and retry controls.',
)


DOWNLOAD_LIST_BACKUP_PREVIEW = (
    'Download list backup in development',
    'Windows tests covered saving and restoring download lists, including queue order and custom categories, and reading a backup of 100,000 entries. Use Tasks → Export → Download list backup to save a JSON file, and Tasks → Import → Download list backup to review and merge it. Restored unfinished downloads wait for you to start them. Keep the downloaded files separately.',
)


ARCHIVE_PREVIEW = (
    'Archive verification and ZIP repair in development',
    'Windows testing on the archive verification development branch covered completed ZIP, 7z, and RAR downloads. The 7z and RAR checks require 7-Zip. For an eligible single-file HTTP(S) ZIP, Swoopdl refetches damaged entry ranges. Repair needs byte-range support, the same file on the server, and free space for a temporary copy. The verified copy replaces the original only after repair succeeds.',
)


THEMES = [
    ('fluent', 'Swoopdl Fluent'), ('win', 'Win'), ('mac', 'Mac'), ('aqua', 'Aqua'),
    ('classic', 'IDM Classic'), ('metro', 'Metro'), ('high-contrast', 'High contrast'),
]
THEME_IMAGE_SIZES = {'aqua': (932, 501), 'metro': (932, 501)}

HELP_GROUPS = [
    ('Setup', [('getting-started', 'Getting started'), ('browser-integration', 'Browser integration'),
               ('browser-help', 'Browser troubleshooting'), ('portable', 'Portable installation'),
               ('options', 'Options'), ('keyboard-shortcuts', 'Keyboard shortcuts'),
               ('themes', 'Themes'), ('languages', 'Languages')]),
    ('Downloads', [('adding-downloads', 'Adding downloads'), ('download-list', 'Download list'),
                   ('connections-and-speed', 'Connections and speed'), ('queues-and-scheduler', 'Queues and scheduler'),
                   ('video', 'Video'), ('torrents', 'Torrents'), ('torrent-security', 'Torrent security'),
                   ('link-grabber', 'Link Grabber'), ('site-grabber', 'Site Grabber'),
                   ('galleries', 'Galleries'), ('hugging-face', 'Hugging Face'), ('debrid', 'Debrid')]),
    ('Step-by-step guides', [('guide-first-download', 'First download'),
                            ('guide-catch-browser-downloads', 'Capture browser downloads'),
                            ('guide-download-overnight', 'Download overnight'),
                            ('guide-keep-speed-for-everything-else', 'Limit bandwidth'),
                            ('guide-resume-broken-download', 'Resume a broken download'),
                            ('guide-find-in-long-list', 'Find a file in the list'),
                            ('guide-usb-stick', 'Use a USB stick'), ('guide-video-from-page', 'Save a video')]),
    ('Automation and support', [('remote-control', 'Remote control'), ('server', 'Server mode'),
                               ('command-line', 'Command line'), ('ai-assistants', 'AI assistants'),
                               ('troubleshooting', 'Troubleshooting'), ('crash-reports', 'Crash reports')]),
]

GUIDES = {
    'guide-first-download': ('Your first download.', 'From a link to a file, in three steps.', [
        ('Copy the original link', 'Find a direct file link from a source you trust. Links that expire or require a sign-in may need to be refreshed.'),
        ('Add it to Swoopdl', 'Choose Add URL, paste the address, and review the suggested file name and destination. Make sure the destination has enough disk space.'),
        ('Start and follow the progress', 'Start the transfer and watch its progress in the download list. Use pause and resume where the source server supports them.')]),
    'guide-catch-browser-downloads': ('Bring your browser along.', 'Enable capture only after approving the local extension.', HELP['browser-integration'][2]),
    'guide-download-overnight': ('Leave it for the night.', 'Build a queue that fits your schedule.', HELP['queues-and-scheduler'][2]),
    'guide-keep-speed-for-everything-else': ('Leave a little bandwidth.', 'Keep a call or another application comfortable.', HELP['connections-and-speed'][2]),
    'guide-resume-broken-download': ('Pick up where you left off.', 'Give an interrupted file another chance.', [
        ('Keep the partial file', 'Do not delete or move the partial download and its saved state. Swoopdl uses that information to continue a supported transfer.'),
        ('Check the original source', 'Confirm that the original link still works and the file has not changed. Refresh an expired link using the original source.'),
        ('Edit connection settings', 'In the development build, open Options > Connection > Site rules to set request headers and User-Agent by site. For one stopped HTTP or HTTPS download, open File Properties > Connection. Keep secrets out of these plain-text fields.'),
        ('Choose resume', 'Select the download and resume it. If the server cannot resume or the source changed, you may need a new transfer.')]),
    'guide-find-in-long-list': ('Find that one file.', 'Keep a long download list useful.', [
        ('Use the list search', 'Search for a recognizable part of the file name. Check categories and completion state if the file is not immediately visible.'),
        ('Organize related files', 'Use categories and consistent destination folders for related work. Remove finished entries only after checking that the files are saved where you expect.')]),
    'guide-usb-stick': ('Take your downloads with you.', 'A few checks before using a portable folder.', [
        ('Keep the application together', 'If you have a portable build, keep its application files together in a writable folder. Leave enough space for downloads and saved state.'),
        ('Check browser setup separately', 'Browser integration needs local native messaging registration and browser approval on each computer. Skip browser setup if you want to avoid those changes.'),
        ('Pause before unplugging', 'Stop active transfers and quit Swoopdl before safely ejecting a removable drive.')]),
    'guide-video-from-page': ('Save a supported video.', 'Choose an available format from the original page.', [
        ('Paste a page link', 'Copy the address of a supported video page and add it in Swoopdl. Only download content you are allowed to save.'),
        ('Save subtitles only', 'In the development build, select Subtitles only in Download video. You can also open the picker from the browser video menu. Review the suggested language and choose Download Now. Swoopdl saves the subtitle file without downloading the video.'),
        ('Choose a format', 'Review the formats and quality levels that the source makes available. Video support uses yt-dlp, with FFmpeg for supported merging tasks.'),
        ('Let the tools finish', 'Helper tools may need to be downloaded on first use. Keep enough space for video, audio, and their merged output.')]),
    'keyboard-shortcuts': ('Keep your hands on the keys.', 'Move through the application with the keyboard.', [
        ('Navigate controls', 'Use Tab and Shift+Tab to move between controls. Use Enter or Space to activate a focused button and Escape to dismiss supported dialogs.'),
        ('Check menus for shortcuts', 'Application menus show the shortcuts available in your build. Operating-system shortcuts and screen-reader behavior can vary by platform.')]),
    'site-grabber': ('Site Grabber', 'Find files or save a site for offline reading.', [
        ('Create a project', 'Open Site Grabber, enter a starting page, and choose a destination and rules for the project.'),
        ('Choose a mode', 'Explore files to review results and queue selected downloads. Choose offline capture to save pages and their resources together.')]),
    'hugging-face': ('Hugging Face', 'Find models and datasets and choose the files you need.', [
        ('Find a repository', 'Search for a model or dataset, or open its repository link in Swoopdl.'),
        ('Select files', 'Pick the files or GGUF variant to download. Use an access token for gated repositories and review the destination before starting.')]),
}

HELP_FEATURES = {
    'adding-downloads': 'batch', 'download-list': 'categories', 'video': 'video', 'torrents': 'torrents',
    'torrent-security': 'torrents', 'options': 'dns-proxies', 'portable': 'systems',
    'browser-help': 'browser-extension', 'themes': 'themes', 'languages': 'languages',
    'link-grabber': 'link-grabber', 'remote-control': 'remote', 'server': 'server',
    'galleries': 'galleries', 'debrid': 'debrid', 'crash-reports': 'crash-reports',
    'ai-assistants': 'ai-assistants', 'command-line': 'command-line',
}


def extra_pages(write, article, icon, esc):
    intro = '<section class="page-hero container"><h1>Desktop themes</h1><p class="lead">Choose a theme in View → Theme. Use View → Dark Mode support and View → Always dark to change its appearance.</p></section>'
    cards = ''.join(f'<section class="theme-card"><h2>{esc(name)}</h2><div class="theme-previews">' + ''.join(
        f'<figure data-theme-preview="{mode}"><a data-gallery-link href="/assets/themes/{slug}-{mode}.webp"><img src="/assets/themes/{slug}-{mode}.webp" '
        f'alt="{esc(name)} theme in {mode} mode" width="{THEME_IMAGE_SIZES.get(slug, (930, 500))[0]}" '
        f'height="{THEME_IMAGE_SIZES.get(slug, (930, 500))[1]}" loading="lazy"></a><figcaption>{mode.title()}</figcaption></figure>'
        for mode in ('light', 'dark')) + '</div></section>' for slug, name in THEMES)
    gallery = ('<div class="container section-bottom" data-gallery><fieldset class="gallery-controls" hidden>'
               '<legend>Preview appearance</legend><label><input type="radio" name="preview-mode" value="light"> Light</label>'
               '<label><input type="radio" name="preview-mode" value="dark"> Dark</label></fieldset>'
               '<div class="theme-gallery">' + cards + '</div>'
               '<dialog class="gallery-dialog" aria-label="Theme screenshot"><button type="button" class="gallery-close">Close</button>'
               '<img alt=""></dialog></div>')
    authoring = '<p class="container"><a class="text-link" href="/developers/themes.html">Create a custom theme</a></p>'
    write('/themes.html', 'Desktop themes', 'Explore real Swoopdl light and dark theme screenshots.', intro + authoring + gallery)
    language_cards = ''.join(f'<a class="language-card" data-language-choice="{item["code"]}" href="?lang={item["code"]}" dir="auto"><strong lang="{item["code"]}" translate="no">{esc(item["native"])}</strong><span lang="en" translate="no">{esc(item["english"])}</span><small translate="no">{esc(item["code"])}</small><small data-language-coverage hidden></small></a>' for item in languages())
    write('/languages.html', 'Languages', 'Choose from the same language list as the Swoopdl application.',
          '<section class="page-hero container"><h1>Languages</h1><p class="lead">Choose from the same 86 languages as the application. Your choice follows you across the website.</p><p class="development-note">Percentages show website translation coverage. Untranslated content appears in English.</p></section>'
          '<section class="container section-bottom" data-directory><label class="directory-search" hidden>Search languages<input type="search" data-directory-search></label>'
          '<p role="status" data-directory-empty hidden>No languages found</p><div class="language-directory">' + language_cards + '</div></section>')
    write('/news.html', 'Development status', 'Current Swoopdl source version and package availability.', article(
        'Development status', 'Swoopdl releases and platform availability.', [
            ('Published packages', '[[PACKAGE_HELP]]'),
            ('Current source version', 'The source checkout is at version [[VERSION]].'),
            UNFINISHED_DOWNLOAD_PREVIEW,
            DOWNLOAD_LIST_BACKUP_PREVIEW,
            ARCHIVE_PREVIEW,
            ARXIV_PREVIEW,
            BILIBILI_PREVIEW,
            MANIFEST_AUDIO_PREVIEW,
            SMOOTH_STREAMING_PREVIEW,
            ('0.2.3 · Live recording controls', 'Record supported live HLS streams to MKV. Set a time limit, adjust playlist refresh timing, or choose how many existing segments to capture before following the stream.'),
            LIVE_RECORDING_PREVIEW,
            ('0.2.2 changes', 'Added resumable eD2k downloads, GitHub download mirrors with checksum verification, and broader browser capture.'),
            ('0.2.1 · December 8, 2026', 'Added resumable HLS and DASH downloads, per-host download profiles, and configuration backup and restore.'),
            ('0.2.0 · December 3, 2026', 'Added HTTP mirror failover with checksum verification and Metalink import.'),
            ('0.1.9 · December 2, 2026', 'Expanded browser extension packaging, added Hugging Face downloads, and introduced an experimental Apple Silicon build.'),
            ('Platform support', 'Swoopdl supports Windows and Linux. The Apple Silicon build for macOS is experimental.'),
        ], label='Swoopdl', extra='<p>[[RELEASES_LINK]]</p><p><a class="button" href="/download.html">Downloads and WinGet availability ' + icon('arrow') + '</a></p>'))
    write('/contributors.html', 'Built on shared work', 'Swoopdl credits and open-source foundations.', article('Shared work. A new direction.', 'Credits and contributors', [('Software authorship', 'Copyright © 2026 Ahmed Nefzaoui and contributors. Existing authorship, license notices, and third-party obligations remain part of the source.'), ('Swoopdl identity', 'This website uses the approved Swoopdl blue and teal artwork from the project. Its interface illustrations and flowing background artwork are original website assets.'), ('Open-source foundations', 'The software and website rely on open-source work. The license page provides the software license, font license, and third-party list.')], label='Swoopdl', extra='<a class="button" href="/license.html">Open-source licenses ' + icon('arrow') + '</a>'))
def help_pages():
    guides = {**HELP, **GUIDES}
    for slug, feature_slug in HELP_FEATURES.items():
        if slug in ('themes', 'languages'):
            continue
        feature = next(row for row in FEATURES if row[0] == feature_slug)
        blocks = [('Use this feature', feature[4]), ('Keep the basics in view', 'Check your source link, destination folder, free disk space, and any optional integration settings before starting a large task.')]
        if slug == 'browser-help':
            setup, *_, capture, _ = HELP['browser-integration'][2]
            blocks = [(*setup, 'not-installed'), (*capture, 'options')]
        if slug == 'video':
            blocks.extend([
                BILIBILI_PREVIEW,
                MANIFEST_AUDIO_PREVIEW,
                SMOOTH_STREAMING_PREVIEW,
                ('Record a live stream with 0.2.3', 'Look up a live page or paste a direct .m3u8 link into the video dialog. Select an MKV recording quality and click Record now. Version 0.2.3 requires FFmpeg and an unencrypted HLS stream that carries video and audio together.'),
                LIVE_RECORDING_PREVIEW,
                ('Set a time limit', 'Enter seconds, M:SS, or H:MM:SS. The timer starts when Swoopdl saves the first segment. Leave the field blank to record until the stream ends or you click Stop and save.'),
                ('Adjust playlist refresh and initial segments', 'Open Advanced to set a minimum playlist refresh interval in seconds or choose how many recent segments to capture at the start. Leave the fields blank to follow the playlist timing and start near the live edge. Set Initial segments to 0 to wait for new segments.'),
                ('Save the recording', 'The progress window shows elapsed time and captured bytes. Swoopdl saves the recording as an MKV file. If finalizing fails, click Resume to retry using the captured segments.'),
            ])
        if slug == 'adding-downloads':
            blocks.append(ARXIV_PREVIEW)
        guides[slug] = (feature[1], feature[2], blocks)
    return guides
