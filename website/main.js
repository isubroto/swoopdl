/* Swoopdl website interactions. Content and navigation remain usable without JavaScript. */
(function () {
  'use strict';
  var root = document.documentElement;
  var scheme = window.matchMedia('(prefers-color-scheme: dark)');
  var button = document.querySelector('.theme-toggle');
  function tr(value) { return window.SwoopdlTranslate ? window.SwoopdlTranslate(value) : value; }
  function currentTheme() {
    return root.getAttribute('data-theme') || (scheme.matches ? 'dark' : 'light');
  }
  function updateThemeButton() {
    if (!button) return;
    var dark = currentTheme() === 'dark';
    button.setAttribute('aria-label', tr(dark ? 'Switch to light theme' : 'Switch to dark theme'));
    button.setAttribute('aria-pressed', String(dark));
    button.setAttribute('title', tr(dark ? 'Switch to light theme' : 'Switch to dark theme'));
    var manual = root.hasAttribute('data-theme');
    document.querySelectorAll('meta[name="theme-color"]').forEach(function (meta, index) {
      var variant = index === 0 ? 'light' : 'dark';
      meta.media = manual ? (variant === currentTheme() ? 'all' : 'not all') : '(prefers-color-scheme: ' + variant + ')';
    });
    var heroSource = document.querySelector('.hero-screenshot source');
    if (heroSource) heroSource.media = manual ? (dark ? 'all' : 'not all') : '(prefers-color-scheme: dark)';
  }
  if (button) {
    button.hidden = false;
    button.addEventListener('click', function () {
      var next = currentTheme() === 'dark' ? 'light' : 'dark';
      root.setAttribute('data-theme', next);
      try { localStorage.setItem('swoopdl-theme', next); } catch (e) { /* Keep the current page usable when storage is unavailable. */ }
      updateThemeButton();
    });
    if (scheme.addEventListener) scheme.addEventListener('change', updateThemeButton);
    updateThemeButton();
    document.addEventListener('swoopdl:language', updateThemeButton);
  }

  var menu = document.querySelector('.mobile-menu');
  if (menu) {
    var summary = menu.querySelector('summary');
    menu.addEventListener('toggle', function () {
      summary.setAttribute('aria-label', tr(menu.open ? 'Close navigation' : 'Open navigation'));
    });
    document.addEventListener('click', function (event) {
      if (menu.open && !menu.contains(event.target)) menu.open = false;
    });
    document.addEventListener('keydown', function (event) {
      if (event.key === 'Escape' && menu.open) {
        menu.open = false;
        summary.focus();
      }
    });
    menu.querySelectorAll('a').forEach(function (link) {
      link.addEventListener('click', function () { menu.open = false; });
    });
  }

  var previews = {
    files: { icon: 'folder', label: 'Ready for the next thing', title: 'Weekend collection.zip', description: 'A big file. A little more control.', stat: '68% downloaded', meta: 'Resume supported', note: 'Your progress stays with you.' },
    torrents: { icon: 'torrent', label: 'All the pieces, together', title: 'Linux desktop.iso', description: 'Set priorities for files and folders.', stat: '68% downloaded', meta: 'Torrent download', note: 'Choose Normal, High, or Maximum. Skip files you don’t need.' },
    video: { icon: 'video', label: 'From a page to your collection', title: 'A little inspiration.mp4', description: 'Choose an available format and quality. If a playlist stops early, see how many videos were listed and the last warning from yt-dlp, when available.', stat: '68% downloaded', meta: 'Video + audio', note: 'With no adapter selected, No proxy/socks bypasses inherited proxies for yt-dlp and gallery-dl.' }
  };
  var tabGroup = document.querySelector('[data-tabs]');
  if (tabGroup) {
    var tabs = Array.from(tabGroup.querySelectorAll('[data-tab]'));
    function choose(tab) {
      var data = previews[tab.getAttribute('data-tab')];
      if (!data) return;
      tabs.forEach(function (item) { item.setAttribute('aria-pressed', String(item === tab)); });
      Object.keys(data).forEach(function (key) {
        var target = document.querySelector('[data-preview-' + key + ']');
        if (!target) return;
        if (key === 'icon') target.setAttribute('href', '/assets/icons.svg#' + data[key]);
        else {
          target.textContent = tr(data[key]);
          var fallback = document.documentElement.lang !== 'en' && window.SwoopdlHasTranslation && !window.SwoopdlHasTranslation(data[key]);
          if (fallback) {
            target.setAttribute('data-english-fallback', ''); target.lang = 'en'; target.dir = 'ltr';
          } else {
            target.removeAttribute('data-english-fallback'); target.removeAttribute('lang'); target.removeAttribute('dir');
          }
        }
      });
    }
    tabs.forEach(function (tab, index) {
      tab.addEventListener('click', function () { choose(tab); });
      tab.addEventListener('keydown', function (event) {
        var target = index;
        if (event.key === 'ArrowDown' || event.key === 'ArrowRight') target = (index + 1) % tabs.length;
        else if (event.key === 'ArrowUp' || event.key === 'ArrowLeft') target = (index + tabs.length - 1) % tabs.length;
        else if (event.key === 'Home') target = 0;
        else if (event.key === 'End') target = tabs.length - 1;
        else return;
        event.preventDefault();
        tabs[target].focus();
        choose(tabs[target]);
      });
    });
    document.addEventListener('swoopdl:language', function () {
      choose(tabGroup.querySelector('[aria-pressed="true"]') || tabs[0]);
    });
  }

  var mobileNote = document.querySelector('[data-mobile-note]');
  var agent = navigator.userAgent;
  var hints = navigator.userAgentData;
  var mobile = (hints && hints.mobile) || /android|iphone|ipad|ipod|mobile/i.test(agent) ||
    (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
  if (mobileNote) mobileNote.hidden = !mobile;
  function recommend(platform) {
    var card = document.getElementById(platform);
    var badge = card && card.querySelector('[data-recommended]');
    if (badge) {
      badge.hidden = false;
      card.classList.add('is-recommended');
      card.parentNode.prepend(card);
    }
    var download = document.querySelector('[data-download-for="' + platform + '"]');
    if (download) {
      document.querySelector('[data-download-default]').hidden = true;
      download.hidden = false;
    }
  }
  if (!mobile && (mobileNote || document.querySelector('[data-download-default]'))) {
    var os = (hints && hints.platform) || agent;
    var desktop = /windows/i.test(os) ? 'windows' : /macintosh|macos/i.test(os) ? 'macos' :
      /linux/i.test(os) ? 'linux' : '';
    function recommendDesktop(architecture) {
      if (!desktop) return;
      if (architecture === 'arm') recommend(desktop === 'macos' ? desktop : desktop + '-arm64');
      if (architecture === 'x86' && desktop !== 'macos') recommend(desktop);
    }
    function fallbackArchitecture() {
      var platform = agent + ' ' + navigator.platform;
      if (/\b(?:arm64|aarch64)\b/i.test(platform)) recommendDesktop('arm');
      else if (/\b(?:x64|x86_64|amd64|WOW64)\b/i.test(platform)) recommendDesktop('x86');
    }
    if (desktop && hints && hints.getHighEntropyValues) {
      hints.getHighEntropyValues(['architecture', 'bitness']).then(function (device) {
        if (!device.architecture || !device.bitness) fallbackArchitecture();
        else if (device.bitness === '64') recommendDesktop(device.architecture);
      }, fallbackArchitecture);
    } else {
      fallbackArchitecture();
    }
  }

  var helpNavigation = document.querySelector('[data-help-navigation]');
  if (helpNavigation) {
    var wideHelp = window.matchMedia('(min-width: 761px)');
    if (wideHelp.matches) helpNavigation.open = true;
    wideHelp.addEventListener('change', function () { helpNavigation.open = wideHelp.matches; });
  }

  document.querySelectorAll('[data-directory]').forEach(function (directory) {
    var search = directory.querySelector('[data-directory-search]');
    var groups = directory.querySelectorAll('.help-index-group');
    var entries = directory.querySelectorAll('.help-index-group li, .language-card');
    var names = Array.from(entries, function (entry) { return entry.textContent; });
    search.closest('label').hidden = false;
    function filterDirectory() {
      var query = search.value.trim().toLocaleLowerCase();
      var matches = 0;
      entries.forEach(function (entry, index) {
        entry.hidden = !(entry.textContent + ' ' + names[index]).toLocaleLowerCase().includes(query);
        if (!entry.hidden) matches++;
      });
      groups.forEach(function (group) { group.hidden = !group.querySelector('li:not([hidden])'); });
      directory.querySelector('[data-directory-empty]').hidden = matches > 0;
    }
    search.addEventListener('input', filterDirectory);
    document.addEventListener('swoopdl:language', filterDirectory);
  });

  if ('ResizeObserver' in window) {
    var tableObserver = new ResizeObserver(function (entries) {
      entries.forEach(function (entry) {
        var region = entry.target.closest('.developer-table');
        region.previousElementSibling.hidden = region.scrollWidth <= region.clientWidth + 1;
      });
    });
    document.querySelectorAll('.developer-table').forEach(function (region) {
      tableObserver.observe(region);
      tableObserver.observe(region.firstElementChild);
    });
  }

  var gallery = document.querySelector('[data-gallery]');
  if (gallery) {
    var controls = gallery.querySelector('.gallery-controls');
    var dialog = gallery.querySelector('dialog');
    var image = dialog.querySelector('img');
    var trigger;
    function showPreviews(mode) {
      controls.querySelector('[value="' + mode + '"]').checked = true;
      gallery.querySelectorAll('[data-theme-preview]').forEach(function (preview) {
        preview.hidden = preview.dataset.themePreview !== mode;
      });
    }
    controls.hidden = false;
    gallery.classList.add('is-filtered');
    showPreviews(currentTheme());
    controls.addEventListener('change', function (event) { showPreviews(event.target.value); });
    if (typeof dialog.showModal === 'function') {
      gallery.addEventListener('click', function (event) {
        var link = event.target.closest('[data-gallery-link]');
        if (!link || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        trigger = link;
        image.src = link.href;
        image.alt = link.querySelector('img').alt;
        dialog.showModal();
      });
      dialog.querySelector('button').addEventListener('click', function () { dialog.close(); });
      dialog.addEventListener('click', function (event) { if (event.target === dialog) dialog.close(); });
      dialog.addEventListener('close', function () {
        image.removeAttribute('src');
        trigger.focus();
      });
    }
  }
  document.querySelectorAll('.desktop-nav a, .mobile-menu nav a').forEach(function (link) {
    var path = window.location.pathname;
    var destination = link.getAttribute('href');
    if (path === destination || (destination.endsWith('/') && path.indexOf(destination) === 0)) link.setAttribute('aria-current', 'page');
  });
})();
