// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Kiseki documentation site: theme switch, diagram rendering, navigation.
// Plain script (no modules) so the pages work from file://.
(function () {
  'use strict';
  var root = document.documentElement;
  var KEY = 'kiseki-docs-theme';

  // ------------------------------------------------------------ theme

  function systemDark() {
    return window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
  }
  function isDark() {
    var t = root.dataset.theme;
    return t ? t === 'dark' : systemDark();
  }
  function labelToggles() {
    var text = isDark() ? 'Light theme' : 'Dark theme';
    document.querySelectorAll('[data-theme-label]').forEach(function (el) {
      el.textContent = text;
    });
    document.querySelectorAll('[data-theme-toggle]').forEach(function (b) {
      b.setAttribute('title', 'Switch to the ' + text.toLowerCase());
    });
  }
  document.querySelectorAll('[data-theme-toggle]').forEach(function (b) {
    b.addEventListener('click', function () {
      var next = isDark() ? 'light' : 'dark';
      root.dataset.theme = next;
      try {
        localStorage.setItem(KEY, next);
      } catch (e) {
        /* private mode: the choice lasts for this page only */
      }
      labelToggles();
      renderDiagrams();
    });
  });
  if (window.matchMedia) {
    window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', function () {
      if (!root.dataset.theme) {
        labelToggles();
        renderDiagrams();
      }
    });
  }
  labelToggles();

  // ------------------------------------------------------------ diagrams

  var css = function (name) {
    return getComputedStyle(root).getPropertyValue(name).trim();
  };

  // The Mermaid theme is built from the page's own colours, so diagrams
  // follow the theme. Nodes marked `:::host`, `:::device` or `:::wire` in
  // the Markdown take the three meaning colours; unmarked nodes are neutral.
  function mermaidConfig() {
    var sans = "'Atkinson Hyperlegible Next', 'Segoe UI', system-ui, sans-serif";
    var paper = css('--paper'), panel = css('--panel'), ink = css('--ink'),
      soft = css('--ink-soft'), muted = css('--muted'), rule = css('--rule');
    var kinds = ['host', 'device', 'wire', 'motionctx', 'irqctx', 'threadctx'].map(function (k) {
      var sel = '.node.' + k + ' ';
      var shapes = ['rect', 'polygon', 'circle', 'ellipse', 'path'].map(function (s) {
        return sel + s;
      }).join(',');
      return shapes + '{fill:' + css('--' + k + '-bg') + ' !important;stroke:' + css('--' + k) + ' !important;}';
    }).join('');
    return {
      startOnLoad: false,
      securityLevel: 'strict',
      theme: 'base',
      fontFamily: sans,
      themeVariables: {
        darkMode: isDark(),
        fontFamily: sans,
        fontSize: '15px',
        background: paper,
        primaryColor: panel,
        primaryTextColor: ink,
        primaryBorderColor: muted,
        secondaryColor: panel,
        secondaryTextColor: ink,
        secondaryBorderColor: muted,
        tertiaryColor: paper,
        tertiaryTextColor: soft,
        tertiaryBorderColor: rule,
        lineColor: soft,
        textColor: ink,
        mainBkg: panel,
        nodeBorder: muted,
        clusterBkg: 'transparent',
        clusterBorder: rule,
        titleColor: soft,
        edgeLabelBackground: paper,
        actorBkg: panel,
        actorBorder: muted,
        actorTextColor: ink,
        actorLineColor: rule,
        signalColor: soft,
        signalTextColor: ink,
        labelBoxBkgColor: panel,
        labelBoxBorderColor: muted,
        labelTextColor: ink,
        loopTextColor: soft,
        noteBkgColor: css('--wire-bg'),
        noteBorderColor: css('--wire'),
        noteTextColor: ink,
        activationBkgColor: panel,
        activationBorderColor: muted,
        sequenceNumberColor: paper,
        labelColor: ink,
        altBackground: panel,
        stateBkg: panel,
        stateLabelColor: ink,
        transitionColor: soft,
        transitionLabelColor: ink,
        compositeBackground: paper,
        compositeBorder: rule,
        specialStateColor: soft,
        innerEndBackground: paper,
      },
      themeCSS:
        kinds +
        '.node rect,.node polygon,.node circle,.node path,.actor,.cluster rect,.note,' +
        '.stateGroup rect,g.stateGroup rect,.state-note rect{stroke-width:1.25px;}' +
        '.node rect,.actor{rx:5px;ry:5px;}' +
        '.cluster rect{stroke-dasharray:4 3;rx:7px;ry:7px;}' +
        '.cluster-label,.cluster .nodeLabel{font-weight:700;}' +
        '.flowchart-link,.messageLine0,.messageLine1,.transition{stroke-width:1.25px;}' +
        '.edgeLabel,.messageText,.noteText,.loopText{font-size:13px;}' +
        '.messageText{stroke:none;}' +
        '.actor-line{stroke-dasharray:2 4;}',
      flowchart: {
        htmlLabels: true,
        wrappingWidth: 320,
        useMaxWidth: true,
        curve: 'basis',
        padding: 14,
        nodeSpacing: 36,
        rankSpacing: 46,
        diagramPadding: 10,
      },
      sequence: {
        useMaxWidth: true,
        diagramMarginX: 12,
        diagramMarginY: 12,
        actorMargin: 46,
        boxMargin: 8,
        messageMargin: 34,
        mirrorActors: false,
        noteMargin: 10,
        wrap: false,
        width: 160,
      },
      state: { useMaxWidth: true, padding: 10 },
    };
  }

  var figures = Array.prototype.slice.call(document.querySelectorAll('.diagram-canvas'));
  figures.forEach(function (c) {
    var pre = c.querySelector('.mermaid-src');
    c.dataset.src = pre ? pre.textContent : '';
  });
  var renderCount = 0;
  var rendering = Promise.resolve();

  function renderDiagrams() {
    if (!figures.length || !window.mermaid) return rendering;
    rendering = rendering.then(function () {
      var fonts = document.fonts
        ? Promise.all([
            document.fonts.load("15px 'Atkinson Hyperlegible Next'"),
            document.fonts.load("700 15px 'Atkinson Hyperlegible Next'"),
          ]).catch(function () {})
        : Promise.resolve();
      return fonts.then(function () {
        window.mermaid.initialize(mermaidConfig());
        var chain = Promise.resolve();
        figures.forEach(function (c) {
          chain = chain.then(function () {
            var id = 'diagram-' + ++renderCount;
            return window.mermaid.render(id, c.dataset.src).then(
              function (out) {
                c.innerHTML = out.svg;
                c.classList.remove('failed');
                var svg = c.querySelector('svg');
                if (svg) {
                  svg.removeAttribute('height');
                  // Wide diagrams keep their natural size and scroll.
                  var natural = parseFloat((svg.style.maxWidth || '').replace('px', ''));
                  c.classList.toggle('wide', natural > c.clientWidth * 1.35);
                  if (natural > c.clientWidth * 1.35) svg.style.width = natural + 'px';
                }
              },
              function (err) {
                // Leave the source readable if a diagram does not parse.
                c.classList.add('failed');
                c.innerHTML = '';
                var pre = document.createElement('pre');
                pre.className = 'mermaid-src';
                pre.textContent = c.dataset.src;
                c.appendChild(pre);
                var stray = document.getElementById('d' + id);
                if (stray) stray.remove();
                console.error('diagram failed', err);
              }
            );
          });
        });
        return chain.then(function () {
          root.dataset.diagrams = 'done';
        });
      });
    });
    return rendering;
  }
  renderDiagrams();

  // Print in the light palette whatever the screen theme is.
  var beforePrintTheme = null;
  window.addEventListener('beforeprint', function () {
    if (isDark()) {
      beforePrintTheme = root.dataset.theme || '';
      root.dataset.theme = 'light';
      renderDiagrams();
    }
  });
  window.addEventListener('afterprint', function () {
    if (beforePrintTheme !== null) {
      if (beforePrintTheme) root.dataset.theme = beforePrintTheme;
      else delete root.dataset.theme;
      beforePrintTheme = null;
      renderDiagrams();
    }
  });

  // Click a diagram to see it large.
  var dialog = document.querySelector('[data-zoom]');
  var zoomCanvas = document.querySelector('[data-zoom-canvas]');
  if (dialog && dialog.showModal) {
    figures.forEach(function (c) {
      c.setAttribute('tabindex', '0');
      c.setAttribute('title', 'Click to enlarge');
      function open() {
        var svg = c.querySelector('svg');
        if (!svg) return;
        var copy = svg.cloneNode(true);
        copy.removeAttribute('id');
        copy.style.maxWidth = 'none';
        copy.style.width = '100%';
        zoomCanvas.innerHTML = '';
        zoomCanvas.appendChild(copy);
        dialog.showModal();
      }
      c.addEventListener('click', open);
      c.addEventListener('keydown', function (e) {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          open();
        }
      });
    });
    dialog.addEventListener('click', function (e) {
      if (e.target === dialog || e.target.closest('[data-zoom-close]')) dialog.close();
    });
  }

  // ------------------------------------------------------------ navigation

  var menu = document.querySelector('[data-menu]');
  if (menu) {
    var setOpen = function (open) {
      document.body.classList.toggle('nav-open', open);
      menu.setAttribute('aria-expanded', String(open));
    };
    menu.addEventListener('click', function () {
      setOpen(!document.body.classList.contains('nav-open'));
    });
    document.addEventListener('click', function (e) {
      if (!document.body.classList.contains('nav-open')) return;
      if (!e.target.closest('.sidebar') && !e.target.closest('[data-menu]')) setOpen(false);
    });
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape') setOpen(false);
    });
  }

  // Keep the current chapter visible in a long sidebar.
  var current = document.querySelector('.sidebar [aria-current="page"]');
  if (current && current.scrollIntoView) current.scrollIntoView({ block: 'nearest' });

  // Mark the section being read in the page's table of contents.
  var tocLinks = Array.prototype.slice.call(document.querySelectorAll('.toc a'));
  if (tocLinks.length && 'IntersectionObserver' in window) {
    var byId = {};
    tocLinks.forEach(function (a) {
      byId[decodeURIComponent(a.getAttribute('href').slice(1))] = a;
    });
    var heads = Object.keys(byId)
      .map(function (id) {
        return document.getElementById(id);
      })
      .filter(Boolean);
    var mark = function () {
      var y = window.scrollY + window.innerHeight * 0.22;
      var here = heads[0];
      heads.forEach(function (h) {
        if (h.getBoundingClientRect().top + window.scrollY <= y) here = h;
      });
      tocLinks.forEach(function (a) {
        a.classList.toggle('here', here && byId[here.id] === a);
      });
    };
    var pending = false;
    window.addEventListener(
      'scroll',
      function () {
        if (pending) return;
        pending = true;
        requestAnimationFrame(function () {
          pending = false;
          mark();
        });
      },
      { passive: true }
    );
    mark();
  }
})();
