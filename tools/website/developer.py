"""Publish the curated developer manuals using the site's standard-library builder."""
from __future__ import annotations

from html import escape
from pathlib import PurePosixPath
import posixpath
import re
from urllib.parse import quote, unquote, urlsplit, urlunsplit


MANUALS = {
    'CONTRIBUTING.md': ('/contributing.html', 'Build and contribute', 'Build from source, run checks, and submit changes.'),
    'docs/ARCHITECTURE.md': ('/developers/architecture.html', 'Architecture', 'Explore the desktop app, download engine, browser integration, and automation.'),
    'docs/SOURCE_GUIDE.md': ('/developers/source-guide.html', 'Source guide', 'Find the implementation, settings, and tests behind each feature.'),
    'docs/themes.md': ('/developers/themes.html', 'Theme authoring', 'Create, test, and share a custom Swoopdl theme.'),
    'docs/theme-reference.md': ('/developers/theme-reference.html', 'Theme reference', 'Look up layout settings, control styles, sizes, and color roles.'),
    'website/README.md': ('/developers/website.html', 'Website development', 'Build and test the website, edit content, and manage translations.'),
    'tools/dev/ci/README.md': ('/developers/local-ci.html', 'Local CI', 'Run the repository workflow checks on a development machine.'),
    'docs/command-line.md': ('/developers/command-line.html', 'Command line and automation', 'Use the desktop switches, standalone CLI, and automation commands.'),
    'docs/ai-assistants.md': ('/developers/mcp.html', 'MCP integration', 'Configure the MCP server and look up its automation tools.'),
}

INLINE = re.compile(r'`([^`]+)`|\[([^\]\n]+)\]\(([^)\s]+)\)|\*\*(.+?)\*\*|(?<!\w)\*([^*\n]+)\*(?!\w)')
LIST = re.compile(r'^ {0,3}([-*+] |\d+\. )(.*)')
TABLE_RULE = re.compile(r'^\s*\|?\s*:?-{3,}:?\s*(?:\|\s*:?-{3,}:?\s*)+\|?\s*$')


def document_url(source, link, repository, help_routes):
    parsed = urlsplit(link)
    if parsed.scheme:
        return link if parsed.scheme in {'https', 'http', 'mailto'} else None
    if parsed.netloc or parsed.path.startswith('/'):
        return None
    if not parsed.path:
        return link
    parent = posixpath.dirname(source)
    target = posixpath.normpath(posixpath.join(parent, unquote(parsed.path)))
    if target in MANUALS:
        path = MANUALS[target][0]
    elif target == 'docs/README.md':
        path = '/help/'
    elif target in help_routes:
        path = help_routes[target]
    elif repository and not target.startswith('../'):
        mode = 'tree' if parsed.path.endswith('/') or not PurePosixPath(target).suffix else 'blob'
        return f'{repository}/{mode}/HEAD/{quote(target, safe="/")}' + (f'#{parsed.fragment}' if parsed.fragment else '')
    else:
        return None
    return urlunsplit(('', '', path, parsed.query, parsed.fragment))


def render_markdown(markdown, resolve):
    """Render the Markdown used in the selected manuals. Raw HTML stays escaped."""
    def inline(line, *, table=False):
        result = []
        at = 0
        for match in INLINE.finditer(line):
            result.append(escape(line[at:match.start()]))
            code, label, url, strong, emphasis = match.groups()
            if code is not None:
                token = ' class="table-token"' if table and not any(char.isspace() for char in code) else ''
                result.append(f'<code translate="no"{token}>{escape(code)}</code>')
            elif url is not None:
                href = resolve(url)
                label = inline(label, table=table)
                result.append(f'<a href="{escape(href)}">{label}</a>' if href else label)
            elif strong is not None:
                result.append(f'<strong>{inline(strong, table=table)}</strong>')
            else:
                result.append(f'<em>{escape(emphasis)}</em>')
            at = match.end()
        result.append(escape(line[at:]))
        return ''.join(result)

    lines = markdown.splitlines()
    blocks, contents, ids = [], [], set()
    title = ''
    at = 0
    while at < len(lines):
        line = lines[at]
        at += 1
        if not line.strip():
            continue
        if line.startswith('```'):
            code = []
            while at < len(lines) and not lines[at].startswith('```'):
                code.append(lines[at])
                at += 1
            at += 1
            blocks.append('<pre dir="ltr" translate="no"><code>' + escape('\n'.join(code)) + '</code></pre>')
            continue
        if heading := re.fullmatch(r'(#{1,6}) (.+)', line):
            marks, label = heading.groups()
            if len(marks) == 1 and not title:
                title = label
                continue
            depth = max(2, len(marks))
            plain = re.sub(r'[`*]', '', label)
            slug = re.sub(r'[^\w -]', '', plain.lower()).replace(' ', '-')
            anchor = slug
            suffix = 1
            while anchor in ids:
                anchor = f'{slug}-{suffix}'
                suffix += 1
            ids.add(anchor)
            if depth == 2:
                contents.append((anchor, plain))
            blocks.append(f'<h{depth} id="{anchor}">{inline(label)}</h{depth}>')
            continue
        if at < len(lines) and '|' in line and TABLE_RULE.fullmatch(lines[at]):
            def row(text, tag):
                cells = re.split(r'(?<!\\)\|', text.strip().strip('|'))
                scope = ' scope="col"' if tag == 'th' else ''
                return '<tr>' + ''.join(
                    f'<{tag}{scope}>{inline(cell.strip(), table=True)}</{tag}>'
                    for cell in cells
                ) + '</tr>'

            at += 1
            rows = []
            while at < len(lines) and lines[at].lstrip().startswith('|'):
                rows.append(row(lines[at], 'td'))
                at += 1
            blocks.append('<p class="developer-table-hint" hidden>Scroll horizontally to see all columns.</p>'
                          '<div class="developer-table" tabindex="0" role="region" aria-label="Reference table"><table><thead>'
                          + row(line, 'th') + '</thead><tbody>' + ''.join(rows) + '</tbody></table></div>')
            continue
        if item := LIST.match(line):
            tag = 'ol' if item[1][0].isdigit() else 'ul'
            items = []
            while item and ('ol' if item[1][0].isdigit() else 'ul') == tag:
                parts = [item[2]]
                while at < len(lines) and lines[at].startswith('  ') and not LIST.match(lines[at]):
                    parts.append(lines[at].strip())
                    at += 1
                items.append('<li>' + inline(' '.join(parts)) + '</li>')
                item = LIST.match(lines[at]) if at < len(lines) else None
                if item and ('ol' if item[1][0].isdigit() else 'ul') == tag:
                    at += 1
            blocks.append(f'<{tag}>' + ''.join(items) + f'</{tag}>')
            continue
        text = [line]
        while at < len(lines) and lines[at].strip() and not (
            lines[at].startswith(('#', '```')) or LIST.match(lines[at])
        ):
            text.append(lines[at].strip())
            at += 1
        blocks.append('<p>' + inline(' '.join(text)) + '</p>')
    return title, ''.join(blocks), contents


def developer_pages(root, write, documentation_article, documentation_directory, repository, help_routes):
    def navigation(current):
        return ''.join(
            f'<li><a href="{path}"' + (' aria-current="page"' if current == path else '') + f'>{escape(label)}</a></li>'
            for path, label, _ in MANUALS.values()
        )

    groups = {
        'Building and contributing': ('CONTRIBUTING.md', 'tools/dev/ci/README.md', 'website/README.md'),
        'Architecture and source': ('docs/ARCHITECTURE.md', 'docs/SOURCE_GUIDE.md'),
        'Themes': ('docs/themes.md', 'docs/theme-reference.md'),
        'Automation': ('docs/command-line.md', 'docs/ai-assistants.md'),
    }
    sections = []
    for heading, sources in groups.items():
        entries = ''.join(
            f'<li><a href="{path}">{escape(label)}</a><p>{escape(summary)}</p></li>'
            for path, label, summary in (MANUALS[source] for source in sources)
        )
        sections.append(f'<section class="help-index-group"><h2>{heading}</h2><ul>{entries}</ul></section>')
    intro = 'Build Swoopdl, contribute changes, and create custom themes.'
    write('/developers/', 'Developer documentation', intro,
          documentation_directory('Developer documentation', intro, ''.join(sections),
                                  'Search developer guides', 'No matching developer guides.',
                                  attrs=' lang="en" dir="ltr" translate="no"'))
    for source, (path, label, summary) in MANUALS.items():
        markdown = (root / source).read_text('utf-8-sig')
        title, content, headings = render_markdown(
            markdown, lambda link: document_url(source, link, repository, help_routes)
        )
        toc = ''.join(f'<a href="#{anchor}">{escape(heading)}</a>' for anchor, heading in headings)
        source_link = f'<p><a href="{escape(repository)}/blob/HEAD/{quote(source)}">View source</a></p>' if repository else ''
        write(path, title or label, summary,
              documentation_article(title or label, '<div class="developer-content">' + content + '</div>',
                                    toc, 'Developer guides',
                                    '<ul><li><a href="/developers/">Developer documentation</a></li>'
                                    + navigation(path) + '</ul>' + source_link,
                                    intro=summary, attrs=' lang="en" dir="ltr" translate="no"'))
