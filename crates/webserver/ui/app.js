/* rust-toolkit dashboard — vanilla JS, no build step. See docs/SPEC-dashboard.md (task 9).
 * Server/file data is only ever inserted with textContent / text nodes, never innerHTML. */
(function () {
  'use strict';

  // ---------- Formatting ----------

  var nf = new Intl.NumberFormat('vi-VN');
  var nf1 = new Intl.NumberFormat('vi-VN', { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  var nfPlain = new Intl.NumberFormat('vi-VN', { useGrouping: false, maximumFractionDigits: 0 });

  function fmtNum(n) { return nf.format(Number(n) || 0); }
  function fmtPlain(n) { return nfPlain.format(Number(n) || 0); }
  function fmtPct(p) { return nf1.format(Number(p) || 0) + '%'; }
  function fmtMs(ms) { return nf.format(Math.round(Number(ms) || 0)) + ' ms'; }
  function fmtBytes(n) {
    n = Number(n) || 0;
    if (n < 1024) return nf.format(Math.round(n)) + ' B';
    var units = ['KB', 'MB', 'GB'];
    var v = n / 1024;
    var i = 0;
    while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
    return nf1.format(v) + ' ' + units[i];
  }

  // ---------- DOM helpers ----------

  function $(id) { return document.getElementById(id); }

  /** Create an element. opts: class, text, style (object), on<event>, anything else -> attribute. */
  function el(tag, opts) {
    var node = document.createElement(tag);
    if (opts) {
      Object.keys(opts).forEach(function (k) {
        var v = opts[k];
        if (v === null || v === undefined || v === false) return;
        if (k === 'class') node.className = v;
        else if (k === 'text') node.textContent = String(v);
        else if (k === 'style') Object.assign(node.style, v);
        else if (k.slice(0, 2) === 'on' && typeof v === 'function') node.addEventListener(k.slice(2), v);
        else node.setAttribute(k, v === true ? '' : String(v));
      });
    }
    for (var i = 2; i < arguments.length; i++) {
      var child = arguments[i];
      if (child === null || child === undefined || child === false) continue;
      node.appendChild(typeof child === 'string' ? document.createTextNode(child) : child);
    }
    return node;
  }

  var SVG_NS = 'http://www.w3.org/2000/svg';
  var ICONS = {
    check: ['M3.5 8.5l3 3 6-7'],
    trash: ['M2.5 4.5h11', 'M6.5 4.5V2.75h3V4.5', 'M4 4.5l.75 9h6.5l.75-9', 'M6.75 7v4', 'M9.25 7v4'],
    close: ['M4.5 4.5l7 7', 'M11.5 4.5l-7 7']
  };

  function icon(name) {
    var svg = document.createElementNS(SVG_NS, 'svg');
    var attrs = {
      viewBox: '0 0 16 16', width: '16', height: '16', fill: 'none', stroke: 'currentColor',
      'stroke-width': '1.75', 'stroke-linecap': 'round', 'stroke-linejoin': 'round',
      'aria-hidden': 'true', focusable: 'false', 'class': 'icon'
    };
    Object.keys(attrs).forEach(function (k) { svg.setAttribute(k, attrs[k]); });
    ICONS[name].forEach(function (d) {
      var p = document.createElementNS(SVG_NS, 'path');
      p.setAttribute('d', d);
      svg.appendChild(p);
    });
    return svg;
  }

  function showError(node, message) {
    node.textContent = message;
    node.hidden = false;
  }

  function clearError(node) {
    node.textContent = '';
    node.hidden = true;
  }

  function setMeta(id, parts) {
    $(id).textContent = parts.filter(Boolean).join(' · ');
  }

  // ---------- HTTP ----------

  var NET_ERR = 'Không kết nối được server.';

  /** fetch wrapper: network failure -> NET_ERR; non-2xx -> server's {"error"} message. */
  function apiFetch(url, opts) {
    return fetch(url, opts).then(
      function (res) {
        if (res.ok) return res;
        return res.json().then(
          function (data) {
            var msg = data && typeof data.error === 'string' && data.error ? data.error : '';
            throw new Error(msg || 'Server trả về lỗi ' + res.status + '.');
          },
          function () { throw new Error('Server trả về lỗi ' + res.status + '.'); }
        );
      },
      function () { throw new Error(NET_ERR); }
    );
  }

  function apiJson(url, opts) {
    return apiFetch(url, opts).then(function (res) {
      if (res.status === 204) return null;
      return res.json().catch(function () { throw new Error(NET_ERR); });
    });
  }

  function jsonBody(method, payload) {
    return { method: method, headers: { 'content-type': 'application/json' }, body: JSON.stringify(payload) };
  }

  /** Busy state: button shows "Đang xử lý…", aria-busy, repeat clicks ignored while lock.busy. */
  function runBusy(btn, lock, labelFn, task) {
    if (lock.busy) return;
    lock.busy = true;
    btn.setAttribute('aria-busy', 'true');
    btn.textContent = 'Đang xử lý…';
    Promise.resolve()
      .then(task)
      .catch(function () { /* errors are rendered by the task itself */ })
      .then(function () {
        lock.busy = false;
        btn.removeAttribute('aria-busy');
        btn.textContent = labelFn();
      });
  }

  // ---------- Drop zone ----------

  function setupDropzone(zone, input, onFiles) {
    zone.addEventListener('click', function (e) {
      if (e.target === input) return;
      input.click();
    });
    zone.addEventListener('keydown', function (e) {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        input.click();
      }
    });
    input.addEventListener('change', function () {
      var files = Array.prototype.slice.call(input.files || []);
      input.value = '';
      if (files.length) onFiles(files);
    });
    zone.addEventListener('dragenter', function (e) {
      e.preventDefault();
      zone.classList.add('is-over');
    });
    zone.addEventListener('dragover', function (e) {
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
      zone.classList.add('is-over');
    });
    zone.addEventListener('dragleave', function (e) {
      if (!e.relatedTarget || !zone.contains(e.relatedTarget)) zone.classList.remove('is-over');
    });
    zone.addEventListener('drop', function (e) {
      e.preventDefault();
      zone.classList.remove('is-over');
      var files = Array.prototype.slice.call((e.dataTransfer && e.dataTransfer.files) || []);
      if (files.length) onFiles(files);
    });
  }

  // Dropping a file outside a drop zone must not navigate away from the dashboard.
  window.addEventListener('dragover', function (e) { e.preventDefault(); });
  window.addEventListener('drop', function (e) { e.preventDefault(); });

  // ---------- Routing ----------

  var ROUTES = ['grep', 'squeeze', 'logs', 'images', 'tasks'];

  function route() {
    var name = location.hash.replace(/^#/, '');
    if (ROUTES.indexOf(name) === -1) name = 'grep';
    Array.prototype.forEach.call(document.querySelectorAll('[data-panel]'), function (p) {
      p.hidden = p.getAttribute('data-panel') !== name;
    });
    Array.prototype.forEach.call(document.querySelectorAll('.nav-item'), function (a) {
      if (a.getAttribute('data-route') === name) a.setAttribute('aria-current', 'page');
      else a.removeAttribute('aria-current');
    });
    if (name === 'tasks') Tasks.ensureLoaded();
  }

  // ---------- 1. Tìm kiếm ----------

  (function () {
    var form = $('grep-form');
    var btn = $('grep-submit');
    var errorLine = $('grep-error');
    var output = $('grep-output');
    var lock = { busy: false };
    var MAX_MATCHES = 500;
    var MAX_ERRORS_SHOWN = 5;

    function render(data, path) {
      var matches = Array.isArray(data.matches) ? data.matches : [];
      var errors = Array.isArray(data.errors) ? data.errors : [];
      var frag = document.createDocumentFragment();

      var summary = fmtNum(data.total_matches) + ' kết quả · ' + fmtNum(data.files_matched) + ' file · ' +
        fmtMs(data.elapsed_ms);
      if (data.truncated) summary += ' · chỉ hiện ' + fmtNum(matches.length) + ' đầu tiên';
      frag.appendChild(el('p', { 'class': 'summary', text: summary }));

      if (errors.length) {
        var list = el('ul', { 'class': 'grep-errors' });
        errors.slice(0, MAX_ERRORS_SHOWN).forEach(function (msg) {
          list.appendChild(el('li', { text: String(msg) }));
        });
        if (errors.length > MAX_ERRORS_SHOWN) {
          list.appendChild(el('li', { text: 'và ' + fmtNum(errors.length - MAX_ERRORS_SHOWN) + ' lỗi khác' }));
        }
        frag.appendChild(list);
      }

      if (!matches.length) {
        frag.appendChild(el('p', { 'class': 'empty', text: 'Không tìm thấy kết quả nào.' }));
      }

      // Group by file, preserving server order.
      var groups = new Map();
      matches.forEach(function (m) {
        var key = String(m.path);
        if (!groups.has(key)) groups.set(key, []);
        groups.get(key).push(m);
      });

      groups.forEach(function (rows, filePath) {
        var group = el('div', { 'class': 'file-group' },
          el('div', { 'class': 'file-header' },
            el('span', { 'class': 'file-path', text: filePath }),
            el('span', { 'class': 'badge', text: fmtNum(rows.length) })
          )
        );
        rows.forEach(function (m) {
          var text = el('span', { 'class': 'line-text' });
          (Array.isArray(m.segments) ? m.segments : []).forEach(function (seg) {
            if (seg.m) text.appendChild(el('mark', { text: seg.t }));
            else text.appendChild(document.createTextNode(String(seg.t)));
          });
          group.appendChild(el('div', { 'class': 'line-row' },
            el('span', { 'class': 'line-no', text: fmtPlain(m.line) }),
            text
          ));
        });
        frag.appendChild(group);
      });

      output.replaceChildren(frag);
      setMeta('grep-meta', [path, fmtMs(data.elapsed_ms)]);
    }

    form.addEventListener('submit', function (e) {
      e.preventDefault();
      var pattern = $('grep-pattern').value;
      if (!pattern) {
        $('grep-pattern').focus();
        return;
      }
      var path = $('grep-path').value.trim() || '.';
      var body = {
        pattern: pattern,
        path: path,
        ignore_case: $('grep-ignore-case').checked,
        invert: $('grep-invert').checked,
        hidden: $('grep-hidden').checked,
        max_matches: MAX_MATCHES
      };
      runBusy(btn, lock, function () { return 'Tìm'; }, function () {
        clearError(errorLine);
        return apiJson('/api/grep', jsonBody('POST', body)).then(
          function (data) { render(data || {}, path); },
          function (err) { showError(errorLine, err.message); }
        );
      });
    });
  })();

  // ---------- 2. Nén file ----------

  (function () {
    var zone = $('squeeze-drop');
    var input = $('squeeze-file');
    var chosen = $('squeeze-chosen');
    var btnCompress = $('squeeze-compress');
    var btnDecompress = $('squeeze-decompress');
    var errorLine = $('squeeze-error');
    var output = $('squeeze-output');
    var historyBox = $('squeeze-history');
    var historyList = $('squeeze-history-list');
    var lock = { busy: false };
    var file = null;
    var current = null;
    var history = [];

    function parseFilename(cd) {
      if (!cd) return '';
      var star = /filename\*\s*=\s*[^']*''([^;]+)/i.exec(cd);
      if (star) {
        try { return decodeURIComponent(star[1].trim()); } catch (_) { /* fall through */ }
      }
      var quoted = /filename\s*=\s*"((?:\\.|[^"\\])*)"/i.exec(cd);
      if (quoted) return quoted[1].replace(/\\(.)/g, '$1');
      var bare = /filename\s*=\s*([^;]+)/i.exec(cd);
      return bare ? bare[1].trim() : '';
    }

    function fallbackName(mode, name) {
      if (mode === 'compress') return name + '.huf';
      return /\.huf$/i.test(name) ? name.slice(0, -4) : name + '.out';
    }

    function headerNum(res, name, fallback) {
      var raw = res.headers.get(name);
      var n = raw === null ? NaN : Number(raw);
      return isFinite(n) ? n : fallback;
    }

    function renderCard(r) {
      var card = el('div', { 'class': 'card result-card' },
        el('div', { 'class': 'result-name', text: r.name }),
        el('div', { 'class': 'result-sizes', text: fmtBytes(r.original) + ' → ' + fmtBytes(r.output) })
      );
      if (r.mode === 'compress') {
        var ratio = r.original > 0 ? (r.output / r.original) * 100 : 0;
        card.appendChild(el('div', { 'class': 'ratio' },
          el('div', { 'class': 'ratio-track', 'aria-hidden': 'true' },
            el('div', { 'class': 'ratio-fill', style: { width: Math.min(100, ratio) + '%' } })
          ),
          el('div', { 'class': 'ratio-label', text: fmtPct(ratio) + ' kích thước gốc' })
        ));
      }
      var foot = el('div', { 'class': 'result-foot' }, el('span', { text: fmtMs(r.elapsed) }));
      if (r.verified === 'true') {
        foot.appendChild(el('span', { 'class': 'verified' }, icon('check'), 'Giải nén lại khớp từng byte'));
      } else if (r.verified === 'false') {
        foot.appendChild(el('span', { 'class': 'verified is-bad', text: 'Giải nén lại không khớp' }));
      }
      foot.appendChild(el('a', { 'class': 'btn btn-secondary', href: r.url, download: r.filename, text: 'Tải xuống' }));
      card.appendChild(foot);
      output.replaceChildren(card);
    }

    function renderHistory() {
      historyBox.hidden = history.length === 0;
      var frag = document.createDocumentFragment();
      history.forEach(function (r) {
        frag.appendChild(el('li', { 'class': 'history-item' },
          el('span', { 'class': 'history-name', text: r.name }),
          el('span', {
            'class': 'history-detail',
            text: (r.mode === 'compress' ? 'Nén' : 'Giải nén') + ' · ' + fmtBytes(r.original) + ' → ' +
              fmtBytes(r.output) + ' · ' + fmtMs(r.elapsed)
          }),
          el('a', { 'class': 'link', href: r.url, download: r.filename, text: 'Tải xuống' })
        ));
      });
      historyList.replaceChildren(frag);
    }

    function run(mode, btn, label) {
      if (!file || lock.busy) return;
      var f = file;
      runBusy(btn, lock, function () { return label; }, function () {
        clearError(errorLine);
        var url = '/api/squeeze/' + mode + '?name=' + encodeURIComponent(f.name);
        return apiFetch(url, { method: 'POST', body: f })
          .then(function (res) {
            return res.blob().then(
              function (blob) { return { res: res, blob: blob }; },
              function () { throw new Error(NET_ERR); }
            );
          })
          .then(function (out) {
            var res = out.res;
            var result = {
              mode: mode,
              name: f.name,
              original: headerNum(res, 'x-original-size', f.size),
              output: headerNum(res, 'x-output-size', out.blob.size),
              elapsed: headerNum(res, 'x-elapsed-ms', 0),
              verified: mode === 'compress' ? res.headers.get('x-verified') : null,
              filename: parseFilename(res.headers.get('content-disposition')) || fallbackName(mode, f.name),
              url: URL.createObjectURL(out.blob)
            };
            if (current) history.unshift(current);
            current = result;
            renderCard(result);
            renderHistory();
            setMeta('squeeze-meta', [result.name, fmtBytes(result.original), fmtMs(result.elapsed)]);
          })
          .catch(function (err) { showError(errorLine, err.message); });
      });
    }

    setupDropzone(zone, input, function (files) {
      file = files[0];
      chosen.textContent = file.name + ' · ' + fmtBytes(file.size);
      btnCompress.disabled = false;
      btnDecompress.disabled = false;
      clearError(errorLine);
    });

    btnCompress.addEventListener('click', function () { run('compress', btnCompress, 'Nén'); });
    btnDecompress.addEventListener('click', function () { run('decompress', btnDecompress, 'Giải nén .huf'); });
  })();

  // ---------- 3. Phân tích log ----------

  (function () {
    var zone = $('logs-drop');
    var input = $('logs-file');
    var chosen = $('logs-chosen');
    var btn = $('logs-submit');
    var errorLine = $('logs-error');
    var output = $('logs-output');
    var lock = { busy: false };
    var file = null;
    var chartSeq = 0;

    function stat(label, value, sub) {
      return el('div', { 'class': 'stat' },
        el('div', { 'class': 'stat-label', text: label }),
        el('div', { 'class': 'stat-value', text: value }),
        sub ? el('div', { 'class': 'stat-sub', text: sub }) : null
      );
    }

    function pad2(n) { return (n < 10 ? '0' : '') + n; }

    function hourBuckets(list) {
      var counts = new Map();
      (Array.isArray(list) ? list : []).forEach(function (h) { counts.set(String(h.hour), Number(h.count) || 0); });
      var buckets = [];
      for (var i = 0; i < 24; i++) {
        var hh = pad2(i);
        buckets.push({ label: i % 3 === 0 ? hh : '', name: hh + ':00', count: counts.get(hh) || 0 });
      }
      if (counts.has('unknown')) {
        buckets.push({ label: '?', name: 'Không rõ giờ', count: counts.get('unknown') });
      }
      return buckets;
    }

    function hourChart(list) {
      var buckets = hourBuckets(list);
      var max = 0;
      var total = 0;
      var peak = buckets[0];
      buckets.forEach(function (b) {
        total += b.count;
        if (b.count > max) { max = b.count; peak = b; }
      });

      var block = el('div', { 'class': 'chart-block' }, el('h2', { 'class': 'section-title', text: 'Request theo giờ' }));
      var chart = el('div', {
        'class': 'col-chart',
        role: 'img',
        'aria-label': 'Request theo giờ: tổng ' + fmtNum(total) + ' request' +
          (max > 0 ? ', cao nhất ' + peak.name + ' với ' + fmtNum(max) + ' request' : '')
      });
      var plot = el('div', { 'class': 'col-plot' });
      var labels = el('div', { 'class': 'col-labels', 'aria-hidden': 'true' });
      var tooltip = el('div', { 'class': 'tooltip', 'aria-hidden': 'true' });
      tooltip.hidden = true;

      buckets.forEach(function (b) {
        var bar = el('div', { 'class': 'col-bar' });
        if (b.count > 0 && max > 0) {
          bar.style.height = (b.count / max) * 100 + '%';
          bar.style.minHeight = '1px';
        } else {
          bar.style.height = '0';
        }
        var col = el('div', { 'class': 'col' }, bar);
        col.addEventListener('pointerenter', function () {
          col.classList.add('is-active');
          tooltip.textContent = b.name + ' · ' + fmtNum(b.count) + ' request';
          tooltip.hidden = false;
          var cw = chart.clientWidth;
          var tw = tooltip.offsetWidth;
          var th = tooltip.offsetHeight;
          var center = col.offsetLeft + col.offsetWidth / 2;
          var left = Math.max(0, Math.min(cw - tw, center - tw / 2));
          var top = Math.max(0, bar.offsetTop - th - 6);
          tooltip.style.left = left + 'px';
          tooltip.style.top = top + 'px';
        });
        col.addEventListener('pointerleave', function () {
          col.classList.remove('is-active');
          tooltip.hidden = true;
        });
        plot.appendChild(col);
        labels.appendChild(el('span', { 'class': 'col-label', text: b.label }));
      });

      chart.appendChild(plot);
      chart.appendChild(labels);
      chart.appendChild(tooltip);
      block.appendChild(chart);

      // Accessible table view.
      var tableId = 'hour-table-' + (++chartSeq);
      var tbody = el('tbody');
      buckets.forEach(function (b) {
        tbody.appendChild(el('tr', null,
          el('td', { text: b.name }),
          el('td', { 'class': 'num', text: fmtNum(b.count) })
        ));
      });
      var tableWrap = el('div', { 'class': 'hour-table-wrap', id: tableId },
        el('table', { 'class': 'data-table' },
          el('caption', { 'class': 'visually-hidden', text: 'Request theo giờ' }),
          el('thead', null, el('tr', null,
            el('th', { scope: 'col', text: 'Giờ' }),
            el('th', { scope: 'col', 'class': 'num', text: 'Request' })
          )),
          tbody
        )
      );
      tableWrap.hidden = true;
      var toggle = el('button', {
        type: 'button', 'class': 'table-toggle', 'aria-expanded': 'false', 'aria-controls': tableId,
        text: 'Xem dạng bảng'
      });
      toggle.addEventListener('click', function () {
        var open = tableWrap.hidden;
        tableWrap.hidden = !open;
        toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
        toggle.textContent = open ? 'Ẩn bảng' : 'Xem dạng bảng';
      });
      block.appendChild(toggle);
      block.appendChild(tableWrap);
      return block;
    }

    function statusBars(classes) {
      classes = classes || {};
      var total = 0;
      Object.keys(classes).forEach(function (k) { total += Number(classes[k]) || 0; });
      var rows = [];
      ['1xx', '2xx', '3xx', '4xx', '5xx', 'other'].forEach(function (k) {
        var count = Number(classes[k]) || 0;
        var always = k === '2xx' || k === '3xx' || k === '4xx' || k === '5xx';
        if (always || count > 0) rows.push({ key: k, count: count });
      });

      var list = el('div', { 'class': 'status-rows' });
      rows.forEach(function (r) {
        var pct = total > 0 ? (r.count / total) * 100 : 0;
        var role = (r.key === '2xx' || r.key === '3xx' || r.key === '4xx' || r.key === '5xx') ? r.key : 'other';
        list.appendChild(el('div', { 'class': 'status-row' },
          el('span', { 'class': 'status-label', text: r.key === 'other' ? 'Khác' : r.key }),
          el('div', { 'class': 'status-track', 'aria-hidden': 'true' },
            el('div', { 'class': 'status-fill role-' + role, style: { width: pct + '%' } })
          ),
          el('span', { 'class': 'status-value', text: fmtPct(pct) + ' · ' + fmtNum(r.count) })
        ));
      });
      return el('div', { 'class': 'chart-block' }, el('h2', { 'class': 'section-title', text: 'Mã trạng thái' }), list);
    }

    function topTable(title, keyHeader, items) {
      items = Array.isArray(items) ? items : [];
      var block = el('div', null, el('h2', { 'class': 'section-title', text: title }));
      if (!items.length) {
        block.appendChild(el('p', { 'class': 'empty', text: 'Không có dữ liệu.' }));
        return block;
      }
      var max = 0;
      items.forEach(function (it) { max = Math.max(max, Number(it.count) || 0); });
      var tbody = el('tbody');
      items.forEach(function (it, i) {
        var count = Number(it.count) || 0;
        tbody.appendChild(el('tr', null,
          el('td', { 'class': 'rank', text: fmtNum(i + 1) }),
          el('td', { 'class': 'key', text: String(it.key) }),
          el('td', { 'class': 'num count-col' },
            el('div', { text: fmtNum(count) }),
            el('div', { 'class': 'count-bar-track', 'aria-hidden': 'true' },
              el('div', { 'class': 'count-bar', style: { width: (max > 0 ? (count / max) * 100 : 0) + '%' } })
            )
          )
        ));
      });
      block.appendChild(el('table', { 'class': 'data-table' },
        el('thead', null, el('tr', null,
          el('th', { scope: 'col', 'class': 'rank', text: '#' }),
          el('th', { scope: 'col', text: keyHeader }),
          el('th', { scope: 'col', 'class': 'num count-col', text: 'Số lượng' })
        )),
        tbody
      ));
      return block;
    }

    function render(data, name) {
      var r = data.report || {};
      var frag = document.createDocumentFragment();
      frag.appendChild(el('div', { 'class': 'stats' },
        stat('Tổng dòng', fmtNum(r.total_lines)),
        stat('Đã phân tích', fmtNum(r.parsed), fmtNum(r.unparsed) + ' dòng lỗi'),
        stat('Tổng dung lượng', fmtBytes(r.total_bytes)),
        stat('Trung bình / request', fmtBytes(r.average_bytes))
      ));
      frag.appendChild(hourChart(r.requests_per_hour));
      frag.appendChild(statusBars(r.status_classes));
      frag.appendChild(el('div', { 'class': 'top-grid' },
        topTable('Top đường dẫn', 'Đường dẫn', r.top_paths),
        topTable('Top IP', 'IP', r.top_ips),
        topTable('Top mã HTTP', 'Mã', r.top_status)
      ));
      output.replaceChildren(frag);
      setMeta('logs-meta', [name, fmtBytes(data.input_bytes), fmtMs(data.elapsed_ms)]);
    }

    setupDropzone(zone, input, function (files) {
      file = files[0];
      chosen.textContent = file.name + ' · ' + fmtBytes(file.size);
      btn.disabled = false;
      clearError(errorLine);
    });

    btn.addEventListener('click', function () {
      if (!file) return;
      var f = file;
      var url = '/api/logs/analyze?top=' + encodeURIComponent($('logs-top').value) +
        '&format=' + encodeURIComponent($('logs-format').value);
      runBusy(btn, lock, function () { return 'Phân tích'; }, function () {
        clearError(errorLine);
        return apiJson(url, { method: 'POST', body: f }).then(
          function (data) { render(data || {}, f.name); },
          function (err) { showError(errorLine, err.message); }
        );
      });
    });
  })();

  // ---------- 4. Xử lý ảnh ----------

  (function () {
    var zone = $('images-drop');
    var input = $('images-file');
    var chips = $('images-chips');
    var btn = $('images-submit');
    var errorLine = $('images-error');
    var output = $('images-output');
    var brightness = $('images-brightness');
    var brightnessValue = $('images-brightness-value');
    var lock = { busy: false };
    var files = [];

    function buttonLabel() { return 'Xử lý ' + fmtNum(files.length) + ' ảnh'; }

    function sync() {
      if (!lock.busy) btn.textContent = buttonLabel();
      btn.disabled = files.length === 0;
      var frag = document.createDocumentFragment();
      files.forEach(function (f, i) {
        var remove = el('button', { type: 'button', 'class': 'icon-btn', 'aria-label': 'Bỏ ' + f.name }, icon('close'));
        remove.addEventListener('click', function () {
          files.splice(i, 1);
          sync();
        });
        frag.appendChild(el('li', { 'class': 'chip' },
          el('span', { 'class': 'chip-name', title: f.name, text: f.name }),
          el('span', { 'class': 'chip-size', text: fmtBytes(f.size) }),
          remove
        ));
      });
      chips.replaceChildren(frag);
    }

    function outName(name) {
      var dot = name.lastIndexOf('.');
      var stem = dot > 0 ? name.slice(0, dot) : name;
      return stem + '_out.png';
    }

    function card(r) {
      var name = String(r.name);
      var c = el('div', { 'class': 'image-card' });
      if (r.ok) {
        var preview = el('div', { 'class': 'image-preview' });
        var safe = typeof r.data_url === 'string' && r.data_url.indexOf('data:image/') === 0;
        if (safe) preview.appendChild(el('img', { src: r.data_url, alt: name }));
        c.appendChild(preview);
        c.appendChild(el('div', { 'class': 'image-name', text: name }));
        c.appendChild(el('div', {
          'class': 'image-detail',
          text: fmtPlain(r.in_w) + '×' + fmtPlain(r.in_h) + ' → ' + fmtPlain(r.out_w) + '×' + fmtPlain(r.out_h) +
            ' · ' + fmtBytes(r.out_bytes)
        }));
        if (safe) c.appendChild(el('a', { 'class': 'link', href: r.data_url, download: outName(name), text: 'Tải xuống' }));
      } else {
        c.appendChild(el('div', { 'class': 'image-name', text: name }));
        c.appendChild(el('p', { 'class': 'image-error', text: r.error ? String(r.error) : 'Không xử lý được ảnh.' }));
      }
      return c;
    }

    function render(data, inputBytes) {
      var results = Array.isArray(data.results) ? data.results : [];
      var frag = document.createDocumentFragment();
      frag.appendChild(el('p', {
        'class': 'summary',
        text: fmtNum(results.length) + ' ảnh · ' + fmtNum(data.ok) + ' thành công · ' + fmtNum(data.failed) +
          ' lỗi · ' + fmtMs(data.elapsed_ms)
      }));
      var grid = el('div', { 'class': 'image-grid' });
      results.forEach(function (r) { grid.appendChild(card(r)); });
      frag.appendChild(grid);
      output.replaceChildren(frag);
      setMeta('images-meta', [fmtNum(results.length) + ' ảnh', fmtBytes(inputBytes), fmtMs(data.elapsed_ms)]);
    }

    setupDropzone(zone, input, function (list) {
      files = files.concat(list);
      clearError(errorLine);
      sync();
    });

    brightness.addEventListener('input', function () {
      brightnessValue.textContent = fmtPlain(brightness.value);
    });

    btn.addEventListener('click', function () {
      if (!files.length) return;
      var fd = new FormData();
      var inputBytes = 0;
      files.forEach(function (f) {
        fd.append('files', f, f.name);
        inputBytes += f.size;
      });
      var width = $('images-width').value.trim();
      var height = $('images-height').value.trim();
      var crop = $('images-crop').value.trim();
      var bright = Number(brightness.value) || 0;
      if (width) fd.append('width', width);
      if (height) fd.append('height', height);
      if (crop) fd.append('crop', crop);
      if (bright !== 0) fd.append('brightness', String(bright));
      if ($('images-grayscale').checked) fd.append('grayscale', 'true');

      runBusy(btn, lock, buttonLabel, function () {
        clearError(errorLine);
        return apiJson('/api/images/process', { method: 'POST', body: fd }).then(
          function (data) { render(data || {}, inputBytes); },
          function (err) { showError(errorLine, err.message); }
        );
      });
    });

    sync();
  })();

  // ---------- 5. Công việc ----------

  var Tasks = (function () {
    var form = $('tasks-form');
    var inputBox = $('tasks-input');
    var btn = $('tasks-submit');
    var errorLine = $('tasks-error');
    var output = $('tasks-output');
    var pills = Array.prototype.slice.call(document.querySelectorAll('.pill[data-filter]'));
    var lock = { busy: false };
    var tasks = [];
    var filter = 'all';
    var loaded = false;
    var loading = false;
    var editingId = null;

    function replaceTask(updated) {
      for (var i = 0; i < tasks.length; i++) {
        if (tasks[i].id === updated.id) { tasks[i] = updated; return; }
      }
    }

    function findTask(id) {
      for (var i = 0; i < tasks.length; i++) if (tasks[i].id === id) return tasks[i];
      return null;
    }

    function taskUrl(id) { return '/tasks/' + encodeURIComponent(String(id)); }

    function fail(err) { showError(errorLine, err.message); }

    function focusTitle(id) {
      var row = output.querySelector('[data-id="' + String(id).replace(/[^0-9A-Za-z_-]/g, '') + '"]');
      var title = row && row.querySelector('.task-title');
      if (title) title.focus();
    }

    function toggleDone(task, checked) {
      clearError(errorLine);
      apiJson(taskUrl(task.id), jsonBody('PUT', { done: checked })).then(
        function (updated) {
          if (updated) replaceTask(updated);
          render();
        },
        function (err) { fail(err); render(); }
      );
    }

    function remove(task) {
      clearError(errorLine);
      apiFetch(taskUrl(task.id), { method: 'DELETE' }).then(
        function () {
          tasks = tasks.filter(function (t) { return t.id !== task.id; });
          render();
          inputBox.focus();
        },
        fail
      );
    }

    function startEdit(id) {
      editingId = id;
      render();
      var field = output.querySelector('.task-edit');
      if (field) { field.focus(); field.select(); }
    }

    function cancelEdit(id, refocus) {
      if (editingId !== id) return;
      editingId = null;
      render();
      if (refocus) focusTitle(id);
    }

    function commitEdit(task, value) {
      if (editingId !== task.id) return;
      var next = value.trim();
      if (!next || next === task.title) { cancelEdit(task.id, true); return; }
      var old = task.title;
      editingId = null;
      task.title = next; // optimistic; replaced by the server copy below
      render();
      focusTitle(task.id);
      clearError(errorLine);
      apiJson(taskUrl(task.id), jsonBody('PUT', { title: next })).then(
        function (updated) {
          if (updated) replaceTask(updated);
          render();
        },
        function (err) {
          var t = findTask(task.id);
          if (t) t.title = old;
          fail(err);
          render();
        }
      );
    }

    function row(task) {
      var li = el('li', { 'class': 'task-row' + (task.done ? ' is-done' : ''), 'data-id': String(task.id) });
      var check = el('input', { type: 'checkbox', 'aria-label': String(task.title) });
      check.checked = !!task.done;
      check.addEventListener('change', function () { toggleDone(task, check.checked); });
      li.appendChild(check);

      if (editingId === task.id) {
        var field = el('input', { type: 'text', 'class': 'input task-edit', 'aria-label': 'Sửa công việc' });
        field.value = String(task.title);
        field.addEventListener('keydown', function (e) {
          if (e.key === 'Enter') { e.preventDefault(); commitEdit(task, field.value); }
          else if (e.key === 'Escape') { e.preventDefault(); cancelEdit(task.id, true); }
        });
        field.addEventListener('blur', function () { cancelEdit(task.id, false); });
        li.appendChild(field);
      } else {
        var title = el('span', { 'class': 'task-title', tabindex: '0', text: String(task.title) });
        title.addEventListener('dblclick', function () { startEdit(task.id); });
        title.addEventListener('keydown', function (e) {
          if (e.key === 'Enter' || e.key === 'F2') { e.preventDefault(); startEdit(task.id); }
        });
        li.appendChild(title);
      }

      var del = el('button', { type: 'button', 'class': 'icon-btn', 'aria-label': 'Xóa' }, icon('trash'));
      del.addEventListener('click', function () { remove(task); });
      li.appendChild(del);
      return li;
    }

    function render() {
      var doneCount = tasks.filter(function (t) { return t.done; }).length;
      $('tasks-count-all').textContent = fmtNum(tasks.length);
      $('tasks-count-active').textContent = fmtNum(tasks.length - doneCount);
      $('tasks-count-done').textContent = fmtNum(doneCount);
      pills.forEach(function (p) {
        p.setAttribute('aria-pressed', p.getAttribute('data-filter') === filter ? 'true' : 'false');
      });

      if (!loaded) { output.replaceChildren(); return; }
      if (!tasks.length) {
        output.replaceChildren(el('p', { 'class': 'empty', text: 'Thêm công việc đầu tiên của bạn ở trên.' }));
        return;
      }
      var visible = tasks.filter(function (t) {
        return filter === 'all' || (filter === 'done' ? t.done : !t.done);
      });
      if (!visible.length) {
        output.replaceChildren(el('p', { 'class': 'empty', text: 'Không có công việc nào ở mục này.' }));
        return;
      }
      var list = el('ul', { 'class': 'task-list' });
      visible.forEach(function (t) { list.appendChild(row(t)); });
      output.replaceChildren(list);
    }

    function ensureLoaded() {
      if (loaded || loading) return;
      loading = true;
      clearError(errorLine);
      apiJson('/tasks').then(
        function (data) {
          tasks = Array.isArray(data) ? data : [];
          loaded = true;
          loading = false;
          render();
        },
        function (err) {
          loading = false; // retried on the next visit to #tasks
          fail(err);
        }
      );
    }

    form.addEventListener('submit', function (e) {
      e.preventDefault();
      var title = inputBox.value.trim();
      if (!title) { inputBox.focus(); return; }
      runBusy(btn, lock, function () { return 'Thêm'; }, function () {
        clearError(errorLine);
        return apiJson('/tasks', jsonBody('POST', { title: title })).then(
          function (task) {
            if (task) tasks.push(task);
            inputBox.value = '';
            render();
          },
          fail
        );
      });
    });

    pills.forEach(function (p) {
      p.addEventListener('click', function () {
        filter = p.getAttribute('data-filter');
        editingId = null;
        render();
      });
    });

    render();
    return { ensureLoaded: ensureLoaded };
  })();

  window.addEventListener('hashchange', route);
  route();
})();
